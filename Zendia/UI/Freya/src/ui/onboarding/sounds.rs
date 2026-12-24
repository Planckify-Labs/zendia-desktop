/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What onboarding sounds like: soft tones on one five-note scale (C major pentatonic), made here and not recorded, so
//! whatever sounds together goes together.
//!
//! A thread holds the sound card, since opening it takes a while. It lets go of it when nothing has been heard for some
//! time and when onboarding is over. Without a sound card, onboarding is silent.

use super::stage::cue::Cue;
use super::stage::keys::Tap;
use super::stage::play::Step;
use super::stage::ready::Mode;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, FromSample, SampleFormat, SizedSample, StreamConfig};
use std::f32::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// How loud all of it is.
const LOUDNESS: f32 = 0.24;
/// Everything above this is softened, Hz.
const SOFT_ABOVE: f32 = 3400.0;
/// As many voices as may sound at once.
const VOICES: usize = 32;
/// How long turning the sound on or off takes, s.
const RAMP: f32 = 0.02;
/// How far ahead the sound card is given its sound: what's heard comes this much after what's seen, s.
const AHEAD: f32 = 0.04;
/// The sound card is let go when nothing was heard for this long.
const IDLE: Duration = Duration::from_secs(20);
/// Longer than the longest cue, for the last one to ring out.
const RING_OUT: Duration = Duration::from_millis(1300);

const C5: f32 = 523.25;
const D5: f32 = 587.33;
const E5: f32 = 659.25;
const G5: f32 = 783.99;
const A5: f32 = 880.0;
const C6: f32 = 1046.5;
/// Things go into the sidebar up this ladder.
const LADDER: [f32; 9] = [C5, D5, E5, G5, A5, C6, 1174.66, 1318.51, 1567.98];

/// The moments climb the scale, once while setting up and once more on the look round.
fn note_of(step: Step) -> f32 {
    match step {
        Step::Hello | Step::Name => C5,
        Step::Light | Step::Ads => D5,
        Step::Move | Step::Errand => E5,
        Step::Apps | Step::Command => G5,
        Step::Ready | Step::Keys => A5,
        Step::End => C6,
    }
}

fn note_at(ladder: &[f32], at: usize) -> f32 {
    ladder[at.min(ladder.len() - 1)]
}

#[derive(Clone, Copy, Debug)]
struct Voice {
    /// It slides from the first to the second, a little past it, and ends on the third, Hz.
    from: f32,
    note: f32,
    to: f32,
    /// A short knock instead of a tone.
    knock: bool,
    after: f32,
    attack: f32,
    lasts: f32,
    gain: f32,
    /// How much of the octave above is in it.
    above: f32,
    age: f32,
    phase: f32,
    phase_above: f32,
}

impl Voice {
    fn tone(note: f32, from: f32, lasts: f32, gain: f32, above: f32) -> Self {
        Self {
            from,
            note,
            to: note,
            knock: false,
            after: 0.0,
            attack: 0.008,
            lasts,
            gain,
            above,
            age: 0.0,
            phase: 0.0,
            phase_above: 0.0,
        }
    }

    fn knock(note: f32, lasts: f32, gain: f32) -> Self {
        Self {
            to: note * 0.42,
            knock: true,
            attack: 0.003,
            ..Self::tone(note, note, lasts, gain, 0.0)
        }
    }

    fn after(mut self, secs: f32) -> Self {
        self.after = secs;
        self
    }

    fn ending_on(mut self, note: f32) -> Self {
        self.to = note;
        self
    }

    fn pitch(&self, at: f32) -> f32 {
        let slide = |from: f32, to: f32, share: f32| from * (to / from).powf(share.clamp(0.0, 1.0));
        if self.knock || (self.from - self.note).abs() < 0.01 {
            return slide(self.from, self.to, at / self.lasts);
        }
        let (rises, settles) = (0.055_f32.min(self.lasts * 0.35), 0.12_f32.min(self.lasts * 0.65));
        let past = self.note * 1.025;
        if at <= rises {
            slide(self.from, past, at / rises)
        } else {
            slide(past, self.to, (at - rises) / (settles - rises))
        }
    }

    /// Fast up, then slowly down to nothing by `lasts`.
    fn swell(&self, at: f32, lasts: f32) -> f32 {
        if at < self.attack {
            at / self.attack
        } else {
            0.0001_f32.powf(((at - self.attack) / (lasts - self.attack)).min(1.0))
        }
    }

    /// The next sample. None once it's over.
    fn next(&mut self, dt: f32) -> Option<f32> {
        let at = self.age - self.after;
        self.age += dt;
        if at < 0.0 {
            return Some(0.0);
        }
        if at >= self.lasts {
            return None;
        }
        self.phase = (self.phase + self.pitch(at) * dt).fract();
        let wave = if self.knock {
            triangle(self.phase)
        } else {
            (self.phase * TAU).sin()
        };
        let mut sum = wave * self.swell(at, self.lasts);
        let above_lasts = self.lasts * 0.72;
        if self.above > 0.0 && at < above_lasts {
            self.phase_above = (self.phase_above + self.note * 2.0 * dt).fract();
            sum += triangle(self.phase_above) * self.swell(at, above_lasts) * self.above;
        }
        Some(sum * self.gain)
    }
}

fn triangle(phase: f32) -> f32 {
    1.0 - 4.0 * ((phase + 0.25).fract() - 0.5).abs()
}

fn chord(notes: &[f32], apart: f32, lasts: f32, slide: f32, gain: f32, less: f32, above: f32) -> Vec<Voice> {
    let voice = |(at, note): (usize, &f32)| {
        let at = at as f32;
        Voice::tone(*note, note * slide, lasts, gain - at * less, above).after(at * apart)
    };
    notes.iter().enumerate().map(voice).collect()
}

/// What a cue sounds like.
fn voices(cue: Cue) -> Vec<Voice> {
    let plop = |note: f32| Voice::tone(note, note * 0.84, 0.24, 0.34, 0.16);
    match cue {
        Cue::Start => chord(&[C5, E5, G5, C6], 0.055, 0.48, 0.96, 0.24, 0.02, 0.18),
        Cue::Step { to, back: false } => {
            let (note, below) = (note_of(to), note_of(to) * 0.75);
            vec![
                Voice::tone(below, below, 0.14, 0.18, 0.08),
                Voice::tone(note, note * 0.9, 0.26, 0.30, 0.16).after(0.055),
            ]
        }
        Cue::Step { to, back: true } => {
            let (note, over) = (note_of(to), note_of(to) * 1.12);
            vec![
                Voice::tone(over, over, 0.13, 0.18, 0.06),
                Voice::tone(note, note * 1.05, 0.22, 0.24, 0.10).after(0.05),
            ]
        }
        Cue::Light(light) => vec![plop(note_at(&LADDER, light))],
        Cue::Choose(true) => vec![
            Voice::knock(1600.0, 0.028, 0.09),
            Voice::tone(E5, E5 * 0.88, 0.16, 0.24, 0.12),
        ],
        Cue::Choose(false) => vec![
            Voice::knock(1050.0, 0.028, 0.09),
            Voice::tone(440.0, 440.0 * 1.08, 0.16, 0.24, 0.12),
        ],
        Cue::Into(count) => {
            let note = note_at(&LADDER, count.saturating_sub(1));
            vec![
                Voice::knock(1700.0, 0.028, 0.08),
                Voice::tone(note, note * 0.86, 0.22, 0.28, 0.20),
            ]
        }
        Cue::Out(count) => {
            let note = note_at(&LADDER, count.saturating_sub(1));
            vec![Voice::tone(note * 0.75, note * 0.85, 0.15, 0.18, 0.06).ending_on(note * 0.70)]
        }
        Cue::Key(tap) => {
            let note = match tap {
                Tap::Letter('j') => G5,
                Tap::Letter('k') => A5,
                Tap::Letter(_) => C6,
                _ => D5,
            };
            vec![Voice::knock(note, 0.028, 0.1)]
        }
        Cue::Mode(mode) => vec![plop(match mode {
            Mode::Browse => C5,
            Mode::Type => D5,
            Mode::Select => E5,
        })],
        Cue::Clear => {
            let ping = |at: f32| Voice::tone(1174.66, 987.77, 0.11, 0.18, 0.10).after(at);
            vec![ping(0.0), ping(0.09), ping(0.18)]
        }
        Cue::Done => vec![
            Voice::tone(G5, G5 * 0.96, 0.2, 0.2, 0.14),
            Voice::tone(C6, C6 * 0.96, 0.34, 0.22, 0.16).after(0.09),
        ],
        Cue::Finish => chord(&[C5, E5, G5, 987.77, 1174.66], 0.048, 0.68, 0.98, 0.22, 0.018, 0.22),
    }
}

/// Takes the edge off: a second-order low-pass filter.
struct Softener {
    feed: [f32; 3],
    back: [f32; 2],
    kept: [f32; 2],
}

impl Softener {
    fn new(rate: f32) -> Self {
        let turn = TAU * SOFT_ABOVE.min(rate * 0.45) / rate;
        let width = turn.sin() / (2.0 * 0.7);
        let (all, edge) = (1.0 + width, 1.0 - turn.cos());
        Self {
            feed: [edge / 2.0 / all, edge / all, edge / 2.0 / all],
            back: [-2.0 * turn.cos() / all, (1.0 - width) / all],
            kept: [0.0; 2],
        }
    }

    fn next(&mut self, sample: f32) -> f32 {
        let soft = self.feed[0] * sample + self.kept[0];
        self.kept[0] = self.feed[1] * sample - self.back[0] * soft + self.kept[1];
        self.kept[1] = self.feed[2] * sample - self.back[1] * soft;
        soft
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum News {
    Cue(Cue),
    Mute(bool),
}

struct Synth {
    voices: Vec<Voice>,
    softener: Softener,
    rate: f32,
    muted: bool,
    level: f32,
}

impl Synth {
    fn new(rate: f32) -> Self {
        Self {
            voices: Vec::with_capacity(VOICES),
            softener: Softener::new(rate),
            rate,
            muted: false,
            level: 1.0,
        }
    }

    fn hear(&mut self, news: News) {
        match news {
            News::Mute(muted) => {
                self.muted = muted;
                // With nothing playing, there's nothing to fade in, and what comes next is heard whole.
                if !muted && self.voices.is_empty() {
                    self.level = 1.0;
                }
            }
            News::Cue(cue) => {
                // With no room left, the new ones are left out: one that's cut off would click.
                let room = VOICES - self.voices.len();
                self.voices.extend(voices(cue).into_iter().take(room));
            }
        }
    }

    fn next(&mut self) -> f32 {
        let step = 1.0 / (RAMP * self.rate);
        self.level = if self.muted {
            (self.level - step).max(0.0)
        } else {
            (self.level + step).min(1.0)
        };
        if self.level == 0.0 {
            self.voices.clear();
        }
        let (mut sum, dt) = (0.0, 1.0 / self.rate);
        self.voices.retain_mut(|voice| match voice.next(dt) {
            Some(sample) => {
                sum += sample;
                true
            }
            None => false,
        });
        (self.softener.next(sum) * LOUDNESS * self.level).clamp(-0.95, 0.95)
    }
}

/// Onboarding's sounds, for as long as it's open.
pub struct Sounds(Sender<News>);

impl Sounds {
    /// Opens the sound card, so the first press is heard at once.
    pub fn open() -> Self {
        let (say, heard) = channel();
        let thread = std::thread::Builder::new().name("zendia-onboarding-sounds".into());
        if let Err(error) = thread.spawn(move || hold(&heard)) {
            eprintln!("zendia: onboarding has no sound: {error}");
        }
        Self(say)
    }

    pub fn play(&self, cue: Cue) {
        let _ = self.0.send(News::Cue(cue));
    }

    pub fn mute(&self, muted: bool) {
        let _ = self.0.send(News::Mute(muted));
    }
}

/// The sound card while it's open.
struct Output {
    _stream: cpal::Stream,
    say: Sender<News>,
    /// It stopped working: unplugged, say.
    broken: Arc<AtomicBool>,
}

/// Passes on what's heard, until onboarding is over.
fn hold(heard: &Receiver<News>) {
    let mut output = open_output();
    let mut muted = false;
    loop {
        match heard.recv_timeout(IDLE) {
            Ok(news) => {
                if output
                    .as_ref()
                    .is_some_and(|output| output.broken.load(Ordering::Relaxed))
                {
                    output = None;
                }
                if let News::Mute(now) = news {
                    muted = now;
                } else if output.is_none() && !muted {
                    output = open_output();
                }
                if let Some(output) = &output {
                    let _ = output.say.send(news);
                }
            }
            Err(RecvTimeoutError::Timeout) => output = None,
            Err(RecvTimeoutError::Disconnected) => {
                if output.is_some() {
                    std::thread::sleep(RING_OUT);
                }
                return;
            }
        }
    }
}

fn open_output() -> Option<Output> {
    let device = cpal::default_host().default_output_device()?;
    let config = device.default_output_config().ok()?;
    let format = config.sample_format();
    let usual = config.config();
    let ahead = StreamConfig {
        buffer_size: BufferSize::Fixed((usual.sample_rate.0 as f32 * AHEAD) as u32),
        ..usual.clone()
    };
    // Not every sound card takes a wish.
    let opened = [ahead, usual].into_iter().find_map(|config| match format {
        SampleFormat::F32 => play_on::<f32>(&device, &config),
        SampleFormat::I16 => play_on::<i16>(&device, &config),
        SampleFormat::I32 => play_on::<i32>(&device, &config),
        SampleFormat::U16 => play_on::<u16>(&device, &config),
        SampleFormat::U8 => play_on::<u8>(&device, &config),
        _ => None,
    });
    if opened.is_none() {
        eprintln!("zendia: onboarding has no sound: the sound card can't be opened");
    }
    opened
}

fn play_on<T: SizedSample + FromSample<f32>>(device: &cpal::Device, config: &StreamConfig) -> Option<Output> {
    let (say, heard) = channel();
    let broken = Arc::new(AtomicBool::new(false));
    let mut synth = Synth::new(config.sample_rate.0 as f32);
    let channels = usize::from(config.channels).max(1);
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                while let Ok(news) = heard.try_recv() {
                    synth.hear(news);
                }
                for frame in data.chunks_mut(channels) {
                    frame.fill(T::from_sample(synth.next()));
                }
            },
            {
                let broken = Arc::clone(&broken);
                move |error| {
                    if matches!(error, cpal::StreamError::DeviceNotAvailable) {
                        broken.store(true, Ordering::Relaxed);
                    }
                }
            },
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some(Output {
        _stream: stream,
        say,
        broken,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn every_cue() -> Vec<Cue> {
        let steps = Step::ALL
            .into_iter()
            .flat_map(|to| [false, true].map(|back| Cue::Step { to, back }));
        let counted = (0..12).flat_map(|at| [Cue::Light(at), Cue::Into(at), Cue::Out(at)]);
        let modes = [Mode::Browse, Mode::Type, Mode::Select].map(Cue::Mode);
        let taps = [
            Tap::Letter('j'),
            Tap::Letter('k'),
            Tap::Letter('s'),
            Tap::Space,
            Tap::Escape,
        ]
        .map(Cue::Key);
        let others = [
            Cue::Start,
            Cue::Choose(true),
            Cue::Choose(false),
            Cue::Clear,
            Cue::Done,
            Cue::Finish,
        ];
        steps.chain(counted).chain(modes).chain(taps).chain(others).collect()
    }

    fn render(synth: &mut Synth, secs: f32) -> Vec<f32> {
        (0..(RATE * secs) as usize).map(|_| synth.next()).collect()
    }

    fn loudest(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0, |most, sample| sample.abs().max(most))
    }

    #[test]
    fn every_cue_is_heard_and_rings_out_without_a_click() {
        for cue in every_cue() {
            let mut synth = Synth::new(RATE);
            synth.hear(News::Cue(cue));
            let samples = render(&mut synth, RING_OUT.as_secs_f32());
            let most = loudest(&samples);
            assert!((0.004..0.3).contains(&most), "{cue:?} is {most} loud");
            let jump = samples
                .windows(2)
                .map(|two| (two[1] - two[0]).abs())
                .fold(0.0, f32::max);
            assert!(jump < 0.04, "{cue:?} jumps by {jump}");
            assert!(synth.voices.is_empty(), "{cue:?} doesn't end");
            assert!(loudest(&samples[samples.len() - 100..]) < 1e-5, "{cue:?} is cut off");
        }
    }

    #[test]
    fn however_much_happens_it_stays_bearable() {
        let mut synth = Synth::new(RATE);
        for _ in 0..40 {
            synth.hear(News::Cue(Cue::Finish));
        }
        assert_eq!(synth.voices.len(), VOICES);
        assert!(loudest(&render(&mut synth, 1.0)) <= 0.95);
    }

    #[test]
    fn muted_it_fades_out_at_once_and_forgets_what_was_playing() {
        let mut synth = Synth::new(RATE);
        synth.hear(News::Cue(Cue::Finish));
        render(&mut synth, 0.1);
        synth.hear(News::Mute(true));
        render(&mut synth, RAMP * 2.0);
        assert!(loudest(&render(&mut synth, 0.2)) < 1e-4);
        synth.hear(News::Mute(false));
        assert!(loudest(&render(&mut synth, 0.2)) < 1e-4);

        let first = |synth: &mut Synth| {
            synth.hear(News::Cue(Cue::Choose(true)));
            loudest(&render(synth, 0.3))
        };
        synth.hear(News::Mute(true));
        render(&mut synth, RAMP * 2.0);
        synth.hear(News::Mute(false));
        assert!((first(&mut synth) - first(&mut Synth::new(RATE))).abs() < 1e-3);
    }
}

/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What dictation makes of what a site's page tells: whether a press did anything, whether all that was said has
//! reached the site, and whether the site has written all of it down.

use std::time::Duration;

/// How the microphone of a page does, as the engine tells it (`run_kept_microphone_command`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageMicrophone {
    /// The page's own tracks that are live: the site listens.
    pub tracks: u64,
    /// The browser keeps a microphone for the page.
    pub kept: bool,
    /// It hears, or will in a moment.
    pub opens: bool,
    pub failed: bool,
    pub heard: Duration,
    pub loudest: f64,
    pub voice: bool,
    /// Nothing more is heard: the user is done.
    pub closed: bool,
    /// How much of what was heard the site still has to get.
    pub behind: Duration,
    /// How long ago the last sound of a voice went to the site.
    pub voice_left: Option<Duration>,
    /// The site stopped by itself, and the user said something that it did not get, or not well.
    pub unread_voice: bool,
    /// When the page's own microphone caught its first sound, in nanoseconds of a clock that all pages share.
    pub began_at: Option<i64>,
}

impl PageMicrophone {
    /// `None` where the engine has no such microphone, or the page is gone.
    pub fn from_json(value: Option<&serde_json::Value>) -> Option<Self> {
        let value = value?.as_object()?;
        let number = |name: &str| value.get(name).and_then(serde_json::Value::as_i64).unwrap_or(0);
        let flag = |name: &str| value.get(name).and_then(serde_json::Value::as_bool).unwrap_or(false);
        let milliseconds = |name: &str| Duration::from_millis(number(name).max(0) as u64);
        let stage = value.get("stage").and_then(serde_json::Value::as_str).unwrap_or("");
        Some(Self {
            tracks: number("tracks").max(0) as u64,
            kept: flag("kept"),
            opens: matches!(stage, "open" | "opening"),
            failed: stage == "failed",
            heard: milliseconds("heard_ms"),
            loudest: value.get("loudest").and_then(serde_json::Value::as_f64).unwrap_or(0.0),
            voice: flag("voice"),
            closed: flag("closed"),
            behind: milliseconds("behind_ms"),
            voice_left: value
                .get("voice_left_ms_ago")
                .and_then(serde_json::Value::as_i64)
                .and_then(|value| u64::try_from(value).ok())
                .map(Duration::from_millis),
            unread_voice: flag("unread_voice"),
            began_at: value.get("began_at").and_then(serde_json::Value::as_i64),
        })
    }

    /// The user is done and said nothing.
    pub fn nothing_was_said(&self) -> bool {
        self.kept && self.closed && !self.voice
    }

    /// Not even the noise of a room: the microphone is muted, or another one is the right one.
    pub fn is_dead(&self) -> bool {
        self.kept && self.heard >= Duration::from_millis(600) && self.loudest < 0.00005
    }
}

/// What the page tells about a press of its microphone button.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageCheck {
    pub login: bool,
    /// The click arrived at the button.
    pub hit: bool,
    /// The button, or those next to it, changed since.
    pub reacted: bool,
    pub stop_hit: bool,
    /// The button is what it was before the press.
    pub at_rest: bool,
    pub microphone: Option<PageMicrophone>,
}

impl PageCheck {
    pub fn from_json(value: &serde_json::Value) -> Self {
        let flag = |name: &str| value.get(name).and_then(serde_json::Value::as_bool).unwrap_or(false);
        Self {
            login: flag("login"),
            hit: flag("hit"),
            reacted: flag("reacted"),
            stop_hit: flag("stop_hit"),
            at_rest: flag("at_rest"),
            microphone: PageMicrophone::from_json(value.get("microphone")),
        }
    }
}

/// What to do about a press that has not made the site listen yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterPress {
    Wait,
    PressAgain,
    GiveUp,
}

/// A click can get lost: the page moved the button, replaced it, or had not begun to listen for clicks. A site that did
/// react is left alone, since another press would stop what it is starting.
pub fn after_press(check: &PageCheck, since_press: Duration) -> AfterPress {
    let limit = if check.reacted {
        Duration::from_millis(10_000)
    } else if check.hit {
        Duration::from_millis(2_500)
    } else {
        Duration::from_millis(600)
    };
    if since_press < limit {
        AfterPress::Wait
    } else if check.reacted {
        AfterPress::GiveUp
    } else {
        AfterPress::PressAgain
    }
}

/// How far a site that writes along while the user speaks is with it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WritesAlong {
    /// How long ago its text last changed.
    pub text_age: Option<Duration>,
    /// How long it took from the first sound of a voice to the first text, now or the last time.
    pub takes: Option<Duration>,
}

/// Whether the site has got all that was said, and may be told to stop listening.
///
/// A site that writes along is given the time it takes to write the last words too: told to stop, it may drop what it
/// has not finished.
pub fn site_heard_everything(microphone: &PageMicrophone, writes_along: Option<WritesAlong>) -> bool {
    /// What is on its way through the page.
    const IN_THE_PAGE: Duration = Duration::from_millis(250);
    const SETTLED: Duration = Duration::from_millis(300);
    const LONGEST: Duration = Duration::from_millis(6_000);
    if !microphone.closed || !microphone.behind.is_zero() {
        return false;
    }
    let Some(voice_left) = microphone.voice_left else {
        // A site that has the microphone may take a moment to begin to read it.
        return !microphone.voice;
    };
    if voice_left < IN_THE_PAGE {
        return false;
    }
    let Some(writing) = writes_along else {
        return true;
    };
    voice_left >= LONGEST
        || (voice_left >= last_words_take(writing.takes) && writing.text_age.is_none_or(|age| age >= SETTLED))
}

/// How long to wait for the last words of a site that takes so long to write its first.
pub fn last_words_take(first_words_take: Option<Duration>) -> Duration {
    first_words_take
        .map_or(Duration::from_millis(1_200), |takes| {
            takes * 7 / 5 + Duration::from_millis(250)
        })
        .clamp(Duration::from_millis(400), Duration::from_millis(5_000))
}

/// How far a site is with writing down what it heard, once it was told to stop.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Writing {
    pub has_text: bool,
    /// The text changed after the last sound of a voice went to the site: it has the last words.
    pub text_has_last_words: bool,
    /// The last words may still be on their way, at the pace the site writes. One that stops by itself owes them.
    pub owes_words: bool,
    /// How long nothing changed, neither the text nor the site's microphone.
    pub quiet_for: Duration,
    /// The site's button is back to what it was before: it does nothing more, or does not show that it does.
    pub at_rest: bool,
    pub voice: bool,
    /// The text had settled before the site was told to stop.
    pub was_settled: bool,
    /// How long the user spoke.
    pub heard: Duration,
    pub since_stop: Duration,
}

pub const NOTHING_WRITTEN: &str = "nothing was written";

/// Why the site is done writing, or `None` while there may be more to come.
pub fn done_writing(writing: &Writing) -> Option<&'static str> {
    let seconds = Duration::from_millis;
    if writing.since_stop >= seconds(if writing.at_rest { 20_000 } else { 60_000 }) {
        return Some("timed out");
    }
    if writing.has_text && writing.owes_words {
        return None;
    }
    let (wait, why) = match (writing.has_text, writing.text_has_last_words, writing.at_rest) {
        (true, true, true) if writing.was_settled => (seconds(350), "the text settled"),
        (true, true, true) => (seconds(500), "the text settled"),
        (true, true, false) => (seconds(1_500), "the text settled"),
        (true, false, true) => (seconds(2_500), "the text settled without its last words"),
        (true, false, false) => (seconds(8_000), "the text settled without its last words"),
        (false, _, true) if !writing.voice => (seconds(400), "nothing was said"),
        (false, _, _) if !writing.voice => (seconds(1_500), "nothing was said"),
        (false, _, true) => (seconds(5_000), NOTHING_WRITTEN),
        // It writes down a recording, which takes longer the longer that is.
        (false, _, false) => (
            (seconds(8_000) + writing.heard / 2).min(seconds(30_000)),
            NOTHING_WRITTEN,
        ),
    };
    (writing.quiet_for >= wait).then_some(why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn spoken(voice_left: Option<u64>, behind: u64) -> PageMicrophone {
        PageMicrophone {
            kept: true,
            opens: true,
            closed: true,
            voice: true,
            loudest: 0.1,
            behind: ms(behind),
            voice_left: voice_left.map(Duration::from_millis),
            ..Default::default()
        }
    }

    #[test]
    fn the_state_of_the_microphone_is_read_from_the_page() {
        let state = json!({
            "tracks": 1, "kept": true, "stage": "open", "given": 1, "heard_ms": 1500, "loudest": 0.08, "voice": true,
            "closed": true, "read": true, "behind_ms": 320, "voice_left_ms_ago": 90
        });
        let microphone = PageMicrophone::from_json(Some(&state)).unwrap();
        assert_eq!(
            (microphone.tracks, microphone.opens, microphone.closed),
            (1, true, true)
        );
        assert_eq!((microphone.heard, microphone.behind), (ms(1500), ms(320)));
        assert_eq!(microphone.voice_left, Some(ms(90)));

        let unread = json!({"tracks": 0, "kept": true, "stage": "opening", "voice_left_ms_ago": -1});
        let microphone = PageMicrophone::from_json(Some(&unread)).unwrap();
        assert!(microphone.opens && microphone.voice_left.is_none());

        // A page that has just been replaced, or an engine without it.
        assert_eq!(PageMicrophone::from_json(None), None);
        assert_eq!(PageMicrophone::from_json(Some(&serde_json::Value::Null)), None);
        assert!(!PageMicrophone::from_json(Some(&json!({"tracks": 0}))).unwrap().kept);
    }

    #[test]
    fn a_tap_on_the_key_says_nothing_but_a_quick_word_does() {
        let mut microphone = spoken(None, 200);
        assert!(!microphone.nothing_was_said());
        microphone.voice = false;
        assert!(microphone.nothing_was_said());
        // Still held: the word may yet come.
        microphone.closed = false;
        assert!(!microphone.nothing_was_said());
    }

    #[test]
    fn a_muted_microphone_is_told_from_a_quiet_room() {
        let room = PageMicrophone {
            kept: true,
            heard: ms(2_000),
            loudest: 0.0004,
            ..Default::default()
        };
        assert!(!room.is_dead());
        let muted = PageMicrophone { loudest: 0.0, ..room };
        assert!(muted.is_dead());
        // It has not had the time to deliver anything.
        assert!(
            !PageMicrophone {
                heard: ms(100),
                ..muted
            }
            .is_dead()
        );
    }

    #[test]
    fn a_lost_click_is_repeated_and_a_slow_site_is_left_alone() {
        let lost = PageCheck::default();
        assert_eq!(after_press(&lost, ms(300)), AfterPress::Wait);
        assert_eq!(after_press(&lost, ms(700)), AfterPress::PressAgain);

        // The click arrived at a button that nothing listened to yet.
        let ignored = PageCheck {
            hit: true,
            ..Default::default()
        };
        assert_eq!(after_press(&ignored, ms(700)), AfterPress::Wait);
        assert_eq!(after_press(&ignored, ms(2_600)), AfterPress::PressAgain);

        // The button shows that it works on it: another press would stop it.
        let starting = PageCheck {
            hit: true,
            reacted: true,
            ..Default::default()
        };
        assert_eq!(after_press(&starting, ms(5_000)), AfterPress::Wait);
        assert_eq!(after_press(&starting, ms(10_000)), AfterPress::GiveUp);
    }

    #[test]
    fn the_site_is_stopped_only_once_it_has_the_last_words() {
        // Part of it still waits in the browser.
        assert!(!site_heard_everything(&spoken(Some(400), 80), None));
        // The last sound has only just gone to the page.
        assert!(!site_heard_everything(&spoken(Some(100), 0), None));
        // A site that writes at the end needs no more than the sound.
        assert!(site_heard_everything(&spoken(Some(260), 0), None));
        // It has the microphone, and has not begun to read what was said.
        assert!(!site_heard_everything(&spoken(None, 0), None));
        // One that writes along takes a second for it, so the last words are not there yet.
        let slow = |text_age| {
            Some(WritesAlong {
                text_age: Some(ms(text_age)),
                takes: Some(ms(1_000)),
            })
        };
        assert!(!site_heard_everything(&spoken(Some(1_600), 0), slow(900)));
        assert!(site_heard_everything(&spoken(Some(1_700), 0), slow(900)));
        // It is still writing.
        assert!(!site_heard_everything(&spoken(Some(1_700), 0), slow(100)));
        assert!(site_heard_everything(&spoken(Some(6_000), 0), slow(100)));
        let quick = Some(WritesAlong {
            text_age: Some(ms(350)),
            takes: Some(ms(200)),
        });
        assert!(site_heard_everything(&spoken(Some(540), 0), quick));
        // Nobody knows yet how long it takes, and it has written nothing.
        let unknown = Some(WritesAlong::default());
        assert!(!site_heard_everything(&spoken(Some(1_000), 0), unknown));
        assert!(site_heard_everything(&spoken(Some(1_200), 0), unknown));
        // The key is still down.
        let held = PageMicrophone {
            closed: false,
            ..spoken(Some(5_000), 0)
        };
        assert!(!site_heard_everything(&held, None));
    }

    #[test]
    fn text_without_its_last_words_is_waited_for() {
        let writing = Writing {
            has_text: true,
            text_has_last_words: true,
            owes_words: false,
            quiet_for: ms(400),
            at_rest: true,
            voice: true,
            was_settled: true,
            heard: ms(2_000),
            since_stop: ms(900),
        };
        assert_eq!(done_writing(&writing), Some("the text settled"));
        // It stopped by itself, and takes longer to write than the pause between the last two words was.
        assert_eq!(
            done_writing(&Writing {
                owes_words: true,
                ..writing
            }),
            None
        );
        // It was told to stop while it still wrote.
        assert_eq!(
            done_writing(&Writing {
                was_settled: false,
                ..writing
            }),
            None
        );
        // The end of a quick sentence is still to come: the old rule cut it off after 1.5 seconds.
        let waiting = Writing {
            text_has_last_words: false,
            quiet_for: ms(1_600),
            ..writing
        };
        assert_eq!(done_writing(&waiting), None);
        // A site that shows that it is at work gets longer.
        let busy = Writing {
            quiet_for: ms(5_000),
            at_rest: false,
            ..waiting
        };
        assert_eq!(done_writing(&busy), None);
        assert!(
            done_writing(&Writing {
                quiet_for: ms(8_000),
                ..busy
            })
            .is_some()
        );
    }

    #[test]
    fn a_site_that_writes_at_the_end_gets_the_time_for_it() {
        let transcribing = Writing {
            voice: true,
            heard: ms(20_000),
            quiet_for: ms(12_000),
            since_stop: ms(12_000),
            ..Default::default()
        };
        assert_eq!(done_writing(&transcribing), None);
        let short = Writing {
            heard: ms(2_000),
            ..transcribing
        };
        assert_eq!(done_writing(&short), Some(NOTHING_WRITTEN));
        let idle = Writing {
            at_rest: true,
            ..transcribing
        };
        assert_eq!(done_writing(&idle), Some(NOTHING_WRITTEN));
        // Nobody spoke: there is nothing to wait for.
        let silence = Writing {
            voice: false,
            quiet_for: ms(1_500),
            ..Default::default()
        };
        assert_eq!(done_writing(&silence), Some("nothing was said"));
        assert_eq!(
            done_writing(&Writing {
                since_stop: ms(60_000),
                ..transcribing
            }),
            Some("timed out")
        );
    }
}

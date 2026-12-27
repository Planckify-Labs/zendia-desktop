/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! MediaRecorder, https://w3c.github.io/mediacapture-record/#mediarecorder-api
//!
//! NB: C++ takes the media from the tracks, encodes it and writes the file, see MediaCapture/MediaRecording.h.

use core::cell::{Cell, RefCell};
use core::ffi::c_void;
use core::ptr::NonNull;
use std::time::{Duration, Instant};

use ak::Utf16String;
use libjs_rust::api::{Gc, GcRefCell, Realm, Trace, Vm};

use super::blob_event::{BlobEvent, BlobEventInit};
use super::media_stream::MediaStream;
use super::media_stream_track::{AnyMediaStreamTrack, MediaStreamTrackKind};
use crate::bindings::WebIdlResult;
use crate::bindings::dom_node::dom_exception;
use crate::bindings::event_target::{CppEventTarget, GetTheParent};
use crate::bindings::global_object::window_from_global_object;
use crate::bindings::interface::{InterfaceCell, Ref, Wrappable, allocate, cell_into_abi};
use crate::bindings::promise::{TaskSource, queue_a_global_task};
use crate::bindings::world::BrandedCallContext;
use crate::dom::event::{Event, EventInit};
use crate::file_api::blob::{AnyBlob, Blob};

unsafe extern "C" {
    fn web_media_recording_create(
        recorder: *mut c_void,
        audio_bitrate: u32,
        has_video: bool,
        on_tick: unsafe extern "C" fn(*mut c_void),
    ) -> *mut c_void;
    fn web_media_recording_add_track(recording: *mut c_void, track: *mut c_void);
    fn web_media_recording_start(recording: *mut c_void, tick_interval: u32);
    fn web_media_recording_pause(recording: *mut c_void);
    fn web_media_recording_resume(recording: *mut c_void);
    fn web_media_recording_take(
        recording: *mut c_void,
        is_last: bool,
        context: *mut c_void,
        receive: unsafe extern "C" fn(*mut c_void, *const u8, usize),
    );
    fn web_media_recording_has_failed(recording: *const c_void) -> bool;
    fn web_media_recording_destroy(recording: *mut c_void);
}

const DEFAULT_AUDIO_BITRATE: u32 = 128_000;
const DEFAULT_VIDEO_BITRATE: u32 = 2_500_000;
/// How often the recording takes what the tracks gave, at most and at least, in milliseconds.
const TICK_INTERVAL: (u32, u32) = (10, 100);

// https://w3c.github.io/mediacapture-record/#recordingstate
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordingState {
    Inactive,
    Recording,
    Paused,
}

// https://w3c.github.io/mediacapture-record/#bitratemode
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BitrateMode {
    Constant,
    Variable,
}

/// The dictionary MediaRecorderOptions of MediaCapture/MediaRecorder.idl.
pub(crate) struct MediaRecorderOptions {
    pub(crate) mime_type: Utf16String,
    pub(crate) audio_bits_per_second: Option<u32>,
    pub(crate) video_bits_per_second: Option<u32>,
    pub(crate) bits_per_second: Option<u32>,
    pub(crate) audio_bitrate_mode: BitrateMode,
}

/// What a MIME type asks a recording to be, if there can be one like that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Format {
    /// Whether the container is one for video.
    video: bool,
    names_codecs: bool,
}

/// The empty type leaves the choice to the recorder.
fn format_of(mime_type: &str) -> Option<Format> {
    let mut parts = mime_type.split(';');
    let video = match parts.next()?.trim().to_ascii_lowercase().as_str() {
        "audio/webm" => false,
        "video/webm" => true,
        _ => return None,
    };
    let mut names_codecs = false;
    for parameter in parts {
        let Some((name, value)) = parameter.split_once('=') else {
            // A type may end with a semicolon.
            if parameter.trim().is_empty() {
                continue;
            }
            return None;
        };
        if !name.trim().eq_ignore_ascii_case("codecs") {
            continue;
        }
        let mut codecs = value.trim().trim_matches('"').split(',').map(str::trim).peekable();
        names_codecs = codecs.peek().is_some_and(|codec| !codec.is_empty());
        if !codecs.all(|codec| match codec.to_ascii_lowercase().as_str() {
            "" => !names_codecs,
            "opus" => true,
            "vp8" | "vp8.0" => video,
            _ => false,
        }) {
            return None;
        }
    }
    Some(Format { video, names_codecs })
}

fn format_of_string(mime_type: &Utf16String) -> Option<Format> {
    format_of(&String::from_utf16_lossy(&mime_type.to_utf16()))
}

/// What C++ records with, which this owns.
struct CppRecording(NonNull<c_void>);

impl Drop for CppRecording {
    fn drop(&mut self) {
        // SAFETY: The recorder owns the recording, which C++ allocated.
        unsafe { web_media_recording_destroy(self.0.as_ptr()) };
    }
}

impl CppRecording {
    fn take(&self, is_last: bool) -> Vec<u8> {
        unsafe extern "C" fn receive(context: *mut c_void, bytes: *const u8, length: usize) {
            if length > 0 {
                // SAFETY: C++ lends the bytes for this call, and the context is the Vec below.
                unsafe { (*context.cast::<Vec<u8>>()).extend_from_slice(core::slice::from_raw_parts(bytes, length)) };
            }
        }
        let mut bytes = Vec::new();
        // SAFETY: The recording is live, and `receive` is called with the context before this returns.
        unsafe { web_media_recording_take(self.0.as_ptr(), is_last, (&raw mut bytes).cast(), receive) };
        bytes
    }
}

// https://w3c.github.io/mediacapture-record/#mediarecorder-api
#[derive(Trace)]
pub(crate) struct MediaRecorder {
    event_target: CppEventTarget,
    realm: Gc<Realm>,
    stream: Ref<MediaStream>,
    /// [[ConstrainedMimeType]], or the type of the recording once there is one.
    #[gc(untraced)]
    mime_type: RefCell<Utf16String>,
    #[gc(untraced)]
    requested_mime_type: Utf16String,
    #[gc(untraced)]
    state: Cell<RecordingState>,
    audio_bits_per_second: u32,
    video_bits_per_second: u32,
    #[gc(untraced)]
    audio_bitrate_mode: BitrateMode,
    #[gc(untraced)]
    recording: RefCell<Option<CppRecording>>,
    /// The tracks of the stream when the recording started, and those of them that are recorded.
    stream_tracks: GcRefCell<Vec<AnyMediaStreamTrack>>,
    recorded_tracks: GcRefCell<Vec<AnyMediaStreamTrack>>,
    #[gc(untraced)]
    timeslice: Cell<Option<Duration>>,
    #[gc(untraced)]
    started_at: Cell<Option<Instant>>,
    /// When the data that comes next began.
    #[gc(untraced)]
    gathering_since: Cell<Option<Instant>>,
}

impl Wrappable for MediaRecorder {
    fn cpp_parent(&self) -> Option<NonNull<c_void>> {
        self.event_target.as_cpp_parent()
    }
}

impl GetTheParent for MediaRecorder {
    fn get_the_parent(&self) -> Option<CppEventTarget> {
        None
    }
}

impl MediaRecorder {
    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-mediarecorder
    pub(crate) fn construct(
        cx: &BrandedCallContext<'_>,
        stream: Ref<MediaStream>,
        options: MediaRecorderOptions,
    ) -> WebIdlResult<Ref<Self>> {
        // 3. If invoking is type supported algorithm given options' mimeType member as input returns false, then throw a
        //    NotSupportedError DOMException and abort these steps.
        if !Self::type_is_supported(&options.mime_type) {
            return Err(dom_exception(
                "NotSupportedError",
                "Nothing can be recorded in that type",
            ));
        }

        // 10. If options's bitsPerSecond member is present, the bits are for the audio and the video together.
        let (audio_share, video_share) = match options.bits_per_second {
            Some(bits) => {
                let audio = (bits / 10).clamp(6_000, DEFAULT_AUDIO_BITRATE);
                (audio, bits.saturating_sub(audio).max(100_000))
            }
            None => (DEFAULT_AUDIO_BITRATE, DEFAULT_VIDEO_BITRATE),
        };
        let recorder = allocate(cx.vm(), |_| Self {
            event_target: CppEventTarget::new(),
            realm: cx.realm(),
            stream,
            mime_type: RefCell::new(options.mime_type.clone()),
            requested_mime_type: options.mime_type,
            state: Cell::new(RecordingState::Inactive),
            // NB: These are the bitrates that Opus has for two channels.
            audio_bits_per_second: options
                .audio_bits_per_second
                .unwrap_or(audio_share)
                .clamp(6_000, 510_000),
            video_bits_per_second: options.video_bits_per_second.unwrap_or(video_share),
            audio_bitrate_mode: options.audio_bitrate_mode,
            recording: RefCell::new(None),
            stream_tracks: GcRefCell::new(Vec::new()),
            recorded_tracks: GcRefCell::new(Vec::new()),
            timeslice: Cell::new(None),
            started_at: Cell::new(None),
            gathering_since: Cell::new(None),
        });
        recorder.event_target.set_owner(recorder);
        Ok(recorder)
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-stream
    pub(crate) fn stream(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Ref<MediaStream>> {
        Ok(self.stream)
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-mimetype
    pub(crate) fn mime_type(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<Utf16String> {
        Ok(self.mime_type.borrow().clone())
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-state
    pub(crate) fn state(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<RecordingState> {
        Ok(self.state.get())
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-videobitspersecond
    pub(crate) fn video_bits_per_second(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<u32> {
        Ok(self.video_bits_per_second)
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-audiobitspersecond
    pub(crate) fn audio_bits_per_second(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<u32> {
        Ok(self.audio_bits_per_second)
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-audiobitratemode
    pub(crate) fn audio_bitrate_mode(&self, _: &BrandedCallContext<'_>) -> WebIdlResult<BitrateMode> {
        Ok(self.audio_bitrate_mode)
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-istypesupported
    pub(crate) fn is_type_supported(_: &BrandedCallContext<'_>, r#type: Utf16String) -> WebIdlResult<bool> {
        Ok(Self::type_is_supported(&r#type))
    }

    fn type_is_supported(mime_type: &Utf16String) -> bool {
        mime_type.is_empty() || format_of_string(mime_type).is_some()
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-start
    pub(crate) fn start(this: &Ref<Self>, cx: &BrandedCallContext<'_>, timeslice: Option<u32>) -> WebIdlResult<()> {
        // 5. If the value of recorder's state attribute is not inactive, throw an InvalidStateError DOMException.
        if this.state.get() != RecordingState::Inactive {
            return Err(dom_exception("InvalidStateError", "The recorder records already"));
        }

        // 7. If stream is inactive, throw a NotSupportedError DOMException.
        let tracks: Vec<_> = this.stream.tracks_of_kind(cx.vm(), None).values().to_vec();
        if !tracks.iter().any(|track| track.is_live()) {
            return Err(dom_exception("NotSupportedError", "No track of the stream is live"));
        }

        // 11. If the tracks can't be recorded in the constrained type, throw a NotSupportedError DOMException.
        let format = format_of_string(&this.requested_mime_type);
        let of_kind = |kind| {
            tracks
                .iter()
                .copied()
                .filter(move |track| track.is_live() && track.kind_value() == kind)
        };
        // NB: There is one picture in a file, so that is the first track's.
        let video = of_kind(MediaStreamTrackKind::Video)
            .next()
            .filter(|_| format.is_none_or(|format| format.video));
        let recorded: Vec<_> = of_kind(MediaStreamTrackKind::Audio).chain(video).collect();
        if recorded.is_empty() {
            return Err(dom_exception(
                "NotSupportedError",
                "The type has no place for the tracks of the stream",
            ));
        }

        let has_audio = recorded.len() > usize::from(video.is_some());
        if !format.is_some_and(|format| format.names_codecs) {
            *this.mime_type.borrow_mut() = Utf16String::from_ascii(match (video.is_some(), has_audio) {
                (true, true) => b"video/webm;codecs=vp8,opus".as_slice(),
                (true, false) => b"video/webm;codecs=vp8",
                (false, _) if format.is_some_and(|format| format.video) => b"video/webm;codecs=opus",
                (false, _) => b"audio/webm;codecs=opus",
            });
        }

        // 13. Set recorder's state to recording, and run the following steps in parallel.
        this.state.set(RecordingState::Recording);
        this.event_target.set_has_pending_activity(this.realm, true);
        let now = Instant::now();
        this.started_at.set(Some(now));
        this.gathering_since.set(Some(now));
        this.timeslice
            .set(timeslice.map(|timeslice| Duration::from_millis(timeslice.into())));

        // SAFETY: The recorder outlives the recording, which it owns. A pending activity keeps it alive for as long.
        let recording = CppRecording(
            NonNull::new(unsafe {
                web_media_recording_create(
                    cell_into_abi(*this),
                    this.audio_bits_per_second,
                    video.is_some(),
                    tick_of_recorder,
                )
            })
            .expect("C++ makes a recording"),
        );
        for track in &recorded {
            // SAFETY: The recording and the track are live.
            unsafe { web_media_recording_add_track(recording.0.as_ptr(), track.as_abi()) };
        }
        let interval = timeslice
            .unwrap_or(TICK_INTERVAL.1)
            .clamp(TICK_INTERVAL.0, TICK_INTERVAL.1);
        // SAFETY: The recording is live.
        unsafe { web_media_recording_start(recording.0.as_ptr(), interval) };
        *this.recording.borrow_mut() = Some(recording);
        *this.stream_tracks.borrow_mut(cx.vm()) = tracks;
        *this.recorded_tracks.borrow_mut(cx.vm()) = recorded;

        // 13.4. Queue a task that fires an event named start at recorder.
        Self::queue_event(this, cx.vm(), "start");
        Ok(())
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-stop
    pub(crate) fn stop(this: &Ref<Self>, cx: &BrandedCallContext<'_>) -> WebIdlResult<()> {
        // 2. If recorder's state attribute is inactive, abort these steps.
        // 3. Inactivate the recorder with recorder.
        // 4. Queue a task that fires dataavailable with what was recorded, and then stop.
        Self::finish(this, cx.vm(), None);
        Ok(())
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-pause
    pub(crate) fn pause(this: &Ref<Self>, cx: &BrandedCallContext<'_>) -> WebIdlResult<()> {
        match this.state.get() {
            RecordingState::Inactive => {
                return Err(dom_exception("InvalidStateError", "The recorder records nothing"));
            }
            RecordingState::Paused => return Ok(()),
            RecordingState::Recording => {}
        }
        this.state.set(RecordingState::Paused);
        if let Some(recording) = &*this.recording.borrow() {
            // SAFETY: The recording is live.
            unsafe { web_media_recording_pause(recording.0.as_ptr()) };
        }
        Self::queue_event(this, cx.vm(), "pause");
        Ok(())
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-resume
    pub(crate) fn resume(this: &Ref<Self>, cx: &BrandedCallContext<'_>) -> WebIdlResult<()> {
        match this.state.get() {
            RecordingState::Inactive => {
                return Err(dom_exception("InvalidStateError", "The recorder records nothing"));
            }
            RecordingState::Recording => return Ok(()),
            RecordingState::Paused => {}
        }
        this.state.set(RecordingState::Recording);
        if let Some(recording) = &*this.recording.borrow() {
            // SAFETY: The recording is live.
            unsafe { web_media_recording_resume(recording.0.as_ptr()) };
        }
        Self::queue_event(this, cx.vm(), "resume");
        Ok(())
    }

    // https://w3c.github.io/mediacapture-record/#dom-mediarecorder-requestdata
    pub(crate) fn request_data(this: &Ref<Self>, cx: &BrandedCallContext<'_>) -> WebIdlResult<()> {
        // 1. If state is inactive throw an InvalidStateError DOMException and terminate these steps.
        if this.state.get() == RecordingState::Inactive {
            return Err(dom_exception("InvalidStateError", "The recorder records nothing"));
        }
        Self::queue_data(this, cx.vm());
        Ok(())
    }

    fn queue_event(this: &Ref<Self>, vm: &Vm, name: &'static str) {
        queue_a_global_task(
            vm,
            this.realm.global_object(),
            TaskSource::DOMManipulation,
            (*this, EventName(name)),
            |_, (this, name)| this.fire(name.0),
        );
    }

    fn fire(&self, name: &str) {
        let event = Event::create(self.realm, name, false, false, false);
        self.event_target.dispatch_event(event);
    }

    /// What was recorded since the last time, as a Blob, with its time.
    fn gather(&self, vm: &Vm, is_last: bool) -> (AnyBlob, f64) {
        let bytes = self
            .recording
            .borrow()
            .as_ref()
            .map_or_else(Vec::new, |recording| recording.take(is_last));
        let since = self.gathering_since.replace(Some(Instant::now()));
        let timecode = match (self.started_at.get(), since) {
            (Some(started_at), Some(since)) => since.duration_since(started_at).as_secs_f64() * 1000.0,
            _ => 0.0,
        };
        let blob = allocate(vm, |_| Blob::new(bytes, self.mime_type.borrow().clone()));
        (AnyBlob::Blob(blob), timecode)
    }

    fn fire_data(&self, vm: &Vm, data: AnyBlob, timecode: f64) {
        let init = BlobEventInit {
            parent: EventInit::default(),
            data,
            timecode: Some(timecode),
        };
        let event = BlobEvent::create(vm, self.realm, &Utf16String::from_ascii(b"dataavailable"), init);
        self.event_target.dispatch_event(event);
    }

    fn queue_data(this: &Ref<Self>, vm: &Vm) {
        let (data, timecode) = this.gather(vm, false);
        queue_a_global_task(
            vm,
            this.realm.global_object(),
            TaskSource::DOMManipulation,
            (*this, data, timecode),
            |vm, (this, data, timecode)| this.fire_data(vm, data, timecode),
        );
    }

    /// Ends the recording, because of the error if there is one, and hands over what is left of it.
    /// https://w3c.github.io/mediacapture-record/#inactivate-the-recorder
    fn finish(this: &Ref<Self>, vm: &Vm, error: Option<&'static str>) {
        if this.state.replace(RecordingState::Inactive) == RecordingState::Inactive {
            return;
        }
        let (data, timecode) = this.gather(vm, true);
        this.let_go_of_recording(vm);
        queue_a_global_task(
            vm,
            this.realm.global_object(),
            TaskSource::DOMManipulation,
            (*this, data, timecode, EventName(error.unwrap_or_default())),
            |vm, (this, data, timecode, error)| {
                if !error.0.is_empty() {
                    this.fire(error.0);
                }
                this.fire_data(vm, data, timecode);
                this.fire("stop");
                // NB: The page may have started it again in one of its handlers.
                if this.state.get() == RecordingState::Inactive {
                    this.event_target.set_has_pending_activity(this.realm, false);
                }
            },
        );
    }

    fn let_go_of_recording(&self, vm: &Vm) {
        drop(self.recording.borrow_mut().take());
        self.stream_tracks.borrow_mut(vm).clear();
        self.recorded_tracks.borrow_mut(vm).clear();
    }

    /// Runs every now and then while there is a recording.
    fn tick(this: &Ref<Self>, vm: &Vm) {
        if this.state.get() == RecordingState::Inactive {
            return;
        }
        let window =
            window_from_global_object(this.realm.global_object()).expect("MediaRecorder is exposed only on Window");
        if !window.associated_document().is_fully_active() {
            // Nobody is left to hear of it.
            this.state.set(RecordingState::Inactive);
            this.let_go_of_recording(vm);
            this.event_target.set_has_pending_activity(this.realm, false);
            return;
        }

        // If at any point, a track is added to or removed from stream's track set, the UA MUST fire an error event with an
        // InvalidModificationError and stop.
        let tracks: Vec<_> = this.stream.tracks_of_kind(vm, None).values().to_vec();
        let failed = this
            .recording
            .borrow()
            .as_ref()
            // SAFETY: The recording is live.
            .is_some_and(|recording| unsafe { web_media_recording_has_failed(recording.0.as_ptr()) });
        if failed || tracks != *this.stream_tracks.borrow() {
            return Self::finish(this, vm, Some("error"));
        }
        // If all recorded tracks become ended, stop.
        if !this.recorded_tracks.borrow().iter().any(|track| track.is_live()) {
            return Self::finish(this, vm, None);
        }
        if this.state.get() == RecordingState::Recording
            && let (Some(timeslice), Some(since)) = (this.timeslice.get(), this.gathering_since.get())
            && since.elapsed() >= timeslice
        {
            Self::queue_data(this, vm);
        }
    }
}

/// The name of an event, which a task captures.
#[derive(Clone, Copy, Trace)]
struct EventName(#[gc(untraced)] &'static str);

unsafe extern "C" fn tick_of_recorder(recorder: *mut c_void) {
    // SAFETY: The recorder is live as long as its recording ticks.
    let cell = unsafe { &*recorder.cast::<InterfaceCell>() };
    MediaRecorder::tick(&cell.object::<MediaRecorder>(), Vm::of_this_thread());
}

#[cfg(test)]
mod tests {
    use super::{Format, format_of};

    #[test]
    fn a_type_says_what_can_be_recorded() {
        let audio = |names_codecs| {
            Some(Format {
                video: false,
                names_codecs,
            })
        };
        let video = |names_codecs| {
            Some(Format {
                video: true,
                names_codecs,
            })
        };
        assert_eq!(format_of("audio/webm"), audio(false));
        assert_eq!(format_of("audio/webm;codecs=opus"), audio(true));
        assert_eq!(format_of("Audio/WebM; codecs=\"opus\""), audio(true));
        assert_eq!(format_of("video/webm"), video(false));
        assert_eq!(format_of("video/webm;codecs=vp8,opus"), video(true));
        assert_eq!(format_of("video/webm; codecs=\"vp8, opus\""), video(true));
        for other in [
            "",
            "audio/mp4",
            "audio/ogg;codecs=opus",
            "audio/webm;codecs=vp8",
            "video/webm;codecs=h264",
            "audio/webm;codecs=pcm",
            "audio",
            "audio/webm;nonsense",
        ] {
            assert_eq!(format_of(other), None, "{other}");
        }
    }
}

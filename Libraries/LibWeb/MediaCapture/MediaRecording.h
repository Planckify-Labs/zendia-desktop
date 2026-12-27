/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/AtomicRefCounted.h>
#include <AK/ByteBuffer.h>
#include <AK/Function.h>
#include <AK/Mutex.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/NonnullRefPtr.h>
#include <AK/Optional.h>
#include <AK/OwnPtr.h>
#include <AK/Time.h>
#include <AK/Vector.h>
#include <LibCore/Forward.h>
#include <LibGC/Root.h>
#include <LibMediaCodecs/FFmpeg/FFmpegAudioConverter.h>
#include <LibMediaCodecs/FFmpeg/FFmpegAudioEncoder.h>
#include <LibWeb/MediaCapture/MediaStreamTrack.h>
#include <LibWeb/MediaCapture/TrackMedia.h>
#include <LibWeb/MediaCapture/WebMWriter.h>

namespace Web::MediaCapture {

class VideoTrackEncoder;

// What a MediaRecorder records: takes the sound and the pictures of tracks, and gives them out as WebM. The sound of all
// audio tracks is mixed into one, as a WebM file has only one that players play.
class MediaRecording {
    AK_MAKE_NONCOPYABLE(MediaRecording);
    AK_MAKE_NONMOVABLE(MediaRecording);
    AK_ALLOC_WITH_KMALLOC;

public:
    MediaRecording(u32 audio_bitrate, bool has_video, Function<void()> on_tick);
    ~MediaRecording();

    void add_audio_track(MediaStreamTrack&);
    void add_video_track(MediaStreamTrack&);
    void start(AK::Duration tick_interval);

    void pause();
    void resume();

    // Hands over what was recorded since the last time. The last piece holds everything up to now.
    ByteBuffer take(bool is_last);

    // The recording can't go on, as what a track gives can't be recorded.
    bool has_failed() const { return m_has_failed; }

    // Nothing is recorded any more.
    void close();

private:
    static constexpr u32 SAMPLE_RATE = 48'000;
    static constexpr size_t ENCODED_FRAMES = SAMPLE_RATE / 50;

    struct Chunk {
        Vector<float> samples;
        u8 channel_count { 0 };
        u32 sample_rate { 0 };
        MonotonicTime captured_at;
    };
    // Shared with the thread that produces the sound.
    struct Queue final : public AtomicRefCounted<Queue> {
        Mutex mutex;
        Vector<Chunk> chunks;
        size_t queued_frames { 0 };
        bool is_paused { false };
    };
    struct AudioInput {
        AK_ALLOC_WITH_KMALLOC;

    public:
        GC::Root<TrackMedia> media;
        NonnullRefPtr<AudioFrameSink> sink;
        NonnullRefPtr<Queue> queue;
        OwnPtr<Media::FFmpeg::FFmpegAudioConverter> converter;
        u32 converter_sample_rate { 0 };
        u64 frames_converted { 0 };
        // Interleaved, with the channels of the recording.
        Vector<float> samples;
        Optional<MonotonicTime> heard_at;
    };
    struct Frame {
        WebMWriter::Track track;
        AK::Duration time;
        bool is_key_frame { false };
        ByteBuffer data;
    };

    AK::Duration time_of(MonotonicTime) const;
    AK::Duration time_now() const;

    void tick();
    void record_audio(bool is_last);
    void convert(AudioInput&, Chunk const&);
    void mix_and_encode(bool is_last);
    void encode_audio_frame(ReadonlySpan<float>);
    ErrorOr<void> ensure_audio_encoder();

    void record_video_frame(Media::CodecID, bool is_key_frame, MonotonicTime captured_at, ReadonlyBytes);
    void video_output_changed();

    u32 const m_audio_bitrate;
    bool const m_has_video;
    Function<void()> m_on_tick;
    RefPtr<Core::Timer> m_timer;

    MonotonicTime m_started_at;
    Optional<MonotonicTime> m_paused_at;
    AK::Duration m_paused_for;

    Vector<NonnullOwnPtr<AudioInput>> m_audio_inputs;
    Vector<float> m_mix_buffer;
    u8 m_channel_count { 0 };
    OwnPtr<Media::FFmpeg::FFmpegAudioEncoder> m_audio_encoder;
    u64 m_audio_frames_encoded { 0 };
    Optional<AK::Duration> m_audio_began_at;

    GC::Root<MediaStreamTrack> m_video_track;
    RefPtr<VideoFrameSink> m_video_sink;
    RefPtr<VideoTrackEncoder> m_black_frame_encoder;
    Optional<WebMWriter::VideoFormat> m_video_format;
    MonotonicTime m_key_frame_asked_for_at;

    // Encoded, and not written yet: sound and pictures arrive at different times and must be written in order.
    Vector<Frame> m_frames;
    AK::Duration m_end;
    WebMWriter m_writer;
    bool m_wrote_header { false };
    bool m_has_failed { false };
    bool m_is_closed { false };
};

}

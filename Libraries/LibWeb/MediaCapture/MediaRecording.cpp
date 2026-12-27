/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/InsertionSort.h>
#include <LibAudio/ChannelMap.h>
#include <LibAudio/SampleSpecification.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Timer.h>
#include <LibMediaCodecs/AudioBlock.h>
#include <LibWeb/MediaCapture/BlackVideoSource.h>
#include <LibWeb/MediaCapture/MediaRecording.h>
#include <LibWeb/MediaCapture/VideoTrackEncoder.h>

namespace Web::MediaCapture {

// A page that is busy for longer than this loses sound, so that it doesn't use up the memory.
static constexpr size_t LONGEST_QUEUE_IN_SECONDS = 120;
// A track that gives nothing for this long is silent, and the others don't wait for it.
static constexpr auto SILENT_AFTER = AK::Duration::from_milliseconds(500);
// Pictures are encoded in another process, and arrive this much after the sound at most.
static constexpr auto VIDEO_DELAY = AK::Duration::from_milliseconds(500);
// Players can only start at a key frame.
static constexpr auto KEY_FRAME_INTERVAL = AK::Duration::from_seconds(5);
static constexpr size_t LONGEST_BLOCK = 1024;

static Audio::ChannelMap channel_map_for(u8 channel_count)
{
    return channel_count == 1 ? Audio::ChannelMap::mono() : Audio::ChannelMap::stereo();
}

MediaRecording::MediaRecording(u32 audio_bitrate, bool has_video, Function<void()> on_tick)
    : m_audio_bitrate(audio_bitrate)
    , m_has_video(has_video)
    , m_on_tick(move(on_tick))
    , m_started_at(MonotonicTime::now())
    , m_key_frame_asked_for_at(m_started_at)
{
}

MediaRecording::~MediaRecording()
{
    close();
}

void MediaRecording::close()
{
    if (exchange(m_is_closed, true))
        return;
    if (m_timer)
        m_timer->stop();
    m_black_frame_encoder = nullptr;
    for (auto& input : m_audio_inputs)
        input->media->remove_audio_sink(input->sink);
    if (m_video_sink) {
        m_video_sink->on_frame = nullptr;
        m_video_sink->on_output_change = nullptr;
        m_video_track->media().remove_video_sink(*m_video_sink);
    }
}

void MediaRecording::add_audio_track(MediaStreamTrack& track)
{
    auto queue = adopt_ref(*new Queue);
    auto sink = adopt_ref(*new AudioFrameSink);
    // Everything is taken at once, also what a microphone heard before the page asked for it.
    sink->on_ask_for_room = [](size_t, u32) { return true; };
    sink->on_frames = [queue](float const* samples, size_t frame_count, u8 channel_count, u32 sample_rate, MonotonicTime captured_at) {
        if (channel_count == 0 || sample_rate == 0 || frame_count == 0)
            return;
        MutexLocker locker(queue->mutex);
        if (queue->is_paused || (queue->queued_frames + frame_count) / sample_rate > LONGEST_QUEUE_IN_SECONDS)
            return;
        Vector<float> copy;
        copy.append(samples, frame_count * channel_count);
        queue->chunks.append({ move(copy), channel_count, sample_rate, captured_at });
        queue->queued_frames += frame_count;
    };
    m_audio_inputs.append(make<AudioInput>(GC::make_root(track.media()), sink, move(queue), nullptr, 0u, 0ull, Vector<float> {}, Optional<MonotonicTime> {}));
    track.media().add_audio_sink(move(sink));
}

void MediaRecording::add_video_track(MediaStreamTrack& track)
{
    m_video_track = GC::make_root(track);
    m_video_sink = adopt_ref(*new VideoFrameSink);
    m_video_sink->codec = Media::CodecID::VP8;
    m_video_sink->on_frame = [this](EncodedVideoFrame const& frame) {
        if (!m_black_frame_encoder)
            record_video_frame(frame.codec_id, frame.is_key_frame, frame.captured_at, frame.data);
    };
    m_video_sink->on_output_change = [this] { video_output_changed(); };
    track.media().add_video_sink(*m_video_sink);
    track.media().request_video_key_frame();
    video_output_changed();
}

void MediaRecording::start(AK::Duration tick_interval)
{
    m_timer = Core::Timer::create_repeating(tick_interval, [this] { tick(); });
    m_timer->start();
}

void MediaRecording::tick()
{
    if (!m_paused_at.has_value()) {
        record_audio(false);
        if (m_video_sink && MonotonicTime::now() - m_key_frame_asked_for_at > KEY_FRAME_INTERVAL) {
            m_key_frame_asked_for_at = MonotonicTime::now();
            if (m_black_frame_encoder)
                m_black_frame_encoder->request_key_frame();
            else
                m_video_track->media().request_video_key_frame();
        }
    }
    // NB: This may be the end of the recording.
    m_on_tick();
}

void MediaRecording::pause()
{
    if (m_paused_at.has_value())
        return;
    record_audio(false);
    m_paused_at = MonotonicTime::now();
    for (auto& input : m_audio_inputs) {
        MutexLocker locker(input->queue->mutex);
        input->queue->is_paused = true;
    }
}

void MediaRecording::resume()
{
    if (!m_paused_at.has_value())
        return;
    m_paused_for += MonotonicTime::now() - *m_paused_at;
    m_paused_at = {};
    for (auto& input : m_audio_inputs) {
        MutexLocker locker(input->queue->mutex);
        input->queue->is_paused = false;
    }
    // The frames in between were not recorded, and those that follow need them, up to the next key frame.
    if (m_video_sink) {
        m_video_sink->needs_key_frame = true;
        m_video_track->media().request_video_key_frame();
    }
}

AK::Duration MediaRecording::time_of(MonotonicTime at) const
{
    return max(at - m_started_at - m_paused_for, AK::Duration::zero());
}

AK::Duration MediaRecording::time_now() const
{
    return time_of(m_paused_at.value_or(MonotonicTime::now()));
}

void MediaRecording::record_audio(bool is_last)
{
    if (m_audio_inputs.is_empty())
        return;
    for (auto& input : m_audio_inputs) {
        Vector<Chunk> chunks;
        {
            MutexLocker locker(input->queue->mutex);
            chunks = exchange(input->queue->chunks, {});
            input->queue->queued_frames = 0;
        }
        for (auto const& chunk : chunks) {
            if (m_channel_count == 0)
                m_channel_count = min<u8>(chunk.channel_count, 2);
            if (!m_audio_began_at.has_value())
                m_audio_began_at = m_has_video ? time_of(chunk.captured_at) : AK::Duration::zero();
            convert(*input, chunk);
        }
        if (!chunks.is_empty())
            input->heard_at = MonotonicTime::now();
        if (is_last && input->converter && input->converter_sample_rate != SAMPLE_RATE) {
            // The converter holds the last samples back until others follow.
            Chunk silence { {}, 1, input->converter_sample_rate, MonotonicTime::now() };
            silence.samples.resize(input->converter_sample_rate / 100);
            convert(*input, silence);
        }
    }
    mix_and_encode(is_last);
}

void MediaRecording::convert(AudioInput& input, Chunk const& chunk)
{
    auto frame_count = chunk.samples.size() / chunk.channel_count;
    auto sample_of = [&](size_t frame, u8 channel) {
        auto const* samples = &chunk.samples[frame * chunk.channel_count];
        if (chunk.channel_count == 1)
            return samples[0];
        return m_channel_count == 1 ? (samples[0] + samples[1]) / 2 : samples[channel];
    };

    if (chunk.sample_rate == SAMPLE_RATE) {
        for (size_t frame = 0; frame < frame_count; ++frame) {
            for (u8 channel = 0; channel < m_channel_count; ++channel)
                input.samples.append(sample_of(frame, channel));
        }
        return;
    }

    if (!input.converter || input.converter_sample_rate != chunk.sample_rate) {
        auto converter = Media::FFmpeg::FFmpegAudioConverter::try_create();
        if (converter.is_error() || converter.value()->set_output_sample_specification(Audio::SampleSpecification(SAMPLE_RATE, channel_map_for(m_channel_count))).is_error()) {
            m_has_failed = true;
            return;
        }
        input.converter = converter.release_value();
        input.converter_sample_rate = chunk.sample_rate;
        input.frames_converted = 0;
    }
    for (size_t offset = 0; offset < frame_count; offset += LONGEST_BLOCK) {
        auto frames = min(LONGEST_BLOCK, frame_count - offset);
        Media::AudioBlock block;
        block.initialize(Audio::SampleSpecification(chunk.sample_rate, channel_map_for(m_channel_count)),
            AK::Duration::from_time_units(static_cast<i64>(input.frames_converted), 1, chunk.sample_rate), frames);
        input.frames_converted += frames;
        for (u8 channel = 0; channel < m_channel_count; ++channel) {
            auto output = block.channel_data(channel);
            for (size_t frame = 0; frame < frames; ++frame)
                output[frame] = sample_of(offset + frame, channel);
        }
        if (input.converter->push_block(block).is_error())
            return;
        while (true) {
            Media::AudioBlock converted;
            if (input.converter->retrieve_block(converted).is_error() || converted.is_empty())
                break;
            for (size_t frame = 0; frame < converted.frame_count(); ++frame) {
                for (u8 channel = 0; channel < m_channel_count; ++channel)
                    input.samples.append(converted.sample(channel, frame));
            }
        }
    }
}

void MediaRecording::mix_and_encode(bool is_last)
{
    if (m_channel_count == 0)
        return;

    size_t most = 0;
    size_t least = NumericLimits<size_t>::max();
    for (auto const& input : m_audio_inputs) {
        most = max(most, input->samples.size());
        auto is_silent = input->samples.is_empty() && (!input->heard_at.has_value() || MonotonicTime::now() - *input->heard_at > SILENT_AFTER);
        if (!is_silent)
            least = min(least, input->samples.size());
    }
    auto count = is_last ? most : min(most, least);

    auto samples_per_frame = ENCODED_FRAMES * m_channel_count;
    size_t taken = 0;
    m_mix_buffer.resize(samples_per_frame);
    auto& mixed = m_mix_buffer;
    auto encode_next = [&] {
        mixed.span().fill(0);
        for (auto const& input : m_audio_inputs) {
            for (size_t i = 0; i < samples_per_frame && taken + i < input->samples.size(); ++i)
                mixed[i] += input->samples[taken + i];
        }
        if (m_audio_inputs.size() > 1) {
            for (auto& sample : mixed)
                sample = clamp(sample, -1.0f, 1.0f);
        }
        encode_audio_frame(mixed);
        taken += samples_per_frame;
    };
    while (taken + samples_per_frame <= count)
        encode_next();
    if (is_last) {
        if (taken < count)
            encode_next();
        // The encoder gives what it was given a little later.
        encode_next();
    }
    for (auto& input : m_audio_inputs)
        input->samples.remove(0, min(taken, input->samples.size()));
}

ErrorOr<void> MediaRecording::ensure_audio_encoder()
{
    if (m_audio_encoder)
        return {};
    auto encoder = Media::FFmpeg::FFmpegAudioEncoder::try_create(Media::CodecID::Opus, Audio::SampleSpecification(SAMPLE_RATE, channel_map_for(m_channel_count)), static_cast<int>(m_audio_bitrate));
    if (encoder.is_error())
        return Error::from_string_literal("There is no Opus encoder");
    m_audio_encoder = encoder.release_value();
    if (static_cast<size_t>(m_audio_encoder->frame_size()) != ENCODED_FRAMES)
        return Error::from_string_literal("The Opus encoder takes frames of another size");
    return {};
}

void MediaRecording::encode_audio_frame(ReadonlySpan<float> samples)
{
    if (m_has_failed)
        return;
    if (auto result = ensure_audio_encoder(); result.is_error()) {
        dbgln("MediaRecording: {}", result.error());
        m_has_failed = true;
        return;
    }
    auto time_after = [](u64 frames) { return AK::Duration::from_time_units(static_cast<i64>(frames), 1, SAMPLE_RATE); };
    Media::AudioBlock block;
    block.initialize(Audio::SampleSpecification(SAMPLE_RATE, channel_map_for(m_channel_count)), time_after(m_audio_frames_encoded), ENCODED_FRAMES);
    for (u8 channel = 0; channel < m_channel_count; ++channel) {
        auto output = block.channel_data(channel);
        for (size_t frame = 0; frame < ENCODED_FRAMES; ++frame)
            output[frame] = samples[(frame * m_channel_count) + channel];
    }
    auto time = m_audio_began_at.value_or({}) + time_after(m_audio_frames_encoded);
    m_audio_frames_encoded += ENCODED_FRAMES;
    if (m_audio_encoder->receive_pcm_data(block.media_time_start(), block).is_error()) {
        m_has_failed = true;
        return;
    }
    while (true) {
        Media::FFmpeg::FFmpegAudioEncoder::Packet packet;
        auto result = m_audio_encoder->write_next_packet(packet);
        if (result.is_error()) {
            m_has_failed = true;
            return;
        }
        if (!result.value())
            return;
        m_frames.append({ WebMWriter::Track::Audio, time, true, move(packet.data) });
        m_end = max(m_end, time + time_after(ENCODED_FRAMES));
    }
}

// https://datatracker.ietf.org/doc/html/rfc6386#section-9.1
static Optional<Gfx::IntSize> size_of_vp8_key_frame(ReadonlyBytes data)
{
    if (data.size() < 10 || data[3] != 0x9D || data[4] != 0x01 || data[5] != 0x2A)
        return {};
    return Gfx::IntSize { (data[6] | (data[7] << 8)) & 0x3FFF, (data[8] | (data[9] << 8)) & 0x3FFF };
}

void MediaRecording::record_video_frame(Media::CodecID codec_id, bool is_key_frame, MonotonicTime captured_at, ReadonlyBytes data)
{
    if (m_paused_at.has_value() || m_has_failed)
        return;
    if (!m_video_format.has_value()) {
        if (!is_key_frame)
            return;
        auto size = codec_id == Media::CodecID::VP8 ? size_of_vp8_key_frame(data) : m_video_track->media().video_picture_size();
        if (!size.has_value() || !WebMWriter::can_hold_video(codec_id)) {
            m_has_failed = true;
            return;
        }
        m_video_format = WebMWriter::VideoFormat { codec_id, *size };
    }
    if (codec_id != m_video_format->codec_id) {
        m_has_failed = true;
        return;
    }
    auto copy = ByteBuffer::copy(data);
    if (copy.is_error()) {
        m_has_failed = true;
        return;
    }
    auto time = time_of(captured_at);
    m_frames.append({ WebMWriter::Track::Video, time, is_key_frame, copy.release_value() });
    m_end = max(m_end, time);
}

// https://w3c.github.io/mediacapture-record/#dom-mediarecorder-start
// A track that is muted or disabled is recorded as black frames.
void MediaRecording::video_output_changed()
{
    if (!m_video_track->output_is_disabled()) {
        if (!m_black_frame_encoder)
            return;
        m_black_frame_encoder = nullptr;
        m_video_sink->needs_key_frame = true;
        m_video_track->media().request_video_key_frame();
        return;
    }
    if (m_black_frame_encoder)
        return;
    auto size = m_video_format.has_value() ? Optional<Gfx::IntSize> { m_video_format->size } : m_video_track->media().video_picture_size();
    if (!size.has_value() || size->is_empty())
        return;
    m_black_frame_encoder = VideoTrackEncoder::create(Media::CodecID::VP8, BlackVideoSource::create(*size), [this](Media::CodecID codec_id, bool is_key_frame, MonotonicTime captured_at, ReadonlyBytes data) {
        record_video_frame(codec_id, is_key_frame, captured_at, data);
    });
}

ByteBuffer MediaRecording::take(bool is_last)
{
    if (!m_paused_at.has_value() || is_last)
        record_audio(is_last);

    if (!m_wrote_header) {
        // NB: The header says what is in the file. The pictures begin a moment after the sound.
        if (m_has_video && !m_video_format.has_value() && !is_last)
            return {};
        if (!m_audio_encoder && !m_video_format.has_value()) {
            if (!is_last || m_audio_inputs.is_empty())
                return {};
            // Nothing was heard at all. That makes a file without sound in it.
            m_channel_count = 1;
            if (ensure_audio_encoder().is_error())
                return {};
        }
        Optional<WebMWriter::AudioFormat> audio;
        if (m_audio_encoder) {
            auto codec_private = ByteBuffer::copy(m_audio_encoder->codec_private());
            if (codec_private.is_error())
                return {};
            auto delay = AK::Duration::from_time_units(m_audio_encoder->frames_of_delay(), 1, SAMPLE_RATE);
            audio = WebMWriter::AudioFormat { SAMPLE_RATE, m_channel_count, delay, codec_private.release_value() };
        }
        m_writer.write_header(audio, m_video_format, is_last ? Optional<AK::Duration> { m_end } : Optional<AK::Duration> {});
        m_wrote_header = true;
    }

    // NB: Frames with the same time stay in the order they came in.
    AK::insertion_sort(m_frames, [](auto const& a, auto const& b) { return a.time < b.time; });
    auto until = time_now() - VIDEO_DELAY;
    size_t written = 0;
    for (auto const& frame : m_frames) {
        if (m_has_video && !is_last && frame.time > until)
            break;
        m_writer.write_frame(frame.track, frame.time, frame.is_key_frame, frame.data);
        ++written;
    }
    m_frames.remove(0, written);
    return m_writer.take();
}

extern "C" {

// Called by Bindings/Rust/src/media_capture/media_recorder.rs.
MediaRecording* web_media_recording_create(void* recorder, u32 audio_bitrate, bool has_video, void (*on_tick)(void*));
void web_media_recording_add_track(MediaRecording*, MediaStreamTrack*);
void web_media_recording_start(MediaRecording*, u32 tick_interval);
void web_media_recording_pause(MediaRecording*);
void web_media_recording_resume(MediaRecording*);
void web_media_recording_take(MediaRecording*, bool is_last, void* context, void (*receive)(void*, u8 const*, size_t));
bool web_media_recording_has_failed(MediaRecording const*);
void web_media_recording_destroy(MediaRecording*);
}

MediaRecording* web_media_recording_create(void* recorder, u32 audio_bitrate, bool has_video, void (*on_tick)(void*))
{
    return new MediaRecording(audio_bitrate, has_video, [recorder, on_tick] { on_tick(recorder); });
}

void web_media_recording_add_track(MediaRecording* recording, MediaStreamTrack* track)
{
    if (track->is_audio())
        recording->add_audio_track(*track);
    else
        recording->add_video_track(*track);
}

void web_media_recording_start(MediaRecording* recording, u32 tick_interval)
{
    recording->start(AK::Duration::from_milliseconds(tick_interval));
}

void web_media_recording_pause(MediaRecording* recording)
{
    recording->pause();
}

void web_media_recording_resume(MediaRecording* recording)
{
    recording->resume();
}

void web_media_recording_take(MediaRecording* recording, bool is_last, void* context, void (*receive)(void*, u8 const*, size_t))
{
    auto bytes = recording->take(is_last);
    receive(context, bytes.data(), bytes.size());
}

bool web_media_recording_has_failed(MediaRecording const* recording)
{
    return recording->has_failed();
}

void web_media_recording_destroy(MediaRecording* recording)
{
    // NB: This may be called from within a tick, or while a track gives a frame.
    recording->close();
    Core::deferred_invoke([recording] { delete recording; });
}

}

/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Array.h>
#include <AK/Base64.h>
#include <AK/ByteString.h>
#include <AK/Endian.h>
#include <AK/JsonObject.h>
#include <AK/Math.h>
#include <LibAudio/ChannelMap.h>
#include <LibAudio/RecordStream.h>
#include <LibAudio/SampleSpecification.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Promise.h>
#include <LibMediaCodecs/AudioBlock.h>
#include <LibMediaCodecs/FFmpeg/FFmpegAudioConverter.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/MediaCapture/KeptMicrophone.h>
#include <LibWeb/MediaCapture/MediaDevices.h>
#include <LibWeb/MediaCapture/TrackMedia.h>

namespace Web::MediaCapture {

// Nobody reads for this long only if the page never asks: the oldest goes then.
static constexpr size_t MAXIMUM_UNREAD_BLOCKS = 300 * 100;
// What was read stays for this long, for the embedder to copy: another page gets it if this one is lost.
static constexpr u64 BLOCKS_KEPT_FOR_COPYING = 20 * 100;
// A page often reads its microphone twice, for the recording and for the waves it draws. Whoever comes this late after
// the first one joins in with what is heard now.
static constexpr auto JOINING_TIME = AK::Duration::from_milliseconds(2'000);
// A capture time that is off must not keep the microphone from closing.
static constexpr auto CLOSING_TIME_LIMIT = AK::Duration::from_milliseconds(1'000);

// A sink that is this far behind catches up in the pauses.
static constexpr u64 BLOCKS_BEHIND_BEFORE_SKIPPING = 15;
// Of a pause, this much is left before what follows, and after what came before it.
static constexpr u64 QUIET_BLOCKS_LEFT_BEFORE_VOICE = 12;
static constexpr size_t QUIET_BLOCKS_LEFT_AFTER_VOICE = 20;

// This many blocks in a row are a voice. A key that is let go of or a tap on the table is loud too, but short.
static constexpr size_t VOICE_BLOCKS = 4;
// A page that stops because of a pause may do so while the next word begins, and doesn't write that word then. One that
// stops longer after the beginning of a word than this had another reason.
static constexpr u64 LONGEST_BEGINNING_OF_WORD = 60;
static constexpr u64 QUIET_BLOCKS_BETWEEN_WORDS = 15;

ErrorOr<NonnullRefPtr<KeptAudio>> KeptAudio::create()
{
    auto converter = TRY(Media::FFmpeg::FFmpegAudioConverter::try_create());
    TRY(converter->set_output_sample_specification(Audio::SampleSpecification(SAMPLE_RATE, Audio::ChannelMap::mono())));
    return adopt_nonnull_ref_or_enomem(new (nothrow) KeptAudio(move(converter)));
}

KeptAudio::KeptAudio(NonnullOwnPtr<Media::FFmpeg::FFmpegAudioConverter> converter)
    : m_converter(move(converter))
{
}

KeptAudio::~KeptAudio() = default;

static float loudness_of(ReadonlySpan<float> samples)
{
    float sum = 0;
    for (auto sample : samples)
        sum += sample * sample;
    return AK::sqrt(sum / static_cast<float>(samples.size()));
}

void KeptAudio::append_block(ReadonlySpan<float> block)
{
    VERIFY(block.size() == BLOCK_FRAMES);
    auto loudness = loudness_of(block);
    m_samples.append(block.data(), block.size());
    m_loudness.append(loudness);
    m_loudest = max(m_loudest, loudness);

    if (m_loudness.size() >= 5) {
        float recent = 0;
        for (size_t i = m_loudness.size() - 5; i < m_loudness.size(); ++i)
            recent += m_loudness[i];
        m_room_loudness = min(m_room_loudness, recent / 5);
    }
    m_voice_blocks_in_a_row = is_voice(end_block() - 1) ? m_voice_blocks_in_a_row + 1 : 0;
    if (m_voice_blocks_in_a_row >= VOICE_BLOCKS)
        m_has_voice = true;
}

void KeptAudio::append(ReadonlySpan<float> samples)
{
    m_unfinished_block.append(samples.data(), samples.size());
    size_t used = 0;
    for (; m_unfinished_block.size() - used >= BLOCK_FRAMES; used += BLOCK_FRAMES)
        append_block(m_unfinished_block.span().slice(used, BLOCK_FRAMES));
    if (used > 0)
        m_unfinished_block.remove(0, used);
}

void KeptAudio::append_own(ReadonlySpan<float> samples)
{
    auto skipped = min(m_samples_to_skip, samples.size());
    m_samples_to_skip -= skipped;
    m_samples_skipped += skipped;
    append(samples.slice(skipped));
}

void KeptAudio::finish_last_block()
{
    if (m_unfinished_block.is_empty())
        return;
    m_unfinished_block.resize(BLOCK_FRAMES);
    append_block(m_unfinished_block);
    m_unfinished_block.clear();
}

// Both leave room for doubt on the side of speech: a quiet voice must neither be skipped nor go unnoticed.
bool KeptAudio::is_quiet(u64 block) const
{
    return loudness_at(block) < max(0.0008f, min(m_room_loudness * 1.8f, 0.003f));
}

bool KeptAudio::is_voice(u64 block) const
{
    return loudness_at(block) > max(0.0015f, min(m_room_loudness, 0.01f) * 3);
}

void KeptAudio::add(ReadonlySpan<float> interleaved_samples, u8 channel_count, u32 sample_rate, MonotonicTime captured_at)
{
    if (channel_count == 0 || sample_rate == 0)
        return;
    auto frame_count = interleaved_samples.size() / channel_count;
    if (frame_count == 0)
        return;

    MutexLocker locker(m_mutex);

    auto frames_to_keep = frame_count;
    if (m_is_closed) {
        frames_to_keep = 0;
    } else if (m_closes_at.has_value()) {
        auto time_left = *m_closes_at - captured_at;
        if (time_left <= AK::Duration::zero() || MonotonicTime::now() > *m_closes_at + CLOSING_TIME_LIMIT) {
            frames_to_keep = 0;
            m_is_closed = true;
        } else {
            frames_to_keep = min(frame_count, static_cast<size_t>(time_left.to_milliseconds() + 1) * sample_rate / 1000);
        }
    }

    if (frames_to_keep > 0) {
        if (!m_began_at.has_value())
            m_began_at = captured_at;
        m_captured_until = captured_at + AK::Duration::from_time_units(static_cast<i64>(frames_to_keep), 1, sample_rate);
        // An AudioBlock takes 1024 frames.
        for (size_t offset = 0; offset < frames_to_keep; offset += 1024) {
            auto frames = min(static_cast<size_t>(1024), frames_to_keep - offset);
            convert_and_append(interleaved_samples.slice(offset * channel_count, frames * channel_count), channel_count, sample_rate);
        }
    }
    if (m_is_closed)
        finish_last_block();

    auto new_blocks = static_cast<double>(frame_count) * 100 / sample_rate;
    for (auto& reader : m_readers)
        feed(reader, new_blocks, captured_at);
    forget_what_all_have_read();
}

void KeptAudio::convert_and_append(ReadonlySpan<float> interleaved_samples, u8 channel_count, u32 sample_rate)
{
    // The converter counts on timestamps that follow each other in one rate.
    if (m_received_sample_rate != sample_rate) {
        m_received_sample_rate = sample_rate;
        m_frames_received = 0;
    }
    auto frame_count = interleaved_samples.size() / channel_count;
    auto timestamp = AK::Duration::from_time_units(static_cast<i64>(m_frames_received), 1, sample_rate);
    m_frames_received += frame_count;

    auto input_channels = min<u8>(channel_count, 2);
    Media::AudioBlock input;
    input.initialize(Audio::SampleSpecification(sample_rate, input_channels == 1 ? Audio::ChannelMap::mono() : Audio::ChannelMap::stereo()), timestamp, frame_count);
    for (size_t channel = 0; channel < input_channels; ++channel) {
        auto output = input.channel_data(channel);
        for (size_t frame = 0; frame < frame_count; ++frame)
            output[frame] = interleaved_samples[(frame * channel_count) + channel];
    }
    if (m_converter->push_block(input).is_error())
        return;
    while (true) {
        Media::AudioBlock converted;
        if (m_converter->retrieve_block(converted).is_error() || converted.is_empty())
            return;
        append_own(converted.channel_data(0));
    }
}

bool KeptAudio::may_skip(Reader const& reader) const
{
    auto end = end_block();
    if (end - reader.next_block <= BLOCKS_BEHIND_BEFORE_SKIPPING || reader.quiet_blocks_in_a_row < QUIET_BLOCKS_LEFT_AFTER_VOICE)
        return false;
    for (u64 ahead = 0; ahead <= QUIET_BLOCKS_LEFT_BEFORE_VOICE; ++ahead) {
        if (!is_quiet(reader.next_block + ahead))
            return false;
    }
    return true;
}

void KeptAudio::feed(Reader& reader, double new_blocks, MonotonicTime captured_at)
{
    static constexpr Array<float, BLOCK_FRAMES> silence {};

    // A sink that knows its room takes what fits. One that starts late has none until it does, and then the first word
    // is still here. Any other sink gets as much as time went by.
    reader.allowance = min(reader.allowance + new_blocks, new_blocks + 1);
    size_t silent_blocks = 0;
    while (true) {
        auto has_unread_block = reader.next_block < end_block();
        if (!has_unread_block && !m_is_closed)
            return;
        if (has_unread_block && may_skip(reader)) {
            ++reader.next_block;
            continue;
        }

        auto has_room = reader.sink->has_room_for(BLOCK_FRAMES, SAMPLE_RATE);
        if (has_room.has_value()) {
            if (!*has_room)
                return;
        } else if (reader.allowance < 1) {
            return;
        }
        reader.allowance -= 1;

        if (!has_unread_block) {
            // The end of speech is told by the silence that follows it. No more of it than there is time, as a sink
            // that nothing empties may take any amount.
            if (++silent_blocks > static_cast<size_t>(AK::ceil(new_blocks)) + 1)
                return;
            reader.sink->deliver(silence.data(), BLOCK_FRAMES, 1, SAMPLE_RATE, captured_at);
            continue;
        }

        auto block = reader.next_block++;
        reader.quiet_blocks_in_a_row = is_quiet(block) ? reader.quiet_blocks_in_a_row + 1 : 0;
        if (is_voice(block))
            reader.voice_left_at = MonotonicTime::now();
        auto const* samples = reader.owner->is_silenced() ? silence.data() : m_samples.data() + ((block - m_first_block) * BLOCK_FRAMES);
        reader.sink->deliver(samples, BLOCK_FRAMES, 1, SAMPLE_RATE, captured_at);
    }
}

void KeptAudio::forget_what_all_have_read()
{
    u64 first_needed = m_first_block;
    if (m_readers.is_empty()) {
        if (m_loudness.size() > MAXIMUM_UNREAD_BLOCKS)
            first_needed = end_block() - MAXIMUM_UNREAD_BLOCKS;
    } else if (m_first_read_at.has_value() && MonotonicTime::now() - *m_first_read_at > JOINING_TIME) {
        first_needed = end_block() - min(end_block(), BLOCKS_KEPT_FOR_COPYING);
        for (auto const& reader : m_readers)
            first_needed = min(first_needed, reader.next_block);
    }
    if (first_needed <= m_first_block)
        return;
    // Moving what is left to the front is not worth it for every block.
    auto unneeded = static_cast<size_t>(first_needed - m_first_block);
    if (unneeded < 200)
        return;
    m_samples.remove(0, unneeded * BLOCK_FRAMES);
    m_loudness.remove(0, unneeded);
    m_first_block = first_needed;
}

void KeptAudio::close_at(MonotonicTime time)
{
    MutexLocker locker(m_mutex);
    if (!m_closes_at.has_value())
        m_closes_at = time;
}

void KeptAudio::reopen()
{
    MutexLocker locker(m_mutex);
    m_closes_at = {};
    m_is_closed = false;
}

void KeptAudio::add_reader(NonnullRefPtr<AudioFrameSink> sink, AudioFrameFanout const& owner)
{
    MutexLocker locker(m_mutex);
    auto now = MonotonicTime::now();
    if (!m_first_read_at.has_value())
        m_first_read_at = now;
    auto is_late = now - *m_first_read_at > JOINING_TIME;
    auto clamped_read_until = clamp(m_read_until, m_first_block, end_block());
    m_readers.append(Reader {
        .sink = move(sink),
        .owner = &owner,
        .next_block = !is_late ? m_first_block : (m_readers.is_empty() ? clamped_read_until : end_block()),
        // The pause before the first word has nothing in front of it to leave room after.
        .quiet_blocks_in_a_row = QUIET_BLOCKS_LEFT_AFTER_VOICE,
        .voice_left_at = {},
    });
}

void KeptAudio::remove_reader(AudioFrameSink const& sink)
{
    remove_readers_matching([&](auto const& reader) { return reader.sink.ptr() == &sink; });
}

void KeptAudio::remove_readers_of(AudioFrameFanout const& owner)
{
    remove_readers_matching([&](auto const& reader) { return reader.owner == &owner; });
}

void KeptAudio::remove_readers_matching(Function<bool(Reader const&)> matches)
{
    MutexLocker locker(m_mutex);
    if (m_readers.is_empty())
        return;
    u64 read_until = 0;
    for (auto const& reader : m_readers)
        read_until = max(read_until, reader.next_block);
    m_readers.remove_all_matching(matches);
    if (m_readers.is_empty())
        m_read_until = read_until;
}

u64 KeptAudio::first_block_to_read_again() const
{
    auto read_until = clamp(m_read_until, m_first_block, end_block());
    auto earliest = read_until - min(read_until - m_first_block, LONGEST_BEGINNING_OF_WORD);
    auto word_begins = read_until;
    for (auto block = read_until; block > earliest;) {
        --block;
        if (!is_quiet(block))
            word_begins = block;
        else if (word_begins - block >= QUIET_BLOCKS_BETWEEN_WORDS)
            return word_begins < read_until ? word_begins - min(word_begins - m_first_block, QUIET_BLOCKS_LEFT_BEFORE_VOICE) : read_until;
    }
    return read_until - m_first_block <= LONGEST_BEGINNING_OF_WORD ? m_first_block : read_until;
}

bool KeptAudio::has_voice_from(u64 block) const
{
    size_t in_a_row = 0;
    for (; block < end_block(); ++block) {
        in_a_row = is_voice(block) ? in_a_row + 1 : 0;
        if (in_a_row >= VOICE_BLOCKS)
            return true;
    }
    return false;
}

void KeptAudio::move_what_was_read_to(KeptAudio& other)
{
    MutexLocker locker(m_mutex);
    MutexLocker other_locker(other.m_mutex);
    auto blocks = static_cast<size_t>(first_block_to_read_again() - m_first_block);
    auto has_voice = has_voice_from(m_first_block + blocks);

    other.m_first_block = m_first_block;
    other.m_samples.append(m_samples.data(), blocks * BLOCK_FRAMES);
    other.m_loudness.append(m_loudness.data(), blocks);
    other.m_room_loudness = m_room_loudness;
    other.m_loudest = m_loudest;
    other.m_has_voice = m_has_voice;
    other.m_is_closed = true;
    other.m_began_at = m_began_at;
    if (m_captured_until.has_value()) {
        m_began_at = *m_captured_until - AK::Duration::from_milliseconds(static_cast<i64>(m_loudness.size() - blocks) * BLOCK_MILLISECONDS);
        other.m_captured_until = m_began_at;
    }
    other.m_first_read_at = m_first_read_at;
    other.m_read_until = other.end_block();

    auto moved_end = m_first_block + blocks;
    m_samples.remove(0, blocks * BLOCK_FRAMES);
    m_loudness.remove(0, blocks);
    m_first_block = 0;
    m_read_until = 0;
    m_samples_of_another_page = 0;
    m_has_voice = has_voice;
    m_first_read_at = {};
    for (auto& reader : m_readers)
        reader.next_block = reader.next_block > moved_end ? min(reader.next_block - moved_end, end_block()) : 0;
}

KeptAudio::State KeptAudio::state() const
{
    MutexLocker locker(m_mutex);
    State state {
        .heard_milliseconds = static_cast<i64>(end_block()) * BLOCK_MILLISECONDS,
        .loudest = m_loudest,
        .has_voice = m_has_voice,
        .is_closed = m_is_closed,
        .is_read = !m_readers.is_empty(),
        .has_unread_voice = m_readers.is_empty() && m_first_read_at.has_value() && has_voice_from(first_block_to_read_again()),
        .began_at = m_began_at,
    };
    auto now = MonotonicTime::now();
    for (auto const& reader : m_readers) {
        state.behind_milliseconds = max(state.behind_milliseconds, static_cast<i64>(end_block() - reader.next_block) * BLOCK_MILLISECONDS);
        if (reader.voice_left_at.has_value()) {
            auto since = (now - *reader.voice_left_at).to_milliseconds();
            state.milliseconds_since_voice = state.milliseconds_since_voice < 0 ? since : min(state.milliseconds_since_voice, since);
        }
    }
    return state;
}

ErrorOr<KeptAudio::Samples> KeptAudio::samples_for_another_page(u64 first_block) const
{
    MutexLocker locker(m_mutex);
    if (first_block >= end_block())
        return Samples {};
    auto blocks = min(end_block() - first_block, static_cast<u64>(MAXIMUM_UNREAD_BLOCKS));
    if (blocks % 3 != 0)
        blocks = m_is_closed ? blocks + 3 - (blocks % 3) : blocks - (blocks % 3);

    // What is not here any more, and what fills the last three up, is silence.
    auto bytes = TRY(ByteBuffer::create_zeroed(blocks * BLOCK_FRAMES * sizeof(i16)));
    auto copied_from = max(first_block, m_first_block);
    auto copied_to = min(first_block + blocks, end_block());
    auto offset = copied_from < copied_to ? (copied_from - first_block) * BLOCK_FRAMES : 0;
    for (size_t i = (copied_from - m_first_block) * BLOCK_FRAMES; copied_from < copied_to && i < (copied_to - m_first_block) * BLOCK_FRAMES; ++i) {
        LittleEndian<i16> sample = static_cast<i16>(clamp(m_samples[i], -1.0f, 1.0f) * 32'767);
        bytes.overwrite(offset++ * sizeof(i16), &sample, sizeof(i16));
    }

    auto captured_until = m_captured_until;
    if (captured_until.has_value())
        captured_until = *captured_until - AK::Duration::from_time_units(static_cast<i64>((end_block() - copied_to) * BLOCK_FRAMES + m_unfinished_block.size()), 1, SAMPLE_RATE);
    return Samples { move(bytes), captured_until };
}

ErrorOr<void> KeptAudio::add_samples_of_another_page(ReadonlyBytes bytes, Optional<MonotonicTime> captured_until)
{
    auto count = min(bytes.size() / sizeof(i16), MAXIMUM_UNREAD_BLOCKS * BLOCK_FRAMES);
    Vector<float> samples;
    TRY(samples.try_ensure_capacity(count));
    for (size_t i = 0; i < count; ++i) {
        LittleEndian<i16> sample;
        bytes.slice(i * sizeof(i16), sizeof(i16)).copy_to({ &sample, sizeof(i16) });
        samples.unchecked_append(static_cast<float>(static_cast<i16>(sample)) / 32'767);
    }

    MutexLocker locker(m_mutex);
    if (m_first_read_at.has_value())
        return Error::from_string_literal("The page reads the microphone already");
    auto own_samples = move(m_samples);
    own_samples.extend(move(m_unfinished_block));
    // NB: The other page may have been asked again, and what it gave the first time is part of what it gives now.
    auto already_dropped = static_cast<size_t>(m_first_block) * BLOCK_FRAMES;
    if (m_samples_of_another_page > already_dropped)
        own_samples.remove(0, min(m_samples_of_another_page - already_dropped, own_samples.size()));
    m_samples_of_another_page = samples.size();
    m_samples.clear();
    m_loudness.clear();
    m_unfinished_block.clear();
    m_first_block = 0;
    m_room_loudness = 1;
    m_loudest = 0;
    m_voice_blocks_in_a_row = 0;
    m_has_voice = false;
    append(samples);
    m_samples_to_skip = 0;
    if (captured_until.has_value() && m_began_at.has_value() && *captured_until > *m_began_at) {
        auto heard_by_both = static_cast<size_t>((*captured_until - *m_began_at).to_milliseconds()) * SAMPLE_RATE / 1000;
        m_samples_to_skip = heard_by_both - min(heard_by_both, m_samples_skipped);
    }
    append_own(own_samples);
    return {};
}

ErrorOr<NonnullRefPtr<KeptMicrophone>> KeptMicrophone::create()
{
    return adopt_nonnull_ref_or_enomem(new (nothrow) KeptMicrophone(TRY(KeptAudio::create())));
}

static u64 s_next_kept_microphone_id = 1;

KeptMicrophone::KeptMicrophone(NonnullRefPtr<KeptAudio> audio)
    : m_audio(move(audio))
    , m_id(s_next_kept_microphone_id++)
{
}

KeptMicrophone::~KeptMicrophone()
{
    if (m_stream) {
        m_stream->on_capture_lost = nullptr;
        m_stream->on_capture_revoked = nullptr;
    }
    auto waiting = exchange(m_waiting, {});
    for (auto& callback : waiting)
        callback(false);
}

void KeptMicrophone::open(Utf16String device_id, OpenStream open_stream)
{
    if (m_stage != Stage::Closed)
        return;
    m_device_id = move(device_id);
    m_open_stream = move(open_stream);
    m_stage = Stage::Opening;
    request_stream();
}

void KeptMicrophone::request_stream()
{
    auto promise = m_open_stream(m_device_id->to_byte_string(), [audio = m_audio](ReadonlyBytes data, Audio::SampleSpecification const& specification, MonotonicTime captured_at) {
        // Runs on the capture thread, and may still do so while this microphone goes away.
        audio->add({ reinterpret_cast<float const*>(data.data()), data.size() / sizeof(float) }, specification.channel_count(), specification.sample_rate(), captured_at);
    });
    promise->when_resolved([weak_self = make_weak_ptr<KeptMicrophone>()](NonnullRefPtr<Audio::RecordStream>& stream) {
        auto self = weak_self.strong_ref();
        if (!self || self->m_stage == Stage::Failed)
            return;
        self->m_stream = stream;
        // The AudioServer is gone: the next one goes on from here.
        stream->on_capture_lost = [weak_self] {
            Core::deferred_invoke([weak_self] {
                if (auto self = weak_self.strong_ref()) {
                    self->m_stream = nullptr;
                    self->request_stream();
                }
            });
        };
        stream->on_capture_revoked = [weak_self] {
            Core::deferred_invoke([weak_self] {
                auto self = weak_self.strong_ref();
                if (!self)
                    return;
                self->m_stream = nullptr;
                self->m_stage = Stage::Failed;
                if (self->on_revoked)
                    self->on_revoked();
            });
        };
        self->settle(Stage::Open);
    });
    promise->when_rejected([weak_self = make_weak_ptr<KeptMicrophone>()](Error&) {
        if (auto self = weak_self.strong_ref())
            self->failed();
    });
}

void KeptMicrophone::failed()
{
    settle(Stage::Failed);
}

void KeptMicrophone::settle(Stage stage)
{
    NonnullRefPtr protector { *this };
    m_stage = stage;
    for (auto& callback : exchange(m_waiting, {}))
        callback(stage == Stage::Open);
}

void KeptMicrophone::when_opened(Function<void(bool)> callback)
{
    if (m_stage == Stage::Open || m_stage == Stage::Failed) {
        callback(m_stage == Stage::Open);
        return;
    }
    m_waiting.append(move(callback));
}

static StringView name_of(KeptMicrophone::Stage stage)
{
    switch (stage) {
    case KeptMicrophone::Stage::Closed:
        return "closed"sv;
    case KeptMicrophone::Stage::Opening:
        return "opening"sv;
    case KeptMicrophone::Stage::Open:
        return "open"sv;
    case KeptMicrophone::Stage::Failed:
        return "failed"sv;
    }
    VERIFY_NOT_REACHED();
}

String run_kept_microphone_command(HTML::Window& window, StringView command, StringView argument)
{
    using enum MediaDevices::KeptFor;
    auto media_devices = window.media_devices();
    auto closing_time = [&] {
        return MonotonicTime::now() + AK::Duration::from_milliseconds(min(argument.to_number<u32>().value_or(0), 5'000u));
    };

    if (command == "keep"sv) {
        media_devices->keep_microphone(NextRequest);
    } else if (command == "keep_after_next"sv) {
        media_devices->keep_microphone(RequestAfterNext);
    } else if (command == "close"sv) {
        media_devices->close_kept_microphone(closing_time(), NextRequest);
    } else if (command == "close_after_next"sv) {
        media_devices->close_kept_microphone(closing_time(), RequestAfterNext);
    } else if (command == "split"sv) {
        media_devices->split_kept_microphone();
    } else if (command == "advance"sv) {
        media_devices->advance_kept_microphone();
    } else if (command == "end_tracks"sv) {
        media_devices->end_microphone_tracks();
    } else if (command == "let_go"sv) {
        media_devices->let_go_of_kept_microphones();
    } else if (command == "take"sv) {
        auto const* microphone = media_devices->kept_microphone();
        if (!microphone)
            return {};
        auto samples = microphone->audio().samples_for_another_page(argument.to_number<u64>().value_or(0));
        if (samples.is_error())
            return {};
        auto encoded = encode_base64(samples.value().bytes);
        if (encoded.is_error())
            return {};
        auto until = samples.value().captured_until.map([](auto time) { return time.nanoseconds(); });
        return MUST(String::formatted("{} {}", until.value_or(0), encoded.value()));
    } else if (command == "give"sv) {
        auto space = argument.find(' ').value_or(0);
        auto until = argument.substring_view(0, space).to_number<i64>().value_or(0);
        if (auto samples = decode_base64(argument.substring_view(space).trim(" "sv)); !samples.is_error())
            (void)media_devices->add_microphone_samples_of_another_page(samples.value(), until > 0 ? MonotonicTime {} + AK::Duration::from_nanoseconds(until) : Optional<MonotonicTime> {});
    }

    JsonObject state;
    state.set("tracks"sv, media_devices->live_microphone_track_count());
    if (auto const* microphone = media_devices->kept_microphone()) {
        auto audio = microphone->audio().state();
        state.set("kept"sv, true);
        state.set("stage"sv, name_of(microphone->stage()));
        state.set("given"sv, microphone->tracks_given());
        state.set("heard_ms"sv, audio.heard_milliseconds);
        state.set("loudest"sv, static_cast<double>(audio.loudest));
        state.set("voice"sv, audio.has_voice);
        state.set("closed"sv, audio.is_closed);
        state.set("read"sv, audio.is_read);
        state.set("behind_ms"sv, audio.behind_milliseconds);
        state.set("voice_left_ms_ago"sv, audio.milliseconds_since_voice);
        state.set("unread_voice"sv, audio.has_unread_voice);
        if (audio.began_at.has_value())
            state.set("began_at"sv, audio.began_at->nanoseconds());
    }
    return state.serialized();
}

}

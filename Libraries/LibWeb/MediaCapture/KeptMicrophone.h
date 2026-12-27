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
#include <AK/NonnullRefPtr.h>
#include <AK/OwnPtr.h>
#include <AK/RefCounted.h>
#include <AK/RefPtr.h>
#include <AK/Span.h>
#include <AK/String.h>
#include <AK/StringView.h>
#include <AK/Time.h>
#include <AK/Utf16String.h>
#include <AK/Vector.h>
#include <AK/Weakable.h>
#include <LibCore/Forward.h>
#include <LibCore/Promise.h>
#include <LibWeb/Export.h>
#include <LibWeb/Forward.h>

namespace Audio {

class RecordStream;
class SampleSpecification;

}

namespace Media::FFmpeg {

class FFmpegAudioConverter;

}

namespace Web::MediaCapture {

class AudioFrameFanout;
struct AudioFrameSink;

// Zendia: What a microphone heard since before the page asked for it. Every sink of a track that is given it reads from
// the first word on, at its own pace: one that is slow to start misses nothing, and catches up in the pauses of speech.
//
// The sound is kept as mono at 16 kHz, which is what speech recognition works with, in blocks of 10 ms.
class KeptAudio final : public AtomicRefCounted<KeptAudio> {
public:
    static constexpr u32 SAMPLE_RATE = 16'000;
    static constexpr size_t BLOCK_FRAMES = SAMPLE_RATE / 100;
    static constexpr i64 BLOCK_MILLISECONDS = 10;

    struct State {
        i64 heard_milliseconds { 0 };
        float loudest { 0 };
        bool has_voice { false };
        bool is_closed { false };
        bool is_read { false };
        // How much of what was heard the slowest sink still has to get.
        i64 behind_milliseconds { 0 };
        // How long ago the last sound of a voice went to the page; negative if none did yet.
        i64 milliseconds_since_voice { -1 };
        // The page stopped reading, and a voice was heard that it didn't read, or not well.
        bool has_unread_voice { false };
        // When the first sound that it heard itself was captured.
        Optional<MonotonicTime> began_at;
    };

    static ErrorOr<NonnullRefPtr<KeptAudio>> create();
    ~KeptAudio();

    // Called on the capture thread, which also feeds the sinks.
    void add(ReadonlySpan<float> interleaved_samples, u8 channel_count, u32 sample_rate, MonotonicTime captured_at);

    // What is captured from then on is not kept: the sinks get silence once they have read what was.
    void close_at(MonotonicTime);
    // Hears again, or goes on hearing. What was captured in between is left out.
    void reopen();

    void add_reader(NonnullRefPtr<AudioFrameSink>, AudioFrameFanout const& owner);
    void remove_reader(AudioFrameSink const&);
    void remove_readers_of(AudioFrameFanout const&);

    // Leaves what the page had not read when it stopped, for whoever reads next, as if this one had begun with that. The
    // other one, which is new, gets the rest and is closed.
    void move_what_was_read_to(KeptAudio& other);

    State state() const;

    // What was heard from this block on as 16-bit samples, and the way back in, ahead of what this one hears itself: for
    // a page that takes over from one that couldn't use it. The blocks come in threes, so that the Base64 of one call
    // can be put behind that of the call before. Both know when the last of it was captured, if it was: what this one heard
    // itself up to then is left out, so that the two meet without a gap and nothing is there twice.
    struct Samples {
        ByteBuffer bytes;
        Optional<MonotonicTime> captured_until;
    };
    ErrorOr<Samples> samples_for_another_page(u64 first_block) const;
    ErrorOr<void> add_samples_of_another_page(ReadonlyBytes, Optional<MonotonicTime> captured_until);

private:
    struct Reader {
        NonnullRefPtr<AudioFrameSink> sink;
        AudioFrameFanout const* owner { nullptr };
        u64 next_block { 0 };
        // What a sink that can't tell whether it has room may be given, in blocks.
        double allowance { 0 };
        size_t quiet_blocks_in_a_row { 0 };
        Optional<MonotonicTime> voice_left_at;
    };

    explicit KeptAudio(NonnullOwnPtr<Media::FFmpeg::FFmpegAudioConverter>);

    void convert_and_append(ReadonlySpan<float> interleaved_samples, u8 channel_count, u32 sample_rate);
    void append(ReadonlySpan<float>);
    void append_own(ReadonlySpan<float>);
    void append_block(ReadonlySpan<float>);
    void finish_last_block();
    void feed(Reader&, double new_blocks, MonotonicTime captured_at);
    void forget_what_all_have_read();
    void remove_readers_matching(Function<bool(Reader const&)>);
    u64 first_block_to_read_again() const;
    bool has_voice_from(u64 block) const;

    u64 end_block() const { return m_first_block + m_loudness.size(); }
    float loudness_at(u64 block) const { return m_loudness[block - m_first_block]; }
    bool is_quiet(u64 block) const;
    bool is_voice(u64 block) const;
    bool may_skip(Reader const&) const;

    mutable Mutex m_mutex;
    NonnullOwnPtr<Media::FFmpeg::FFmpegAudioConverter> m_converter;
    u64 m_frames_received { 0 };
    u32 m_received_sample_rate { 0 };

    // The blocks that are kept start at m_first_block, counted since the beginning.
    u64 m_first_block { 0 };
    Vector<float> m_samples;
    Vector<float> m_loudness;
    Vector<float> m_unfinished_block;

    // The quietest 50 ms, which is what the room sounds like without a voice.
    float m_room_loudness { 1 };
    float m_loudest { 0 };
    size_t m_voice_blocks_in_a_row { 0 };
    bool m_has_voice { false };

    // The time of the first and behind the last sample that was captured, and how many of those to come another page has
    // heard already.
    Optional<MonotonicTime> m_began_at;
    Optional<MonotonicTime> m_captured_until;
    size_t m_samples_to_skip { 0 };
    size_t m_samples_skipped { 0 };
    // How many samples another page gave. They come first.
    size_t m_samples_of_another_page { 0 };

    Optional<MonotonicTime> m_closes_at;
    bool m_is_closed { false };
    Optional<MonotonicTime> m_first_read_at;
    Vector<Reader> m_readers;
    // Where the last reader was when it went.
    u64 m_read_until { 0 };
};

// Zendia: The microphone of a document whose page is about to ask for it, opened as soon as the user begins to speak to
// the browser. The document's MediaDevices holds it, and so does every track that was made from it.
class KeptMicrophone final
    : public RefCounted<KeptMicrophone>
    , public Weakable<KeptMicrophone> {
public:
    enum class Stage : u8 {
        Closed,
        Opening,
        Open,
        Failed,
    };

    static ErrorOr<NonnullRefPtr<KeptMicrophone>> create();
    ~KeptMicrophone();

    KeptAudio& audio() { return m_audio; }
    KeptAudio const& audio() const { return m_audio; }
    Stage stage() const { return m_stage; }
    u64 id() const { return m_id; }
    size_t tracks_given() const { return m_tracks_given; }
    void was_given_to_track() { ++m_tracks_given; }

    using OpenStream = Function<NonnullRefPtr<Core::Promise<NonnullRefPtr<Audio::RecordStream>>>(StringView device_id, Function<void(ReadonlyBytes, Audio::SampleSpecification const&, MonotonicTime)>)>;
    void open(Utf16String device_id, OpenStream);
    void failed();

    // Runs the callback once it is known whether the device opened, at once if it is.
    void when_opened(Function<void(bool opened)>);

    // The permission to capture is gone.
    Function<void()> on_revoked;

private:
    explicit KeptMicrophone(NonnullRefPtr<KeptAudio>);
    void request_stream();
    void settle(Stage);

    NonnullRefPtr<KeptAudio> m_audio;
    u64 m_id { 0 };
    RefPtr<Audio::RecordStream> m_stream;
    OpenStream m_open_stream;
    Optional<Utf16String> m_device_id;
    Stage m_stage { Stage::Closed };
    Vector<Function<void(bool)>> m_waiting;
    size_t m_tracks_given { 0 };
};

// Zendia: What the browser's own script in a page's window does with its microphones, by command:
//   "keep", "keep_after_next"      opens one, if the page may use the microphone, or has the one there is hear again
//   "close", "close_after_next"    keeps nothing captured later than as many milliseconds from now as the argument says
//   "advance"                      is done with the one for the page's next request and with the page's tracks, and goes
//                                  on with the one after it
//   "split"                        the page stopped by itself: what it had not read by then is for the request after next,
//                                  and so is what is heard from now on
//   "end_tracks"                   takes the microphone from the page
//   "let_go"                       is done with both
//   "take"                         answers with when the last of what was heard was captured, and with the sound from the
//                                  block on that the argument says: the argument of "give" in another page
// All others answer with how things are, as JSON.
WEB_API String run_kept_microphone_command(HTML::Window&, StringView command, StringView argument);

}

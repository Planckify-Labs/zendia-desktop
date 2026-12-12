/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibCore/File.h>
#include <LibMedia/CENC.h>
#include <LibMedia/Containers/ISOBMFF/ISOBMFFDemuxer.h>
#include <LibMedia/DecryptingDemuxer.h>
#include <LibMedia/IncrementallyPopulatedStream.h>
#include <LibMedia/MediaSourceExtensions/ISOBMFFByteStreamParser.h>
#include <LibMedia/ReadonlyBytesCursor.h>
#include <LibTest/TestCase.h>

// cenc_red.mp4 is a red picture encrypted with Common Encryption (cenc, AES-CTR) by ffmpeg, key id 000102...0f and
// key 00112233...ff; cenc_red_decrypted.mp4 is what ffmpeg decrypts it to.
static constexpr u8 key_id[16] = { 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f };
static constexpr u8 key[16] = { 0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff };

static NonnullRefPtr<Media::Demuxer> open_demuxer(StringView path)
{
    auto file = MUST(Core::File::open(path, Core::File::OpenMode::Read));
    auto stream = Media::IncrementallyPopulatedStream::create_from_buffer(MUST(file->read_until_eof()));
    return MUST(Media::ISOBMFF::ISOBMFFDemuxer::from_stream(stream));
}

static Vector<ByteBuffer> video_samples(Media::Demuxer& demuxer)
{
    auto track = MUST(demuxer.get_preferred_track_for_type(Media::TrackType::Video));
    VERIFY(track.has_value());
    MUST(demuxer.create_context_for_track(*track));
    Vector<ByteBuffer> samples;
    while (true) {
        auto frame = demuxer.get_next_sample_for_track(*track);
        if (frame.is_error())
            break;
        samples.append(MUST(ByteBuffer::copy(frame.value().data())));
    }
    return samples;
}

TEST_CASE(encrypted_samples_carry_their_encryption)
{
    auto demuxer = open_demuxer("./cenc_red.mp4"sv);
    auto track = MUST(demuxer->get_preferred_track_for_type(Media::TrackType::Video));
    VERIFY(track.has_value());
    MUST(demuxer->create_context_for_track(*track));
    auto frame = MUST(demuxer->get_next_sample_for_track(*track));
    auto encryption = frame.encryption();
    EXPECT(encryption.has_value());
    EXPECT(encryption->key_id.span() == ReadonlyBytes { key_id, sizeof(key_id) });
    EXPECT(encryption->iv.size() == 8 || encryption->iv.size() == 16);
}

TEST_CASE(decrypting_demuxer_gives_what_ffmpeg_decrypts)
{
    auto keys = Media::ContentDecryptionKeys::create();
    keys->set_key({ key_id, sizeof(key_id) }, { key, sizeof(key) });
    auto decrypting = Media::DecryptingDemuxer::create(open_demuxer("./cenc_red.mp4"sv), keys);
    auto decrypted = video_samples(*decrypting);
    auto expected = video_samples(*open_demuxer("./cenc_red_decrypted.mp4"sv));

    EXPECT_EQ(decrypted.size(), expected.size());
    EXPECT(!decrypted.is_empty());
    for (size_t index = 0; index < min(decrypted.size(), expected.size()); ++index) {
        if (decrypted[index] != expected[index]) {
            warnln("sample {} differs: {} bytes vs {}", index, decrypted[index].size(), expected[index].size());
            FAIL("A decrypted sample differs from ffmpeg's");
            return;
        }
    }
}

// Media Source Extensions parse the same file as appended segments: its frames carry their encryption too, and decrypt
// to ffmpeg's.
TEST_CASE(media_source_frames_carry_their_encryption)
{
    auto file = MUST(Core::File::open("./cenc_red.mp4"sv, Core::File::OpenMode::Read));
    auto data = MUST(file->read_until_eof());
    auto cursor = adopt_ref(*new Media::ReadonlyBytesCursor(data.bytes()));
    Media::MediaSourceExtensions::ISOBMFFByteStreamParser parser;
    Vector<Media::CodedFrame> frames;
    while (true) {
        if (parser.skip_ignored_bytes(*cursor).is_error() || cursor->position() >= data.size())
            break;
        auto segment_type = MUST(parser.sniff_segment_type(*cursor));
        if (segment_type == Media::MediaSourceExtensions::SegmentType::InitializationSegment) {
            MUST(parser.parse_initialization_segment(*cursor));
            continue;
        }
        if (segment_type != Media::MediaSourceExtensions::SegmentType::MediaSegment)
            break;
        while (true) {
            auto position = cursor->position();
            auto result = MUST(parser.parse_media_segment(*cursor));
            auto made_progress = !result.coded_frames.is_empty() || cursor->position() != position;
            for (auto& demuxed : result.coded_frames)
                frames.append(move(demuxed.coded_frame));
            if (result.completed_segment || !made_progress)
                break;
        }
    }
    auto expected = video_samples(*open_demuxer("./cenc_red_decrypted.mp4"sv));
    EXPECT_EQ(frames.size(), expected.size());
    size_t with_encryption = 0;
    for (size_t index = 0; index < min(frames.size(), expected.size()); ++index) {
        auto const& frame = frames[index];
        if (!frame.encryption().has_value())
            continue;
        ++with_encryption;
        auto bytes = MUST(ByteBuffer::copy(frame.data()));
        MUST(Media::decrypt_sample(bytes.bytes(), { key, sizeof(key) }, *frame.encryption()));
        if (bytes != expected[index]) {
            warnln("frame {} differs", index);
            FAIL("A decrypted Media Source frame differs from ffmpeg's");
            return;
        }
    }
    EXPECT_EQ(with_encryption, frames.size());
}

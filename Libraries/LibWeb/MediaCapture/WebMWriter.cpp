/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/BitCast.h>
#include <LibWeb/MediaCapture/WebMWriter.h>

namespace Web::MediaCapture {

// https://www.matroska.org/technical/elements.html
namespace ID {

static constexpr u32 EBML = 0x1A45DFA3;
static constexpr u32 EBMLVersion = 0x4286;
static constexpr u32 EBMLReadVersion = 0x42F7;
static constexpr u32 EBMLMaxIDLength = 0x42F2;
static constexpr u32 EBMLMaxSizeLength = 0x42F3;
static constexpr u32 DocType = 0x4282;
static constexpr u32 DocTypeVersion = 0x4287;
static constexpr u32 DocTypeReadVersion = 0x4285;
static constexpr u32 Segment = 0x18538067;
static constexpr u32 Info = 0x1549A966;
static constexpr u32 TimestampScale = 0x2AD7B1;
static constexpr u32 Duration = 0x4489;
static constexpr u32 MuxingApp = 0x4D80;
static constexpr u32 WritingApp = 0x5741;
static constexpr u32 Tracks = 0x1654AE6B;
static constexpr u32 TrackEntry = 0xAE;
static constexpr u32 TrackNumber = 0xD7;
static constexpr u32 TrackUID = 0x73C5;
static constexpr u32 TrackType = 0x83;
static constexpr u32 CodecID = 0x86;
static constexpr u32 CodecPrivate = 0x63A2;
static constexpr u32 CodecDelay = 0x56AA;
static constexpr u32 SeekPreRoll = 0x56BB;
static constexpr u32 Audio = 0xE1;
static constexpr u32 SamplingFrequency = 0xB5;
static constexpr u32 Channels = 0x9F;
static constexpr u32 Video = 0xE0;
static constexpr u32 PixelWidth = 0xB0;
static constexpr u32 PixelHeight = 0xBA;
static constexpr u32 Cluster = 0x1F43B675;
static constexpr u32 Timestamp = 0xE7;
static constexpr u32 SimpleBlock = 0xA3;

}

// A block says its time relative to its cluster in 16 bits. Players can start at a cluster.
static constexpr i64 LONGEST_CLUSTER_IN_MILLISECONDS = 5'000;
static constexpr i64 LONGEST_CLUSTER_WITH_VIDEO_IN_MILLISECONDS = 30'000;

static void write_big_endian(ByteBuffer& out, u64 value, size_t size)
{
    for (size_t i = size; i > 0; --i)
        out.append(static_cast<u8>(value >> ((i - 1) * 8)));
}

static void write_id(ByteBuffer& out, u32 id)
{
    write_big_endian(out, id, id > 0xFFFFFF ? 4 : (id > 0xFFFF ? 3 : (id > 0xFF ? 2 : 1)));
}

static void write_size(ByteBuffer& out, u64 size)
{
    size_t length = 1;
    // NB: A size of only ones means that it is unknown.
    while (size >= (1ull << (7 * length)) - 1)
        ++length;
    write_big_endian(out, size | (1ull << (7 * length)), length);
}

static void write_element(ByteBuffer& out, u32 id, ReadonlyBytes content)
{
    write_id(out, id);
    write_size(out, content.size());
    out.append(content);
}

static void write_string(ByteBuffer& out, u32 id, StringView value)
{
    write_element(out, id, value.bytes());
}

static void write_unsigned(ByteBuffer& out, u32 id, u64 value)
{
    size_t size = 1;
    while (size < 8 && (value >> (size * 8)) != 0)
        ++size;
    write_id(out, id);
    write_size(out, size);
    write_big_endian(out, value, size);
}

static void write_float(ByteBuffer& out, u32 id, double value)
{
    write_id(out, id);
    write_size(out, sizeof(double));
    write_big_endian(out, bit_cast<u64>(value), sizeof(double));
}

static Optional<StringView> webm_name_of(Media::CodecID codec_id)
{
    switch (codec_id) {
    case Media::CodecID::VP8:
        return "V_VP8"sv;
    case Media::CodecID::VP9:
        return "V_VP9"sv;
    default:
        return {};
    }
}

bool WebMWriter::can_hold_video(Media::CodecID codec_id)
{
    return webm_name_of(codec_id).has_value();
}

void WebMWriter::write_header(Optional<AudioFormat> const& audio, Optional<VideoFormat> const& video, Optional<AK::Duration> duration)
{
    m_has_video = video.has_value();

    ByteBuffer ebml;
    write_unsigned(ebml, ID::EBMLVersion, 1);
    write_unsigned(ebml, ID::EBMLReadVersion, 1);
    write_unsigned(ebml, ID::EBMLMaxIDLength, 4);
    write_unsigned(ebml, ID::EBMLMaxSizeLength, 8);
    write_string(ebml, ID::DocType, "webm"sv);
    write_unsigned(ebml, ID::DocTypeVersion, 4);
    write_unsigned(ebml, ID::DocTypeReadVersion, 2);
    write_element(m_written, ID::EBML, ebml);

    // The segment goes on until the end of the file.
    write_id(m_written, ID::Segment);
    write_big_endian(m_written, 0x01FF'FFFF'FFFF'FFFF, 8);

    ByteBuffer info;
    write_unsigned(info, ID::TimestampScale, 1'000'000);
    if (duration.has_value())
        write_float(info, ID::Duration, static_cast<double>(duration->to_microseconds()) / 1000);
    write_string(info, ID::MuxingApp, "Zendia"sv);
    write_string(info, ID::WritingApp, "Zendia"sv);
    write_element(m_written, ID::Info, info);

    ByteBuffer tracks;
    if (audio.has_value()) {
        ByteBuffer settings;
        write_float(settings, ID::SamplingFrequency, audio->sample_rate);
        write_unsigned(settings, ID::Channels, audio->channel_count);

        ByteBuffer track;
        write_unsigned(track, ID::TrackNumber, to_underlying(Track::Audio));
        write_unsigned(track, ID::TrackUID, to_underlying(Track::Audio));
        write_unsigned(track, ID::TrackType, 2);
        write_string(track, ID::CodecID, "A_OPUS"sv);
        write_element(track, ID::CodecPrivate, audio->codec_private);
        write_unsigned(track, ID::CodecDelay, static_cast<u64>(max<i64>(0, audio->codec_delay.to_nanoseconds())));
        write_unsigned(track, ID::SeekPreRoll, 80'000'000);
        write_element(track, ID::Audio, settings);
        write_element(tracks, ID::TrackEntry, track);
    }
    if (video.has_value()) {
        ByteBuffer settings;
        write_unsigned(settings, ID::PixelWidth, static_cast<u64>(video->size.width()));
        write_unsigned(settings, ID::PixelHeight, static_cast<u64>(video->size.height()));

        ByteBuffer track;
        write_unsigned(track, ID::TrackNumber, to_underlying(Track::Video));
        write_unsigned(track, ID::TrackUID, to_underlying(Track::Video));
        write_unsigned(track, ID::TrackType, 1);
        write_string(track, ID::CodecID, webm_name_of(video->codec_id).value());
        write_element(track, ID::Video, settings);
        write_element(tracks, ID::TrackEntry, track);
    }
    write_element(m_written, ID::Tracks, tracks);
}

void WebMWriter::write_frame(Track track, AK::Duration time, bool is_key_frame, ReadonlyBytes frame)
{
    auto milliseconds = max<i64>(time.to_milliseconds(), 0);
    if (!m_cluster.is_empty()) {
        auto age = milliseconds - m_cluster_start;
        auto starts_new_cluster = m_has_video
            ? ((track == Track::Video && is_key_frame) || age > LONGEST_CLUSTER_WITH_VIDEO_IN_MILLISECONDS)
            : age >= LONGEST_CLUSTER_IN_MILLISECONDS;
        if (starts_new_cluster || age < NumericLimits<i16>::min())
            finish_cluster();
    }
    if (m_cluster.is_empty()) {
        m_cluster_start = milliseconds;
        write_unsigned(m_cluster, ID::Timestamp, static_cast<u64>(milliseconds));
    }

    write_id(m_cluster, ID::SimpleBlock);
    write_size(m_cluster, frame.size() + 4);
    m_cluster.append(0x80 | to_underlying(track));
    write_big_endian(m_cluster, static_cast<u16>(static_cast<i16>(milliseconds - m_cluster_start)), 2);
    m_cluster.append(is_key_frame ? 0x80 : 0);
    m_cluster.append(frame);
}

void WebMWriter::finish_cluster()
{
    if (m_cluster.is_empty())
        return;
    write_element(m_written, ID::Cluster, m_cluster);
    m_cluster.clear();
}

ByteBuffer WebMWriter::take()
{
    finish_cluster();
    return exchange(m_written, {});
}

}

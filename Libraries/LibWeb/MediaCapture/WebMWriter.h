/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteBuffer.h>
#include <AK/Optional.h>
#include <AK/Time.h>
#include <LibGfx/Size.h>
#include <LibMediaCodecs/CodecID.h>
#include <LibWeb/Export.h>

namespace Web::MediaCapture {

// Writes encoded audio and video as WebM, in pieces that make up the file when they are put together.
// https://www.webmproject.org/docs/container/
class WEB_API WebMWriter {
public:
    struct AudioFormat {
        u32 sample_rate { 0 };
        u8 channel_count { 0 };
        // The first samples a decoder gives are not part of the sound.
        AK::Duration codec_delay;
        ByteBuffer codec_private;
    };
    struct VideoFormat {
        Media::CodecID codec_id { Media::CodecID::Unknown };
        Gfx::IntSize size;
    };
    enum class Track : u8 {
        Audio = 1,
        Video = 2,
    };

    static bool can_hold_video(Media::CodecID);

    // Comes before any frame. The duration is only known if the whole file is.
    void write_header(Optional<AudioFormat> const&, Optional<VideoFormat> const&, Optional<AK::Duration> duration);
    // The times of the frames must not decrease.
    void write_frame(Track, AK::Duration time, bool is_key_frame, ReadonlyBytes);

    // Hands over what was written since the last time. What follows it starts a new cluster.
    ByteBuffer take();

private:
    void finish_cluster();

    ByteBuffer m_written;
    ByteBuffer m_cluster;
    i64 m_cluster_start { 0 };
    bool m_has_video { false };
};

}

/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// Zendia: a screen or window the user shares (getDisplayMedia()), read as a camera's pictures. The desktop's ScreenCast
// portal hands the browser a connection to the PipeWire daemon that may read that one stream, and its node; the Hub
// passes them on for the tab, and a page of the tab opens the "zendia-display" device to read it.

#include <AK/NonnullOwnPtr.h>
#include <CameraServer/CameraBackend.h>
#include <CameraServer/PipeWireDisplayStream.h>
#include <pipewire/pipewire.h>
#include <spa/param/video/format-utils.h>
#include <spa/pod/builder.h>
#include <unistd.h>

namespace CameraServer {

namespace {

class DisplayStream final : public CameraStream {
public:
    DisplayStream(NonnullRefPtr<CameraStreamListener> listener)
        : m_listener(move(listener))
    {
    }

    ErrorOr<void> start(int pipewire_fd, u32 node_id, Camera::StreamRequest request)
    {
        ArmedScopeGuard close_fd_on_error = [&] {
            if (pipewire_fd >= 0)
                ::close(pipewire_fd);
        };
        pw_init(nullptr, nullptr);
        m_loop = pw_thread_loop_new("Ladybird screen", nullptr);
        if (!m_loop)
            return Error::from_string_literal("Unable to create the screen's PipeWire loop");
        // Locked memory and real-time priority are unnecessary here, and the Linux sandbox permits neither.
        auto* context_properties = pw_properties_new(
            "mem.allow-mlock", "false",
            "module.rt", "false",
            nullptr);
        m_context = pw_context_new(pw_thread_loop_get_loop(m_loop), context_properties, 0);
        if (!m_context)
            return Error::from_string_literal("Unable to create the screen's PipeWire context");
        if (pw_thread_loop_start(m_loop) < 0)
            return Error::from_string_literal("Unable to start the screen's PipeWire loop");

        pw_thread_loop_lock(m_loop);
        ScopeGuard unlock = [&] { pw_thread_loop_unlock(m_loop); };

        // NB: The connection is the portal's, which lets it read the shared stream alone. PipeWire takes the descriptor.
        close_fd_on_error.disarm();
        m_core = pw_context_connect_fd(m_context, pipewire_fd, nullptr, 0);
        if (!m_core)
            return Error::from_string_literal("Unable to connect to PipeWire for the screen");

        // NB: The portal names the stream by its node id, which the stream connects to directly (target.object would
        //     read it as an object serial).
        auto* properties = pw_properties_new(
            PW_KEY_MEDIA_TYPE, "Video",
            PW_KEY_MEDIA_CATEGORY, "Capture",
            PW_KEY_MEDIA_ROLE, "Screen",
            nullptr);
        m_stream = pw_stream_new(m_core, "Ladybird screen", properties);
        if (!m_stream)
            return Error::from_errno(errno);

        static constexpr pw_stream_events stream_events = [] {
            pw_stream_events events {};
            events.version = PW_VERSION_STREAM_EVENTS;
            events.state_changed = [](void* data, pw_stream_state, pw_stream_state state, char const* error) {
                static_cast<DisplayStream*>(data)->state_changed(state, error);
            };
            events.param_changed = [](void* data, u32 id, spa_pod const* param) {
                static_cast<DisplayStream*>(data)->param_changed(id, param);
            };
            events.process = [](void* data) {
                static_cast<DisplayStream*>(data)->process();
            };
            return events;
        }();
        pw_stream_add_listener(m_stream, &m_stream_listener, &stream_events, this);

        // Screens give BGRx/BGRA or RGBx/RGBA (wlroots/Sway/Hyprland/NVIDIA); negotiate all four.
        static constexpr u32 MAXIMUM_FRAME_RATE = 60;
        auto wanted_frame_rate = min(request.frame_rate ? request.frame_rate : DEFAULT_FRAME_RATE, MAXIMUM_FRAME_RATE);
        u8 buffer[1024];
        spa_pod_builder builder;
        spa_pod_builder_init(&builder, buffer, sizeof(buffer));
        spa_rectangle default_size { 1920, 1080 };
        spa_rectangle minimum_size { 1, 1 };
        spa_rectangle maximum_size { 8192, 8192 };
        spa_fraction frame_rate { wanted_frame_rate, 1 };
        spa_fraction minimum_frame_rate { 0, 1 };
        spa_fraction maximum_frame_rate { MAXIMUM_FRAME_RATE, 1 };
        spa_pod const* parameters[1];
        parameters[0] = static_cast<spa_pod const*>(spa_pod_builder_add_object(&builder,
            SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat,
            SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
            SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
            SPA_FORMAT_VIDEO_format, SPA_POD_CHOICE_ENUM_Id(5, SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRA, SPA_VIDEO_FORMAT_RGBx, SPA_VIDEO_FORMAT_RGBA),
            SPA_FORMAT_VIDEO_size, SPA_POD_CHOICE_RANGE_Rectangle(&default_size, &minimum_size, &maximum_size),
            SPA_FORMAT_VIDEO_framerate, SPA_POD_CHOICE_RANGE_Fraction(&frame_rate, &minimum_frame_rate, &maximum_frame_rate)));

        auto flags = static_cast<pw_stream_flags>(PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_DONT_RECONNECT);
        if (auto result = pw_stream_connect(m_stream, PW_DIRECTION_INPUT, node_id, flags, parameters, 1); result < 0)
            return Error::from_errno(-result);
        return {};
    }

    virtual ~DisplayStream() override
    {
        if (m_loop)
            pw_thread_loop_stop(m_loop);
        if (m_stream) {
            spa_hook_remove(&m_stream_listener);
            pw_stream_destroy(m_stream);
        }
        if (m_core)
            pw_core_disconnect(m_core);
        if (m_context)
            pw_context_destroy(m_context);
        if (m_loop)
            pw_thread_loop_destroy(m_loop);
    }

private:
    void state_changed(pw_stream_state state, char const* error)
    {
        if (state == PW_STREAM_STATE_ERROR) {
            warnln("CameraServer: The screen stream failed: {}", error ? error : "unknown error");
            end();
        } else if (state == PW_STREAM_STATE_UNCONNECTED) {
            end();
        }
    }

    void end()
    {
        if (m_ended)
            return;
        m_ended = true;
        m_listener->ended();
    }

    void param_changed(u32 id, spa_pod const* param)
    {
        if (id != SPA_PARAM_Format || !param)
            return;
        spa_video_info_raw info {};
        if (spa_format_video_raw_parse(param, &info) < 0) {
            end();
            return;
        }
        if (info.format == SPA_VIDEO_FORMAT_BGRx || info.format == SPA_VIDEO_FORMAT_BGRA) {
            m_format = PixelFormat::BGRA;
        } else if (info.format == SPA_VIDEO_FORMAT_RGBx || info.format == SPA_VIDEO_FORMAT_RGBA) {
            m_format = PixelFormat::RGBA;
        } else {
            end();
            return;
        }
        m_width = info.size.width;
        m_height = info.size.height;
        auto frame_rate = info.framerate.denom != 0 ? info.framerate.num / info.framerate.denom : 0;
        if (frame_rate == 0 && info.max_framerate.denom != 0)
            frame_rate = info.max_framerate.num / info.max_framerate.denom;
        m_listener->format_decided(m_width, m_height, frame_rate ? frame_rate : DEFAULT_FRAME_RATE);

        u8 buffer[256];
        spa_pod_builder builder;
        spa_pod_builder_init(&builder, buffer, sizeof(buffer));
        spa_pod const* parameters[1];
        parameters[0] = static_cast<spa_pod const*>(spa_pod_builder_add_object(&builder,
            SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
            SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(1),
            SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int((1 << SPA_DATA_MemPtr) | (1 << SPA_DATA_MemFd))));
        pw_stream_update_params(m_stream, parameters, 1);
    }

    void process()
    {
        pw_buffer* newest = nullptr;
        while (auto* next = pw_stream_dequeue_buffer(m_stream)) {
            if (newest)
                pw_stream_queue_buffer(m_stream, newest);
            newest = next;
        }
        if (!newest)
            return;
        auto const* buffer = newest->buffer;
        if (m_width != 0 && buffer->n_datas == 1 && buffer->datas[0].data && buffer->datas[0].chunk) {
            auto const& data = buffer->datas[0];
            auto const& chunk = *data.chunk;
            auto offset = data.maxsize != 0 ? chunk.offset % data.maxsize : 0;
            auto size = min(chunk.size, data.maxsize - offset);
            auto bytes_per_row = chunk.stride > 0 ? static_cast<size_t>(chunk.stride) : static_cast<size_t>(m_width * 4);
            if (!(chunk.flags & SPA_CHUNK_FLAG_CORRUPTED) && size >= bytes_per_row * m_height) {
                m_listener->frame_arrived(RawFrame {
                    .format = m_format,
                    .width = m_width,
                    .height = m_height,
                    .data = { static_cast<u8 const*>(data.data) + offset, size },
                    .bytes_per_row = bytes_per_row,
                    .captured_at = MonotonicTime::now(),
                });
            }
        }
        pw_stream_queue_buffer(m_stream, newest);
    }

    NonnullRefPtr<CameraStreamListener> m_listener;
    pw_thread_loop* m_loop { nullptr };
    pw_context* m_context { nullptr };
    pw_core* m_core { nullptr };
    pw_stream* m_stream { nullptr };
    spa_hook m_stream_listener {};
    PixelFormat m_format { PixelFormat::BGRA };
    u32 m_width { 0 };
    u32 m_height { 0 };
    bool m_ended { false };
};

}

ErrorOr<NonnullOwnPtr<CameraStream>> open_display_stream(int pipewire_fd, u32 node_id, Camera::StreamRequest request, NonnullRefPtr<CameraStreamListener> listener)
{
    // NB: PipeWire takes the descriptor it is given; the tab's own copy stays for the next stream.
    auto fd = dup(pipewire_fd);
    if (fd < 0)
        return Error::from_errno(errno);
    auto stream = make<DisplayStream>(move(listener));
    if (auto result = stream->start(fd, node_id, request); result.is_error())
        return result.release_error();
    return stream;
}

}

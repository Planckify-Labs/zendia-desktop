/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <CameraServer/PipeWireDisplayStream.h>
#include <CameraServer/ServerConnection.h>
#if defined(ZENDIA_CAMERASERVER_WINDOWS_DISPLAY)
#    include <CameraServer/WindowsDisplayStream.h>
#endif

namespace CameraServer {

ServerConnection::ServerConnection(NonnullOwnPtr<IPC::Transport> transport, int client_id, CameraBackend& backend, CapturePermissionRequest request_capture_permission)
    : IPC::ConnectionFromClient<CameraClientEndpoint, CameraServerEndpoint>(*this, move(transport), client_id)
    , m_backend(backend)
    , m_request_capture_permission(move(request_capture_permission))
{
}

ServerConnection::~ServerConnection()
{
    close_streams();
}

void ServerConnection::die()
{
    close_streams();
    if (on_death)
        on_death();
}

void ServerConnection::close_streams()
{
    for (auto& [stream_id, stream] : exchange(m_streams, {}))
        stream_gone(stream);
}

void ServerConnection::stream_gone(Stream& stream)
{
    // Disable session callbacks before closing the camera.
    if (stream.session)
        stream.session->close();
    stream.camera = nullptr;
    if (stream.may_capture && on_capture_stopped)
        on_capture_stopped(stream.page_label);
}

void ServerConnection::set_capture_permitted(bool permitted)
{
    if (m_capture_permitted == permitted)
        return;
    m_capture_permitted = permitted;
    if (!permitted) {
        // NB: The shared screen is not the camera's to take away.
        Vector<u64> closed;
        for (auto& [stream_id, stream] : m_streams) {
            if (!stream.is_display)
                closed.append(stream_id);
        }
        for (auto stream_id : closed) {
            async_capture_stream_closed(stream_id);
            if (auto stream = m_streams.take(stream_id); stream.has_value())
                stream_gone(*stream);
        }
    }
    if (m_client_watches_devices)
        send_device_list();
}

void ServerConnection::set_capture_muted(bool muted)
{
    if (m_capture_muted == muted)
        return;
    m_capture_muted = muted;
    for (auto& [stream_id, stream] : m_streams) {
        if (!stream.is_display && stream.session)
            stream.session->set_muted(muted);
    }
}

void ServerConnection::set_devices(Vector<Camera::DeviceInfo> const& devices)
{
    m_devices = devices;
    if (m_client_watches_devices)
        send_device_list();
}

void ServerConnection::watch_devices()
{
    m_client_watches_devices = true;
    // A list not yet available follows as soon as the platform reports one.
    if (m_devices.has_value())
        send_device_list();
}

void ServerConnection::send_device_list()
{
    if (!m_devices.has_value())
        return;
    // A page without the permission may learn only that cameras exist, so that is all its process learns.
    if (!m_capture_permitted) {
        Vector<Camera::DeviceInfo> existence;
        if (!m_devices->is_empty())
            existence.append(Camera::DeviceInfo { .dom_device_id = {}, .label = {}, .group_id = {}, .is_default = true });
        async_devices_changed(move(existence));
        return;
    }
    async_devices_changed(*m_devices);
}

void ServerConnection::create_capture_stream(u64 stream_id, ByteString device_id, u64 page_label, Camera::StreamRequest request)
{
    if (m_streams.contains(stream_id)) {
        did_misbehave("create_capture_stream: stream ID already exists");
        return;
    }
    if (m_streams.size() >= MAXIMUM_STREAMS) {
        async_capture_stream_creation_failed(stream_id, Camera::CaptureFailure::DeviceUnavailable);
        return;
    }

    // The Browser rules on every request, so a client once allowed cannot simply start another.
    Stream stream;
    stream.generation = m_next_stream_generation++;
    stream.page_label = page_label;
    stream.is_display = device_id == ZENDIA_DISPLAY_DEVICE_ID;
    auto generation = stream.generation;
    m_streams.set(stream_id, move(stream));

    // Zendia: the shared screen was the Browser's grant to the tab; there is nothing more to ask.
    if (device_id == ZENDIA_DISPLAY_DEVICE_ID) {
        auto source = zendia_display_source ? zendia_display_source() : Optional<ZendiaDisplaySource> {};
        capture_permission_decided(stream_id, generation, device_id, request, source.has_value());
        return;
    }
    m_request_capture_permission(device_id, page_label, [weak_self = make_weak_ptr<ServerConnection>(), stream_id, generation, device_id, request](bool allowed) {
        if (auto self = weak_self.strong_ref())
            self->capture_permission_decided(stream_id, generation, device_id, request, allowed);
    });
}

void ServerConnection::capture_permission_decided(u64 stream_id, u64 generation, ByteString const& device_id, Camera::StreamRequest request, bool allowed)
{
    // The client may have given up on the stream, or the tab lost the permission, while the Browser was asked. It may
    // even have asked for another stream under the same ID since, which this decision is not for.
    auto stream = m_streams.get(stream_id);
    if (!stream.has_value() || stream->generation != generation)
        return;
    if (!allowed) {
        m_streams.remove(stream_id);
        async_capture_stream_creation_failed(stream_id, Camera::CaptureFailure::Refused);
        return;
    }

    // The stream counts as capturing from here on, even while the camera opens.
    stream->may_capture = true;
    if (on_capture_started)
        on_capture_started(stream->page_label);

    auto weak_self = make_weak_ptr<ServerConnection>();
    auto fail = [weak_self, stream_id](Camera::CaptureFailure reason) {
        auto self = weak_self.strong_ref();
        if (!self)
            return;
        auto stream = self->m_streams.take(stream_id);
        if (!stream.has_value())
            return;
        self->stream_gone(*stream);
        if (stream->is_open)
            self->async_capture_stream_ended(stream_id);
        else
            self->async_capture_stream_creation_failed(stream_id, reason);
    };

    // The client hears of the stream once the camera says what it gives, and of a camera that fails before that as one
    // that would not open.
    auto session = CaptureSession::create({
                                              .on_ready = [weak_self, stream_id](u32 width, u32 height, u32 frame_rate, Vector<Core::AnonymousBuffer> const& buffers) {
            auto self = weak_self.strong_ref();
            if (!self)
                return;
            auto stream = self->m_streams.get(stream_id);
            if (!stream.has_value())
                return;
            stream->is_open = true;
            self->async_capture_stream_created(stream_id, width, height, frame_rate, buffers); },
                                              .on_frame = [weak_self, stream_id](u32 buffer_index, MonotonicTime captured_at) {
            auto self = weak_self.strong_ref();
            if (self && self->m_streams.contains(stream_id))
                self->async_frame_captured(stream_id, buffer_index, captured_at); },
                                              .on_ended = [fail](auto reason) { fail(reason); },
                                          },
        request);
    stream->session = session;
    if (!stream->is_display && m_capture_muted)
        session->set_muted(true);

    auto open_display = [&]() -> ErrorOr<NonnullOwnPtr<CameraStream>> {
#if defined(ZENDIA_CAMERASERVER_PIPEWIRE)
        auto source = zendia_display_source ? zendia_display_source() : Optional<ZendiaDisplaySource> {};
        if (!source.has_value())
            return Error::from_string_literal("No screen is shared");
        return open_display_stream(source->pipewire_fd, source->node_id, request, session);
#elif defined(ZENDIA_CAMERASERVER_WINDOWS_DISPLAY)
        auto source = zendia_display_source ? zendia_display_source() : Optional<ZendiaDisplaySource> {};
        if (!source.has_value() || source->target_id.is_empty()) {
            warnln("CameraServer: open_display called with no display source target set");
            return Error::from_string_literal("No screen is shared");
        }
        warnln("CameraServer: opening Windows display stream for target '{}'", source->target_id);
        return open_windows_display_stream(source->target_id, request, session);
#else
        return Error::from_string_literal("Screen sharing is not available on this platform");
#endif
    };
    auto camera = stream->is_display ? open_display() : m_backend.open(device_id, request, session);
    if (camera.is_error()) {
        warnln("CameraServer: Unable to open a camera: {}", camera.error());
        fail(Camera::CaptureFailure::DeviceUnavailable);
        return;
    }
    stream->camera = camera.release_value();
}

void ServerConnection::zendia_close_display_streams()
{
    Vector<u64> closed;
    for (auto& [stream_id, stream] : m_streams) {
        if (stream.is_display)
            closed.append(stream_id);
    }
    for (auto stream_id : closed) {
        auto stream = m_streams.take(stream_id);
        if (!stream.has_value())
            continue;
        auto was_open = stream->is_open;
        stream_gone(*stream);
        if (was_open)
            async_capture_stream_ended(stream_id);
        else
            async_capture_stream_creation_failed(stream_id, Camera::CaptureFailure::DeviceUnavailable);
    }
}

void ServerConnection::destroy_capture_stream(u64 stream_id)
{
    if (auto stream = m_streams.take(stream_id); stream.has_value())
        stream_gone(*stream);
}

void ServerConnection::release_frame(u64 stream_id, u32 buffer_index)
{
    auto stream = m_streams.get(stream_id);
    if (stream.has_value() && stream->session)
        stream->session->release_frame(buffer_index);
}

}

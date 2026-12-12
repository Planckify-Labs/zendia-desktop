/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/NonnullOwnPtr.h>
#include <CameraServer/CameraBackend.h>

namespace CameraServer {

// Zendia: the device a tab's pages open to read the screen or window the user shares with the tab.
static constexpr auto ZENDIA_DISPLAY_DEVICE_ID = "zendia-display"sv;

// Reads the PipeWire stream of the node over the connection the desktop's ScreenCast portal gave.
ErrorOr<NonnullOwnPtr<CameraStream>> open_display_stream(int pipewire_fd, u32 node_id, Camera::StreamRequest, NonnullRefPtr<CameraStreamListener>);

}

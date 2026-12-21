/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/ByteString.h>
#include <AK/NonnullOwnPtr.h>
#include <CameraServer/CameraBackend.h>

namespace CameraServer {

// Captures a Windows monitor ("monitor:<hmonitor_hex>" or "monitor-index:<n>") or window ("window:<hwnd_hex>")
// using Windows.Graphics.Capture (WGC) with an automatic GDI fallback.
ErrorOr<NonnullOwnPtr<CameraStream>> open_windows_display_stream(ByteString const& target_id, Camera::StreamRequest, NonnullRefPtr<CameraStreamListener>);

}

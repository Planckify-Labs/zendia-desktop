/*
 * Copyright (c) 2024, Andrew Kaster <akaster@serenityos.org>
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Optional.h>
#include <AK/Types.h>
#include <LibGfx/Size.h>
#include <LibIPC/Forward.h>
#include <LibWebCommon/Export.h>
#include <LibWebCommon/HTML/CrossProcessId.h>
#include <LibWebCommon/PixelUnits.h>

namespace Web::HTML {

struct PictureInPictureWindowHints {
    // The navigable whose active document requests the window for one of its videos.
    CrossProcessId navigable_id;
    Gfx::IntSize video_size;
    // Zendia: the window shows a document of its own (documentPictureInPicture.requestWindow()), not a video's
    // player; video_size is the size the page asked for.
    bool is_document { false };
};

struct WebViewHints {
    bool popup = false;
    Optional<PictureInPictureWindowHints> picture_in_picture_window;
    Optional<DevicePixels> width;
    Optional<DevicePixels> height;
    Optional<DevicePixels> screen_x;
    Optional<DevicePixels> screen_y;
};

}

namespace IPC {

template<>
WEBCOMMON_API ErrorOr<void> encode(Encoder&, Web::HTML::PictureInPictureWindowHints const&);

template<>
WEBCOMMON_API ErrorOr<Web::HTML::PictureInPictureWindowHints> decode(Decoder&);

template<>
WEBCOMMON_API ErrorOr<void> encode(Encoder&, Web::HTML::WebViewHints const&);

template<>
WEBCOMMON_API ErrorOr<Web::HTML::WebViewHints> decode(Decoder&);

}

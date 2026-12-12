/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <LibWeb/DOM/Document.h>
#include <LibWeb/HTML/LocalTraversableNavigable.h>
#include <LibWeb/HTML/Scripting/Environments.h>
#include <LibWeb/HTML/Window.h>
#include <LibWeb/HTML/WindowProxy.h>
#include <LibWeb/Page/Page.h>
#include <LibWeb/PictureInPicture/DocumentPictureInPicture.h>
#include <LibWeb/PictureInPicture/PictureInPictureController.h>
#include <LibWeb/WebIDL/Promise.h>

namespace Web::PictureInPicture {

extern "C" {
// Defined in Bindings/Rust/src/picture_in_picture/document_picture_in_picture.rs.
void* web_rust_document_picture_in_picture_create(void* window, void* settings_object);
void web_rust_document_picture_in_picture_did_open_window(DocumentPictureInPicture*, void* window_proxy, void* promise);

// Called by Bindings/Rust/src/picture_in_picture/document_picture_in_picture.rs.
// The steps of requestWindow() that need the page: 0 when the window is being opened (the controller settles the
// promise), otherwise why it can't be.
u8 web_html_document_picture_in_picture_request_window(HTML::Window*, u64 width, u64 height, WebIDL::Promise*);
// The WindowProxy of the open window, or null.
HTML::WindowProxy* web_html_document_picture_in_picture_window(HTML::Window*);
}

GC::Ref<DocumentPictureInPicture> DocumentPictureInPicture::create(HTML::Window& window)
{
    return GC::Ref { *static_cast<DocumentPictureInPicture*>(web_rust_document_picture_in_picture_create(static_cast<GC::Cell*>(&window), &HTML::relevant_settings_object(window))) };
}

void DocumentPictureInPicture::did_open_window(HTML::LocalTraversableNavigable& traversable, WebIDL::Promise& promise)
{
    web_rust_document_picture_in_picture_did_open_window(this, traversable.active_window_proxy().ptr(), &promise);
}

// Why requestWindow() can't open a window, as the Rust side rejects its promise.
enum class RequestWindowError : u8 {
    None = 0,
    NotTopLevel = 1,
    FromPictureInPictureWindow = 2,
    NoTransientActivation = 3,
    OneDimensionZero = 4,
    NotSupported = 5,
    NotFullyActive = 6,
};

// https://wicg.github.io/document-picture-in-picture/#dom-documentpictureinpicture-requestwindow
u8 web_html_document_picture_in_picture_request_window(HTML::Window* window, u64 width, u64 height, WebIDL::Promise* promise)
{
    auto& document = window->associated_document();
    auto& controller = window->page().picture_in_picture_controller();

    if (!document.is_fully_active())
        return to_underlying(RequestWindowError::NotFullyActive);

    if (!controller.has_picture_in_picture_support())
        return to_underlying(RequestWindowError::NotSupported);

    // 1. If Picture-in-Picture support is false, throw a "NotSupportedError" DOMException.
    // 2. If this's relevant global object's navigable is not a top-level traversable, throw a "NotAllowedError"
    //    DOMException.
    auto navigable = document.navigable();
    if (!navigable || !navigable->is_top_level_traversable())
        return to_underlying(RequestWindowError::NotTopLevel);

    // 3. If this's relevant global object's navigable's is document picture-in-picture is true, throw a
    //    "NotAllowedError" DOMException.
    if (controller.is_document_window(*navigable))
        return to_underlying(RequestWindowError::FromPictureInPictureWindow);

    // 4. If options["width"] exists and is greater than zero, but options["height"] does not exist or is zero, throw a
    //    RangeError.
    // 5. If options["height"] exists and is greater than zero, but options["width"] does not exist or is zero, throw a
    //    RangeError.
    if ((width > 0) != (height > 0))
        return to_underlying(RequestWindowError::OneDimensionZero);

    // 6. If this's relevant global object does not have transient activation, throw a "NotAllowedError" DOMException.
    if (!window->has_transient_activation())
        return to_underlying(RequestWindowError::NoTransientActivation);

    // 7. Consume user activation given this's relevant global object.
    window->consume_user_activation();

    // 8.-16. Close any existing window, create a new top-level traversable for the window, set its document's origin
    //        and mode to the opener's, and open it at the requested size: the controller does these, and settles the
    //        promise once the UI process opened the window.
    auto clamp = [](u64 value) { return static_cast<int>(min<u64>(value, 10000)); };
    controller.request_document_window(*window, Gfx::IntSize { clamp(width), clamp(height) }, *promise);
    return to_underlying(RequestWindowError::None);
}

HTML::WindowProxy* web_html_document_picture_in_picture_window(HTML::Window* window)
{
    auto traversable = window->page().picture_in_picture_controller().document_window_opened_by(*window);
    if (!traversable)
        return nullptr;
    return traversable->active_window_proxy().ptr();
}

}

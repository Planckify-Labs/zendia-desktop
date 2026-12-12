/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <LibGC/Ptr.h>
#include <LibGfx/Size.h>
#include <LibWeb/Bindings/DocumentPictureInPicture.h>
#include <LibWeb/Bindings/RustInterface.h>
#include <LibWeb/Forward.h>

namespace Web::PictureInPicture {

// Zendia: https://wicg.github.io/document-picture-in-picture/#documentpictureinpicture
// The C++ side of a DocumentPictureInPicture, which is implemented in Rust
// (Libraries/LibWeb/Bindings/Rust/src/picture_in_picture/document_picture_in_picture.rs): what C++ creates and tells.
class WEB_API DocumentPictureInPicture final : public Bindings::RustInterfaceCell {
    WEB_RUST_INTERFACE(DocumentPictureInPicture, document_picture_in_picture)

public:
    [[nodiscard]] static GC::Ref<DocumentPictureInPicture> create(HTML::Window&);

    // The window the UI process opened for requestWindow() shows the traversable's page: the promise resolves with its
    // WindowProxy, and "enter" fires.
    void did_open_window(HTML::LocalTraversableNavigable&, WebIDL::Promise&);
};

}

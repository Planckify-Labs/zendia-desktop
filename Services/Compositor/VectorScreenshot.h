/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Function.h>
#include <AK/HashMap.h>
#include <AK/NonnullOwnPtr.h>
#include <Compositor/Forward.h>
#include <Compositor/SkiaPainter.h>
#include <LibCompositing/PageCapture.h>
#include <LibCompositing/Types.h>
#include <LibCore/AnonymousBuffer.h>
#include <LibGfx/Size.h>

class SkCanvas;

namespace Compositor {

class CpuPainterResources;

// Zendia: what a page is painted into to be written as a document. The replay draws straight into it, not into tiles,
// so text and shapes reach the document as text and shapes. Everything it keeps is in memory, never on the GPU.
class VectorTarget {
    AK_MAKE_NONCOPYABLE(VectorTarget);
    AK_MAKE_NONMOVABLE(VectorTarget);

public:
    AK_ALLOC_WITH_KMALLOC;

    // Writes the document. It holds all it needs, so that it can run on a thread of its own.
    using Writer = Function<ErrorOr<Core::AnonymousBuffer>()>;

    static NonnullOwnPtr<VectorTarget> create(Gfx::IntSize, Compositing::VectorScreenshot const&);
    virtual ~VectorTarget();

    // The canvas that Skia draws into, where the target has one.
    virtual SkCanvas* canvas() { return nullptr; }

    // A painter for the frame of a context, which draws into the frame of the painter around it, if there is one.
    Compositing::RustFFI::FfiRasterPainter begin_painting(u64 context_id, Gfx::PaintingSurface&, Compositing::RustFFI::CanvasAtStart const&, PainterResources const&);

    // Paints over what the clip holds with the color that a frame starts with.
    virtual void clear(Compositing::RustFFI::CanvasAtStart const&, Gfx::Color) = 0;

    // Nothing may be painted after this.
    virtual Writer finish() = 0;

protected:
    VectorTarget();
    virtual Compositing::RustFFI::FfiRasterPainter make_painter(Gfx::PaintingSurface&, Compositing::RustFFI::CanvasAtStart const&, PainterResources const&) = 0;

private:
    HashMap<u64, NonnullOwnPtr<CpuPainterResources>> m_resources;
};

ErrorOr<Core::AnonymousBuffer> buffer_holding(ReadonlyBytes);

}

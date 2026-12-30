/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/Types.h>
#include <AK/Vector.h>
#include <LibGfx/Rect.h>

namespace Compositing {

// Zendia: what a capture of a page is answered as.
enum class PageCaptureFormat : u8 {
    Bitmap,
    Pdf,
    Svg,
};

// Zendia: a screenshot that the Compositor writes as a document, whose text and shapes stay text and shapes, or draws as
// a bitmap of another scale than the page is shown at.
struct VectorScreenshot {
    PageCaptureFormat format { PageCaptureFormat::Pdf };
    // The parts of the area that each page of a PDF shows, measured from the corner of the area. Without any, the
    // document is one page of the whole area.
    Vector<Gfx::IntRect> sheets;
    bool grayscale { false };
    // How many device pixels are one unit of an SVG, which is a CSS pixel, or one pixel of a bitmap.
    float device_pixels_per_unit { 1 };
};

}

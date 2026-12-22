/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// NB: This file is built without run-time type information, as Skia is, whose canvases have none to derive from.

#include <Compositor/GrayscaleCanvas.h>
#include <core/SkCanvas.h>
#include <core/SkColorFilter.h>
#include <core/SkPaint.h>
#include <core/SkPicture.h>
#include <utils/SkPaintFilterCanvas.h>

namespace Compositor {

namespace {

class GrayscaleCanvas final : public SkPaintFilterCanvas {
public:
    explicit GrayscaleCanvas(SkCanvas& canvas)
        : SkPaintFilterCanvas(&canvas)
    {
        static constexpr float to_gray[20] = {
            0.2126f, 0.7152f, 0.0722f, 0, 0,
            0.2126f, 0.7152f, 0.0722f, 0, 0,
            0.2126f, 0.7152f, 0.0722f, 0, 0,
            0, 0, 0, 1, 0
        };
        m_filter = SkColorFilters::Matrix(to_gray);
    }

private:
    bool onFilter(SkPaint& paint) const override
    {
        // Skia applies the filter to the color of a paint before it writes text and shapes.
        paint.setColorFilter(paint.getColorFilter() ? m_filter->makeComposed(paint.refColorFilter()) : m_filter);
        return true;
    }

    void onDrawPicture(SkPicture const* picture, SkMatrix const* matrix, SkPaint const* paint) override
    {
        if (paint) {
            SkPaintFilterCanvas::onDrawPicture(picture, matrix, paint);
            return;
        }
        // The filter canvas would draw the picture into one image, to apply the filter to that.
        SkAutoCanvasRestore restore_matrix { this, true };
        if (matrix)
            concat(*matrix);
        picture->playback(this);
    }

    sk_sp<SkColorFilter> m_filter;
};

}

std::unique_ptr<SkCanvas> create_grayscale_canvas(SkCanvas& canvas)
{
    return std::make_unique<GrayscaleCanvas>(canvas);
}

}

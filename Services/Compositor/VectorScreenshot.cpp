/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/HashTable.h>
#include <Compositor/DisplayListRasterCache.h>
#include <Compositor/GrayscaleCanvas.h>
#include <Compositor/SkiaBackendContext.h>
#include <Compositor/SkiaUtils.h>
#include <Compositor/SvgPainter.h>
#include <Compositor/VectorScreenshot.h>
#include <core/SkBBHFactory.h>
#include <core/SkCanvas.h>
#include <core/SkDocument.h>
#include <core/SkImage.h>
#include <core/SkPicture.h>
#include <core/SkPictureRecorder.h>
#include <core/SkPixmap.h>
#include <core/SkStream.h>
#include <docs/SkPDFDocument.h>
#include <docs/SkPDFJpegHelpers.h>
#include <gpu/ganesh/GrDirectContext.h>

namespace Compositor {

ErrorOr<Core::AnonymousBuffer> buffer_holding(ReadonlyBytes bytes)
{
    if (bytes.is_empty())
        return Error::from_string_literal("The document is empty");
    auto buffer = TRY(Core::AnonymousBuffer::create_with_size(bytes.size()));
    bytes.copy_to({ buffer.data<u8>(), buffer.size() });
    return buffer;
}

// The resources of a context, whose images are read back into memory where the context keeps them on the GPU.
class CpuPainterResources final : public PainterResources {
    AK_MAKE_NONCOPYABLE(CpuPainterResources);
    AK_MAKE_NONMOVABLE(CpuPainterResources);

public:
    AK_ALLOC_WITH_KMALLOC;

    explicit CpuPainterResources(PainterResources const& resources)
        : m_resources(resources)
    {
    }

    ~CpuPainterResources() = default;

    RefPtr<Gfx::SkiaBackendContext> const& skia_backend_context() const override { return m_no_backend_context; }
    Gfx::Font const* font(Compositing::FontResourceId id) const override { return m_resources.font(id); }
    Compositing::RegisteredImageFrame const* image_frame(Compositing::ImageFrameResourceId id) const override { return m_resources.image_frame(id); }
    sk_sp<SkImage> image_of_image_frame(Compositing::RegisteredImageFrame const& image_frame, Compositing::ImageFrameResourceId id) const override
    {
        return m_raster_cache.image_for_image_frame(image_frame.frame(), id, m_no_backend_context);
    }
    sk_sp<SkImage> image_of_canvas(Compositing::CanvasId id) const override { return in_memory(m_resources.image_of_canvas(id)); }
    sk_sp<SkImage> image_of_current_video_frame(Media::VideoSinkHandle handle, Gfx::IntSize& visible_size) const override
    {
        return in_memory(m_resources.image_of_current_video_frame(handle, visible_size));
    }
    sk_sp<SkImage> image_of_held_video_frame(Media::VideoSinkHandle handle, u64 generation, Gfx::IntSize& visible_size) const override
    {
        return in_memory(m_resources.image_of_held_video_frame(handle, generation, visible_size));
    }
    DisplayListRasterCache* raster_cache() const override { return &m_raster_cache; }

private:
    sk_sp<SkImage> in_memory(sk_sp<SkImage> image) const
    {
        if (!image || !image->isTextureBacked())
            return image;
        auto const& context = m_resources.skia_backend_context();
        return context ? image->makeRasterImage(context->sk_context()) : nullptr;
    }

    PainterResources const& m_resources;
    RefPtr<Gfx::SkiaBackendContext> m_no_backend_context;
    mutable DisplayListRasterCache m_raster_cache;
};

namespace {

// Whether the picture is one of few colors, such as a drawing or a picture of text, which JPEG smears and Flate packs
// about as well.
bool has_few_colors(SkPixmap const& pixmap)
{
    static constexpr int SAMPLES_PER_AXIS = 64;
    static constexpr size_t FEW_COLORS = 512;
    if (pixmap.info().bytesPerPixel() != 4)
        return false;
    HashTable<u32> colors;
    for (int row = 0; row < SAMPLES_PER_AXIS; ++row) {
        auto y = static_cast<int>(static_cast<i64>(row) * pixmap.height() / SAMPLES_PER_AXIS);
        for (int column = 0; column < SAMPLES_PER_AXIS; ++column) {
            auto x = static_cast<int>(static_cast<i64>(column) * pixmap.width() / SAMPLES_PER_AXIS);
            colors.set(*pixmap.addr32(x, y));
            if (colors.size() > FEW_COLORS)
                return false;
        }
    }
    return true;
}

bool encode_photograph(SkWStream* stream, SkPixmap const& pixmap, int quality)
{
    // The image is stored without loss where this answers that it encoded nothing.
    return !has_few_colors(pixmap) && SkPDF::JPEG::Encode(stream, pixmap, quality);
}

class PdfTarget final : public VectorTarget {
public:
    PdfTarget(Gfx::IntSize size, Compositing::VectorScreenshot const& screenshot)
        : m_size(size)
        , m_screenshot(screenshot)
    {
        if (m_screenshot.sheets.is_empty())
            m_screenshot.sheets.append({ {}, size });
        // Each page replays only what its sheet shows.
        SkRTreeFactory bounding_box_hierarchy;
        m_canvas = m_recorder.beginRecording(SkRect::MakeIWH(size.width(), size.height()), &bounding_box_hierarchy);
    }

    SkCanvas* canvas() override { return m_canvas; }

    void clear(Compositing::RustFFI::CanvasAtStart const& canvas_at_start, Gfx::Color color) override
    {
        SkAutoCanvasRestore restore_canvas_when_cleared { m_canvas, true };
        SkiaPainter::start_canvas(*m_canvas, canvas_at_start);
        m_canvas->drawColor(Gfx::to_skia_color(color), SkBlendMode::kSrcOver);
    }

    Writer finish() override
    {
        m_canvas = nullptr;
        return [picture = m_recorder.finishRecordingAsPicture(), screenshot = move(m_screenshot), size = m_size]() -> ErrorOr<Core::AnonymousBuffer> {
            SkDynamicMemoryWStream stream;
            SkPDF::Metadata metadata;
            metadata.fProducer = "Ladybird";
            metadata.fEncodingQuality = 90;
            metadata.jpegDecoder = SkPDF::JPEG::Decode;
            metadata.jpegEncoder = encode_photograph;
            auto document = SkPDF::MakeDocument(&stream, metadata);
            if (!document)
                return Error::from_string_literal("Skia was built without PDF support");
            for (auto const& sheet : screenshot.sheets) {
                auto shown = sheet.intersected({ {}, size });
                if (sheet.is_empty() || shown.is_empty())
                    return Error::from_string_literal("A sheet shows nothing of the page");
                auto* canvas = document->beginPage(sheet.width(), sheet.height());
                canvas->translate(-sheet.x(), -sheet.y());
                canvas->clipIRect(SkIRect::MakeXYWH(shown.x(), shown.y(), shown.width(), shown.height()));
                if (screenshot.grayscale) {
                    create_grayscale_canvas(*canvas)->drawPicture(picture);
                } else {
                    canvas->drawPicture(picture);
                }
                document->endPage();
            }
            document->close();
            auto data = stream.detachAsData();
            return buffer_holding({ data->bytes(), data->size() });
        };
    }

private:
    Compositing::RustFFI::FfiRasterPainter make_painter(Gfx::PaintingSurface& surface, Compositing::RustFFI::CanvasAtStart const& canvas_at_start, PainterResources const& resources) override
    {
        auto painter = make<SkiaPainter>(surface, canvas_at_start, resources, PainterOptions { .draws_text_unhinted_and_uncached = true });
        auto raster_painter = painter->raster_painter();
        (void)painter.leak_ptr();
        return raster_painter;
    }

    Gfx::IntSize m_size;
    Compositing::VectorScreenshot m_screenshot;
    SkPictureRecorder m_recorder;
    SkCanvas* m_canvas { nullptr };
};

}

VectorTarget::VectorTarget() = default;
VectorTarget::~VectorTarget() = default;

NonnullOwnPtr<VectorTarget> VectorTarget::create(Gfx::IntSize size, Compositing::VectorScreenshot const& screenshot)
{
    if (screenshot.format == Compositing::PageCaptureFormat::Svg)
        return make<SvgTarget>(size, screenshot.device_pixels_per_unit);
    return make<PdfTarget>(size, screenshot);
}

Compositing::RustFFI::FfiRasterPainter VectorTarget::begin_painting(u64 context_id, Gfx::PaintingSurface& surface, Compositing::RustFFI::CanvasAtStart const& canvas_at_start, PainterResources const& resources)
{
    auto& cpu_resources = *m_resources.ensure(context_id, [&] { return make<CpuPainterResources>(resources); });
    return make_painter(surface, canvas_at_start, cpu_resources);
}

}

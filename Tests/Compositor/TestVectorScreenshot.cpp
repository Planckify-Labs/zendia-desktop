/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/MemoryStream.h>
#include <AK/NonnullOwnPtr.h>
#include <Compositor/PaintingSurface.h>
#include <Compositor/SkiaBackendContext.h>
#include <Compositor/VectorScreenshot.h>
#include <LibCompositing/DisplayList/RegisteredImageFrames.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/DecodedImageFrame.h>
#include <LibGfx/RustFFI.h>
#include <LibTest/TestCase.h>
#include <core/SkImage.h>

namespace {

using Compositing::PageCaptureFormat;
using Compositing::RustFFI::FfiPaint;
using Compositing::RustFFI::FfiRasterPainter;
using Compositing::RustFFI::FfiShape;
using Compositing::RustFFI::ShapeKind;
using Gfx::FFI::FilterOperationType;

class NoResources final : public Compositor::PainterResources {
public:
    RefPtr<Gfx::SkiaBackendContext> const& skia_backend_context() const override { return m_no_context; }
    Gfx::Font const* font(Compositing::FontResourceId) const override { return nullptr; }
    Compositing::RegisteredImageFrame const* image_frame(Compositing::ImageFrameResourceId) const override { return nullptr; }
    sk_sp<SkImage> image_of_image_frame(Compositing::RegisteredImageFrame const&, Compositing::ImageFrameResourceId) const override { return nullptr; }
    sk_sp<SkImage> image_of_canvas(Compositing::CanvasId) const override { return nullptr; }

private:
    RefPtr<Gfx::SkiaBackendContext> m_no_context;
};

struct Document {
    Core::AnonymousBuffer buffer;

    StringView text() const { return { buffer.data<char>(), buffer.size() }; }
    size_t count(StringView needle) const { return text().count(needle); }
    bool contains(StringView needle) const { return text().contains(needle); }
};

template<typename Paint>
ErrorOr<Document> write(Gfx::IntSize size, Compositing::VectorScreenshot const& screenshot, Paint paint)
{
    NoResources resources;
    auto target = Compositor::VectorTarget::create(size, screenshot);
    auto surface = Gfx::PaintingSurface::create_for_vector_target(size, *target);
    auto painter = target->begin_painting(1, *surface, { .matrix = Gfx::FloatMatrix4x4::identity(), .clip_bounds = { {}, size }, .allows_lcd_text = false }, resources);
    paint(painter);
    (void)adopt_own(*static_cast<Compositor::RasterPainterBase*>(painter.context));
    return Document { TRY(target->finish()()) };
}

template<typename Paint>
Document write_svg(Gfx::IntSize size, Paint paint)
{
    return MUST(write(size, { .format = PageCaptureFormat::Svg, .sheets = {} }, move(paint)));
}

FfiPaint paint_of(Gfx::Color color)
{
    FfiPaint paint {};
    paint.color = color;
    paint.opacity = 1;
    paint.compositing_and_blending_operator = Gfx::CompositingAndBlendingOperator::SourceOver;
    paint.anti_aliased = true;
    return paint;
}

void fill_rect(FfiRasterPainter& painter, Gfx::FloatRect rect, Gfx::Color color)
{
    FfiShape shape {};
    shape.kind = ShapeKind::Rect;
    shape.rect = rect;
    auto paint = paint_of(color);
    painter.fill(painter.context, &shape, &paint);
}

void push_clip(FfiRasterPainter& painter, Gfx::FloatRect rect)
{
    Compositing::ReplayClip clip {};
    clip.rect = rect;
    clip.mode = Compositing::ClipMode::Intersect;
    clip.anti_aliased = true;
    painter.push_clip(painter.context, &clip);
}

void push_filter(FfiRasterPainter& painter, ReadonlyBytes filter)
{
    Compositing::ReplayLayer layer {};
    layer.opacity = 1;
    layer.blend_mode = Gfx::CompositingAndBlendingOperator::Normal;
    layer.filter_bytes = filter.data();
    layer.filter_bytes_size = filter.size();
    painter.push_layer(painter.context, &layer);
}

class Filter {
public:
    template<typename... Values>
    explicit Filter(Values... values)
    {
        (append(values), ...);
    }

    template<typename T>
    void append(T value) { MUST(m_stream.write_value(value)); }

    ByteBuffer bytes() { return MUST(m_stream.read_until_eof()); }

private:
    AllocatingMemoryStream m_stream;
};

void draw_bitmap(FfiRasterPainter& painter, Gfx::Bitmap& bitmap)
{
    auto surface = Gfx::PaintingSurface::wrap_bitmap(bitmap);
    Compositing::RustFFI::FfiImageSource source {};
    source.kind = Compositing::RustFFI::ImageSourceKind::Surface;
    source.surface = surface.ptr();
    Compositing::RustFFI::ImageDraw draw {};
    draw.dst_rect = bitmap.rect().to_type<float>();
    draw.scaling_mode = Gfx::ScalingMode::NearestNeighbor;
    draw.compositing_and_blending_operator = Gfx::CompositingAndBlendingOperator::SourceOver;
    draw.opacity = 1;
    auto draw_found_image = [&](void const* image) { painter.draw_image(painter.context, image, &draw); };
    painter.with_image(painter.context, &source, [](void* context, void const* image) { (*static_cast<decltype(draw_found_image)*>(context))(image); }, &draw_found_image);
}

NonnullRefPtr<Gfx::Bitmap> bitmap_of(Gfx::IntSize size, auto color_at)
{
    auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, Gfx::AlphaType::Premultiplied, size));
    for (int y = 0; y < size.height(); ++y) {
        for (int x = 0; x < size.width(); ++x)
            bitmap->set_pixel(x, y, color_at(x, y));
    }
    return bitmap;
}

}

TEST_CASE(svg_has_the_size_of_the_page_in_css_pixels)
{
    auto svg = MUST(write({ 400, 200 }, { .format = PageCaptureFormat::Svg, .sheets = {}, .grayscale = false, .device_pixels_per_unit = 2 }, [](auto& painter) {
        fill_rect(painter, { 50, 30, 100, 60 }, Gfx::Color(0xef, 0x44, 0x44));
    }));
    EXPECT(svg.contains("width=\"200\" height=\"100\" viewBox=\"0 0 400 200\""sv));
    EXPECT(svg.contains("<rect x=\"50\" y=\"30\" width=\"100\" height=\"60\" fill=\"#ef4444\"/>"sv));
    EXPECT(svg.text().ends_with("</svg>\n"sv));

    for (auto scale : { AK::NaN<float>, AK::Infinity<float>, 0.f, -2.f }) {
        auto document = MUST(write({ 40, 20 }, { .format = PageCaptureFormat::Svg, .sheets = {}, .grayscale = false, .device_pixels_per_unit = scale }, [](auto&) { }));
        EXPECT(document.contains("viewBox=\"0 0 40 20\""sv));
        EXPECT(!document.contains("nan"sv));
        EXPECT(!document.contains("inf"sv));
    }
}

TEST_CASE(svg_defines_the_same_clip_and_filter_once)
{
    auto blur = Filter { FilterOperationType::Blur, 4.f, 4.f, false, false }.bytes();
    auto svg = write_svg({ 300, 200 }, [&](auto& painter) {
        for (int i = 0; i < 2; ++i) {
            push_clip(painter, { 10, 10, 120, 80 });
            push_filter(painter, blur);
            fill_rect(painter, { 10, 10, 100, 2 }, Gfx::Color::Blue);
            painter.pop(painter.context);
            painter.pop(painter.context);
        }
    });
    EXPECT_EQ(svg.count("<clipPath "sv), 1u);
    EXPECT_EQ(svg.count("<filter "sv), 1u);
    EXPECT_EQ(svg.count("clip-path=\"url(#"sv), 2u);
    EXPECT_EQ(svg.count("filter=\"url(#"sv), 2u);
    // The box of a thin line leaves no room for its blur.
    EXPECT(svg.contains("filterUnits=\"userSpaceOnUse\""sv));
    EXPECT(svg.contains("stdDeviation=\"4 4\""sv));
}

TEST_CASE(svg_leaves_out_clips_that_change_nothing)
{
    auto svg = write_svg({ 400, 300 }, [](auto& painter) {
        push_clip(painter, { 0, 0, 400, 300 });
        fill_rect(painter, { 10, 20, 50, 40 }, Gfx::Color(0x11, 0x22, 0x33));
        push_clip(painter, { 50, 50, 20, 20 });
        painter.pop(painter.context);
        painter.pop(painter.context);
    });
    EXPECT(!svg.contains("clip-path="sv));
    EXPECT(!svg.contains("<g"sv));
    EXPECT(svg.contains("<rect x=\"10\" y=\"20\" width=\"50\" height=\"40\" fill=\"#112233\"/>"sv));
}

TEST_CASE(svg_runs_the_inner_filter_of_a_composition_first)
{
    auto composition = Filter {
        FilterOperationType::Compose,
        // The outer filter: red inside of what it is given.
        FilterOperationType::Blend, false, true, FilterOperationType::Flood, Gfx::Color(Gfx::Color::Red).value(), 1.f, Gfx::CompositingAndBlendingOperator::SourceIn,
        // The inner one.
        FilterOperationType::Blur, 2.f, 2.f, false, false
    }
                           .bytes();
    auto exclusive = Filter { FilterOperationType::Blend, false, false, Gfx::CompositingAndBlendingOperator::Xor }.bytes();
    auto svg = write_svg({ 200, 200 }, [&](auto& painter) {
        for (auto const& filter : { composition, exclusive }) {
            push_filter(painter, filter);
            fill_rect(painter, { 0, 0, 50, 50 }, Gfx::Color::Blue);
            painter.pop(painter.context);
        }
    });
    auto blur = svg.text().find("<feGaussianBlur"sv);
    auto composite = svg.text().find("operator=\"in\""sv);
    VERIFY(blur.has_value() && composite.has_value());
    EXPECT(*blur < *composite);
    EXPECT(!svg.contains("\"inner"sv));
    EXPECT(svg.contains("<feFlood flood-color=\"#ff0000\""sv));
    EXPECT(svg.contains("operator=\"xor\""sv));
}

TEST_CASE(svg_paints_without_a_filter_that_is_broken)
{
    Filter deep;
    for (int i = 0; i < 100; ++i) {
        deep.append(FilterOperationType::Blur);
        deep.append(1.f);
        deep.append(1.f);
        deep.append(false);
        deep.append(i < 99);
    }
    Filter merge_of_too_many { FilterOperationType::Merge, 0xffffffffu };
    Filter cut_short { FilterOperationType::Blur, 1.f };
    auto svg = write_svg({ 100, 100 }, [&](auto& painter) {
        for (auto* filter : { &deep, &merge_of_too_many, &cut_short }) {
            auto bytes = filter->bytes();
            push_filter(painter, bytes);
            fill_rect(painter, { 0, 0, 20, 20 }, Gfx::Color::Green);
            painter.pop(painter.context);
        }
    });
    EXPECT(!svg.contains("<filter"sv));
    EXPECT_EQ(svg.count("<rect "sv), 3u);
}

TEST_CASE(svg_leaves_out_what_is_not_there)
{
    auto unknown_image = Filter { FilterOperationType::Image, static_cast<u64>(999999), 0, 0, 10, 10, 0.f, 0.f, 10.f, 10.f, Gfx::ScalingMode::Bilinear }.bytes();
    auto svg = write_svg({ 100, 100 }, [&](auto& painter) {
        push_filter(painter, unknown_image);
        Compositing::DisplayListGlyph glyph { .position = { 5, 15 }, .glyph_id = 42 };
        Compositing::RustFFI::GlyphRunDraw run {};
        run.font_id = Compositing::FontResourceId { 999999 };
        run.glyphs = { &glyph, 1 };
        run.scale = 1;
        run.horizontal_scale = 1;
        auto paint = paint_of(Gfx::Color::Black);
        painter.draw_glyph_run(painter.context, &run, &paint);
        painter.pop(painter.context);
    });
    EXPECT(svg.text().starts_with("<svg "sv));
    EXPECT(svg.text().ends_with("</svg>\n"sv));
    EXPECT(!svg.contains("<use"sv));
}

TEST_CASE(svg_gives_up_a_document_that_grows_too_large)
{
    Vector<Gfx::FloatVector3> vertices;
    for (int i = 0; i < 100'000; ++i)
        vertices.append({ 100.25f + static_cast<float>(i % 800), 100.75f + static_cast<float>((i / 800) % 800), 0 });
    auto result = write({ 1000, 1000 }, { .format = PageCaptureFormat::Svg, .sheets = {} }, [&](auto& painter) {
        for (int i = 0; i < 120; ++i) {
            vertices[0] = { 0.25f + static_cast<float>(i), 100.75f, 0 };
            painter.push_device_space_plane_clip(painter.context, vertices.data(), vertices.size());
            fill_rect(painter, { 0, 0, 1000, 1000 }, Gfx::Color::Red);
            painter.pop(painter.context);
        }
    });
    EXPECT(result.is_error());
}

TEST_CASE(svg_keeps_drawings_without_loss)
{
    auto svg_of = [](Gfx::Bitmap& bitmap) {
        return write_svg({ 400, 400 }, [&](auto& painter) { draw_bitmap(painter, bitmap); });
    };
    auto photograph = bitmap_of({ 300, 300 }, [](int x, int y) {
        auto wave = [](float phase) { return static_cast<u8>(128 + (sinf(phase) * 100)); };
        auto grain = ((x * 7919) ^ (y * 104729)) % 9;
        return Gfx::Color(wave(x * 0.02f) + grain, wave(y * 0.03f) + grain, wave((x + y) * 0.015f) + grain);
    });
    EXPECT(svg_of(*photograph).contains("href=\"data:image/jpeg;base64,"sv));
    auto transparent = bitmap_of({ 300, 300 }, [](int, int) { return Gfx::Color(255, 0, 0, 128); });
    EXPECT(svg_of(*transparent).contains("href=\"data:image/png;base64,"sv));
    auto icon = bitmap_of({ 32, 32 }, [](int, int) { return Gfx::Color(Gfx::Color::Blue); });
    EXPECT(svg_of(*icon).contains("href=\"data:image/png;base64,"sv));
}

TEST_CASE(svg_projects_flat_shapes_in_perspective)
{
    auto svg = write_svg({ 400, 300 }, [](auto& painter) {
        auto perspective = Gfx::FloatMatrix4x4::identity();
        perspective[3, 0] = 0.002f;
        painter.set_matrix(painter.context, &perspective);
        fill_rect(painter, { 20, 20, 100, 80 }, Gfx::Color(0xef, 0x44, 0x44));
    });
    // A transform attribute has no perspective, so the projected corners are what is written.
    EXPECT(!svg.contains("<rect "sv));
    EXPECT(svg.contains("fill=\"#ef4444\""sv));
}

TEST_CASE(pdf_has_a_page_for_each_sheet)
{
    auto paint = [](auto& painter) { fill_rect(painter, { 0, 0, 200, 400 }, Gfx::Color::Red); };
    auto whole = MUST(write({ 200, 400 }, { .format = PageCaptureFormat::Pdf, .sheets = {} }, paint));
    EXPECT(whole.text().starts_with("%PDF-"sv));
    EXPECT(whole.contains("/Count 1"sv));
    EXPECT(whole.contains("/MediaBox [0 0 200 400]"sv));

    auto sheets = MUST(write({ 200, 400 }, { .format = PageCaptureFormat::Pdf, .sheets = { { 0, 0, 200, 150 }, { 0, 150, 200, 150 }, { 0, 300, 200, 100 } } }, paint));
    EXPECT(sheets.contains("/Count 3"sv));
    EXPECT_EQ(sheets.count("/MediaBox [0 0 200 150]"sv), 2u);
    EXPECT_EQ(sheets.count("/MediaBox [0 0 200 100]"sv), 1u);

    auto nothing_shown = write({ 200, 400 }, { .format = PageCaptureFormat::Pdf, .sheets = { { 0, 500, 200, 100 } } }, paint);
    EXPECT(nothing_shown.is_error());
}

TEST_CASE(gray_pdf_keeps_its_shapes)
{
    auto pdf = MUST(write({ 200, 100 }, { .format = PageCaptureFormat::Pdf, .sheets = {}, .grayscale = true }, [](auto& painter) {
        fill_rect(painter, { 10, 10, 50, 50 }, Gfx::Color::Red);
    }));
    // Not a picture of the page.
    EXPECT(!pdf.contains("/Subtype /Image"sv));
}

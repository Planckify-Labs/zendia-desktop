/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#include <AK/Base64.h>
#include <AK/MemoryStream.h>
#include <AK/ScopeGuard.h>
#include <AK/Utf8View.h>
#include <Compositor/FontSkia.h>
#include <Compositor/PaintingSurface.h>
#include <Compositor/SkiaBackendContext.h>
#include <Compositor/SkiaUtils.h>
#include <Compositor/SvgPainter.h>
#include <LibCompositing/DisplayList/RegisteredImageFrames.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/ColorFilterType.h>
#include <LibGfx/DecodedImageFrame.h>
#include <LibGfx/ImageFormats/PNGWriter.h>
#include <LibGfx/RustFFI.h>
#include <core/SkBitmap.h>
#include <core/SkCanvas.h>
#include <core/SkFont.h>
#include <core/SkM44.h>
#include <core/SkPath.h>
#include <core/SkPathBuilder.h>
#include <core/SkPathUtils.h>
#include <core/SkRRect.h>
#include <core/SkStream.h>
#include <core/SkSurface.h>
#include <core/SkTypeface.h>
#include <encode/SkJpegEncoder.h>
#include <pathops/SkPathOps.h>

namespace Compositor {

struct SvgNumber {
    char characters[40] {};
    size_t length { 0 };

    StringView view() const { return { characters, length }; }
};

}

template<>
struct AK::Formatter<Compositor::SvgNumber> : Formatter<StringView> {
    ErrorOr<void> format(FormatBuilder& builder, Compositor::SvgNumber const& number)
    {
        return Formatter<StringView>::format(builder, number.view());
    }
};

namespace Compositor {

using namespace Compositing;
using RustFFI::FfiPaint;
using RustFFI::FfiRasterPainter;
using RustFFI::FfiShape;
using Operator = Gfx::CompositingAndBlendingOperator;

// The Compositor paints for every tab, so one page cannot have it hold a document of any size.
static constexpr size_t MAXIMUM_DOCUMENT_BYTES = 128 * MiB;
static constexpr size_t MAXIMUM_PIXELS_PAINTED_BY_SKIA = 64 * MiB;
static constexpr int MAXIMUM_IMAGE_DIMENSION = 8192;
static constexpr size_t MAXIMUM_FILTER_DEPTH = 64;

// The shortest decimal of the value to so many places.
static SvgNumber number(double value, int places = 3)
{
    SvgNumber result;
    if (!isfinite(value))
        value = 0;
    auto scale = 1ull;
    for (int i = 0; i < places; ++i)
        scale *= 10;
    value = clamp(value, -1e12, 1e12);
    auto scaled = llround(fabs(value) * static_cast<double>(scale));
    auto whole = static_cast<u64>(scaled) / scale;
    auto fraction = static_cast<u64>(scaled) % scale;
    if (value < 0 && scaled != 0)
        result.characters[result.length++] = '-';
    char digits[24];
    size_t digit_count = 0;
    do {
        digits[digit_count++] = static_cast<char>('0' + (whole % 10));
        whole /= 10;
    } while (whole > 0);
    while (digit_count > 0)
        result.characters[result.length++] = digits[--digit_count];
    if (fraction == 0)
        return result;
    result.characters[result.length++] = '.';
    for (auto place = scale / 10; place > 0 && fraction > 0; place /= 10) {
        result.characters[result.length++] = static_cast<char>('0' + (fraction / place));
        fraction %= place;
    }
    return result;
}

static String hex_color(Color color)
{
    return MUST(String::formatted("#{:02x}{:02x}{:02x}", color.red(), color.green(), color.blue()));
}

static SkM44 to_matrix(Gfx::FloatMatrix4x4 const& matrix)
{
    return SkM44(
        matrix[0, 0], matrix[0, 1], matrix[0, 2], matrix[0, 3],
        matrix[1, 0], matrix[1, 1], matrix[1, 2], matrix[1, 3],
        matrix[2, 0], matrix[2, 1], matrix[2, 2], matrix[2, 3],
        matrix[3, 0], matrix[3, 1], matrix[3, 2], matrix[3, 3]);
}

static Gfx::FloatMatrix4x4 to_float_matrix(SkM44 const& matrix)
{
    auto result = Gfx::FloatMatrix4x4::identity();
    for (int row = 0; row < 4; ++row) {
        for (int column = 0; column < 4; ++column)
            result[row, column] = matrix.rc(row, column);
    }
    return result;
}

static void append_transform(StringBuilder& builder, SkMatrix const& matrix, StringView attribute = "transform"sv)
{
    if (matrix.isIdentity())
        return;
    if (matrix.isTranslate()) {
        builder.appendff(" {}=\"translate({} {})\"", attribute, number(matrix.getTranslateX()), number(matrix.getTranslateY()));
        return;
    }
    builder.appendff(" {}=\"matrix({} {} {} {} {} {})\"", attribute, number(matrix.getScaleX(), 6), number(matrix.getSkewY(), 6),
        number(matrix.getSkewX(), 6), number(matrix.getScaleY(), 6), number(matrix.getTranslateX(), 4), number(matrix.getTranslateY(), 4));
}

static void append_rect(StringBuilder& builder, SkRect const& rect)
{
    builder.appendff(" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", number(rect.x()), number(rect.y()), number(max(0.f, rect.width())), number(max(0.f, rect.height())));
}

static void append_path_data(StringBuilder& builder, SkPath const& path)
{
    auto append_points = [&](char verb, ReadonlySpan<SkPoint> points) {
        builder.append(verb);
        for (size_t i = 0; i < points.size(); ++i)
            builder.appendff("{}{} {}", i == 0 ? ""sv : " "sv, number(points[i].x()), number(points[i].y()));
    };
    SkPath::Iter iterator { path, false };
    SkPoint points[4];
    for (auto verb = iterator.next(points); verb != SkPath::kDone_Verb; verb = iterator.next(points)) {
        switch (verb) {
        case SkPath::kMove_Verb:
            append_points('M', { points, 1 });
            break;
        case SkPath::kLine_Verb:
            append_points('L', { points + 1, 1 });
            break;
        case SkPath::kQuad_Verb:
            append_points('Q', { points + 1, 2 });
            break;
        case SkPath::kConic_Verb: {
            // Four quads stay within a hundredth of a pixel of a corner that is hundreds of pixels wide.
            SkPoint quads[9];
            auto count = SkPath::ConvertConicToQuads(points[0], points[1], points[2], iterator.conicWeight(), quads, 2);
            for (int i = 0; i < count; ++i)
                append_points('Q', { quads + 1 + (static_cast<ptrdiff_t>(i) * 2), 2 });
            break;
        }
        case SkPath::kCubic_Verb:
            append_points('C', { points + 1, 3 });
            break;
        case SkPath::kClose_Verb:
            builder.append('Z');
            break;
        case SkPath::kDone_Verb:
            break;
        }
    }
}

// Characters that XML does not allow are left out.
static void append_text(StringBuilder& builder, StringView text)
{
    for (auto code_point : Utf8View { text }) {
        if (code_point == '&')
            builder.append("&amp;"sv);
        else if (code_point == '<')
            builder.append("&lt;"sv);
        else if (code_point == '>')
            builder.append("&gt;"sv);
        else if (code_point == '\t' || code_point == '\n' || code_point == '\r')
            builder.append(' ');
        else if (code_point >= 0x20 && code_point != 0xfffe && code_point != 0xffff)
            builder.append_code_point(code_point);
    }
}

static bool fills_even_odd(SkPath const& path)
{
    return path.getFillType() == SkPathFillType::kEvenOdd;
}

static SkRRect to_rounded_rect(auto const& rect, Gfx::CornerRadii const& radii)
{
    SkVector const corners[4] = {
        { static_cast<float>(radii.top_left.horizontal_radius), static_cast<float>(radii.top_left.vertical_radius) },
        { static_cast<float>(radii.top_right.horizontal_radius), static_cast<float>(radii.top_right.vertical_radius) },
        { static_cast<float>(radii.bottom_right.horizontal_radius), static_cast<float>(radii.bottom_right.vertical_radius) },
        { static_cast<float>(radii.bottom_left.horizontal_radius), static_cast<float>(radii.bottom_left.vertical_radius) },
    };
    SkRRect result;
    result.setRectRadii(Gfx::to_skia_rect(rect), corners);
    return result;
}

static SkRRect to_rounded_rect(RustFFI::RoundedRect const& rounded_rect)
{
    SkVector corners[4];
    for (size_t i = 0; i < 4; ++i)
        corners[i].set(rounded_rect.corner_radii[i].width(), rounded_rect.corner_radii[i].height());
    SkRRect result;
    result.setRectRadii(Gfx::to_skia_rect(rounded_rect.rect), corners);
    return result;
}

static SkPath path_of(FfiShape const& shape)
{
    switch (shape.kind) {
    case RustFFI::ShapeKind::EverythingInsideClip:
        break;
    case RustFFI::ShapeKind::Rect:
        return SkPath::Rect(Gfx::to_skia_rect(shape.rect));
    case RustFFI::ShapeKind::Path: {
        auto path = Gfx::skia_path_from_serialized_bytes(shape.path_bytes);
        path.setFillType(Gfx::to_skia_path_fill_type(shape.winding_rule));
        return path;
    }
    case RustFFI::ShapeKind::Line:
        return SkPath::Line(Gfx::to_skia_point(shape.from), Gfx::to_skia_point(shape.to));
    case RustFFI::ShapeKind::Ellipse:
        return SkPath::Oval(Gfx::to_skia_rect(shape.rect));
    case RustFFI::ShapeKind::RoundedRect:
        return SkPath::RRect(to_rounded_rect(shape.rounded_rect));
    case RustFFI::ShapeKind::RoundedRectRing: {
        auto outer = to_rounded_rect(shape.rounded_rect);
        auto inner = to_rounded_rect(shape.inner_rounded_rect);
        // An even-odd fill would also paint where the inner rect reaches outside the outer one.
        if (outer.rect().contains(inner.rect()))
            return SkPathBuilder(SkPathFillType::kEvenOdd).addRRect(outer).addRRect(inner).detach();
        return Op(SkPath::RRect(outer), SkPath::RRect(inner), kDifference_SkPathOp).value_or(SkPath::RRect(outer));
    }
    case RustFFI::ShapeKind::SpreadPath: {
        auto path = Gfx::skia_path_from_serialized_bytes(shape.path_bytes);
        if (shape.spread != 0) {
            SkPaint outline_paint;
            outline_paint.setStyle(SkPaint::kStroke_Style);
            outline_paint.setStrokeWidth(2 * AK::abs(shape.spread));
            outline_paint.setStrokeJoin(SkPaint::kMiter_Join);
            auto outline = skpathutils::FillPathWithPaint(path, outline_paint);
            if (auto result = Op(path, outline, shape.spread > 0 ? kUnion_SkPathOp : kDifference_SkPathOp); result.has_value())
                path = *result;
        }
        if (shape.cut_out_of.has_value()) {
            if (auto result = Op(SkPath::Rect(Gfx::to_skia_rect(*shape.cut_out_of)), path, kDifference_SkPathOp); result.has_value())
                path = *result;
        }
        return path;
    }
    }
    return {};
}

static StringView css_blend_mode(Operator mode)
{
    switch (mode) {
    case Operator::Multiply:
        return "multiply"sv;
    case Operator::Screen:
        return "screen"sv;
    case Operator::Darken:
        return "darken"sv;
    case Operator::Lighten:
        return "lighten"sv;
    case Operator::Overlay:
        return "overlay"sv;
    case Operator::ColorDodge:
        return "color-dodge"sv;
    case Operator::ColorBurn:
        return "color-burn"sv;
    case Operator::HardLight:
        return "hard-light"sv;
    case Operator::SoftLight:
        return "soft-light"sv;
    case Operator::Difference:
        return "difference"sv;
    case Operator::Exclusion:
        return "exclusion"sv;
    case Operator::Hue:
        return "hue"sv;
    case Operator::Saturation:
        return "saturation"sv;
    case Operator::Color:
        return "color"sv;
    case Operator::Luminosity:
        return "luminosity"sv;
    case Operator::Lighter:
    case Operator::PlusLighter:
        return "plus-lighter"sv;
    case Operator::PlusDarker:
        return "plus-darker"sv;
    default:
        return {};
    }
}

static bool draws_over(Operator mode)
{
    return mode == Operator::Normal || mode == Operator::SourceOver;
}

static bool needs_isolation(StringView markup)
{
    return markup.contains("mix-blend-mode"sv);
}

// A PNG, or a JPEG of a large photograph.
static ErrorOr<String> data_uri_of(SkImage const& image)
{
    auto bitmap = TRY(Gfx::Bitmap::create(Gfx::BitmapFormat::RGBA8888, Gfx::AlphaType::Unpremultiplied, { image.width(), image.height() }));
    auto info = SkImageInfo::Make(image.width(), image.height(), kRGBA_8888_SkColorType, kUnpremul_SkAlphaType, SkColorSpace::MakeSRGB());
    SkPixmap pixmap { info, bitmap->scanline_u8(0), bitmap->pitch() };
    if (!image.readPixels(nullptr, pixmap, 0, 0))
        return Error::from_string_literal("Unable to read the pixels of an image");
    auto png = TRY(Gfx::PNGWriter::encode(*bitmap));
    static constexpr size_t LARGE_IMAGE_BYTES = 64 * KiB;
    if (png.size() > LARGE_IMAGE_BYTES && pixmap.computeIsOpaque()) {
        SkDynamicMemoryWStream jpeg;
        SkJpegEncoder::Options options;
        options.fQuality = 90;
        // A picture that JPEG makes only somewhat smaller is a drawing, which it would smear.
        if (SkJpegEncoder::Encode(&jpeg, pixmap, options) && jpeg.bytesWritten() < png.size() / 3) {
            auto encoded = jpeg.detachAsData();
            return String::formatted("data:image/jpeg;base64,{}", TRY(encode_base64({ encoded->bytes(), encoded->size() })));
        }
    }
    return String::formatted("data:image/png;base64,{}", TRY(encode_base64(png)));
}

// Writes the primitives of a serialized filter graph, whose layout SkiaFilterReader reads as well.
class SvgFilterWriter {
public:
    SvgFilterWriter(ReadonlyBytes bytes, StringBuilder& out, Function<Optional<String>(u64)> const& image_uri, u32& next_result)
        : m_bytes(bytes)
        , m_stream(bytes)
        , m_out(out)
        , m_image_uri(image_uri)
        , m_next_result(next_result)
    {
    }

    ErrorOr<String> write_graph(String const& input)
    {
        auto result = TRY(filter(input, 0));
        if (!m_stream.is_eof())
            return Error::from_string_literal("A filter is followed by something else");
        return result;
    }

private:
    template<typename T>
    ErrorOr<T> value()
    {
        return m_stream.read_value<T>();
    }

    String result_name() { return MUST(String::formatted("r{}", m_next_result++)); }

    ErrorOr<String> optional_filter(String const& input, size_t depth)
    {
        if (!TRY(value<bool>()))
            return input;
        return filter(input, depth + 1);
    }

    ErrorOr<Optional<ReadonlyBytes>> optional_color_table()
    {
        if (!TRY(value<bool>()))
            return OptionalNone {};
        auto size = TRY(value<u32>());
        if (size != 256 || m_stream.offset() + size > m_bytes.size())
            return Error::from_string_literal("A color table of a filter has the wrong size");
        auto table = m_bytes.slice(m_stream.offset(), size);
        TRY(m_stream.discard(size));
        return table;
    }

    String write_matrix(String const& input, ReadonlySpan<float> matrix)
    {
        auto result = result_name();
        m_out.appendff("<feColorMatrix in=\"{}\" type=\"matrix\" values=\"", input);
        for (size_t i = 0; i < matrix.size(); ++i)
            m_out.appendff("{}{}", i == 0 ? ""sv : " "sv, number(matrix[i], 5));
        m_out.appendff("\" result=\"{}\"/>", result);
        return result;
    }

    String write_transfer(String const& input, StringView channel, Function<float(float)> const& transfer)
    {
        auto result = result_name();
        StringBuilder table;
        static constexpr int STEPS = 64;
        for (int i = 0; i <= STEPS; ++i)
            table.appendff("{}{}", i == 0 ? ""sv : " "sv, number(transfer(static_cast<float>(i) / STEPS), 4));
        m_out.appendff("<feComponentTransfer in=\"{}\" result=\"{}\">", input, result);
        for (auto character : channel)
            m_out.appendff("<feFunc{} type=\"table\" tableValues=\"{}\"/>", character, table.string_view());
        m_out.append("</feComponentTransfer>"sv);
        return result;
    }

    ErrorOr<String> filter(String const& input, size_t depth);

    ReadonlyBytes m_bytes;
    FixedMemoryStream m_stream;
    StringBuilder& m_out;
    Function<Optional<String>(u64)> const& m_image_uri;
    u32& m_next_result;
};

ErrorOr<String> SvgFilterWriter::filter(String const& default_input, size_t depth)
{
    if (depth >= MAXIMUM_FILTER_DEPTH)
        return Error::from_string_literal("A filter is nested too deep");
    using FilterOperationType = Gfx::FFI::FilterOperationType;
    auto type = TRY(value<FilterOperationType>());
    switch (type) {
    case FilterOperationType::Arithmetic: {
        auto background = TRY(optional_filter(default_input, depth));
        auto foreground = TRY(optional_filter(default_input, depth));
        auto k1 = TRY(value<float>());
        auto k2 = TRY(value<float>());
        auto k3 = TRY(value<float>());
        auto k4 = TRY(value<float>());
        auto result = result_name();
        m_out.appendff("<feComposite in=\"{}\" in2=\"{}\" operator=\"arithmetic\" k1=\"{}\" k2=\"{}\" k3=\"{}\" k4=\"{}\" result=\"{}\"/>", foreground, background, number(k1, 5), number(k2, 5), number(k3, 5), number(k4, 5), result);
        return result;
    }
    case FilterOperationType::Compose: {
        // The outer filter comes first, and takes what the inner one makes. Its primitives wait in a builder of their
        // own, with a name for the result of the inner filter that is replaced once it is known.
        auto inner_name = MUST(String::formatted("inner{}", m_next_result++));
        StringBuilder outer_primitives;
        SvgFilterWriter outer { m_bytes.slice(m_stream.offset()), outer_primitives, m_image_uri, m_next_result };
        auto outer_result = TRY(outer.filter(inner_name, depth + 1));
        TRY(m_stream.discard(outer.m_stream.offset()));
        auto inner_result = TRY(filter(default_input, depth + 1));
        auto quoted_name = MUST(String::formatted("\"{}\"", inner_name));
        auto quoted_result = MUST(String::formatted("\"{}\"", inner_result));
        m_out.append(TRY(TRY(outer_primitives.to_string()).replace(quoted_name, quoted_result, ReplaceMode::All)));
        return outer_result == inner_name ? inner_result : outer_result;
    }
    case FilterOperationType::Blend: {
        auto background = TRY(optional_filter(default_input, depth));
        auto foreground = TRY(optional_filter(default_input, depth));
        auto mode = TRY(value<Operator>());
        auto result = result_name();
        auto composite = [&](String const& over, String const& under, StringView composite_operator) {
            m_out.appendff("<feComposite in=\"{}\" in2=\"{}\" operator=\"{}\" result=\"{}\"/>", over, under, composite_operator, result);
        };
        switch (mode) {
        case Operator::Clear:
            m_out.appendff("<feFlood flood-opacity=\"0\" result=\"{}\"/>", result);
            break;
        case Operator::Copy:
            return foreground;
        case Operator::Normal:
        case Operator::SourceOver:
            composite(foreground, background, "over"sv);
            break;
        case Operator::DestinationOver:
            composite(background, foreground, "over"sv);
            break;
        case Operator::SourceIn:
            composite(foreground, background, "in"sv);
            break;
        case Operator::DestinationIn:
            composite(background, foreground, "in"sv);
            break;
        case Operator::SourceOut:
            composite(foreground, background, "out"sv);
            break;
        case Operator::DestinationOut:
            composite(background, foreground, "out"sv);
            break;
        case Operator::SourceATop:
            composite(foreground, background, "atop"sv);
            break;
        case Operator::DestinationATop:
            composite(background, foreground, "atop"sv);
            break;
        case Operator::Xor:
            composite(foreground, background, "xor"sv);
            break;
        case Operator::Lighter:
        case Operator::PlusLighter:
            composite(foreground, background, "lighter"sv);
            break;
        default:
            m_out.appendff("<feBlend in=\"{}\" in2=\"{}\" mode=\"{}\" result=\"{}\"/>", foreground, background, mode == Operator::PlusDarker ? "darken"sv : css_blend_mode(mode), result);
            break;
        }
        return result;
    }
    case FilterOperationType::Flood: {
        auto color = Color::from_bgra(TRY(value<u32>()));
        auto opacity = TRY(value<float>());
        auto result = result_name();
        m_out.appendff("<feFlood flood-color=\"{}\" flood-opacity=\"{}\" result=\"{}\"/>", hex_color(color), number(color.alpha() / 255.f * opacity, 4), result);
        return result;
    }
    case FilterOperationType::DisplacementMap: {
        auto color = TRY(optional_filter(default_input, depth));
        auto displacement = TRY(optional_filter(default_input, depth));
        auto scale = TRY(value<float>());
        auto x_channel = TRY(value<Gfx::FFI::ChannelSelector>());
        auto y_channel = TRY(value<Gfx::FFI::ChannelSelector>());
        auto name = [](Gfx::FFI::ChannelSelector channel) {
            switch (channel) {
            case Gfx::FFI::ChannelSelector::Red:
                return "R"sv;
            case Gfx::FFI::ChannelSelector::Green:
                return "G"sv;
            case Gfx::FFI::ChannelSelector::Blue:
                return "B"sv;
            default:
                return "A"sv;
            }
        };
        auto result = result_name();
        m_out.appendff("<feDisplacementMap in=\"{}\" in2=\"{}\" scale=\"{}\" xChannelSelector=\"{}\" yChannelSelector=\"{}\" result=\"{}\"/>", color, displacement, number(scale), name(x_channel), name(y_channel), result);
        return result;
    }
    case FilterOperationType::DropShadow: {
        auto offset_x = TRY(value<float>());
        auto offset_y = TRY(value<float>());
        auto radius = TRY(value<float>());
        auto color = Color::from_bgra(TRY(value<u32>()));
        auto input = TRY(optional_filter(default_input, depth));
        auto result = result_name();
        m_out.appendff("<feDropShadow in=\"{}\" dx=\"{}\" dy=\"{}\" stdDeviation=\"{}\" flood-color=\"{}\" flood-opacity=\"{}\" result=\"{}\"/>", input, number(offset_x), number(offset_y), number(max(0.f, radius)), hex_color(color), number(color.alpha() / 255.f, 4), result);
        return result;
    }
    case FilterOperationType::Blur: {
        auto radius_x = TRY(value<float>());
        auto radius_y = TRY(value<float>());
        (void)TRY(value<bool>());
        auto input = TRY(optional_filter(default_input, depth));
        auto result = result_name();
        m_out.appendff("<feGaussianBlur in=\"{}\" stdDeviation=\"{} {}\" result=\"{}\"/>", input, number(max(0.f, radius_x)), number(max(0.f, radius_y)), result);
        return result;
    }
    case FilterOperationType::ColorFilter: {
        auto color_filter = TRY(value<Gfx::ColorFilterType>());
        auto amount = TRY(value<float>());
        auto input = TRY(optional_filter(default_input, depth));
        auto rest = 1 - amount;
        // https://drafts.csswg.org/filter-effects-1/#FilterPrimitiveRepresentation
        switch (color_filter) {
        case Gfx::ColorFilterType::Grayscale: {
            Array const matrix {
                0.2126f + 0.7874f * rest, 0.7152f - 0.7152f * rest, 0.0722f - 0.0722f * rest, 0.f, 0.f,
                0.2126f - 0.2126f * rest, 0.7152f + 0.2848f * rest, 0.0722f - 0.0722f * rest, 0.f, 0.f,
                0.2126f - 0.2126f * rest, 0.7152f - 0.7152f * rest, 0.0722f + 0.9278f * rest, 0.f, 0.f,
                0.f, 0.f, 0.f, 1.f, 0.f
            };
            return write_matrix(input, matrix);
        }
        case Gfx::ColorFilterType::Brightness: {
            Array const matrix { amount, 0.f, 0.f, 0.f, 0.f, 0.f, amount, 0.f, 0.f, 0.f, 0.f, 0.f, amount, 0.f, 0.f, 0.f, 0.f, 0.f, 1.f, 0.f };
            return write_matrix(input, matrix);
        }
        case Gfx::ColorFilterType::Contrast: {
            auto intercept = 0.5f - (0.5f * amount);
            Array const matrix { amount, 0.f, 0.f, 0.f, intercept, 0.f, amount, 0.f, 0.f, intercept, 0.f, 0.f, amount, 0.f, intercept, 0.f, 0.f, 0.f, 1.f, 0.f };
            return write_matrix(input, matrix);
        }
        case Gfx::ColorFilterType::Invert: {
            auto slope = 1 - (2 * amount);
            Array const matrix { slope, 0.f, 0.f, 0.f, amount, 0.f, slope, 0.f, 0.f, amount, 0.f, 0.f, slope, 0.f, amount, 0.f, 0.f, 0.f, 1.f, 0.f };
            return write_matrix(input, matrix);
        }
        case Gfx::ColorFilterType::Opacity: {
            Array const matrix { 1.f, 0.f, 0.f, 0.f, 0.f, 0.f, 1.f, 0.f, 0.f, 0.f, 0.f, 0.f, 1.f, 0.f, 0.f, 0.f, 0.f, 0.f, amount, 0.f };
            return write_matrix(input, matrix);
        }
        case Gfx::ColorFilterType::Sepia: {
            Array const matrix {
                0.393f + 0.607f * rest, 0.769f - 0.769f * rest, 0.189f - 0.189f * rest, 0.f, 0.f,
                0.349f - 0.349f * rest, 0.686f + 0.314f * rest, 0.168f - 0.168f * rest, 0.f, 0.f,
                0.272f - 0.272f * rest, 0.534f - 0.534f * rest, 0.131f + 0.869f * rest, 0.f, 0.f,
                0.f, 0.f, 0.f, 1.f, 0.f
            };
            return write_matrix(input, matrix);
        }
        case Gfx::ColorFilterType::Saturate: {
            auto result = result_name();
            m_out.appendff("<feColorMatrix in=\"{}\" type=\"saturate\" values=\"{}\" result=\"{}\"/>", input, number(amount, 4), result);
            return result;
        }
        }
        return Error::from_string_literal("A filter has an unknown color filter");
    }
    case FilterOperationType::ColorMatrix: {
        Array<float, 20> matrix;
        for (auto& entry : matrix)
            entry = TRY(value<float>());
        return write_matrix(TRY(optional_filter(default_input, depth)), matrix);
    }
    case FilterOperationType::ColorTable: {
        auto a = TRY(optional_color_table());
        auto r = TRY(optional_color_table());
        auto g = TRY(optional_color_table());
        auto b = TRY(optional_color_table());
        auto result = TRY(optional_filter(default_input, depth));
        auto apply = [&](StringView channel, Optional<ReadonlyBytes> const& table) {
            if (table.has_value())
                result = write_transfer(result, channel, [&](float position) { return (*table)[static_cast<size_t>(lroundf(position * 255))] / 255.f; });
        };
        apply("R"sv, r);
        apply("G"sv, g);
        apply("B"sv, b);
        apply("A"sv, a);
        return result;
    }
    case FilterOperationType::Saturate: {
        auto saturation = TRY(value<float>());
        auto input = TRY(optional_filter(default_input, depth));
        auto result = result_name();
        m_out.appendff("<feColorMatrix in=\"{}\" type=\"saturate\" values=\"{}\" result=\"{}\"/>", input, number(saturation, 4), result);
        return result;
    }
    case FilterOperationType::HueRotate: {
        auto degrees = TRY(value<float>());
        auto input = TRY(optional_filter(default_input, depth));
        auto result = result_name();
        m_out.appendff("<feColorMatrix in=\"{}\" type=\"hueRotate\" values=\"{}\" result=\"{}\"/>", input, number(degrees), result);
        return result;
    }
    case FilterOperationType::Image: {
        auto image_id = TRY(value<u64>());
        for (int i = 0; i < 4; ++i)
            (void)TRY(value<i32>());
        auto x = TRY(value<float>());
        auto y = TRY(value<float>());
        auto width = TRY(value<float>());
        auto height = TRY(value<float>());
        (void)TRY(value<Gfx::ScalingMode>());
        auto result = result_name();
        if (auto uri = m_image_uri(image_id); uri.has_value())
            m_out.appendff("<feImage href=\"{}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" result=\"{}\"/>", *uri, number(x), number(y), number(width), number(height), result);
        else
            m_out.appendff("<feFlood flood-opacity=\"0\" result=\"{}\"/>", result);
        return result;
    }
    case FilterOperationType::Merge: {
        auto count = TRY(value<u32>());
        // Each input takes at least a byte, so a count past the end of the filter is not of one.
        if (count > m_bytes.size() - m_stream.offset())
            return Error::from_string_literal("A filter merges more than it holds");
        Vector<String> inputs;
        for (u32 i = 0; i < count; ++i)
            inputs.append(TRY(optional_filter(default_input, depth)));
        auto result = result_name();
        m_out.appendff("<feMerge result=\"{}\">", result);
        for (auto const& input : inputs)
            m_out.appendff("<feMergeNode in=\"{}\"/>", input);
        m_out.append("</feMerge>"sv);
        return result;
    }
    case FilterOperationType::Offset: {
        auto x = TRY(value<float>());
        auto y = TRY(value<float>());
        auto input = TRY(optional_filter(default_input, depth));
        auto result = result_name();
        m_out.appendff("<feOffset in=\"{}\" dx=\"{}\" dy=\"{}\" result=\"{}\"/>", input, number(x), number(y), result);
        return result;
    }
    case FilterOperationType::Erode:
    case FilterOperationType::Dilate: {
        auto radius_x = TRY(value<float>());
        auto radius_y = TRY(value<float>());
        auto input = TRY(optional_filter(default_input, depth));
        auto result = result_name();
        m_out.appendff("<feMorphology in=\"{}\" operator=\"{}\" radius=\"{} {}\" result=\"{}\"/>", input, type == FilterOperationType::Erode ? "erode"sv : "dilate"sv, number(max(0.f, radius_x)), number(max(0.f, radius_y)), result);
        return result;
    }
    case FilterOperationType::Turbulence: {
        auto turbulence_type = TRY(value<Gfx::FFI::TurbulenceType>());
        auto base_frequency_x = TRY(value<float>());
        auto base_frequency_y = TRY(value<float>());
        auto octaves = TRY(value<i32>());
        auto seed = TRY(value<float>());
        (void)TRY(value<i32>());
        (void)TRY(value<i32>());
        auto result = result_name();
        m_out.appendff("<feTurbulence type=\"{}\" baseFrequency=\"{} {}\" numOctaves=\"{}\" seed=\"{}\" result=\"{}\"/>",
            turbulence_type == Gfx::FFI::TurbulenceType::FractalNoise ? "fractalNoise"sv : "turbulence"sv, number(base_frequency_x, 6), number(base_frequency_y, 6), clamp(octaves, 0, 16), number(seed), result);
        return result;
    }
    case FilterOperationType::ColorSpaceConversion: {
        auto source = TRY(value<Gfx::InterpolationColorSpace>());
        auto destination = TRY(value<Gfx::InterpolationColorSpace>());
        auto input = TRY(optional_filter(default_input, depth));
        if (source == destination)
            return input;
        if (destination == Gfx::InterpolationColorSpace::LinearRGB)
            return write_transfer(input, "RGB"sv, [](float c) { return c <= 0.04045f ? c / 12.92f : powf((c + 0.055f) / 1.055f, 2.4f); });
        return write_transfer(input, "RGB"sv, [](float c) { return c <= 0.0031308f ? c * 12.92f : (1.055f * powf(c, 1 / 2.4f)) - 0.055f; });
    }
    case FilterOperationType::Crop: {
        auto x = TRY(value<float>());
        auto y = TRY(value<float>());
        auto width = TRY(value<float>());
        auto height = TRY(value<float>());
        auto input = TRY(optional_filter(default_input, depth));
        auto result = result_name();
        m_out.appendff("<feOffset in=\"{}\" dx=\"0\" dy=\"0\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" result=\"{}\"/>", input, number(x), number(y), number(width), number(height), result);
        return result;
    }
    }
    return Error::from_string_literal("A filter has an unknown operation");
}

namespace {

// A tile that the replay painted for a pattern, which stays markup.
struct MarkupRaster {
    AK_ALLOC_WITH_KMALLOC;

    Gfx::IntSize size;
    String markup;
};

struct FoundImage {
    RustFFI::FfiImageSource const& source;
    sk_sp<SkImage> image {};
    Gfx::IntSize visible_size {};
    bool is_forced_dark { false };
};

}

// What the replay of the display list of one frame draws through. The markup is in device pixels: each element carries
// the matrix it is drawn with, and each clip is mapped into device pixels before it is written.
class SvgPainter final : public RasterPainterBase {
    AK_MAKE_NONCOPYABLE(SvgPainter);
    AK_MAKE_NONMOVABLE(SvgPainter);

public:
    // Hands its markup to the painter around it once it is destroyed, or to `markup` where one is given.
    SvgPainter(SvgTarget&, RustFFI::CanvasAtStart const&, PainterResources const&, StringBuilder* markup = nullptr);
    ~SvgPainter() override;

    FfiRasterPainter raster_painter();

    void append(StringView);

private:
    struct Callbacks;

    // What a clip that was entered while the frame was drawn into begins.
    struct Clipped {
        String clip_id;
        StringBuilder markup;
    };
    struct Layer {
        String opening;
        size_t groups_to_close { 0 };
        Operator mode { Operator::Normal };
        bool leaves_luminance_as_alpha { false };
    };
    // Something that composites with what lies below a frame, in which nothing has been drawn that it could.
    struct Composite {
        Operator mode;
        bool is_luminance;
        String markup;
    };
    struct Frame {
        SkM44 matrix;
        SkRect clip_bounds;
        StringBuilder markup {};
        Vector<Clipped> clips {};
        Vector<Composite> composites_with_below {};
        Optional<Layer> layer {};
    };

    Frame& frame() { return m_frames.last(); }
    Frame const& frame() const { return m_frames.last(); }
    SkMatrix matrix() const { return frame().matrix.asM33(); }
    StringBuilder& output() { return frame().clips.is_empty() ? frame().markup : frame().clips.last().markup; }

    void push_frame();
    void composite(Operator, bool is_luminance, StringView markup);
    String masked(StringView markup, StringView mask, bool is_luminance, bool is_inverted);
    void clip_to(SkPath const& device_path, bool is_difference);

    struct PaintServer {
        String attributes;
        // Whether the paint is a pattern or a gradient, which stands still where the element that it paints moves.
        bool is_placed { false };
    };
    Optional<PaintServer> define_paint(FfiPaint const&, SkRect const& local_bounds, StringView attribute);
    Optional<String> define_gradient(RustFFI::Gradient const&);
    Optional<String> define_pattern(RustFFI::ImagePattern const&, Gfx::IntSize picture_size, StringView picture, SkRect const& local_bounds);
    void append_stops(StringBuilder&, RustFFI::Gradient const&);
    // An element that shows the part of a picture in the rect. The picture is markup of its size.
    static String placed_picture(StringView picture, Gfx::IntSize picture_size, SkRect const& source_rect, SkRect const& destination_rect);
    String picture_of(sk_sp<SkImage> const&, Gfx::ScalingMode);
    Optional<String> image_uri(u64 image_frame_id);

    Optional<String> define_filter(ReadonlyBytes filter_bytes, SkRect const& local_bounds);
    String define_filter_of(StringView primitives, SkRect const& bounds);
    // Draws markup that is in the coordinates of the current matrix the way the paint says beyond its color.
    void draw(FfiPaint const&, SkRect const& local_bounds, Function<Optional<String>(FfiPaint const&)> const& markup_painted_with);
    void draw_shape(FfiShape const&, FfiPaint const&, RustFFI::Stroke const*);
    // Has Skia paint into an image what covers the device rect.
    void paint_with_skia(SkRect device_bounds, Operator, Function<void(FfiRasterPainter&)> const&);
    bool shows(SkRect const& device_bounds) const;

    void push_clip(ReplayClip const&);
    void push_layer(ReplayLayer const&);
    void pop();
    void draw_glyph_run(RustFFI::GlyphRunDraw const&, FfiPaint const&);
    void with_image(RustFFI::FfiImageSource const&, void (*use_image)(void*, void const*), void* context);
    void draw_image(FoundImage const&, RustFFI::ImageDraw const&);
    void* make_raster(Gfx::IntSize, RustFFI::CanvasAtStart const&, void (*paint)(void*, FfiRasterPainter*), void* context);
    void draw_raster(MarkupRaster const&, RustFFI::RasterDraw const&);

    SvgTarget& m_target;
    PainterResources const& m_resources;
    RustFFI::CanvasAtStart m_canvas_at_start;
    StringBuilder* m_markup { nullptr };
    Vector<Frame> m_frames;
};

struct SvgPainter::Callbacks {
    static SvgPainter& painter(void* context) { return *static_cast<SvgPainter*>(context); }
};

FfiRasterPainter SvgPainter::raster_painter()
{
    return {
        .context = this,
        .start = m_canvas_at_start,
        .paints_on_gpu = false,
        .set_matrix = [](void* context, Gfx::FloatMatrix4x4 const* matrix) { Callbacks::painter(context).frame().matrix = to_matrix(*matrix); },
        .push_clip = [](void* context, ReplayClip const* clip) { Callbacks::painter(context).push_clip(*clip); },
        .push_clip_path = [](void* context, Gfx::FFI::PathGeometryData const* path_data, u64, Gfx::WindingRule winding_rule) {
            auto& self = Callbacks::painter(context);
            self.push_frame();
            auto path = Gfx::to_skia_path(Gfx::PathData::from_ffi(*path_data));
            path.setFillType(Gfx::to_skia_path_fill_type(winding_rule));
            self.clip_to(path.makeTransform(self.matrix()), false); },
        .push_layer = [](void* context, ReplayLayer const* layer) { Callbacks::painter(context).push_layer(*layer); },
        .pop = [](void* context) { Callbacks::painter(context).pop(); },
        .push_device_space_plane_clip = [](void* context, Gfx::FloatVector3 const* vertices, size_t vertex_count) {
            auto& self = Callbacks::painter(context);
            Vector<SkPoint, 8> points;
            for (auto const& vertex : ReadonlySpan<Gfx::FloatVector3> { vertices, vertex_count })
                points.append({ vertex.x, vertex.y });
            self.push_frame();
            self.frame().matrix = {};
            self.clip_to(SkPath::Polygon({ points.data(), points.size() }, true), false); },
        .push_transform = [](void* context, Gfx::AffineTransform const* transform) {
            auto& self = Callbacks::painter(context);
            self.push_frame();
            self.frame().matrix.preConcat(SkM44(Gfx::to_skia_matrix(*transform))); },
        .push = [](void* context) { Callbacks::painter(context).push_frame(); },
        .clip_path_bytes = [](void* context, u8 const* path_bytes, size_t path_bytes_size, Gfx::WindingRule winding_rule, ClipMode mode) {
            auto& self = Callbacks::painter(context);
            auto path = Gfx::skia_path_from_serialized_bytes({ path_bytes, path_bytes_size });
            path.setFillType(Gfx::to_skia_path_fill_type(winding_rule));
            self.clip_to(path.makeTransform(self.matrix()), mode == ClipMode::Difference); },
        .draw_glyph_run = [](void* context, RustFFI::GlyphRunDraw const* draw, FfiPaint const* paint) { Callbacks::painter(context).draw_glyph_run(*draw, *paint); },
        .bounds_of_glyph_run = [](void* context, RustFFI::GlyphRunDraw const* draw, Gfx::FloatRect* bounds) {
            auto& self = Callbacks::painter(context);
            auto surface = Gfx::PaintingSurface::create_with_size({ 1, 1 }, Gfx::BitmapFormat::BGRA8888, Gfx::AlphaType::Premultiplied);
            SkiaPainter painter { *surface, { .matrix = Gfx::FloatMatrix4x4::identity(), .clip_bounds = { 0, 0, 1, 1 }, .allows_lcd_text = false }, self.m_resources, {} };
            auto skia = painter.raster_painter();
            skia.bounds_of_glyph_run(skia.context, draw, bounds); },
        .with_image = [](void* context, RustFFI::FfiImageSource const* source, void (*use_image)(void*, void const*), void* use_context) { Callbacks::painter(context).with_image(*source, use_image, use_context); },
        .draw_image = [](void* context, void const* image, RustFFI::ImageDraw const* draw) { Callbacks::painter(context).draw_image(*static_cast<FoundImage const*>(image), *draw); },
        .make_raster = [](void* context, Gfx::IntSize size, RustFFI::CanvasAtStart const* canvas_at_start, void (*paint)(void*, FfiRasterPainter*), void* paint_context) { return Callbacks::painter(context).make_raster(size, *canvas_at_start, paint, paint_context); },
        .draw_raster = [](void* context, void* raster, RustFFI::RasterDraw const* draw) { Callbacks::painter(context).draw_raster(*static_cast<MarkupRaster const*>(raster), *draw); },
        .fill = [](void* context, FfiShape const* shape, FfiPaint const* paint) { Callbacks::painter(context).draw_shape(*shape, *paint, nullptr); },
        .stroke = [](void* context, FfiShape const* shape, RustFFI::Stroke const* stroke, FfiPaint const* paint) { Callbacks::painter(context).draw_shape(*shape, *paint, stroke); },
        .release_raster = [](void* raster) { delete static_cast<MarkupRaster*>(raster); },
        .draw_surface = [](void* context, RustFFI::SurfaceDraw const* draw) {
            RustFFI::FfiImageSource source { .kind = RustFFI::ImageSourceKind::Surface, .image_frame = {}, .canvas_id = {}, .video_sink_handle = {}, .generation = 0, .surface = draw->surface };
            struct Use {
                SvgPainter& painter;
                RustFFI::SurfaceDraw const& draw;
            } use { Callbacks::painter(context), *draw };
            use.painter.with_image(source, [](void* use_context, void const* image) {
                auto& use = *static_cast<Use*>(use_context);
                use.painter.draw_image(*static_cast<FoundImage const*>(image), {
                    .src_rect = use.draw.source_rect.to_type<float>(),
                    .dst_rect = use.draw.target_rect.to_type<float>(),
                    .scaling_mode = use.draw.filtered ? Gfx::ScalingMode::Bilinear : Gfx::ScalingMode::NearestNeighbor,
                    .compositing_and_blending_operator = Operator::Normal,
                    .isolated_backdrop_color = {},
                    .opacity = 1,
                    .anti_aliased = false,
                    .filter_bytes = {},
                }); }, &use); },
    };
}

SvgPainter::SvgPainter(SvgTarget& target, RustFFI::CanvasAtStart const& canvas_at_start, PainterResources const& resources, StringBuilder* markup)
    : m_target(target)
    , m_resources(resources)
    , m_canvas_at_start(canvas_at_start)
    , m_markup(markup)
{
    auto clip = Gfx::to_skia_rect(canvas_at_start.clip_bounds);
    // Where the frame around this one leaves out what the clip does, or the document or the tile ends there, it is not
    // written again.
    auto clip_bounds = markup || m_target.m_painters.is_empty() ? clip : m_target.m_painters.last()->frame().clip_bounds;
    m_frames.append({ .matrix = {}, .clip_bounds = clip_bounds });
    clip_to(SkPath::Rect(clip), false);
    frame().matrix = to_matrix(canvas_at_start.matrix);
    m_target.m_painters.append(this);
}

SvgPainter::~SvgPainter()
{
    m_target.m_painters.take_last();
    // The painter pops what the replay did not into a frame that is not of the replay.
    m_frames.prepend({ .matrix = {}, .clip_bounds = frame().clip_bounds });
    while (m_frames.size() > 1)
        pop();
    auto markup = output().string_view();
    if (m_markup) {
        m_markup->append(markup);
    } else if (!m_target.m_painters.is_empty()) {
        // A page inside another one blends with nothing outside of itself.
        auto& outer = *m_target.m_painters.last();
        if (needs_isolation(markup))
            outer.append(MUST(String::formatted("<g style=\"isolation:isolate\">{}</g>", markup)));
        else
            outer.append(markup);
    } else {
        m_target.m_body.append(markup);
    }
}

void SvgPainter::push_frame()
{
    Frame inner { .matrix = frame().matrix, .clip_bounds = frame().clip_bounds };
    m_frames.append(move(inner));
}

void SvgPainter::append(StringView markup)
{
    if (m_target.has_room_for(markup.length()))
        output().append(markup);
}

void SvgPainter::pop()
{
    if (m_frames.size() < 2)
        return;
    auto popped = m_frames.take_last();

    auto enclosed_in_clips = [&](StringBuilder contents, size_t clip_count) {
        for (size_t i = clip_count; i > 0; --i) {
            StringBuilder clipped;
            if (!contents.is_empty())
                clipped.appendff("<g clip-path=\"url(#{})\">{}</g>", popped.clips[i - 1].clip_id, contents.string_view());
            contents = move(clipped);
        }
        return contents;
    };
    StringBuilder contents;
    for (size_t i = popped.clips.size(); i > 0; --i) {
        StringBuilder clipped;
        clipped.append(popped.clips[i - 1].markup.string_view());
        clipped.append(contents.string_view());
        contents = move(clipped);
        if (contents.is_empty())
            continue;
        StringBuilder group;
        group.appendff("<g clip-path=\"url(#{})\">{}</g>", popped.clips[i - 1].clip_id, contents.string_view());
        contents = move(group);
    }
    popped.markup.append(contents.string_view());

    for (auto const& below : popped.composites_with_below) {
        StringBuilder markup;
        markup.append(below.markup);
        composite(below.mode, below.is_luminance, enclosed_in_clips(move(markup), popped.clips.size()).string_view());
    }

    auto markup = popped.markup.string_view();
    if (!popped.layer.has_value()) {
        append(markup);
        return;
    }
    auto const& layer = *popped.layer;
    StringBuilder group;
    if (!markup.is_empty()) {
        auto opening = layer.opening.bytes_as_string_view();
        auto isolates = opening.is_empty() && needs_isolation(markup);
        group.append(isolates ? "<g style=\"isolation:isolate\">"sv : opening);
        group.append(markup);
        for (size_t i = 0; i < layer.groups_to_close + (isolates ? 1 : 0); ++i)
            group.append("</g>"sv);
    }
    composite(layer.mode, layer.leaves_luminance_as_alpha, group.string_view());
}

// https://drafts.csswg.org/compositing-1/#porterduffcompositingoperators
void SvgPainter::composite(Operator mode, bool is_luminance, StringView source)
{
    if (draws_over(mode)) {
        append(source);
        return;
    }
    auto& current = frame();
    auto has_drawn = !current.markup.is_empty() || any_of(current.clips, [](auto const& clip) { return !clip.markup.is_empty(); });
    if (!has_drawn && !current.layer.has_value() && m_frames.size() > 1) {
        current.composites_with_below.append({ mode, is_luminance, MUST(String::from_utf8(source)) });
        return;
    }
    if (auto css_mode = css_blend_mode(mode); !css_mode.is_empty()) {
        if (!source.is_empty())
            append(MUST(String::formatted("<g style=\"mix-blend-mode:{}\">{}</g>", css_mode, source)));
        return;
    }

    auto destination = MUST(output().to_string());
    StringBuilder result;
    // What is left of the destination, and then of the source.
    switch (mode) {
    case Operator::Copy:
        result.append(source);
        break;
    case Operator::DestinationOver:
        result.append(source);
        result.append(destination);
        break;
    case Operator::SourceIn:
        result.append(masked(source, destination, false, false));
        break;
    case Operator::SourceOut:
        result.append(masked(source, destination, false, true));
        break;
    case Operator::DestinationIn:
        result.append(masked(destination, source, is_luminance, false));
        break;
    case Operator::DestinationOut:
        result.append(masked(destination, source, false, true));
        break;
    case Operator::SourceATop:
        result.append(destination);
        result.append(masked(source, destination, false, false));
        break;
    case Operator::DestinationATop:
        result.append(masked(source, destination, false, true));
        result.append(masked(destination, source, false, false));
        break;
    case Operator::Xor:
        result.append(masked(destination, source, false, true));
        result.append(masked(source, destination, false, true));
        break;
    default:
        break;
    }
    output().clear();
    append(result.string_view());
}

String SvgPainter::masked(StringView markup, StringView mask, bool is_luminance, bool is_inverted)
{
    if (markup.is_empty() || (mask.is_empty() && !is_inverted))
        return {};
    if (mask.is_empty())
        return MUST(String::from_utf8(markup));
    StringBuilder region;
    append_rect(region, Gfx::to_skia_rect(m_canvas_at_start.clip_bounds).makeOutset(1, 1));
    StringBuilder definition;
    definition.appendff(" maskUnits=\"userSpaceOnUse\"{} style=\"mask-type:{}\">", region.string_view(), is_luminance || is_inverted ? "luminance"sv : "alpha"sv);
    if (is_inverted) {
        // Black wherever the mask covers, over white.
        auto black = m_target.define("filter"sv, MUST(String::formatted(" filterUnits=\"userSpaceOnUse\"{} color-interpolation-filters=\"sRGB\"><feColorMatrix type=\"matrix\" values=\"0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0\"/></filter>", region.string_view())));
        definition.appendff("<rect{} fill=\"#ffffff\"/><g filter=\"url(#{})\">{}</g>", region.string_view(), black, mask);
    } else {
        definition.append(mask);
    }
    definition.append("</mask>"sv);
    return MUST(String::formatted("<g mask=\"url(#{})\">{}</g>", m_target.define("mask"sv, definition.string_view()), markup));
}

void SvgPainter::clip_to(SkPath const& device_path, bool is_difference)
{
    auto& current = frame();
    auto path = device_path;
    if (is_difference) {
        auto everything = SkRect::Make(current.clip_bounds.roundOut()).makeOutset(1, 1);
        if (!SkRect::Intersects(everything, device_path.getBounds()))
            return;
        if (auto result = Op(SkPath::Rect(everything), device_path, kDifference_SkPathOp); result.has_value())
            path = *result;
    } else if (device_path.conservativelyContainsRect(current.clip_bounds)) {
        return;
    }
    if (!is_difference && !current.clip_bounds.intersect(path.getBounds()))
        current.clip_bounds = SkRect::MakeEmpty();

    StringBuilder definition;
    SkRect rect;
    if (path.isRect(&rect)) {
        definition.append("><rect"sv);
        append_rect(definition, rect);
    } else {
        definition.append("><path d=\""sv);
        append_path_data(definition, path);
        definition.append('"');
        if (fills_even_odd(path))
            definition.append(" clip-rule=\"evenodd\""sv);
    }
    definition.append("/></clipPath>"sv);
    current.clips.append({ m_target.define("clipPath"sv, definition.string_view()), {} });
}

void SvgPainter::push_clip(ReplayClip const& clip)
{
    push_frame();
    auto path = SkPath::RRect(to_rounded_rect(clip.rect, clip.corner_radii)).makeTransform(matrix());
    SkRect rect;
    if (!clip.anti_aliased && path.isRect(&rect))
        path = SkPath::Rect(SkRect::Make(rect.round()));
    clip_to(path, clip.mode == ClipMode::Difference);
}

String SvgPainter::define_filter_of(StringView primitives, SkRect const& bounds)
{
    // Skia filters in the color space of the surface, which is sRGB.
    StringBuilder definition;
    definition.append(" filterUnits=\"userSpaceOnUse\""sv);
    append_rect(definition, bounds);
    definition.appendff(" color-interpolation-filters=\"sRGB\">{}</filter>", primitives);
    return m_target.define("filter"sv, definition.string_view());
}

Optional<String> SvgPainter::image_uri(u64 image_frame_id)
{
    auto const* registered_frame = m_resources.image_frame(ImageFrameResourceId { image_frame_id });
    auto image = registered_frame ? m_resources.image_of_image_frame(*registered_frame, ImageFrameResourceId { image_frame_id }) : nullptr;
    if (!image || !m_target.has_room_for(0))
        return {};
    // An element that a filter names is not drawn by every viewer, so the image is written into the filter itself.
    auto uri = data_uri_of(*image);
    if (uri.is_error())
        return {};
    return uri.release_value();
}

Optional<String> SvgPainter::define_filter(ReadonlyBytes filter_bytes, SkRect const& local_bounds)
{
    StringBuilder primitives;
    u32 next_result = 1;
    Function<Optional<String>(u64)> uri_of_image = [this](u64 id) { return image_uri(id); };
    auto result = SvgFilterWriter { filter_bytes, primitives, uri_of_image, next_result }.write_graph("SourceGraphic"_string);
    if (result.is_error()) {
        dbgln("SVG: Leaving out a filter: {}", result.error());
        return {};
    }
    if (primitives.is_empty())
        return {};
    // Without this, a filter shows its last primitive, which is not always its result.
    primitives.appendff("<feOffset in=\"{}\" dx=\"0\" dy=\"0\"/>", result.value());
    // A shadow or a blur of what lies outside of the clip reaches into it.
    return define_filter_of(primitives.string_view(), local_bounds.makeOutset(max(256.f, local_bounds.width() / 4), max(256.f, local_bounds.height() / 4)));
}

void SvgPainter::push_layer(ReplayLayer const& layer)
{
    push_frame();
    StringBuilder attributes;
    StringBuilder inside;
    size_t groups_to_close = 0;
    auto enclose = [&](String const& opening) {
        auto enclosed = MUST(inside.to_string());
        inside.clear();
        inside.append(opening);
        inside.append(enclosed);
        ++groups_to_close;
    };
    auto add_filter = [&](String const& id, SkMatrix const& to_device, SkMatrix const& from_device) {
        inside.append("<g"sv);
        append_transform(inside, to_device);
        inside.appendff(" filter=\"url(#{})\">", id);
        ++groups_to_close;
        if (to_device.isIdentity())
            return;
        inside.append("<g"sv);
        append_transform(inside, from_device);
        inside.append('>');
        ++groups_to_close;
    };

    auto to_device = matrix();
    SkMatrix from_device;
    if (!to_device.hasPerspective() && to_device.invert(&from_device)) {
        auto local_bounds = from_device.mapRect(frame().clip_bounds);
        if (layer.shadow_color.has_value()) {
            auto const& color = *layer.shadow_color;
            auto primitives = MUST(String::formatted("<feGaussianBlur in=\"SourceAlpha\" stdDeviation=\"{}\"/><feOffset dx=\"{}\" dy=\"{}\" result=\"s\"/><feFlood flood-color=\"{}\" flood-opacity=\"{}\"/><feComposite in2=\"s\" operator=\"in\"/>",
                number(max(0.f, layer.shadow_sigma)), number(layer.shadow_offset.x()), number(layer.shadow_offset.y()), hex_color(color), number(color.alpha() / 255.f, 4)));
            auto reach = (3 * max(0.f, layer.shadow_sigma)) + 1;
            auto bounds = local_bounds;
            bounds.join(local_bounds.makeOffset(-layer.shadow_offset.x(), -layer.shadow_offset.y()));
            add_filter(define_filter_of(primitives, bounds.makeOutset(reach, reach)), to_device, from_device);
        } else if (layer.filter_bytes_size) {
            if (auto id = define_filter({ layer.filter_bytes, layer.filter_bytes_size }, local_bounds); id.has_value())
                add_filter(*id, to_device, from_device);
        }
    }
    auto leaves_luminance_as_alpha = layer.color_filter == LayerColorFilter::LuminanceToAlpha;
    if (layer.color_filter == LayerColorFilter::ForceDarkImage) {
        // Lightness is turned around, and hues that turned with it are turned back.
        enclose(MUST(String::formatted("<g filter=\"url(#{})\">", define_filter_of("<feColorMatrix type=\"matrix\" values=\"-1 0 0 0 1 0 -1 0 0 1 0 0 -1 0 1 0 0 0 1 0\"/><feColorMatrix type=\"hueRotate\" values=\"180\"/>"sv, frame().clip_bounds.makeOutset(1, 1)))));
    } else if (leaves_luminance_as_alpha && layer.blend_mode != Operator::DestinationIn) {
        leaves_luminance_as_alpha = false;
        enclose(MUST(String::formatted("<g filter=\"url(#{})\">", define_filter_of("<feColorMatrix type=\"matrix\" values=\"0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0.2126 0.7152 0.0722 0 0\"/>"sv, frame().clip_bounds.makeOutset(1, 1)))));
    }
    if (layer.opacity < 1) {
        attributes.appendff("<g opacity=\"{}\">", number(layer.opacity, 4));
        ++groups_to_close;
    }
    attributes.append(inside.string_view());
    frame().layer = Layer {
        .opening = MUST(attributes.to_string()),
        .groups_to_close = groups_to_close,
        .mode = layer.blend_mode,
        .leaves_luminance_as_alpha = leaves_luminance_as_alpha,
    };
}

bool SvgPainter::shows(SkRect const& device_bounds) const
{
    // The bounds of a line have no area.
    return !m_target.m_is_too_large && SkRect::Intersects(device_bounds.makeOutset(1, 1), frame().clip_bounds);
}

void SvgPainter::paint_with_skia(SkRect device_bounds, Operator mode, Function<void(FfiRasterPainter&)> const& paint)
{
    if (!device_bounds.intersect(frame().clip_bounds))
        return;
    auto bounds = device_bounds.makeOutset(1, 1).roundOut();
    if (bounds.width() > MAXIMUM_IMAGE_DIMENSION || bounds.height() > MAXIMUM_IMAGE_DIMENSION)
        return;
    // The image is seen larger than the page, so it is painted at twice its size unless that would make it a large one.
    auto area = static_cast<size_t>(bounds.width()) * static_cast<size_t>(bounds.height());
    auto scale = area <= 1 * MiB && max(bounds.width(), bounds.height()) * 2 <= MAXIMUM_IMAGE_DIMENSION ? 2 : 1;
    area *= static_cast<size_t>(scale) * static_cast<size_t>(scale);
    if (m_target.m_pixels_painted_by_skia + area > MAXIMUM_PIXELS_PAINTED_BY_SKIA)
        return;
    m_target.m_pixels_painted_by_skia += area;
    auto bitmap_or_error = Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, Gfx::AlphaType::Premultiplied, { bounds.width() * scale, bounds.height() * scale });
    if (bitmap_or_error.is_error())
        return;
    auto bitmap = bitmap_or_error.release_value();
    {
        auto surface = Gfx::PaintingSurface::wrap_bitmap(*bitmap);
        auto to_bitmap = SkM44::Scale(scale, scale).preTranslate(-bounds.x(), -bounds.y()).preConcat(frame().matrix);
        SkiaPainter painter { *surface, { .matrix = to_float_matrix(to_bitmap), .clip_bounds = bitmap->rect(), .allows_lcd_text = false }, m_resources, { .draws_text_unhinted_and_uncached = true } };
        auto raster_painter = painter.raster_painter();
        paint(raster_painter);
    }
    auto size = bitmap->size();
    auto image = Gfx::sk_image_adopting_bitmap(move(bitmap), {});
    if (!image)
        return;
    composite(mode, false, placed_picture(picture_of(image, Gfx::ScalingMode::Bilinear), size, SkRect::MakeIWH(size.width(), size.height()), SkRect::Make(bounds)));
}

void SvgPainter::append_stops(StringBuilder& builder, RustFFI::Gradient const& gradient)
{
    auto append_stop = [&](float offset, Color color) {
        builder.appendff("<stop offset=\"{}\" stop-color=\"{}\"", number(offset, 5), hex_color(color));
        if (color.alpha() < 255)
            builder.appendff(" stop-opacity=\"{}\"", number(color.alpha() / 255.f, 4));
        builder.append("/>"sv);
    };
    auto count = min(gradient.colors.size(), gradient.positions.size());
    auto const& method = gradient.interpolation_method;
    // SVG interpolates in sRGB, from colors that their alpha has not multiplied.
    auto is_srgb = method.type == Gfx::GradientInterpolationMethod::Type::Rectangular && method.rectangular_color_space == Gfx::RectangularColorSpace::Srgb;
    auto is_translucent = any_of(gradient.colors, [](auto const& color) { return color.alpha() < 255; });
    if (count < 2 || (!gradient.converts_linear_rgb_to_srgb && (!gradient.interpolates_with_method || (is_srgb && !is_translucent)))) {
        for (size_t i = 0; i < count; ++i)
            append_stop(gradient.positions[i], gradient.colors[i]);
        return;
    }

    // Any other gradient gets the stops in between from the one that Skia paints.
    static constexpr int STEPS = 16;
    auto bitmap = MUST(Gfx::Bitmap::create(Gfx::BitmapFormat::BGRA8888, Gfx::AlphaType::Unpremultiplied, { STEPS + 1, 1 }));
    auto surface = Gfx::PaintingSurface::wrap_bitmap(*bitmap);
    for (size_t i = 0; i + 1 < count; ++i) {
        auto from = gradient.positions[i];
        auto to = gradient.positions[i + 1];
        if (to <= from || (gradient.colors[i] == gradient.colors[i + 1] && !gradient.converts_linear_rgb_to_srgb)) {
            append_stop(from, gradient.colors[i]);
            append_stop(to, gradient.colors[i + 1]);
            continue;
        }
        Array const colors { gradient.colors[i], gradient.colors[i + 1] };
        Array const positions { 0.f, 1.f };
        FfiPaint paint {};
        paint.source_kind = RustFFI::PaintSourceKind::Gradient;
        paint.gradient = gradient;
        paint.gradient.kind = RustFFI::GradientKind::Linear;
        paint.gradient.start_point = { 0.5f, 0 };
        paint.gradient.end_point = { STEPS + 0.5f, 0 };
        paint.gradient.transform = {};
        paint.gradient.colors = colors;
        paint.gradient.positions = positions;
        paint.gradient.spread_method = DisplayListGradientSpreadMethod::Pad;
        paint.gradient.dithered = false;
        paint.opacity = 1;
        paint.compositing_and_blending_operator = Operator::Copy;
        FfiShape shape {};
        shape.kind = RustFFI::ShapeKind::Rect;
        shape.rect = { 0, 0, STEPS + 1, 1 };
        {
            SkiaPainter painter { *surface, { .matrix = Gfx::FloatMatrix4x4::identity(), .clip_bounds = bitmap->rect(), .allows_lcd_text = false }, m_resources, {} };
            auto raster_painter = painter.raster_painter();
            raster_painter.fill(raster_painter.context, &shape, &paint);
        }
        for (int step = 0; step <= STEPS; ++step)
            append_stop(from + ((to - from) * static_cast<float>(step) / STEPS), bitmap->get_pixel(step, 0));
    }
}

Optional<String> SvgPainter::define_gradient(RustFFI::Gradient const& gradient)
{
    StringBuilder definition;
    definition.append(" gradientUnits=\"userSpaceOnUse\""sv);
    auto start = gradient.start_point;
    auto end = gradient.end_point;
    StringView tag;
    switch (gradient.kind) {
    case RustFFI::GradientKind::Linear:
        tag = "linearGradient"sv;
        definition.appendff(" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"", number(start.x()), number(start.y()), number(end.x()), number(end.y()));
        break;
    case RustFFI::GradientKind::TwoCircleRadial:
        // SVG has the gradient run outwards from a circle inside the other one.
        if (gradient.end_radius <= gradient.start_radius || hypotf(start.x() - end.x(), start.y() - end.y()) > gradient.end_radius - gradient.start_radius)
            return {};
        tag = "radialGradient"sv;
        definition.appendff(" cx=\"{}\" cy=\"{}\" r=\"{}\" fx=\"{}\" fy=\"{}\"", number(end.x()), number(end.y()), number(gradient.end_radius), number(start.x()), number(start.y()));
        if (gradient.start_radius > 0)
            definition.appendff(" fr=\"{}\"", number(gradient.start_radius));
        break;
    case RustFFI::GradientKind::Sweep:
        return {};
    }
    if (gradient.transform.has_value())
        append_transform(definition, Gfx::to_skia_matrix(*gradient.transform), "gradientTransform"sv);
    if (gradient.spread_method == DisplayListGradientSpreadMethod::Reflect)
        definition.append(" spreadMethod=\"reflect\""sv);
    else if (gradient.spread_method == DisplayListGradientSpreadMethod::Repeat)
        definition.append(" spreadMethod=\"repeat\""sv);
    definition.append('>');
    append_stops(definition, gradient);
    definition.appendff("</{}>", tag);
    return m_target.define(tag, definition.string_view());
}

String SvgPainter::picture_of(sk_sp<SkImage> const& image, Gfx::ScalingMode scaling_mode)
{
    auto id = m_target.define_image(image);
    return MUST(String::formatted("<use href=\"#{}\"{}/>", id, scaling_mode == Gfx::ScalingMode::NearestNeighbor ? " style=\"image-rendering:pixelated\""sv : ""sv));
}

String SvgPainter::placed_picture(StringView picture, Gfx::IntSize picture_size, SkRect const& source_rect, SkRect const& destination_rect)
{
    StringBuilder builder;
    if (source_rect == SkRect::MakeIWH(picture_size.width(), picture_size.height())) {
        builder.append("<g"sv);
        append_transform(builder, SkMatrix::RectToRectOrIdentity(source_rect, destination_rect));
        builder.appendff(">{}</g>", picture);
        return MUST(builder.to_string());
    }
    // An <svg> shows nothing outside of its view box.
    builder.append("<svg"sv);
    append_rect(builder, destination_rect);
    builder.appendff(" viewBox=\"{} {} {} {}\" preserveAspectRatio=\"none\">{}</svg>", number(source_rect.x()), number(source_rect.y()), number(source_rect.width()), number(source_rect.height()), picture);
    return MUST(builder.to_string());
}

Optional<String> SvgPainter::define_pattern(RustFFI::ImagePattern const& pattern, Gfx::IntSize picture_size, StringView picture, SkRect const& local_bounds)
{
    auto source_rect = pattern.source_rect.value_or(Gfx::FloatRect { {}, picture_size.to_type<float>() });
    auto tile_rect = pattern.tiles_at_picture_size ? source_rect : pattern.tile_rect;
    auto tile_step = pattern.tiles_at_picture_size ? source_rect.size() : pattern.tile_step;
    if (source_rect.is_empty() || tile_rect.is_empty() || tile_step.is_empty())
        return {};
    auto transform = pattern.transform.has_value() ? Gfx::to_skia_matrix(*pattern.transform) : SkMatrix {};
    SkMatrix to_pattern;
    if (!transform.invert(&to_pattern))
        return {};
    // Along an axis that it does not repeat on, one tile spans all that is painted.
    auto painted = to_pattern.mapRect(local_bounds);
    auto cell = SkRect::MakeXYWH(tile_rect.x(), tile_rect.y(), tile_step.width(), tile_step.height());
    if (!pattern.repeat.x) {
        cell.fLeft = min(cell.fLeft, painted.fLeft - 1);
        cell.fRight = max(tile_rect.right(), painted.fRight) + 1;
    }
    if (!pattern.repeat.y) {
        cell.fTop = min(cell.fTop, painted.fTop - 1);
        cell.fBottom = max(tile_rect.bottom(), painted.fBottom) + 1;
    }
    StringBuilder definition;
    definition.append(" patternUnits=\"userSpaceOnUse\""sv);
    append_rect(definition, cell);
    append_transform(definition, transform, "patternTransform"sv);
    auto placed = Gfx::to_skia_rect(tile_rect).makeOffset(-cell.x(), -cell.y());
    // The contents of a pattern start at the corner of its cell once a view box is given, whichever cell that is.
    definition.appendff(" viewBox=\"0 0 {} {}\" preserveAspectRatio=\"none\">{}</pattern>", number(cell.width()), number(cell.height()),
        placed_picture(picture, picture_size, Gfx::to_skia_rect(source_rect), placed));
    return m_target.define("pattern"sv, definition.string_view());
}

Optional<SvgPainter::PaintServer> SvgPainter::define_paint(FfiPaint const& paint, SkRect const& local_bounds, StringView attribute)
{
    StringBuilder attributes;
    auto opacity = paint.opacity;
    Optional<String> server;
    switch (paint.source_kind) {
    case RustFFI::PaintSourceKind::Color:
        attributes.appendff(" {}=\"{}\"", attribute, hex_color(paint.color));
        opacity *= paint.color.alpha() / 255.f;
        break;
    case RustFFI::PaintSourceKind::Gradient:
        server = define_gradient(paint.gradient);
        break;
    case RustFFI::PaintSourceKind::ImageFramePattern: {
        auto const* registered_frame = m_resources.image_frame(paint.image_frame_id);
        if (!registered_frame || (paint.pattern.apply_force_dark && registered_frame->should_force_dark(paint.pattern.force_dark_as_fill)))
            return {};
        auto image = m_resources.image_of_image_frame(*registered_frame, paint.image_frame_id);
        if (!image)
            return {};
        server = define_pattern(paint.pattern, { image->width(), image->height() }, picture_of(image, paint.pattern.scaling_mode), local_bounds);
        break;
    }
    case RustFFI::PaintSourceKind::RasterPattern: {
        auto const& raster = *static_cast<MarkupRaster const*>(paint.raster);
        server = define_pattern(paint.pattern, raster.size, raster.markup, local_bounds);
        break;
    }
    }
    if (server.has_value())
        attributes.appendff(" {}=\"url(#{})\"", attribute, *server);
    else if (paint.source_kind != RustFFI::PaintSourceKind::Color)
        return {};
    if (opacity < 1)
        attributes.appendff(" {}-opacity=\"{}\"", attribute, number(opacity, 4));
    return PaintServer { MUST(attributes.to_string()), server.has_value() };
}

void SvgPainter::draw(FfiPaint const& paint, SkRect const& local_bounds, Function<Optional<String>(FfiPaint const&)> const& markup_painted_with)
{
    auto markup = markup_painted_with(paint);
    if (!markup.has_value())
        return;
    auto mode = paint.compositing_and_blending_operator;
    StringBuilder painted;
    if (paint.isolated_backdrop_color.has_value()) {
        FfiPaint backdrop {};
        backdrop.source_kind = RustFFI::PaintSourceKind::Color;
        backdrop.color = *paint.isolated_backdrop_color;
        backdrop.opacity = 1;
        backdrop.anti_aliased = paint.anti_aliased;
        auto css_mode = css_blend_mode(mode);
        painted.append("<g style=\"isolation:isolate\">"sv);
        painted.append(markup_painted_with(backdrop).value_or({}));
        painted.appendff("<g{}>{}</g></g>", css_mode.is_empty() ? ""_string : MUST(String::formatted(" style=\"mix-blend-mode:{}\"", css_mode)), *markup);
        mode = Operator::Normal;
    } else {
        painted.append(*markup);
    }

    auto wrap = [&](StringView attributes) {
        auto inner = MUST(painted.to_string());
        painted.clear();
        painted.appendff("<g{}>{}</g>", attributes, inner);
    };
    if (paint.blur_sigma > 0 && !paint.blur_ignores_matrix) {
        auto reach = (3 * paint.blur_sigma) + 1;
        auto id = define_filter_of(MUST(String::formatted("<feGaussianBlur stdDeviation=\"{}\"/>", number(paint.blur_sigma))), local_bounds.makeOutset(reach, reach));
        wrap(MUST(String::formatted(" filter=\"url(#{})\"", id)));
    }
    if (!paint.filter_bytes.is_empty()) {
        if (auto id = define_filter(paint.filter_bytes, local_bounds); id.has_value())
            wrap(MUST(String::formatted(" filter=\"url(#{})\"", *id)));
    }
    if (auto to_device = matrix(); !to_device.isIdentity()) {
        StringBuilder transform;
        append_transform(transform, to_device);
        wrap(transform.string_view());
    }
    if (paint.blur_sigma > 0 && paint.blur_ignores_matrix) {
        auto reach = (3 * paint.blur_sigma) + 1;
        auto id = define_filter_of(MUST(String::formatted("<feGaussianBlur stdDeviation=\"{}\"/>", number(paint.blur_sigma))), matrix().mapRect(local_bounds).makeOutset(reach, reach));
        wrap(MUST(String::formatted(" filter=\"url(#{})\"", id)));
    }
    composite(mode, false, painted.string_view());
}

void SvgPainter::draw_shape(FfiShape const& shape, FfiPaint const& paint, RustFFI::Stroke const* stroke)
{
    auto to_device = matrix();
    SkPath path;
    if (shape.kind == RustFFI::ShapeKind::EverythingInsideClip) {
        SkMatrix from_device;
        if (!to_device.invert(&from_device))
            return;
        path = SkPath::Rect(frame().clip_bounds).makeTransform(from_device);
    } else {
        path = path_of(shape);
    }
    if (path.isEmpty())
        return;

    auto local_bounds = path.getBounds();
    if (stroke) {
        auto reach = stroke->thickness * max(0.5f, stroke->join_style == Gfx::JoinStyle::Miter ? stroke->miter_limit / 2 : 1.f);
        local_bounds.outset(reach, reach);
    }
    auto device_bounds = to_device.mapRect(local_bounds);
    if (paint.blur_sigma > 0) {
        auto reach = 3 * (paint.blur_ignores_matrix || to_device.hasPerspective() ? paint.blur_sigma : to_device.mapRadius(paint.blur_sigma));
        device_bounds.outset(reach, reach);
    }
    if (!shows(device_bounds) && paint.filter_bytes.is_empty() && css_blend_mode(paint.compositing_and_blending_operator).is_empty() && draws_over(paint.compositing_and_blending_operator))
        return;

    auto attribute = stroke ? "stroke"sv : "fill"sv;
    auto painted_by_skia = [&] {
        // The tile of a pattern is markup here, which Skia cannot draw.
        if (paint.source_kind == RustFFI::PaintSourceKind::RasterPattern)
            return;
        auto paint_over = paint;
        if (!paint.isolated_backdrop_color.has_value())
            paint_over.compositing_and_blending_operator = Operator::Normal;
        paint_with_skia(device_bounds, paint.isolated_backdrop_color.has_value() ? Operator::Normal : paint.compositing_and_blending_operator, [&](FfiRasterPainter& skia) {
            if (stroke)
                skia.stroke(skia.context, &shape, stroke, &paint_over);
            else
                skia.fill(skia.context, &shape, &paint_over);
        });
    };
    if (to_device.hasPerspective()) {
        auto is_plain = paint.source_kind == RustFFI::PaintSourceKind::Color && !stroke && paint.blur_sigma <= 0 && paint.filter_bytes.is_empty() && !paint.isolated_backdrop_color.has_value();
        if (!is_plain) {
            painted_by_skia();
            return;
        }
        path = path.makeTransform(to_device);
        push_frame();
        frame().matrix = {};
    }
    ScopeGuard pop_flattened = [&] {
        if (to_device.hasPerspective())
            pop();
    };

    // Whether the paint can be written is known before anything is drawn with it.
    auto server = define_paint(paint, local_bounds, attribute);
    if (!server.has_value()) {
        painted_by_skia();
        return;
    }
    draw(paint, local_bounds, [&](FfiPaint const& painted_with) -> Optional<String> {
        auto painted = &painted_with == &paint ? server : define_paint(painted_with, local_bounds, attribute);
        if (!painted.has_value())
            return {};
        StringBuilder element;
        SkRect rect;
        SkRRect rounded_rect;
        if (path.isRect(&rect) && !fills_even_odd(path)) {
            element.append("<rect"sv);
            append_rect(element, rect);
        } else if (path.isOval(&rect)) {
            element.appendff("<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\"", number(rect.centerX()), number(rect.centerY()), number(rect.width() / 2), number(rect.height() / 2));
        } else if (path.isRRect(&rounded_rect) && rounded_rect.isSimple()) {
            element.append("<rect"sv);
            append_rect(element, rounded_rect.rect());
            auto radii = rounded_rect.getSimpleRadii();
            element.appendff(" rx=\"{}\" ry=\"{}\"", number(radii.x()), number(radii.y()));
        } else {
            element.append("<path d=\""sv);
            append_path_data(element, path);
            element.append('"');
            if (!stroke && fills_even_odd(path))
                element.append(" fill-rule=\"evenodd\""sv);
        }
        element.append(painted->attributes);
        if (stroke) {
            element.appendff(" fill=\"none\" stroke-width=\"{}\"", number(stroke->thickness));
            if (stroke->cap_style != Gfx::CapStyle::Butt)
                element.appendff(" stroke-linecap=\"{}\"", stroke->cap_style == Gfx::CapStyle::Round ? "round"sv : "square"sv);
            if (stroke->join_style != Gfx::JoinStyle::Miter)
                element.appendff(" stroke-linejoin=\"{}\"", stroke->join_style == Gfx::JoinStyle::Round ? "round"sv : "bevel"sv);
            else
                element.appendff(" stroke-miterlimit=\"{}\"", number(max(1.f, stroke->miter_limit)));
            if (!stroke->dash_array.is_empty()) {
                element.append(" stroke-dasharray=\""sv);
                for (size_t i = 0; i < stroke->dash_array.size(); ++i)
                    element.appendff("{}{}", i == 0 ? ""sv : " "sv, number(stroke->dash_array[i]));
                element.appendff("\" stroke-dashoffset=\"{}\"", number(stroke->dash_offset));
            }
        }
        if (!paint.anti_aliased)
            element.append(" shape-rendering=\"crispEdges\""sv);
        element.append("/>"sv);
        return MUST(element.to_string());
    });
}

static bool has_glyphs_in_color(SkTypeface const& typeface)
{
    for (auto tag : { SkSetFourByteTag('C', 'O', 'L', 'R'), SkSetFourByteTag('C', 'B', 'D', 'T'), SkSetFourByteTag('s', 'b', 'i', 'x'), SkSetFourByteTag('S', 'V', 'G', ' ') }) {
        if (typeface.getTableSize(tag) > 0)
            return true;
    }
    return false;
}

void SvgPainter::draw_glyph_run(RustFFI::GlyphRunDraw const& draw, FfiPaint const& paint)
{
    auto const* font = m_resources.font(draw.font_id);
    if (draw.glyphs.is_empty() || !font || font->is_invisible())
        return;
    auto skia_font = Compositor::skia_font(*font, draw.scale);
    if (!skia_font.has_value())
        return;
    skia_font->setHinting(SkFontHinting::kNone);
    skia_font->setForceAutoHinting(false);
    skia_font->setBaselineSnap(false);
    skia_font->setScaleX(skia_font->getScaleX() * draw.horizontal_scale);

    auto ascent = font->pixel_metrics().ascent;
    auto position_of = [&](DisplayListGlyph const& glyph) {
        return SkPoint {
            draw.baseline_start.x() + (glyph.position.x() * draw.horizontal_scale * draw.scale),
            draw.baseline_start.y() + ((glyph.position.y() + ascent) * draw.scale)
        };
    };
    auto local_bounds = SkRect::MakeEmpty();
    for (auto const& glyph : draw.glyphs)
        local_bounds.join(skia_font->getBounds(static_cast<SkGlyphID>(glyph.glyph_id), nullptr).makeOffset(position_of(glyph)));
    if (local_bounds.isEmpty())
        return;
    // The outline of a glyph can reach a little past the bounds that its font says it has.
    auto reach = (max(0.f, draw.stroke_width) * 2) + (skia_font->getSize() / 8) + 1;
    local_bounds.outset(reach, reach);

    auto to_device = matrix();
    auto device_bounds = to_device.mapRect(local_bounds);
    if (paint.blur_sigma > 0) {
        auto blur_reach = 3 * (paint.blur_ignores_matrix || to_device.hasPerspective() ? paint.blur_sigma : to_device.mapRadius(paint.blur_sigma));
        device_bounds.outset(blur_reach, blur_reach);
    }
    if (!shows(device_bounds))
        return;

    auto painted_by_skia = [&] {
        if (paint.source_kind == RustFFI::PaintSourceKind::RasterPattern)
            return;
        auto paint_over = paint;
        paint_over.compositing_and_blending_operator = Operator::Normal;
        paint_with_skia(device_bounds, paint.compositing_and_blending_operator, [&](FfiRasterPainter& skia) { skia.draw_glyph_run(skia.context, &draw, &paint_over); });
    };
    // The glyphs are drawn as shapes, as whoever opens the document may not have the font. The text goes over them unseen,
    // to be selected and searched for.
    ScopeGuard write_text = [&] {
        if (draw.text.is_empty() || to_device.hasPerspective())
            return;
        auto left = NumericLimits<float>::max();
        auto right = NumericLimits<float>::lowest();
        for (auto const& glyph : draw.glyphs) {
            auto x = position_of(glyph).x();
            left = min(left, x);
            right = max(right, x + skia_font->getWidth(static_cast<SkGlyphID>(glyph.glyph_id)));
        }
        if (!(right > left))
            return;
        StringBuilder element;
        element.appendff("<text x=\"{}\" y=\"{}\" font-size=\"{}\" textLength=\"{}\" lengthAdjust=\"spacingAndGlyphs\" fill-opacity=\"0\" xml:space=\"preserve\"",
            number(left), number(position_of(draw.glyphs[0]).y()), number(skia_font->getSize()), number(right - left));
        append_transform(element, to_device);
        element.append('>');
        append_text(element, StringView { draw.text });
        element.append("</text>"sv);
        append(element.string_view());
    };

    auto const* typeface = skia_font->getTypeface();
    if (to_device.hasPerspective() || !typeface || has_glyphs_in_color(*typeface)) {
        painted_by_skia();
        return;
    }
    auto attribute = draw.stroke_width > 0 ? "stroke"sv : "fill"sv;
    auto server = define_paint(paint, local_bounds, attribute);
    if (!server.has_value()) {
        painted_by_skia();
        return;
    }
    this->draw(paint, local_bounds, [&](FfiPaint const& painted_with) -> Optional<String> {
        auto painted = &painted_with == &paint ? server : define_paint(painted_with, local_bounds, attribute);
        if (!painted.has_value())
            return {};
        StringBuilder element;
        element.appendff("<g{}", painted->attributes);
        if (draw.stroke_width > 0)
            element.appendff(" fill=\"none\" stroke-width=\"{}\" stroke-miterlimit=\"4\"", number(draw.stroke_width));
        element.append('>');
        for (auto const& glyph : draw.glyphs) {
            auto position = position_of(glyph);
            if (painted->is_placed) {
                // A gradient would move along with the glyph that a <use> moves.
                if (auto outline = skia_font->getPath(static_cast<SkGlyphID>(glyph.glyph_id)); outline.has_value() && !outline->isEmpty()) {
                    element.append("<path d=\""sv);
                    append_path_data(element, outline->makeOffset(position.x(), position.y()));
                    element.append("\"/>"sv);
                }
                continue;
            }
            if (auto id = m_target.define_glyph(*font, *skia_font, glyph.glyph_id); id.has_value())
                element.appendff("<use href=\"#{}\" x=\"{}\" y=\"{}\"/>", *id, number(position.x()), number(position.y()));
        }
        element.append("</g>"sv);
        return MUST(element.to_string());
    });
}

void SvgPainter::with_image(RustFFI::FfiImageSource const& source, void (*use_image)(void*, void const*), void* context)
{
    FoundImage found { source };
    switch (source.kind) {
    case RustFFI::ImageSourceKind::ImageFrame:
        if (auto const* registered_frame = m_resources.image_frame(source.image_frame.id)) {
            found.image = m_resources.image_of_image_frame(*registered_frame, source.image_frame.id);
            found.is_forced_dark = source.image_frame.apply_force_dark && registered_frame->should_force_dark(source.image_frame.force_dark_as_fill);
        }
        break;
    case RustFFI::ImageSourceKind::Canvas:
        found.image = m_resources.image_of_canvas(source.canvas_id);
        break;
    case RustFFI::ImageSourceKind::VideoSink:
        found.image = m_resources.image_of_current_video_frame(source.video_sink_handle, found.visible_size);
        break;
    case RustFFI::ImageSourceKind::HeldVideoFrame:
        found.image = m_resources.image_of_held_video_frame(source.video_sink_handle, source.generation, found.visible_size);
        break;
    case RustFFI::ImageSourceKind::Surface: {
        auto& surface = *static_cast<Gfx::PaintingSurface*>(source.surface);
        found.image = surface.sk_image_snapshot<sk_sp<SkImage>>();
        if (auto backend_context = surface.skia_backend_context(); backend_context && found.image)
            found.image = found.image->makeRasterImage(backend_context->sk_context());
        break;
    }
    }
    if (found.image)
        use_image(context, &found);
}

void SvgPainter::draw_image(FoundImage const& found, RustFFI::ImageDraw const& draw)
{
    auto device_bounds = matrix().mapRect(Gfx::to_skia_rect(draw.dst_rect));
    if (!shows(device_bounds) || draw.dst_rect.is_empty())
        return;
    if (matrix().hasPerspective() || found.is_forced_dark) {
        auto draw_over = draw;
        if (!draw.isolated_backdrop_color.has_value())
            draw_over.compositing_and_blending_operator = Operator::Normal;
        paint_with_skia(device_bounds, draw.isolated_backdrop_color.has_value() ? Operator::Normal : draw.compositing_and_blending_operator, [&](FfiRasterPainter& skia) {
            struct Use {
                FfiRasterPainter& skia;
                RustFFI::ImageDraw const& draw;
            } use { skia, draw_over };
            skia.with_image(skia.context, &found.source, [](void* context, void const* image) {
                auto& use = *static_cast<Use*>(context);
                use.skia.draw_image(use.skia.context, image, &use.draw); }, &use);
        });
        return;
    }

    Gfx::IntSize size { found.image->width(), found.image->height() };
    auto whole = found.visible_size.is_empty() ? size : Gfx::IntSize { min(found.visible_size.width(), size.width()), min(found.visible_size.height(), size.height()) };
    auto source_rect = draw.src_rect.value_or(Gfx::FloatRect { {}, whole.to_type<float>() });
    auto destination_rect = draw.dst_rect;
    // Nothing of the image lies outside of it, or outside of the picture that a decoder left in it.
    auto shown = source_rect.intersected(Gfx::FloatRect { {}, whole.to_type<float>() });
    if (!isfinite(source_rect.width()) || !isfinite(source_rect.height()) || shown.is_empty())
        return;
    auto scale_x = destination_rect.width() / source_rect.width();
    auto scale_y = destination_rect.height() / source_rect.height();
    destination_rect = { destination_rect.x() + ((shown.x() - source_rect.x()) * scale_x), destination_rect.y() + ((shown.y() - source_rect.y()) * scale_y), shown.width() * scale_x, shown.height() * scale_y };

    auto picture = placed_picture(picture_of(found.image, draw.scaling_mode), size, Gfx::to_skia_rect(shown), Gfx::to_skia_rect(destination_rect));
    FfiPaint paint {};
    paint.opacity = 1;
    paint.anti_aliased = draw.anti_aliased;
    paint.compositing_and_blending_operator = draw.compositing_and_blending_operator;
    paint.isolated_backdrop_color = draw.isolated_backdrop_color;
    paint.filter_bytes = draw.filter_bytes;
    this->draw(paint, Gfx::to_skia_rect(draw.dst_rect), [&](FfiPaint const& painted_with) -> Optional<String> {
        if (&painted_with != &paint) {
            StringBuilder backdrop;
            backdrop.append("<rect"sv);
            append_rect(backdrop, Gfx::to_skia_rect(destination_rect));
            backdrop.append(define_paint(painted_with, Gfx::to_skia_rect(destination_rect), "fill"sv)->attributes);
            backdrop.append("/>"sv);
            return MUST(backdrop.to_string());
        }
        if (draw.opacity >= 1)
            return picture;
        return MUST(String::formatted("<g opacity=\"{}\">{}</g>", number(draw.opacity, 4), picture));
    });
}

void* SvgPainter::make_raster(Gfx::IntSize size, RustFFI::CanvasAtStart const& canvas_at_start, void (*paint)(void*, FfiRasterPainter*), void* context)
{
    StringBuilder markup;
    {
        SvgPainter painter { m_target, canvas_at_start, m_resources, &markup };
        auto raster_painter = painter.raster_painter();
        paint(context, &raster_painter);
    }
    return new MarkupRaster { size, MUST(markup.to_string()) };
}

void SvgPainter::draw_raster(MarkupRaster const& raster, RustFFI::RasterDraw const& draw)
{
    if (raster.markup.is_empty() || !shows(matrix().mapRect(Gfx::to_skia_rect(draw.destination_rect))))
        return;
    StringBuilder element;
    element.append("<g"sv);
    append_transform(element, matrix());
    element.append('>');
    element.append(placed_picture(raster.markup, raster.size, Gfx::to_skia_rect(draw.source_rect), Gfx::to_skia_rect(draw.destination_rect)));
    element.append("</g>"sv);
    append(element.string_view());
}

SvgTarget::SvgTarget(Gfx::IntSize size, float device_pixels_per_unit)
    : m_size(size)
    , m_device_pixels_per_unit(isfinite(device_pixels_per_unit) ? clamp(device_pixels_per_unit, 0.1f, 32.f) : 1.f)
{
}

SvgTarget::~SvgTarget() = default;

FfiRasterPainter SvgTarget::make_painter(Gfx::PaintingSurface&, RustFFI::CanvasAtStart const& canvas_at_start, PainterResources const& resources)
{
    auto painter = make<SvgPainter>(*this, canvas_at_start, resources);
    auto raster_painter = painter->raster_painter();
    (void)painter.leak_ptr();
    return raster_painter;
}

void SvgTarget::clear(RustFFI::CanvasAtStart const& canvas_at_start, Color color)
{
    StringBuilder element;
    element.append("<rect"sv);
    append_rect(element, Gfx::to_skia_rect(canvas_at_start.clip_bounds));
    element.appendff(" fill=\"{}\"", hex_color(color));
    if (color.alpha() < 255)
        element.appendff(" fill-opacity=\"{}\"", number(color.alpha() / 255.f, 4));
    element.append("/>"sv);
    if (!m_painters.is_empty())
        m_painters.last()->append(element.string_view());
    else if (has_room_for(element.length()))
        m_body.append(element.string_view());
}

// NB: What is written into a group is written again as the group closes, so this counts more than the document holds.
//     It bounds the work that a page can make of its nesting as well.
bool SvgTarget::has_room_for(size_t bytes)
{
    if (m_is_too_large || bytes > (MAXIMUM_DOCUMENT_BYTES * 8) - m_bytes_written) {
        m_is_too_large = true;
        return false;
    }
    m_bytes_written += bytes;
    return true;
}

String SvgTarget::define(StringView tag, StringView rest)
{
    static constexpr size_t LONGEST_TO_FIND_AGAIN = 4 * KiB;
    auto key = rest.length() <= LONGEST_TO_FIND_AGAIN ? MUST(String::formatted("{}{}", tag, rest)) : String {};
    if (!key.is_empty()) {
        if (auto id = m_ids_by_definition.get(key); id.has_value())
            return *id;
    }
    auto id = MUST(String::formatted("d{}", m_next_id++));
    if (has_room_for(rest.length()))
        m_definitions.appendff("<{} id=\"{}\"{}\n", tag, id, rest);
    if (!key.is_empty())
        m_ids_by_definition.set(move(key), id);
    return id;
}

String SvgTarget::define_image(sk_sp<SkImage> image)
{
    return m_image_ids.ensure(image->uniqueID(), [&] {
        auto id = MUST(String::formatted("i{}", m_next_id++));
        m_images.append({ id, move(image) });
        return id;
    });
}

Optional<String> SvgTarget::define_glyph(Gfx::Font const& font, SkFont const& skia_font, u32 glyph_id)
{
    GlyphKey key { font.id(), bit_cast<u32>(skia_font.getSize()), bit_cast<u32>(skia_font.getScaleX()), glyph_id };
    return m_glyph_ids.ensure(key, [&]() -> Optional<String> {
        auto outline = skia_font.getPath(static_cast<SkGlyphID>(glyph_id));
        if (!outline.has_value() || outline->isEmpty())
            return {};
        StringBuilder data;
        append_path_data(data, *outline);
        auto id = MUST(String::formatted("g{}", m_next_id++));
        if (has_room_for(data.length()))
            m_definitions.appendff("<path id=\"{}\" d=\"{}\"/>\n", id, data.string_view());
        return id;
    });
}

VectorTarget::Writer SvgTarget::finish()
{
    VERIFY(m_painters.is_empty());
    return [is_too_large = m_is_too_large, size = m_size, device_pixels_per_unit = m_device_pixels_per_unit, definitions = move(m_definitions), body = move(m_body), images = move(m_images)]() mutable -> ErrorOr<Core::AnonymousBuffer> {
        if (is_too_large)
            return Error::from_string_literal("The page is too large for an SVG");
        StringBuilder document;
        document.appendff("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\">\n<defs>\n",
            number(size.width() / device_pixels_per_unit), number(size.height() / device_pixels_per_unit), size.width(), size.height());
        for (auto& [id, image] : images) {
            document.appendff("<image id=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"{}\"/>\n", id, image->width(), image->height(), TRY(data_uri_of(*image)));
            image = nullptr;
            if (document.length() > MAXIMUM_DOCUMENT_BYTES)
                return Error::from_string_literal("The images of the page are too large for an SVG");
        }
        document.append(definitions.string_view());
        document.append("</defs>\n"sv);
        document.append(body.string_view());
        document.append("\n</svg>\n"sv);
        if (document.length() > MAXIMUM_DOCUMENT_BYTES)
            return Error::from_string_literal("The page is too large for an SVG");
        return buffer_holding(document.string_view().bytes());
    };
}

}

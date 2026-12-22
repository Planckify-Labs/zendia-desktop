/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

#pragma once

#include <AK/HashMap.h>
#include <AK/String.h>
#include <AK/StringBuilder.h>
#include <Compositor/VectorScreenshot.h>
#include <core/SkFont.h>
#include <core/SkImage.h>

namespace Compositor {

class SvgPainter;

// Zendia: writes what is painted into it as an SVG document. Text is written as the outlines of its glyphs, each of them
// once. What SVG has nothing for, such as a conic gradient or a color glyph, is painted by Skia into an image.
class SvgTarget final : public VectorTarget {
public:
    SvgTarget(Gfx::IntSize, float device_pixels_per_unit);
    ~SvgTarget() override;

    void clear(Compositing::RustFFI::CanvasAtStart const&, Gfx::Color) override;
    Writer finish() override;

private:
    friend class SvgPainter;

    Compositing::RustFFI::FfiRasterPainter make_painter(Gfx::PaintingSurface&, Compositing::RustFFI::CanvasAtStart const&, PainterResources const&) override;

    // The document is given up when it would grow past what a viewer opens. What is painted after that is dropped.
    bool has_room_for(size_t bytes);
    // The id of a definition, which is one that was made before if it says the same. `rest` is what follows the id.
    String define(StringView tag, StringView rest);
    // The id of an <image> of the size of the image, which is encoded as the document is written.
    String define_image(sk_sp<SkImage>);
    Optional<String> define_glyph(Gfx::Font const&, SkFont const&, u32 glyph_id);

    struct GlyphKey {
        u64 font_id { 0 };
        u32 scale_bits { 0 };
        u32 horizontal_scale_bits { 0 };
        u32 glyph_id { 0 };

        bool operator==(GlyphKey const&) const = default;
    };
    struct GlyphKeyTraits : public Traits<GlyphKey> {
        static unsigned hash(GlyphKey const& key)
        {
            return pair_int_hash(pair_int_hash(u64_hash(key.font_id), key.glyph_id), pair_int_hash(key.scale_bits, key.horizontal_scale_bits));
        }
    };
    struct Image {
        String id;
        sk_sp<SkImage> image;
    };

    Gfx::IntSize m_size;
    float m_device_pixels_per_unit { 1 };
    StringBuilder m_definitions;
    StringBuilder m_body;
    u64 m_next_id { 1 };
    size_t m_bytes_written { 0 };
    size_t m_pixels_painted_by_skia { 0 };
    bool m_is_too_large { false };
    HashMap<String, String> m_ids_by_definition;
    HashMap<GlyphKey, Optional<String>, GlyphKeyTraits> m_glyph_ids;
    HashMap<u32, String> m_image_ids;
    Vector<Image> m_images;
    // The painters that paint now, each inside the one before it.
    Vector<SvgPainter*> m_painters;
};

}

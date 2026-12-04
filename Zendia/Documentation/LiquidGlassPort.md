# Liquid Glass (port of glisse)

Source: https://github.com/0kzh/glisse (MIT, Kelvin Zhang; licence kept at
`UI/Freya/src/ui/liquid_glass/assets/glisse-LICENSE.txt`). The port lives in `UI/Freya/src/ui/liquid_glass/` and is
the seed of the planned **Zendia UI** package: it depends on Freya and Skia only, never on the browser's crates. For
now it is shown only in the gallery, under **Liquid Glass**.

## See it

```sh
cargo build -p zendia --bin zendia-gallery
target/debug/zendia-gallery --section liquid-glass --state overview   # or tab-bar, lens, glass, slider
```

| State | What it rebuilds from glisse's site |
| --- | --- |
| `overview` ("Glass page") | The Introduction: tab bar over Ventura, the six lens sliders, the lens over Sky |
| `tab-bar` | The Tab Bar page example |
| `lens` | The lens and its settings alone |
| `glass` | The Glass page: Regular / Clear / Default cards, "As a lens" (sliders + 360px lens), tints |
| `slider` | The Slider page example (260px, over Ventura) |

Each preview has glisse's backdrop swatches (Ventura, Sonoma, iPadOS 26, Sky, plain). The pictures are glisse's own,
in `UI/Freya/src/gallery/assets/liquid_glass/`. The site's Preview/Code toggle is left out, as asked. Text is set in
Geist, as on the site (OFL, `assets/Geist-OFL.txt`; the gallery registers it with `with_glass_fonts`).

## Using it

```rust
use crate::ui::liquid_glass::{Glass, GlassBackdrop, GlassSlider, GlassTabBar, TabItem, GlassTune, GlassVariant};

// Glass over anything: it frosts and bends whatever was drawn behind it.
Glass::new().width(Size::px(132.0)).corner_radius(24.0).variant(GlassVariant::Regular).interactive(true)
    .padding(16.0).child(label().text("Regular"));

// Glass over a picture draws its whole face from the picture's pixels (glisse's optics), exactly as glisse does.
let backdrop = use_hook(GlassBackdrop::new);
backdrop.set_picture(picture("ventura", include_bytes!("ventura.webp")));
use_provide_glass_backdrop(backdrop.clone());
// ...draw `backdrop_picture(&backdrop)` behind, and lift the glass above it:
rect().layer(Layer::Relative(GLASS_OVER_BACKDROP)).child(GlassTabBar::new(items, Some(tab)).on_change(...));
```

- Colours come from `use_provide_glass_tokens(GlassTokens::DARK | LIGHT)` (glisse's `--lg-*` values); glisse turns a
  stage dark over a picture, and the gallery does too.
- `GlassTune` sets glisse's custom properties: `depth` (`--lg-glass-depth`), `bend`, `dispersion`, `zoom`, `blur`
  (`--lg-blur`), `gain`/`saturate`, `tint`, `rim_shine`.
- `paint_glass` draws the material into any custom canvas (the tab bar and slider use it).
- Freya paints by depth, not order: glass must stand at a higher paint layer than its backdrop
  (`GLASS_OVER_BACKDROP`), or it can be drawn under it.

## How it's built (and where each part comes from)

| File | glisse source | What |
| --- | --- | --- |
| `geometry.rs` | `lens.ts` `edgeOf`, `distance`, `squarer` | Rounded and squircle shapes |
| `maps.rs` | `lens.ts` `lensMap`, `puller`, `BEZEL`; `refraction.ts` `rimMap`, `alongRimMap`, `selectionMaps` | Displacement, light, rim and selection maps, in doubles with JavaScript rounding, so the bytes match |
| `optics.rs` | `optics.ts` FRAGMENT shader | Glass over a picture: bevel bend, zoom, 7-reading dispersion, frost from mip levels, gain/saturate/tint, rim light, slider layers. SkSL; the mip chain is built as `generateMipmap` builds it, packed in an atlas, read trilinearly. Faces are cached and redrawn only when an input changes, as glisse does |
| `filters.rs` | `lens.ts` `graph`, `spread`, `inked`, `place` | The SVG filter graph, node for node, as Skia image filters (what Chrome builds from the SVG): the tab lens's ink over its labels, and Chromium's backdrop bending for glass over anything that isn't a picture |
| `glass.rs` | `glass.tsx`, `styles.css .lg-glass`, `refraction.ts` `bend` | The `Glass` component and material; draws on screen-space boxes, so Freya scale effects work as CSS transforms |
| `press.rs` | `press.ts` | Grow on press, stretch and pull along a drag, light under the pointer, the active glass |
| `slider.rs` | `slider.tsx`, `.lg-slider*` | Track, masked bed, frosted thumb with its five shadows, lifted lens with the magnified track, keyboard |
| `tab_bar.rs` | `segments.tsx`, `tab-bar.tsx`, `.lg-tab*` | Springs (REST/DRAG), drag, lift, well, lensed labels, rim, light-page drop-under, keyboard, text-only bars |
| `spring.rs` | `spring.ts` | Exact spring solution per frame; CSS `transition`s with cubic-bezier |
| `text.rs` | (Chrome) | Text placed in a CSS line box as Chrome places it: line top and ascent rounded, half-leading floored, 1/64px line boxes (calibrated against Chrome with Geist) |
| `tokens.rs` | `styles.css :root` | Light and dark values |

## QA (2026-12-05)

The real site was driven in headless Chrome over the DevTools protocol, the gallery under Xvfb with XTEST, with the
same gestures, and the same regions were compared pixel by pixel (mean absolute difference, 0–255):

| State | Mean difference |
| --- | --- |
| Tab bar at rest / held on Search / dragged halfway / released on Library | 0.60 / 1.18 / 1.24 / 0.61 |
| Tab bar on a light page (plain backdrop), incl. the lens dropping under the labels | 0.42 |
| Lens at rest / held / dragged / released | 1.40 / 2.33 / 1.80 / 2.04 |
| Slider at rest / thumb held (lifted lens) | 0.53 / 0.79 |
| Settings changed by clicking the sliders (Depth 0.45, Bend 1.20, Zoom 1.00, Frost 2.0) | 2.23 |
| Glass cards (Regular, Clear, Default); pressed, dragged and released compared by eye | 2.47 |

Also checked: keyboard (tab arrows/Home/End, slider arrows/Page/Home/End, lens arrows with Shift), every gallery
state clicked through in both themes with no panic, swatch switching, unit tests (`cargo test -p zendia --lib
liquid_glass`), clippy clean for the module.

`ZENDIA_GLASS_TRACE=1` logs how long each drawn face takes. Under Xvfb's software renderer a moving 150px lens costs
~55ms a frame in a debug build; on the GPU it is negligible.

## Known differences

- glisse's page sits at fractional offsets (its headings above), so a few elements round to a pixel a browser rounds
  differently; components compared at the same offsets match.
- The text-only tab bar (no icons) follows glisse's CSS but has no example on glisse's site to compare against.
- glisse's other components (Button, Switch, Segmented Control, Menu, Sheet, ...) are not ported yet; they build on
  this material.
- Rehearsals (glisse's idle-time warm-ups for browsers) have no equivalent need in Freya and are left out.

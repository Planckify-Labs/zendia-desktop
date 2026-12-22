# Liquid Glass (port of glisse)

Source: https://github.com/0kzh/glisse (MIT, Kelvin Zhang; licence kept at
`UI/Freya/src/ui/liquid_glass/assets/glisse-LICENSE.txt`). The port lives in `UI/Freya/src/ui/liquid_glass/` and is
the seed of the planned **Zendia UI** package: it depends on Freya and Skia only, never on the browser's crates. The
gallery shows it under **Liquid Glass**; how the whole UI uses it is in `LiquidGlassEverywhere.md`.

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
| `browser` | "In a browser": a toolbar and find bar over a scrolling page, the scroll edge effect, Clear media controls |
| `motion` | Materialize (Show/Hide), shapes merging (Together/Apart, spacing), press light spreading |
| `physics` | How glass moves (`LiquidGlassMotion.md`): a spring tuned by duration and bounce with its curve; the tab bar and slider with flick, rubber band, stretch and momentum; a menu morphing out of its button; badges splitting and absorbed; a sheet dragged between heights. A "Slow motion (10×)" switch (or `ZENDIA_SLOW_MOTION=10`) slows every spring and transition to watch a morph |
| `shapes` | Concentric corners against too round and too square ones; desktop control sizes, one tinted primary action |
| `icons` ("Icon test") | One filled, rounded icon (download, security, folder, bookmark) at 12–64px: solid, duotone, on a glass button, made of glass, and duotone with a glass back, over a white page, a dark page, Ventura and Sky; the glass's settings (variant, depth, bend, dispersion, zoom, frost, rim, tint, saturate, duotone strength) to tune (`IconGuide.md`) |

Every state starts with an **Appearance** panel: the transparency slider, Adaptive, Reduce Transparency, Increase
Contrast, Reduce Motion and Window focused, and Reset. Settings carry across states; the desktop's contrast and motion
settings are read once at start (the panel says what it found). The lens settings (Size, Depth, Bend, Dispersion,
Zoom, Frost) stay under the Glass page's and Lens's previews.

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

## Practical rules (from `LiquidGlassResearch.md`)

The material is glisse's; on top of it the module applies the rules that keep glass usable. All of them are on by
default; `Glass::adaptive(false)` or the Appearance panel's Adaptive turns adaptation off to compare.

```rust
use crate::ui::liquid_glass::{
    Corners, GlassAppearance, GlassGroup, GlassIcon, GlassText, GroupShape, ScrollEdge, ScrollEdgeSide,
    ScrollEdgeStyle, use_desktop_glass_appearance, use_provide_glass_corners, ContainerCorner,
};

// Near the root: the person's settings (desktop contrast and motion read off the UI thread), and the window's corners.
let appearance = use_desktop_glass_appearance(); // State<GlassAppearance>: tinting, reduce_transparency, ...
use_provide_glass_corners(ContainerCorner { radius: 26.0, inset: 8.0 });

// Small glass flips light/dark with what's behind it; text and icons on it flip too.
Glass::new().size(76.0, 36.0).corners(Corners::CONCENTRIC).interactive(true)
    .child(GlassIcon::new(paths::BACK)).child(GlassText::new("Find", 13.0));

// Glass that comes and goes materializes; a lens stays clear whatever the settings.
Glass::new().shown(open);
Glass::new().optical(true);

// Under a bar floating over scrolling content (absolute, under the bar, over the content):
ScrollEdge::new(ScrollEdgeSide::Top, page_background).style(ScrollEdgeStyle::Soft).amount(scrolled / 24.0);

// Shapes that merge as they approach, sharing their press light:
GlassGroup::new(340.0, 56.0).spacing(20.0).shape(GroupShape::new("home", x, 6.0, 52.0, 44.0).content(icon));
```

| Rule | Where |
| --- | --- |
| Adapts to what's behind it: a probe reads rows of the pixels behind the glass as it's drawn (at most every 80ms, plus one owed frame); small glass (shorter side ≤ 80px) flips between light and dark with hysteresis (to dark below 0.4 lightness, back above 0.6), large glass never flips | `adapt.rs` |
| Over busy content (text, detail) the tint and frost rise and the shadow deepens; over a plain light page the shadow falls; larger glass casts a deeper shadow | `glass.rs` `adapted`, `glass_shadow` |
| A darkened edge just outside the rim, stronger over light content, and a brighter rim (macOS 27), with adaptive glass | `glass.rs` `paint_halo`, `with_appearance` |
| Clear glass: 35% black dimming over bright content (local around small glass); its content stays light; it never flips | `glass.rs` `clear_dimming` |
| Transparency slider (0 = iOS 26's clear glass, default 0.25, 1 = fully tinted), Reduce Transparency (frosted, Clear becomes Regular), Increase Contrast (black or white glass, a contrasting border, full-strength text; reduces transparency too), Reduce Motion (no gel flex or overshoot; materialize becomes a fade; the tab lens doesn't lift), window out of focus (rim, saturation and shadow recede) | `appearance.rs`, `GlassMaterial::with_appearance`, `press.rs`, `tab_bar.rs`, `slider.rs` |
| Desktop settings: `org.freedesktop.appearance` `contrast` / `reduced-motion` through the portal, else GNOME's `high-contrast` / `enable-animations`, else KDE's animation speed | `appearance.rs` `from_desktop` |
| Scroll edge: soft (per pixel: light content dissolves into the background, dark content dims) or hard (a uniform frosted band with a hairline, for pinned headers) | `scroll_edge.rs` |
| Fixed, capsule and concentric corners nested from the window's; desktop control radii (rounded rectangles up to 36px, capsules from there or for the action that stands out) | `corners.rs` |
| Text and icons on glass take the glass's colours and vibrancy levels (100/70/50%), semibold; icons are one-colour strokes a quarter px heavier on glass (`IconGuide.md`) | `content.rs` |
| Materialize: bevel, bend, frost, tint and rim come in together (the bend a little stronger on the way), content after | `glass.rs` `presence` |
| Merging shapes: one backdrop shader over the shapes' smooth union, bending, frosting and lighting it; a press lights the shape and spreads to its neighbours | `group.rs`, `field_glass.rs` |
| Glass in any shape (a glyph): the optics read the shape's signed distance field (exact distance transform of the shape drawn four times finer) instead of a rounded box, so the bevel and rim follow the outline; over anything but a picture the shape is only tinted | `field.rs`, `glass.rs` `paint_shaped_glass` |

Reading pixels back costs nothing on the software renderer and a short stall on the GPU, hence the 80ms limit.
Nothing animates at rest: the probe's task sleeps until a frame is drawn, and the transitions stop when they arrive.

## In the browser: the main window (2026-12-06)

The main window is glass over the desktop (`window.rs`, used by `ui/chrome/window.rs`). An app can't
read the pixels under its window, so the window opens see-through (`main.rs`) and the compositor's blur (Hyprland's,
KDE's) does the frost. Over that:

- The space's backdrop gradient is the glass's tint: a light wash, as macOS's sidebars, so the desktop's colours carry
  instead of greying (`window_glass_alpha`: 0.30 at the clearest, 0.46 at the default transparency, near opaque with
  Reduce Transparency or Increase Contrast, +0.08 out of focus). Glass this large
  never bends (glisse's VAST), so nothing is lost by the compositor frosting.
- `WindowGlass` lays the rim along the window's edge (the module's rim map, lit from the top left) and a faint sheen
  under the top edge. Its corners are the compositor's: Hyprland's `decoration:rounding` and `rounding_power`, read
  once through `hyprctl`; square elsewhere. Increase Contrast swaps the rim for a contrasting border.
- An empty tab (`about:newtab`, `about:blank`, no URL yet) and an empty space draw nothing, and the card loses its
  shadow, and the card is a whiter frost over the window's glass (`window_pane_alpha`, 0.61 by default): a
  material, not glass, as content never is glass and glass never sits on glass (`LiquidGlassResearch.md` section 1) (`page_shows_window_glass`; upstream's `newtab.html` is left
  as it is).
- With vim mode on the tint is the mode's colour, the one its indicator (the statusline mascot) shows: Normal green,
  Insert pink, Explorer orange, Toolbar blue, as a pastel. A mode change crossfades the glass's colour.
- An unfocused window with "grey out inactive windows" tints more instead of going solid.
- Settings → Look and Feel → Liquid Glass exposes the transparency tinting slider (`glass.tinting`, 0–100%),
  adaptive floating glass (`glass.adaptive`), Reduce Transparency (`glass.reduce_transparency`), Increase Contrast
  (`glass.increase_contrast`), and Reduce Motion (`glass.reduce_motion`), synchronized live across all OS windows via
  `use_browser_glass_appearance`. `ZENDIA_GLASS_TINTING=0..1` remains supported as an environment override;
  `ZENDIA_WINDOW_GLASS=0` keeps the opaque window fallback.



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
| `spring.rs` | `spring.ts` | Exact spring solution per frame; CSS `transition`s with cubic-bezier. Added: a gel that stretches with a spring's speed (`Spring::jelly`), arrival at the perceptual duration (`Spring::arrived`), `drive` for many springs on one frame loop |
| `motion.rs` | (Apple, WWDC18/23) | `SpringSpec` (duration and bounce, or glisse's stiffness and damping), every motion token, Reduce Motion in one place, the velocity tracker, rubber band, projection, detents, slow motion |
| `sheet.rs` | (Apple's sheet) | A sheet dragged between heights; its glass grows to the edges and turns opaque as it rises |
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

### QA of the practical rules (2026-12-05)

Driven under Xvfb with XTEST and the software renderer, each checked on screenshots:

- In a browser: at rest the page starts under the toolbar; scrolled, the toolbar groups and the find bar each flip dark
  over the dark band and back over the white page, independently; the soft edge dissolves text under the bars and dims
  over the dark band with no grey over the white margins; the hard edge frosts only its band; the Clear controls dim
  over a bright frame and not over a dark one; Increase Contrast, Reduce Transparency, the slider at 0 and 1, an
  unfocused window and the dark page all applied.
- Glass: Regular and Default flip light over the plain light page and over bright parts of Sky; Clear keeps white
  text, dimmed.
- Tab bar: flips light over a light page; press, drag and release still pick tabs; with Reduce Motion the lens doesn't
  lift.
- Motion: materialize and dematerialize stepped through (slowed down for the screenshots); shapes merge as they gather;
  a held press lights its neighbours.
- Idle CPU after settling: 1–2 ticks in 5s in the Glass page, In a browser and Motion (nothing redraws at rest).
- Every Liquid Glass state in both themes without panics; unit tests and clippy clean.

Fixed along the way: `css_text` measured fractional font sizes at the whole size below (Freya keeps sizes as whole px)
and wrapped them out of their line, and at a fractional screen scale (1.0667) its text was laid out a hair wider than
Freya measured it and lost its last word or digit (it's now laid out unlimited, as the single line it is; checked with
`WINIT_X11_SCALE_FACTOR=1.0666667`); the lens settings' sliders took the dark colours on a light page (their rail was
invisible); a transition set to the target it already had wrote its state anyway; the lens demo's lift kept rising after
the press ended until it reached the top; a backdrop filter's layer bounds are only a hint to Skia, so a band's frost
now clips to the band.

The glisse comparison above was made before these rules. With Adaptive off and the transparency slider at 0, in a
focused window, the material is glisse's own again (the darkened edge and brighter rim come with adaptive glass;
the tab bar at rest measured 0.06/255 mean difference from the port as committed before these rules); the
gallery's card labels now use the glass's text styles, so they are a little bolder than glisse's.

## Known differences

- glisse's page sits at fractional offsets (its headings above), so a few elements round to a pixel a browser rounds
  differently; components compared at the same offsets match.
- The text-only tab bar (no icons) follows glisse's CSS but has no example on glisse's site to compare against.
- glisse's other components (Button, Switch, Segmented Control, Menu, Sheet, ...) are not ported yet; they build on
  this material.
- The whole UI is glass now (`LiquidGlassEverywhere.md`), and Settings → Look and Feel → Liquid Glass exposes the
  tinting slider, adaptive toggle, Reduce Transparency, Increase Contrast, and Reduce Motion live across every window
  (2026-12-15).
- Merged shapes (`GlassGroup`) frost and bend what's behind them with their own shader; they don't use the picture
  optics, so over a picture they match single glass closely but not exactly.
- Rehearsals (glisse's idle-time warm-ups for browsers) have no equivalent need in Freya and are left out.

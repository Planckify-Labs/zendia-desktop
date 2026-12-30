# Ink system

How text and icons on glass choose their colour so they stay legible over any tint, any glass setting and anything
behind the window. Written 2026-12-11, before any code. It builds on `LiquidGlassResearch.md` (Apple's legibility
rules), `LiquidGlassEverywhere.md` (where glass is used) and `IconGuide.md` (icons as one-colour masks). Rules marked
**(Zendia)** are the user's decisions.

"Ink" is anything drawn *on* a surface to be read or recognised: text, mono icons, small marks such as a badge's count.
Fills (plates, chips, dots) are not ink, but they get their own contrast floor (section 8).

## 1. What's wrong today

Two screenshots from the user's laptop (Hyprland, light scheme, window glass over the desktop). Contrast is WCAG 2 ratio
of the darkest glyph pixel against the median pixel around it, so it's the best the text gets. Body text needs 4.5 : 1.

**The sidebar, in a pink space:**

| Element | Contrast |
| --- | --- |
| "Space" (bold, primary) | 2.8 : 1 |
| "Chat" | 2.2 : 1 |
| "New Tab" | 1.5 : 1 |
| YouTube, YouTube Music, Offline Games (muted) | about 1.3 : 1 |

**The library's downloads list, on grey glass:**

| Element | Contrast |
| --- | --- |
| Titles (watch.html, See You Again, Hati-Hati di Jalan) | 2.6–2.9 : 1 |
| Search placeholder, Filter | 2.5 : 1 |
| Details (youtube.com, Paused, Canceled) | 1.1–1.2 : 1 |
| Date headers (Dec 5, Dec 6), in the theme's blue | 1.0–1.3 : 1 |
| "All Downloads" chip, green on green | 1.1 : 1 |
| "Queues" chip, dark on its white plate | 11.5 : 1 |

The causes are the same everywhere:

- **Colours come from the scheme, not from what's behind.** About 1,150 uses of `ThemeRole::Text` and `TextMuted` in
  131 files. Light scheme means dark ink whatever the tint. The downloads backdrop is so dark that even pure black
  text could only reach about 3.6 : 1; white would reach about 5.8 : 1.
- **Hierarchy by opacity.** 182 places fade text to 60% or less, and `Emphasis` in `ui/liquid_glass/content.rs` fades
  the foreground to 0.7 and 0.5. Fading takes a different share of the contrast on every backdrop, so a level that
  reads on white glass vanishes on pink.
- **Accent colours used as text.** The theme's blue and green are mid-tones, much like tinted glass.
- **The adaptive pieces exist but aren't wired up.** `adapt.rs` measures what's behind floating glass, and `GlassText` and
  `GlassIcon` exist, but they take the fixed light or dark foreground and almost nothing uses them.

What works: plates. The white chip is the only thing readable at a glance, because its ink is measured against a fill
Zendia controls.

## 2. Rules (Zendia)

1. **The glass and the chrome keep their look; only the ink changes** (the user, 2026-12-11). The window's liquid
   glass (its tint, alpha, frost, rim) and the sidebar's surfaces are never changed for legibility: a coat opaque
   enough for plain ink turned the window into a sheet of colour, and an inner card or denser layer in the sidebar
   read as a new design; all were removed. Legibility comes from the ink itself, as tones of the space's colour,
   from the user's reference designs, and from controls that are already plates (accent-filled buttons become the
   solid inverted pill through the theme).
2. **Ink never depends on the desktop.** Zendia doesn't know, and doesn't try to know, what wallpaper or window is
   behind it: no wallpaper sampling, no screenshots. Ink on the window glass must pass whatever is behind.
3. **Hierarchy is contrast, never opacity.** On glass, no text or icon is faded with `opacity` or `with_alpha` to make
   it quieter. Each level has its own contrast target.
4. **Every ink passes its level's target, on every backdrop it can end up on**, where the surface allows it. The window's
   see-through glass at low tinting doesn't (section 6); what gives there is open (section 13). No glow or shadow
   behind text (the user, 2026-12-11).

## 3. Measuring contrast

Zendia uses **APCA** (the contrast model drafted for WCAG 3), giving a lightness contrast **Lc** from 0 to about 106.
Unlike the WCAG 2 ratio, it treats light-on-dark and dark-on-light differently, as eyes do, and its targets depend on
size and weight. The WCAG 2 ratio is still reported by the legibility checker (section 11) for reference.

## 4. Ink levels

Everything on glass asks for a level, never a colour.

| Level | Use | Lc | Lc with Increase Contrast |
| --- | --- | --- | --- |
| Primary | Titles, tab names, menu items, button labels, values | 75 | 90 |
| Secondary | Details under a title (size, host, status), section labels, placeholders | 60 | 75 |
| Tertiary | Dates and group headers, hints, counts beside primary text, discarded tabs | 45 | 60 |
| Disabled | Controls that can't be used now | 30 | 45 |
| Accent | Text in an accent colour (links, the current day, a status in colour) | as the level it stands for | as that level |

Notes:

- Tertiary at Lc 45 is only for text at 12px semibold or larger. Smaller text uses Secondary at least.
- Disabled is the only level allowed below readable, as WCAG allows; it's always paired with something else showing the
  state (a missing hover, a tooltip saying why).
- Mono icons take the level of the text they stand beside, or Primary when they stand alone. An icon that carries its
  meaning alone (a toolbar button) never goes below Secondary.

## 5. What each surface knows about its backdrop

A backdrop is what lies behind ink: a range of colours from its darkest to its lightest possibility, and how busy it is.
Every surface that ink can sit on provides one to its children through context; the nearest one wins.

| Surface | Backdrop | How |
| --- | --- | --- |
| Window glass (sidebar, top bar, library side panel, settings window) | Zendia's coat over black, and over white | Worked out from the coat's colour (space tint or vim mode colour, `GlassTokens`) and its alpha (`window_glass_alpha`). No pixels read. |
| Content pane (empty tab, new tab) | The pane's coat over black and white | Same, with `window_pane_alpha` |
| Floating glass over the page (menus, popovers, find bar, floating address bar) | The band its face is squeezed into | Zendia drew the pixels behind it, so the glass itself keeps what shows through inside a band of lightness the ink passes on (section 7). The ink solves against the band, which is exact. |
| Plates (selection, chips, hover, cards) | The plate's own fill over its parent's backdrop | Worked out from the fill and its alpha |
| Accent fills (the green current-item plate, badges) | The fill | Exact |

Large glass keeps its polarity steady: the window's backdrop changes only when the space or mode colour, the scheme or
the transparency setting changes, so its ink is solved again only then and eases over 0.3s, as the space gradient does.
Small floating glass keeps flipping live, as `adapt.rs` does now.

## 6. The pattern: tones and layers over the glass

Learned from the user's reference designs (2026-12-11), with their black and white made of the space's colour, and
added over Zendia's glass without changing it:

- **Tones** (`ink::tones`): the ink is a tone of the glass's own hue, pale on glass that reads dark (L 0.985) and deep
  on glass that reads light (L 0.2), never plain black or white. Secondary, Tertiary and Disabled are softer tones of
  the same hue, each solved to its contrast step, so hierarchy is contrast and never opacity. Where see-through glass
  can't give a level its target over every desktop, the levels keep their proportions (section 6b).
- **Solid pieces** carry the main actions and always read, whatever is behind: the inverted pill (the accent role:
  a solid of the primary tone, lettered in the glass's own tone, Lc 95+) and solid icon circles.
- **No card and no layer in the chrome** (the user, 2026-12-11: "it must keep the sidebar looking like what it was
  today"). The references put grouped content on an inner card; in Zendia that, and every softer variant tried (a
  band behind the rows, the sidebar's whole area as a denser region), read as a change to the sidebar's design and
  were removed. The sidebar keeps today's shape and surfaces; only its ink (the tones) changes. The inner card stays
  only in the gallery's mock of the references' layout.
- **Plates follow the ink's side** (found by the user switching themes at random, 2026-12-11: chips, the media card,
  the Import button and the Spaces cards had pale text on pale plates on a dark-reading space in the light scheme).
  Inside an ink surface the adapted theme reports the side the glass reads as (`theme.scheme`: pale ink means Dark),
  its surface roles are that side's own designed colours, and glass inside takes that side's material
  (`use_optional_ink_surface` provides the glass tokens). So every plate chosen by `match theme.scheme`, every
  surface role and every `Glass` whose content its parent built in the surface's ink agree with the ink on them. The
  window shell reads the raw theme for its own glass, so it never chases its own ink. Text faded by opacity on glass
  (`theme.faded(role, share)`) maps to the ink level the share stood for.
- **Translucent layers** of the ink: tags, hover, the selected row, borders (0.08 to 0.2); wells (fields) are a deeper
  layer of the glass's own tone.
- **The theme** (`adapt_theme`): text, muted text, accent, text on accent, selection, hover, borders and focus take
  the tones; status colours and markdown keep their hues, solved to read. `ChromePalette::for_theme` takes its plates
  from the same tones, so existing `theme.color(..)` calls inside the window follow without changes.

What it reaches (gallery, Hyprland's frost, default transparency): the pill and circles Lc 95+ everywhere; text in the
card Lc 73 to 103 in the dark scheme; in the light scheme Lc 90+ over a white window and about Lc 50 over a black
terminal, against Lc 30 for today's text there. Light see-through glass over black is the one case the pattern can
lift but not fully carry; a stronger card is the knob (section 13).

## 6b. Solving an ink


For a level, a backdrop range, and a starting colour (the theme's text colour, or an accent role):

1. **Polarity.** Ink follows the glass's own tint: dark ink or light ink, whichever reads better on the middle of the
   backdrop range (for the window's glass, its coat over a mid grey). The scheme's own polarity wins when the two are
   within Lc 10 there. (Choosing by "whichever needs less help" gave white text on light pink glass, which looked
   wrong; following the tint keeps light glass with dark text.)
2. **Lightness.** Move the starting colour's lightness (in OKLCH) only as far as needed to reach the target against the
   worst end of the range. Tokyonight's text colours stay recognisable; they only move when they fail.
3. **Hue.** Pull neutral ink a little toward the backdrop's hue (chroma up to 0.02), so ink on pink belongs to the pink
   rather than looking like grey printed over it. Apple calls this vibrancy. The pull is dropped if it costs contrast.
4. **Accent ink.** Keep the accent's hue, move lightness and lower chroma until it passes. A blue date header on dark
   grey glass becomes a light blue; on light glass, a deep blue.
5. **No halo.** A glow or shadow behind the glyphs was built and measured (2026-12-11) and rejected by the user: it
   looks wrong, and Apple never draws one. When the glass can't give Primary its target across the whole range (the
   see-through window glass over anything at all), no colour can; the levels then keep their proportions: Primary
   takes the most the glass allows, and each other level the same share of that as its target is of Primary's, so
   hierarchy stays contrast. What to do about the shortfall is open (section 13).
6. **Cache.** A solved ink depends only on (level, backdrop range, starting colour, Increase Contrast), so it's cached;
   a window has a few dozen at most.

### What the window glass can reach

Worst-case Lc of the better of pure black or white ink, across the coat over black and over white. Coat alpha is
`0.3 + 0.62 × tinting` (`CHROME_CLEAR`, `alpha_from`); the default tinting is 0.25.

| Tinting (alpha) | Light glass | Pink space | Grey (downloads) | Dark glass |
| --- | --- | --- | --- | --- |
| 0 (0.30) | 14.6 | 24.9 | 23.2 | 40.3 |
| **0.25 (0.455), default** | **31.6** | **37.8** | **35.5** | **59.5** |
| 0.5 (0.61) | 50.7 | 49.5 | 47.2 | 76.4 |
| 0.75 (0.765) | 71.6 | 60.2 | 58.2 | 90.8 |
| 1 (0.92) | 94.0 | 69.5 | 68.4 | 102.2 |

So at the default setting, **no ink colour alone reaches even Tertiary on any tint** when anything at all could be
behind the window. The worst case is real: a white editor or page behind the window, or a black terminal. See section
13.

## 7. Floating glass: squeezing what's behind it

Apple's glass maps the brightness behind it into a range of tones instead of laying a flat coat over it
(`LiquidGlassResearch.md` section 4), so its labels pass whatever the content. The window glass can't do this over the
desktop: the compositor adds the desktop after Zendia draws. Floating glass over the page can, because Zendia draws both
the page and the glass. So floating glass squeezes what shows through it into a **band** of lightness, and its ink
solves against that band.

**The band** comes from the ink, not a fixed table: the range of backdrop lightness on which the glass's Primary ink
reaches its target. For pure greys (APCA, as in section 3):

| Ink | Primary (Lc 75) | With Increase Contrast (Lc 90) |
| --- | --- | --- |
| Dark (light glass's black at 0.88) | 0.81 to 1.0 | 0.91 to 1.0 |
| Light (dark glass's white) | 0 to 0.48 | 0 to 0.34 |

(Lightness in stored sRGB values, 0 black to 1 white. The solver works out the band for the glass's real tint and
ink, so coloured glass gets its own.)

**How it squeezes.** After the frost and before the tint, each pixel's lightness is moved into the band and its colour
kept: every channel moves by the same amount, so hue and saturation survive and the page still shows through as itself,
only lighter or darker. The mapping is linear (lightness `L` becomes `low + (high − low) × L`), so it's one more line in
the optics shader (`optics.rs`, next to `gain` and `saturation`) and one more colour matrix in the filter path
(`filters::finish`). The rim light, the press light and the darkened edge are drawn after it and don't change.

**Only as much as needed.** The probe in `adapt.rs` gains two more numbers from the rows it already reads: the darkest
and lightest 5% of what's behind (it has only the mean today). The squeeze is just enough to bring that measured range
into the band, eased over 0.25s as the other readings are. Over a plain white page under light glass nothing changes;
over a dark video the same menu lifts until its dark ink passes. Until the first reading arrives (the frame the glass
appears), the full squeeze applies, so a menu never shows illegible for a frame.

**Built so far (2026-12-27).** The probe measures the darkest and the lightest part (`Underneath`), in patches as wide as
the frost blends, so lines of text don't count. Instead of squeezing, glass that keeps its scheme gets a thicker tint
when either end is of the other lightness: up to 0.66 for light glass and 0.76 for dark glass, whose white ink has less
room over grey. `Glass::steady_ink` solves the ink for the range that leaves, which is the same before the first reading
and for a parent, and the test in `kit/liquid.rs` checks it over every page lightness.

A component that builds what goes on its own `surface_glass` stands off that glass, so its `use_theme()` knows nothing of
it. It takes its colours from `use_surface_theme()`: text, icons, lines and status colours solved for the glass, and the
theme's own accent. The menus and the popovers of the address bar do; other popups that build their own rows should.

**Which glass.**

| Glass | Squeeze |
| --- | --- |
| Regular floating glass (menus, popovers, find bar, floating address bar, toasts, tooltips) | Yes |
| Small glass that flips | Yes; its band flips with it, eased with the flip |
| Clear glass | No: Apple's Clear doesn't adapt. It keeps its 35% dimming layer and bright, bold content |
| Window glass over the desktop | No: the desktop isn't Zendia's to squeeze. Its ink uses section 6 |
| Glass over a `GlassBackdrop` picture (the gallery, new tab) | Yes, in the shader path |

**What it buys.** Inside floating glass the ink knows its backdrop exactly, so every floating surface passes,
and Secondary and Tertiary ink pass too (they need less than Primary). Increase Contrast tightens the band instead of
only darkening the coat.

**Checking it.** The gallery `ink` state (section 11) also draws a menu, a popover and a small flipping button over a
white page, a black page, a photo and a paused video frame, and reads back the glass face's pixels: every pixel inside
the rim must be inside the band (a few px of tolerance for the frost's edge). Live QA opens every floating surface
over a white page and over a black one.

## 8. Fills, plates and states

- **Plates** (selection, hover, pressed, chips, cards on glass) need Lc 30 against the backdrop behind them, so their
  shape can be seen (WCAG 1.4.11 asks 3 : 1 for UI parts). Hover may be quieter (Lc 15): it follows the pointer, so
  it's never the only cue. The selected tab in the pink space is a lighter pink on pink today; its plate is solved
  lighter or darker until it passes.
- **Ink on a plate** solves against the plate, not the glass under it.
- **Accent fills** keep `fill_roles`; their ink is solved against the fill (usually the theme's ink colour, which
  already passes on the vivid fills).
- **An accent-filled button's hover and press** come from `solid_fill_states`: its fill steps toward the lettering drawn
  on it, or away from it when that would leave the lettering under 4.5 : 1. Never blend it toward the text role: inside
  glass the accent is the ink, so that is the colour it already has.
- **States without opacity:** unloaded tabs keep Primary; discarded tabs use Tertiary and a greyed-out favicon; a dragged
  row moves as a whole and is the one place opacity stays, because it's a moving preview and not something to read.
  Disabled uses Disabled. Placeholders use Secondary.

## 9. Icons

- **Zendia's icons** are one-colour masks (`IconGuide.md` section 4), so they take a level's ink exactly like text.
- **Duotone icons** (32px and over, over pictures) solve their main colour as ink; the second tone keeps its share of
  it.
- **Favicons and site images** are full colour and can't be recoloured. Each is measured once per image (mean lightness
  and the contrast of its edge pixels) and cached by image. If it would fall below Lc 30 against the backdrop (a black
  logo on dark glass, a white one on light glass), it gets the small glass plate `IconGuide.md` section 2 allows at 20px
  and under. Most favicons already carry their own background and need nothing.

## 10. Accessibility settings

- **Increase Contrast** raises every target (section 4). The glass is near opaque then (`alpha_from` takes it to 0.94),
  so every level passes on light and dark tints.
- **Reduce Transparency** does the same to the coat; targets stay normal.
- **Dark and light schemes** only set the starting colours and the polarity tie-break; the solver does the rest in both.

## 11. Checking it

**Legibility checker.** A debug mode (environment variable and a command-palette toggle) that, after each frame, checks
every text and icon element on glass: its ink against the pixels drawn behind it (Zendia's own) and against the
worst-case range. Elements below their level's target get a red outline with their Lc and WCAG ratio. Layout already
knows where every element is, so this costs nothing when off.

**Gallery state** `--section liquid-glass --state ink`: a sidebar, a menu and a library list drawn over a sweep of
backdrops (white, black, photo, every Tokyonight space colour) at each transparency setting, both schemes, Increase
Contrast on and off. It prints a table of every element's worst Lc and fails on any below target.

**Live QA** under Xvfb (as in `LiquidGlassEverywhere.md`): the checker on, every surface opened in turn (sidebar, top
bar, every library section, settings, page info, every floating menu, found by accessibility role), both schemes, a few
spaces. Pass means no red outlines. Xvfb has no compositor, so the window glass shows black behind it there: the live
run checks the floating glass and plates against real pages, and the checker's worst-case range covers the desktop.
The see-through window over a white and a black window behind it is seen on Hyprland, by the user; screenshots go to
the user for the look.

**Test in code.** A unit test that fails if `ThemeRole::Text`, `TextMuted` or an accent role sets ink colour directly
inside a glass surface, or if text there gets `opacity` or `with_alpha`, as the menu-icons test enforces icons.

## 12. How to build it

**Built so far (2026-12-11, uncommitted):**

- `ui/liquid_glass/ink.rs`: APCA, OKLCH, `Backdrop`, `InkLevel`, polarity, `solve_ink`, `band_for`, with
  tests (every level passes on every coat at every transparency setting; APCA's published values; the bands above).
- `ui/liquid_glass/content.rs`: `InkContext`, `use_provide_ink` / `try_use_ink`, `Emphasis` is now `InkLevel`;
  `GlassText` and `GlassIcon` solve against the nearest ink. (A halo was built, measured and removed.)
- `ui/theme/ink.rs`: `adapt_theme` (text, muted, accents, markdown and which-key colours solved as ink; text on accent
  solved against the adapted accent; dark ink starts from the light scheme's colours and light ink from the dark
  scheme's) and `use_ink_surface`, which provides the adapted theme so every `use_theme()` inside adapts untouched.
  `ResolvedTheme` carries `other_scheme` and the `ink` it was adapted for; `ChromePalette::for_theme` (all 45 call
  sites) takes the solved text and the plates of the ink's polarity.
- The main window provides the surface from its gradient, middle stop and overlay at the glass alpha
  (`window_ink_backdrop`), behind `ZENDIA_INK=1` until the user has looked at the gallery.
- The pattern (section 6): `tones` in `ink.rs`; the theme and chrome palette from them.
- In the real window, on by default (`ZENDIA_INK=0` turns it off to compare):
  - the window's glass is an ink surface (its coat, unchanged);
  - every `Glass` (menus, popovers, the library's surfaces, buttons) provides an ink context from its resting coat,
    and `use_theme()` returns the theme adapted for the nearest one (remembered per ink), so everything inside glass
    takes the tones without call-site changes;
  - the sidebar looks as it did, only its text and icons take the tones;
  - accent-filled buttons are the solid inverted pill, through the theme.
  - Trap found on the way: a component sees the context it provides itself, so a component must never read a
    surface's ink or theme and provide its own in one render (an inner card built that way stacked a new card every
    frame): read in one component, provide in a child.
- Gallery: `--section liquid-glass --state ink`. Every swatch of the space theme picker (its 7 pages, and the
  Auto / Light / Dark switch), the window's glass over a white window, a black terminal and a wallpaper, today's ink
  above and the ink system's below, laid out as the reference designs are (a tag, an inverted pill and a glass
  button, an inner card with a search well, rows with icon circles, a selected row, quieter and fading rows), with
  each role's worst Lc and WCAG ratio. Each panel is the real window glass:
  the desktop frosted as Hyprland frosts it (blur, contrast 0.8916), the space's coat, and `WindowGlass`'s rim and
  sheen.
  `ZENDIA_GALLERY_INK=page,swatch` picks the swatch shown first, for screenshots.

**Still to do**, in order:

1. The user's look at the real window (section 13).
2. The other window glass: library, settings, page info, popup windows, devtools windows (each paints its own coat).
3. Plates: the selected and hovered tab, chips, accent buttons solve their ink against their fill and clear the
   (the 56 places that use `TextOnAccent` first). Floating surfaces inside the window (compact sidebar card, toasts,
   menus) provide their own surface.
4. Kit: `ListRow`, `Picker`, `TextField`, `css_text` take an ink level where they fade text today.
5. Replace opacity-faded text on glass (the 182 places) with levels.
6. The squeeze for floating glass (section 7): the probe's darkest and lightest readings, the band from the ink, the
   shader line and the filter-path matrix, then the floating surfaces' ink solved against the band.
7. Favicon measuring and plates.
8. The legibility checker; then fix whatever it flags, surface by surface, starting with the sidebar and the library.
9. The code test from section 11, once the tree passes it.

## 13. Open decisions

- **The user's look at the real window** (2026-12-11, asked to check later): the sidebar's card, the tones on every
  space, menus and the library. Calls made meanwhile: the selected tab keeps its raised plate (not a solid pill); no
  card or layer in the sidebar (the user's call).
- **Polarity per space in the light scheme.** By section 6 a dark space tint gives the sidebar light text even in the
  light scheme. This follows from the user's request that text read on any colour, but it changes how light-scheme
  spaces look.

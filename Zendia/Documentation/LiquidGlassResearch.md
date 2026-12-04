# Liquid Glass: what makes it practical (research)

The goal is not Apple's exact pixels. It is the rules Apple uses so glass stays usable, what went wrong when it
shipped, and what Apple changed afterwards, applied to Zendia's UI. The glisse port (`LiquidGlassPort.md`) is the
material; this document is about how to use it. Research done 2026-12-05.

## 1. Where glass goes

- **Only the navigation layer, never the content.** Glass "is best reserved for the navigation layer that floats
  above the content of your app" (WWDC25 219). A table or list made of glass "would compete with other elements and
  muddy the hierarchy." Inside content, Apple uses ordinary frosted materials instead (ultra-thin, thin, regular,
  thick; thicker gives fine text better contrast).
- **Sparingly.** "Limit custom glass to the most important functional elements" (HIG Materials).
- **Never glass on glass.** "Always avoid glass on glass." Things on top of glass use fills, transparency and
  vibrancy, so they read as part of the material, not as a second layer.
- **The control is the glass.** Apply the material "directly to the control, not its inner views."
- **No extra backgrounds.** Remove background colours and borders from custom bars; they fight the glass and the
  scroll edge effect.
- **Transient glass.** Sliders and toggles are not glass at rest; they lift into glass only while being used. (Our
  slider already does this, as glisse does.)

## 2. How it stays legible

Apple's material is not a fixed look. "Each layer continuously adapts based on what's behind it" (219):

| What changes | When |
| --- | --- |
| Shadow opacity rises | Over text |
| Shadow opacity falls | Over a plain light background |
| Tint and dynamic range shift | Always, so controls stay legible while letting as much content through as possible |
| Light ↔ dark flip | **Small** elements only (bars, buttons, their glyphs). **Large** ones (menus, sidebars) adapt but never flip: "transitions like these would be distracting" |
| Glyphs flip with the glass | On Regular glass, automatically |
| Thicker look | Larger glass casts deeper shadows, refracts more, scatters light more softly |
| Recedes | When the window loses focus |

**Scroll edge effect.** Where content scrolls under a floating bar, it dissolves into the background (soft). Over
dark content the effect dims instead. Hard edges (a uniform band under the toolbar and pinned headers such as
column titles) are "mostly used on macOS." One per view; only where something floats; never stacked.

**Steady states.** At rest, content and glass shouldn't overlap: "reposition or scale the content."

## 3. Regular and Clear

| | Regular | Clear |
| --- | --- | --- |
| Use | Almost everything; any size, any content; anything with much text (sidebars, popovers, alerts) | Only over rich media (photos, video) |
| Adapts | Yes | No: always more transparent |
| Needs | Nothing | A dimming layer: **35% black** over bright content; none over dark content. Small elements may dim locally |
| Rule | Never mix the two in one place | Allowed only when the content is media-rich, dimming won't hurt it, and what sits on the glass is bold and bright |

## 4. Colour, hierarchy, shape

- **Tint only primary actions.** "When every element is tinted, nothing stands out." Put colour in the content layer.
  The tint is a range of tones mapped to the brightness underneath, not a flat colour. On macOS the primary action is
  a prominent text button.
- **Hierarchy by layout and grouping, not decoration.** Group by function and frequency; at most three groups in a
  toolbar (leading, centre, trailing). Text buttons get their own containers; a symbol next to a text button reads as
  one button. Secondary actions go in a "more" menu.
- **Symbols over text in bars**, one symbol per group of related actions, the same symbols everywhere. On macOS every
  toolbar action must also exist as a menu command, because toolbars can be hidden.
- **Concentric shapes.** Three kinds: fixed radius, capsule (radius = half the height) and concentric (radius = the
  parent's minus the padding). Corners that look pinched or flared mean the radii don't nest. On a desktop, shapes
  align with the window's corners.
- **Desktop density.** On macOS small and medium controls stay rounded rectangles; capsules are for large controls
  and stand-out actions.
- **Text** is bolder; labels and fills use vibrancy levels (primary, secondary, tertiary; quaternary never on thin
  material).

## 5. Motion

- **Press:** the glass lights from under the pointer, the light spreading over the element and onto glass near it,
  and the element flexes like a gel. (Our `press.rs` does the light and the stretch, as glisse does; light spreading
  to neighbours is missing.)
- **Appear and disappear:** glass "materializes" by bending light in and out, not by fading.
- **Morph:** shapes in one container blend as they approach (`GlassEffectContainer`, spacing = how early blending
  starts); menus pop out of the button that opened them; sheets spring from their action.
- **Resting state stays quiet.** Elements lift into glass only while touched.

## 6. What went wrong when it shipped (2025)

From Nielsen Norman Group ("Liquid Glass Is Cracked", Oct 2025), Six Colors, MacRumors and user reports:

1. **Text over text and over busy images.** Mail's search bar over the message list; Messages over photo
   backgrounds; Maps icons lost in food photos. "Anything placed on top of something else becomes harder to see."
2. **Glass with nothing to bend.** On the Mac most windows are white underneath, so sidebars became grey slabs with
   dated shadows: all the cost of glass, none of the benefit.
3. **Small, crowded targets**, against the usual 1 cm × 1 cm target and 0.4 cm gap.
4. **Motion for its own sake.** Tabs that wiggle, buttons that pulse, titles that shimmer. "Motion for motion's sake is
   not usability."
5. **Controls that move or hide.** Safari's forward button appearing and disappearing, tabs moved into a menu, the
   tab bar collapsing during search. Users must relearn targets that change size and place.
6. **Icons too alike** once made transparent, and an illegible Dock outline on macOS.

## 7. What Apple changed afterwards

| Release | Change |
| --- | --- |
| iOS/macOS 26.1 (Oct 2025) | A Clear / Tinted choice in Settings (Tinted: less transparent, more contrast). Combinable with Reduce Transparency and Increase Contrast; on macOS, Increase Contrast forces Reduce Transparency on |
| iOS 27 / macOS 27 (WWDC26) | A **transparency slider** from "ultra clear" to "fully tinted", with a less transparent default |
| | **Better diffusion** of complex content behind glass |
| | A **darkened edge** around glass, and **brighter specular highlights**, for separation |
| | A uniform scroll edge band under floating bars |
| | macOS: a **frosted uniform toolbar** across the top of apps again; sidebars to the window's edge; one consistent window corner radius; coloured sidebar icons for the active app |

In short, Apple moved towards more frost, more edge contrast and user control. The bending stays, but legibility now
outranks transparency.

## 8. Accessibility (all automatic in Apple's material)

- **Reduce Transparency:** glass gets frostier and hides more of what's behind.
- **Increase Contrast:** elements turn mostly black or white, with a contrasting border.
- **Reduce Motion:** effects are toned down and the elastic, gel-like motion is turned off.

## 9. What this means for Zendia

Zendia is a browser: most of what sits under its chrome is **web pages, and most pages are white**. That is exactly
the case where Tahoe's glass failed (item 6.2). So:

1. **Use glass where something moves behind it.** Floating controls over the page (find bar, media and download
   buttons over a video, the compact-mode top bar when it overlays the page), and over the wallpaper or space colour
   (the sidebar's backdrop, new tab). Keep the sidebar, tab list, library and panels on plain or frosted materials,
   as macOS 27 went back to.
2. **Build adaptivity into the material before using it across the UI:** measure the brightness under each glass
   element (we already have the backdrop), flip small elements light/dark with their glyphs, raise shadow opacity
   over text, and add the 26/27 darkened edge.
3. **A transparency setting** from clear to tinted, plus Reduce Transparency, Increase Contrast and Reduce Motion,
   read from the desktop where it tells us and offered in Zendia's settings.
4. **Clear only over video and images**, always with the 35% dimming layer over bright content.
5. **Scroll edge effect** for every bar that floats over scrolling content: soft by default, hard under toolbars with
   pinned headers, dimming over dark content.
6. **Concentric radii** derived from the window's corner radius, so nested shapes always match.
7. **Quiet motion:** the press light and flex, materialize instead of fade, no idle animation, and no controls that
   change place or size between states.
8. **Tint only the primary action**; keep Zendia's accent colours in content (space colours, favicons) rather than in
   the glass.
9. **Icons follow `IconGuide.md`:** plain one-colour masks that can flip with the glass, heavier on glass, kept off
   the rim, and used sparingly in menus.

### Gap against our module

What `ui/liquid_glass` does about each point (2026-12-05; how to use it is in `LiquidGlassPort.md`):

| Feature | `ui/liquid_glass` |
| --- | --- |
| Refraction, frost, dispersion, rim light, press light and flex, lifted slider and tab lens | Done (from glisse) |
| Regular / Clear / Default variants, tint | Done; Clear brings its 35% dimming layer over bright content (locally around small glass), and what's on it stays light |
| Adaptive light/dark, shadow over text, darkened edge | Done (`adapt.rs`): each piece of glass reads the pixels behind it; small glass flips with its glyphs, large glass adapts without flipping; busy content raises frost, tint and shadow, a plain light page lowers the shadow; a darkened edge and brighter rim (macOS 27) |
| Scroll edge effect | Done (`scroll_edge.rs`): soft (decided per pixel: dissolves light content, dims dark content) and hard (uniform band with a hairline) |
| Materialize, merging shapes, light spreading to neighbours | Done: `Glass::shown` materializes (fades with Reduce Motion); `GlassGroup` merges shapes within its spacing and spreads the press light |
| Transparency setting, Reduce Transparency / Increase Contrast / Reduce Motion | Done (`appearance.rs`), with the desktop's contrast and motion read from the freedesktop portal, GNOME or KDE. Not yet in Zendia's settings: glass isn't in the browser's chrome yet |
| Concentric radius helper | Done (`corners.rs`): fixed, capsule and concentric corners nested from the window's; desktop control radii |
| Window-unfocused recede | Done: rim, saturation and shadow drop and the tint thickens while the window isn't focused |

## Sources

- Apple, WWDC25 "Meet Liquid Glass" (219): https://developer.apple.com/videos/play/wwdc2025/219/
- Apple, WWDC25 "Get to know the new design system" (356): https://developer.apple.com/videos/play/wwdc2025/356/
- Apple HIG, Materials and Toolbars; "Adopting Liquid Glass"; SwiftUI `GlassEffectContainer` (read through
  developer.apple.com's JSON data)
- Nielsen Norman Group, "Liquid Glass Is Cracked, and Usability Suffers in iOS 26":
  https://www.nngroup.com/articles/liquid-glass/
- Six Colors, "Soaping up Liquid Glass":
  https://sixcolors.com/post/2025/11/soaping-up-liquid-glass-less-transparency-more-contrast/
- MacRumors, macOS Tahoe review: https://www.macrumors.com/2025/08/01/macos-tahoe-review
- MacRumors, "How Liquid Glass is changing in iOS 27":
  https://www.macrumors.com/2026/06/10/how-liquid-glass-is-changing-in-ios-27/
- Cult of Mac, "5 biggest Liquid Glass changes in iOS 27 and macOS 27":
  https://www.cultofmac.com/news/liquid-glass-changes-ios-27-macos-27

# Icon guide

How Zendia's icons should be designed and used, now that controls are moving to glass (`LiquidGlassResearch.md`).
The rules come from Apple's guidelines and WWDC25 sessions, from what went wrong with macOS Tahoe's icons and what
Apple reversed in macOS 27, and from an audit of our current set. Rules marked **(Zendia)** are our own decisions;
the rest are sourced. Written 2026-12-05, before the icon redesign; the redesign landed the same day and section 11
says how the set is built and used. **The style is filled and rounded** (section 2), and the glass rules in section 4
were checked in the gallery's Icon test:

```sh
Meta/zendia.py gallery -- --section liquid-glass --state icons
```

## 1. Where we were

This is the audit the redesign started from (section 11 has the result).

- **138 placeholder icons** from Zen (MPL-2.0, `Base/res/icons/zen/`), embedded through `ui/kit/icons.rs`. They were
  always meant to be replaced.
- Drawn on an **18px grid with a 1.5px stroke**, outlined into filled paths, one colour (`currentColor`).
- Shown at **27 different sizes**, from 8 to 72px, including 10.5, 11.5, 12.5 and 13.5. An 18px drawing scaled to
  12px has a 1px stroke; at 15px, 1.25px; at 12.5px, 1.04px. So the same set looks thinner or heavier from one place
  to the next, and fractional sizes blur on 1x screens.
- Menus give icons to some items and not others (the app menu at 15px, the context menu by item).
- Pairs such as `camera` / `camera-fill` and `security` / `security-fill` exist, but which one a screen uses is decided
  case by case, not by rule.
- The 138 are not all of them. There are also **24 space icons** (`selectable/`, the icons people pick for a space),
  **about 30 icons drawn inline** in feature code outside the table (the agent panel's chevrons, paperclip, microphone
  and approval shield; web chat's reload, put back, pop out and accounts; eight in the Vim picker; the onboarding's
  play, pause and sound; the window controls; the address bar's floating bar; the Vim hint cursor), and **brand
  logos** (AI chat sites, agents, onboarding apps). Section 9 covers them, and the features that have no icons of
  their own.

## 2. Principles

### One meaning, one icon

- **Every icon means one thing, and every meaning has one icon,** across the whole app: sidebar, toolbar, menus,
  settings and library. macOS Tahoe had "over ten" icons for New, and one square-and-pencil meaning both New and Edit
  (Tonsky). (Zendia: code asks for icons by *meaning*, `Icon::new("new-tab")`, never by drawing; `ICON_TABLE` is the
  single place that maps meanings to drawings.)
- **Test the metaphor.** Hide the label: if someone can't guess the action, the icon is wrong. Nouns are easier than
  verbs, and most commands are verbs (Tonsky).
- **No good metaphor, no icon.** "Don't display an icon if you can't find one that clearly represents the menu item"
  (HIG Menus). A label alone beats a confusing picture.
- **Opposites mirror each other** (back/forward, expand/collapse, pin/unpin, mute/unmute), and things that aren't
  opposites don't look like they are.
- **Different meanings must differ in shape,** not only in fill, angle or stroke. Tahoe's info circle vs filled info
  circle, or a pencil vs a slightly thicker pencil, were unreadable at menu size.
- **No letters in icons** (`Aa`, `Abc`), and no system marks reused as icons: the ellipsis, arrows that look like
  shortcut keys, chevrons that look like submenus.

### Drawing

- **(Zendia) Filled and rounded, every icon.** Solid shapes, round corners, round line ends and joins. Viget's test
  of over 25,000 icon recognitions found solid icons generally recognised a little faster than outline ones (about
  0.1s), outline winning only for a few shapes whose cues sit on their outer edge (a speech bubble, a trash can, a
  key). Solid shapes also survive glass better than thin lines (section 4). What follows from it:
  - **Details are cut out** of the solid shape (a check in a shield, a star in a bookmark), and a shape in front is
    parted from the one behind it by a gap. Gaps have a minimum per size (table below), so they don't close up.
  - **Some meanings are lines by nature:** arrows, chevrons, ×, +, ✓, the menu bars. They are thick lines with round
    ends, which is still the filled family.
  - **Solid icons look heavier than the text beside them.** In menus and list rows, draw them at the size that sits on
    the text's cap height and in the secondary text colour where the label is the main thing.
  - **"Selected" can't be "filled"** any more, so selection is shown by what's behind the icon (Variants, below).
- **Consistent size, detail, stroke and perspective.** Interface icons need "a consistent size, level of detail,
  stroke thickness (or weight), and perspective" (HIG Icons). Front-on, flat and simple; no 3D, no baked shadows.
- **Match the text beside them.** "Match the weights of interface icons and adjacent text" (HIG). Apple's symbols come
  in scales defined by the font's cap height, so an icon next to a label sits with it, not above or below it.
- **Centre optically,** not geometrically. Asymmetric shapes (play, a speaker, a bell) need a small nudge; build the
  nudge into the drawing's padding so code can always centre the box.
- **Design for the size it ships at.** Scaling one drawing to every size gives blurry, uneven strokes (Tonsky on
  Tahoe's 12×12 menu icons). **(Zendia)** A fixed scale, each size drawn on its own pixel grid:

  | Size | Grid | Lines | Smallest gap or cut-out | Use |
  | --- | --- | --- | --- | --- |
  | Small | 12px | 1.25px | 1px | Inline status, tab badges (audio, pinned) |
  | Regular | 16px | 1.5px | 1px | Default: lists, menus, sidebar rows, toolbar buttons |
  | Large | 20px | 1.75px | 1.25px | Buttons on glass bars, the address bar, primary actions |
  | Display | 32px and up | Drawn per use | 2px | Empty states, onboarding, library headers |

  On glass, lines are a quarter pixel heavier (`IconSize::stroke` in `ui/liquid_glass/content.rs`).

  No other sizes. A control that needs more presence gets the next size up, not 13.5px.

### Variants

Made by rule, the same way for every icon (HIG SF Symbols):

| Variant | Means | Use |
| --- | --- | --- |
| Solid | The default | Everywhere: filled and rounded |
| *(none)* | Selected or on | Not a variant: the icon stays the same, and what's behind it shows the state (the glass lens in a tab bar, a tint, a plate behind the selected sidebar row). Apple: "Provide a selected-state version only if necessary" |
| Slash | Unavailable or blocked | Microphone or camera blocked, audio muted |
| Enclosed (circle or square) | Legibility at small size | The 12px size, badges |
| Duotone | Depth, or the rest of a progress | Large illustrative icons and progress only (section 3) |

Don't invent one-off variants. If an icon needs a badge, it uses the shared badge parts.

### Colour

- **One colour by default** (monochrome, `currentColor`), so icons follow the theme and the glass.
- **Two opacities only where section 3 allows it.**
- **Colour only for meaning:** red for destructive actions and data loss, the security states, a recording
  indicator. "Use variable color to communicate change, not depth" (HIG). Decorative colour belongs in content
  (favicons, space colours), not in the chrome.

## 3. Mono and duotone

**Duotone in Zendia means one colour at two strengths**: the main shapes at full strength, a secondary area behind
them fainter. Apple calls this *hierarchical* rendering: "varying the color's opacity according to each layer's
hierarchical level" (HIG SF Symbols). Two *different* colours (Apple's *palette*) are not used in the chrome: they
can't follow the theme or flip with the glass.

### Which is better where

**Mono is the default and wins wherever an icon is small, clickable or next to text.** Duotone's faint layer is the
first thing lost at small sizes: "duotone icons may be harder to read at smaller sizes" (Font Awesome, which suggests
about twice the text size for them), and design systems that offer duotone keep solid icons "where legibility
matters" (Telerik). A control is identified by its shape, and a second strength only adds noise there.

**Duotone earns its place where an icon is large and illustrative,** where it gives depth without colour, and where
the faint part *is* information: the part of a progress that's still to come.

| Mono (always) | Duotone (allowed) |
| --- | --- |
| Every icon at 12px and 16px | Icons at 20px and up, on a solid surface |
| Toolbar, sidebar and tab-strip buttons | Library section headers (downloads, history, media, spaces, space routing) |
| Every icon on glass | Site panel headers: security, tracking protection, permissions, page info (today's `pageinfo-*.png` bitmaps become duotone drawings) |
| Menus and list rows | Permission prompts: camera, microphone, location, notifications, storage, pop-ups |
| Navigation and editing: back, forward, reload, close, add, check, chevrons, arrows, copy, cut, paste, delete | Empty states, onboarding, settings page headers, dialogs' main icon |
| Media controls, pin, bookmark, search, share, print, zoom, full screen | File types in Downloads at their large size |
| Small status marks: tab audio, blocked, pinned | **Progress at any size:** download progress, page loading, the spinner (whose 24% ring already works this way) |

The same meaning can have both: `security` is mono at 16px in the address bar and duotone at 32px in the site panel's
header. Duotone is a variant of an icon, drawn alongside its solid form, not a separate icon.

### Drawing duotone

- **The main layer reads on its own.** Hide the secondary layer: if the icon is no longer clear, it is drawn wrong.
  This is also what keeps it accessible (below).
- **The secondary layer is an area, never a line:** the body of a shield, a document's page, a folder's back. A faint
  thin line just disappears.
- **One strength for every secondary layer**, a theme token (**(Zendia)** start at 35%; others use 20 to 40%: Telerik
  20%, Font Awesome 40%), checked in light and dark.
- **Duotone never means "on" or "selected".** Selection is shown behind the icon (section 2, Variants).
- **On glass, mono,** except progress, whose faint part rises to 50% so it survives the bent backdrop.
- **Increase Contrast hides the secondary layer** (the main layer already reads alone), so it never becomes a solid
  blob.
- **(Zendia)** In the SVG, secondary shapes are marked as such (for example `class="secondary"`), and `ui/kit/icons.rs`
  gives them the theme's strength when it loads the icon, as it already turns `context-fill` into `currentColor`.

## 4. Icons on glass

Glass changes how an icon reads, so drawings and code both have to allow for it:

1. **Icons are plain masks.** Small glass elements flip between light and dark with what's behind them, and their
   glyphs flip with them (WWDC25 219). An icon with baked colours, shadows or gradients can't flip. Every icon must
   be a single shape filled with `currentColor`.
2. **Heavier on glass.** Thin lines are the first thing lost over a busy, bent backdrop; Apple's own glass guidance
   avoids "thin lines" and prefers "bolder line weights" (WWDC25 220). **(Zendia)** Glass bars use the Large size,
   or the Regular size at a heavier stroke, never the Small size.
3. **Keep icons off the rim.** Glass bends most at its edge. Icons and labels stay in the flat middle, with room to
   spare: "avoid intersections between content and Liquid Glass" (219). Check each bar in the gallery over the busiest
   wallpaper.
4. **Symbols in bars, text where there's no shorthand.** Bars "rely more on symbols than text"; use text "when there's
   no clear shorthand" (WWDC25 356). Don't put a symbol and a text button in one capsule: it reads as one button.
   Introduce a group with one symbol and let the text do the rest.
5. **Selection is carried by the glass.** In our tab bar the lens marks the selected item; the icon itself doesn't
   change.
6. **Vibrancy.** On glass, primary, secondary and tertiary icons blend with the material instead of sitting on it as
   flat grey (HIG Materials: "use vibrant colors on top of it"). Our glass module doesn't blend glyphs yet; until it
   does, use the theme's text colours at full, 70% and 50%.
7. **The glass goes behind the icon, not into it,** except at large sizes. Our glass can take an icon's own shape
   (`paint_shaped_glass`), its bevel and rim following the outline. The Icon test shows each test icon five ways at
   12–64px over a white page, a dark page and two wallpapers, with every glass setting to try:

   | Size | Rule | What the test showed |
   | --- | --- | --- |
   | 12–20px | **A solid icon on a glass button.** Never an icon made of glass | Made of glass, the icon is a faint smudge over wallpapers and disappears over a white page. On a glass button it is clear on every backdrop |
   | 32px and up | **Duotone with a glass back** is allowed over pictures and colour (onboarding, empty states over a wallpaper, headers over a space's colour). Not over pages | The solid front carries the meaning; over a white page the glass back vanishes and only the front is left |
   | 48px and up | **An icon made of glass** is allowed as illustration only, over a picture or wallpaper, with the rim and bend turned up (the app icon, onboarding). Never as a control, never over pages | At default settings it reads as a tinted shape; with a strong rim and full depth the bevel and rim light show along the outline |

   Glass in an icon's shape bends only over a picture's pixels; over other content it is just tinted.

## 5. Menus

macOS Tahoe added an icon to almost every menu item. Critics found them illegible at 12×12, inconsistent across apps,
and harmful to scanning, because text stopped lining up (Tonsky; TidBITS; Rogue Amoeba). Safari's File menu went from
4 icons to 18. **macOS 27 removed most of them** and restored "a reduced set of menu item images, similar to the
behavior prior to macOS 26.0" (Apple release notes, via MacRumors and Daring Fireball). The rules, from HIG Menus:

Zendia's own rule replaced these: every row has an icon (section 11, "Menus"). They are kept as the background.

- **Sparingly and with purpose.** Use icons for the most common actions and key features, for places and devices,
  for visual actions (rotate, flip), and for user content (folders, sites, spaces).
- **A whole group or none of it.** Within a group separated by dividers, every item has an icon or no item does, so
  labels stay aligned.
- **Leave out icons for actions without a clear metaphor.**
- **(Zendia)** Website items (open in a space, send to a chat site) use the site's own icon. Generic commands (Copy,
  Paste, Select All, Print) have no icon in menus; the shortcut on the right already identifies them.
- **(Zendia)** Every toolbar action also exists as a menu command or command palette entry, because a toolbar can be
  hidden or narrowed (HIG Toolbars).

Today's app menu and context menu should be audited against these rules when the new set lands.

## 6. Animated icons

**Not for the whole UI.** An icon moves only when it tells the user something that a still icon can't: that a state
changed, how far something has got, that something is still happening, or that an action worked. Everywhere else
icons are still. Apple: "Make sure that animations serve a clear purpose"; "too many animations can overwhelm an
interface and distract people" (HIG SF Symbols). NN/g on Liquid Glass's wiggling tabs and pulsing buttons: "Motion
for motion's sake is not usability"; NN/g treats animation in microinteractions as feedback, not entertainment ("The
Role of Animation and Motion in UX"). Roughly 15 to 20 of the ~130 meanings need motion.

### Where icons move

| Kind | What it says | Plays | Zendia uses |
| --- | --- | --- | --- |
| **State change** | "This is now on / off" | Once, 150–250ms, morphing one drawing into the other (Apple's *Magic Replace*) | Play ↔ pause, mute ↔ unmute, reload ↔ stop, sidebar expand ↔ collapse, pin ↔ unpin, bookmark ↔ bookmarked (its star draws in), full screen ↔ exit, light ↔ dark theme, microphone and camera allowed ↔ blocked (the slash draws on) |
| **Confirmation** | "That worked" | Once, then back after about 1.5s | Copy → check (copy link, copy address), saved, sent to a space |
| **Progress** | "This far" | Follows the real value, never on a timer (Apple's *variable draw*) | Download progress on the downloads button, page loading, archive extraction, installs and updates (yt-dlp, ffmpeg) |
| **Activity** | "Still happening" | Loops only while it's true, stops the moment it isn't, slow (a second or more per cycle) | Audio playing in a tab, the spinner, an agent working |
| **Event** | "Something arrived or finished" | Once, under 500ms | A download added (the arrow drops into the tray), a download finished (a single bounce), a notification badge appearing, a control tile coming on (its icon plays once: the bell swings, the tick is drawn) |
| **Signature hover** | Character | Forward on hover, back on leave, never loops | Only the library button (its sprite already does this). At most one or two such places in the app |

### Where icons never move

- At rest, and on hover, for ordinary buttons.
- In menus, list rows, settings rows, tooltips.
- To attract attention: no pulsing, wiggling or shimmering to make someone click.
- Privacy indicators (microphone, camera, screen sharing in use) are **steady**, not pulsing: they must be noticed,
  never mistaken for decoration, and never distract for the whole length of a call.
- Two animations side by side. If a state change and progress meet in one button (reload ↔ stop while loading), the
  morph finishes first.

### Timing

- NN/g: most UI animation "in the range of 100–500 ms," the shortest that doesn't feel abrupt (NN/g, "Executing UX
  Animations: Duration and Motion Characteristics").
- **(Zendia)** Use the theme's motion tokens (`ui/theme/motion.rs`): state changes around `PICKER_CURSOR` (220ms),
  confirmations and events within `FLOAT_IN` (300ms), hover follow-ups at `HOVER` (120ms). Loops use the spinner's
  pace. No new durations without a token.
- Anything that moves on its own for more than five seconds and isn't essential information must be possible to stop
  (WCAG 2.2, 2.2.2 Pause, Stop, Hide). Our loops are tied to real activity, and Reduce Motion stops them.
- **A loop that can last must not draw the window at the display's rate.** The window is always drawn as a whole, glass
  included, so an endless `use_animation` costs as much as a video for as long as it runs. Use `use_activity_loop`
  (`ui/kit/activity_loop.rs`) and read its phase while painting: a page's frames then move the icon for nothing, and a
  window at rest is drawn 15 times a second (`Pace::Calm`) or 30 (`Pace::Lively`). `use_pulse` is for what can't be
  painted by a callback. `AnimatedIcon::active` does this already.

### Reduce Motion

| Kind | With Reduce Motion |
| --- | --- |
| State change, confirmation | Switch drawings with a short cross-fade |
| Progress | Still shown (it's information), with no easing flourish |
| Activity | A still icon for the state ("playing"), or a static ring for busy |
| Event, signature hover | Nothing |

### How to build them

- **In Freya, with the Skia it already ships; no new dependency.** An `AnimatedIcon` in `ui/kit` parses each icon's
  layers once (`Path::from_svg`), and every frame draws them through a `Fill::Callback`, moving each layer by opacity,
  scale, rotation, or drawing it on and off (`PathEffect::trim`). Timing comes from `freya::animation` or the springs
  and transitions in `ui/liquid_glass/spring.rs`. This is how the glass module already draws. Plain cases need even
  less: a cross-fade or rotation is a Freya element's `opacity` or `rotate`, as the spinner does.
- **Not Lottie.** Freya's engine builds Skia without Skottie (only `textlayout`, `svg` and `webp`), so playing Lottie
  files means changing how Skia is built. Lottie files are also made in After Effects with colours baked in, so they
  wouldn't follow the theme or flip with the glass. GIF and APNG are pictures: blurry when scaled, one colour forever.
- **Animate the drawing in code, from its layers.** Animations stay in `currentColor`, flip with the glass and stay
  sharp at every size.
- **Keep each icon's parts as they're drawn.** Filled icons are areas and thick round lines. **(Zendia)** The master
  keeps areas as shapes and lines as centre lines with round caps, so lines can draw on and off and show progress
  (variable draw); areas reveal with scale or a wipe. Outlines are exported only for still use.
- **Annotate the layers** an animation moves (the slash, the arrow, the speaker's waves), as Apple annotates symbols
  for Draw.
- The library sprite (a strip of 36 frames) stays as the one hand-animated exception.
- The gallery's Icons section plays every animation, with and without Reduce Motion.

## 7. Accessibility

- Every icon-only control has an accessible name and a tooltip (HIG: "Provide alternative text labels").
- Icons that carry meaning have at least **3:1 contrast** with what's behind them (WCAG 2.2, 1.4.11). On glass, check
  against the busiest backdrop, not the average one.
- Click targets are at least **24×24px**, even when the glyph is 16px (WCAG 2.2, 2.5.8).
- Increase Contrast turns icons solid black or white. Reduce Transparency puts them on a frosted, near-opaque surface.
  The glyphs don't change; their background does.
- Meaning is never carried by colour alone: blocked is a slash, not just red.

## 8. Zendia's own app icon

From WWDC25 220 and 361 (Icon Composer):

- **Flat, opaque, simple source art** in layers: a background and one to four foreground layers, each a step in depth.
  Separate colours into their own layers so variants only change fills.
- **No baked effects.** Remove drawn shadows, bevels and highlights; glass, blur, specular light and shadows are
  applied to the layers, not drawn into them.
- **Bold shapes, round corners, no thin lines,** little overlap, front-on view.
- **Six appearances:** default, dark, clear (light and dark) and tinted (light and dark). In mono, one element is
  white and the rest map to greys. Dark mode often needs changed fills: a dark red mark "gets lost against black".
- **1024px canvas;** the rounded-rectangle mask is applied by the system and never drawn into the artwork. On Linux
  there is no system mask, so we ship the masked shape ourselves.
- **Background:** a soft light-to-dark gradient, not flat white or black.

## 9. Icons for features

Features built after the placeholders arrived took whatever icon was nearby, so many icons in Zendia mean nothing
related to what they're on. The agent panel is the clearest case. The redesign covers every feature's meanings, not
only the 138 files.

### What was borrowed (audit, 2026-12-05), and what it uses now

| Feature | Showed | For | Problem | Now |
| --- | --- | --- | --- | --- |
| Agent side panel | `chat` | The Agent panel | Same icon as the Chat feature, so the two can't be told apart | `agent` |
| Agents (sidebar) | `layers` (a space icon) | The list of agents | Layers say nothing about agents | `agents` |
| Web chat | `globe` | AI chat sites in a panel | The globe already means "a website" in the sidebar, picker, history, downloads and spaces | `web-chat` |
| Agent composer | `sparkles` | Agent instructions | Sparkles also meant "What's new", a plugin action, space appearance, a generated view, "Your agent", and the fallback for an unknown agent's logo: at least nine meanings | `instructions`; sparkles only for what an AI made |
| Agent attachments | `new-tab-image` | A file that isn't a picture, and any audio or video | That is Zen's "new tab" drawing | `document`, `image`, `video`, `audio` |
| Agent composer | A drawn square | Stop generating | Not an icon at all, so it can't follow the set | `stop` |
| Agent panel, about, downloads, settings, overlays | `warning` (a space icon) | Errors | A user-pickable space icon standing in for the UI's error and warning, which aren't told apart | `warning`, `error` |
| Agent panel, web chat | Inline SVGs | Chevrons, attachment, microphone, approval, reload, put back, pop out, accounts | Drawn separately from the set, so they won't change with it | `chevron-*`, `attach`, `dictation`, `approval`, `reload`, `put-back`, `pop-out`, `account` |
| Page panes, history | `u-turn-to-left` | "Move to own tab" | A U-turn reads as "go back" | `pop-out` |
| Extensions menu, settings | `sliders` | "Extension Options", "Ladybird Settings" | Two different settings share one mark beside `settings` | `extension-options`, `engine-settings` |
| Downloads, settings, about, plugins, screenshots, tabs | `reload` | Reload the page, retry, restart a plugin, reset to default, check for updates | One drawing, five actions | `reload` (the page only), `retry`, `restart`, `reset`, `update` |
| Media, page media button | `lock` (a space icon) | Locked media | Borrowed from the space set | `lock` (interface) |
| Site panel | `settings-fill` | Cookies, shortcuts, MIDI, serial ports, local network, speakers and five more permissions | One gear for eleven permissions | Each its own: `cookies`, `keyboard`, `midi`, `serial-port`, `local-network`, `this-device`, `speaker`, `open-app`, `tab` |

### Meanings to create

These have no icon today, or only a borrowed one. Each gets a name in `ICON_TABLE`, a drawing, and its variants:

| Area | Meanings |
| --- | --- |
| **Agent** | Agent (the panel), agents (the list), new agent, agent instructions, an agent working (animated), unknown agent, send, stop generating, attach, attachment kinds (document, image, video, audio, archive, code), dictation (listening, animated), approve and deny a tool call, tool call, generated view, model |
| **Chat and web chat** | Chat, web chat, put the reply back in the page, pop out to a tab, signed-in account |
| **Status** | Error and warning as two icons, success, information, "What's new" |
| **Actions now sharing `reload`** | Retry, restart, reset to default, check for updates (reload stays for the page) |
| **Tabs and panes** | Move to own tab, split, unsplit, drag to rearrange |
| **Downloads** | Queue, scheduler, torrent, debrid account, archive (extract, test, repair), link grabber, video download, speed limit (most of these screens use text today; they get icons only where the rules in sections 2 and 5 say so) |
| **Settings** | Extension options, browser engine settings, each settings page's header |
| **Window** | Minimise, maximise, restore, close, drawn in the set rather than inline |
| **Features still to port** | Developer tools, print, picture-in-picture, media controls, notifications, web API permissions, passwords, sessions, sync, live folders, settings headers: the full list, with what to reuse, is in `RemainingPort.md`, "Icons" |

**Sparkles mean "made by AI" and nothing else:** a generated view, an AI suggestion, an agent's draft. They're no
longer the agent panel's, the instructions' or "What's new"'s icon. Because AI runs through all of
Zendia, sparkles must not decorate features; they mark content an AI produced.

### Other kinds of icons

- **Space icons** (`selectable/`, `spaces/icon_catalog.rs`): a separate, larger and more expressive set that people
  pick to name their spaces. Drawn in the same filled, rounded style, but **never used as interface icons**. Today
  `warning`, `lock`, `layers`, `chat`, `globe`, `book` and others are borrowed from it.
- **Brand logos** (AI chat sites, coding agents, onboarding apps, search engines): never redrawn in our style. Use
  the brand's own mark, a one-colour version only where the brand provides one, fitted to a common optical box so they
  line up. They are content, like favicons, so they don't flip with the glass.
- **Window controls:** no glyphs (the user, 2026-12-06): macOS-style dots in the platform's order, filled with the
  theme's levels as fills (minimize warning, maximize success, close danger; `fill_roles` in `ui/theme/mod.rs`).
  Hover grows a soft halo of the dot's own colour where macOS would show a glyph; pressing darkens it.

### Rules for every new feature

1. **Name the meanings first.** A feature's plan lists the icons it needs: the meaning, where it shows, its sizes,
   variants and whether it animates. This happens before UI work, as the downloads and site panel briefs do.
2. **Never borrow across meanings.** If no icon means what the feature needs, show a text label, and add the meaning
   to the backlog table above. A borrowed icon teaches users the wrong meaning and is harder to undo than a missing
   one.
3. **No inline SVGs in feature code.** Every icon goes through `ICON_TABLE`, so the whole set changes in one place.
   (The spinner and the library sprite are drawn by `ui/kit` and stay there.)
4. **Aliases are synonyms only.** `copy` → `edit-copy` is fine; `agents` → `layers` or `webchat` → `globe` is not.
   An alias may only name the same meaning.
5. **Review against the meaning table.** A change that adds an icon checks that its meaning isn't taken, and passes
   the metaphor test with its label hidden.

## 10. How to do the redesign

1. **List meanings, not files.** Turn the 138 drawings, the inline SVGs and the borrowed space icons into the meanings
   the UI needs (section 9 lists the ones missing today), merge duplicates, and drop the ones that fail the metaphor
   test. Mark each meaning: mono only or with a duotone variant (section 3), and still or
   animated, with which kind of motion (section 6).
2. **Decide where icons go:** bars, sidebar and lists yes; menus by the rules in section 5.
3. **Draw each meaning** filled and rounded at Small, Regular and Large, with the Slash and Duotone variants it needs:
   areas as shapes, lines as round-capped centre lines, cut-outs and gaps at their minimum, in `currentColor`,
   optically centred, the animated layers annotated.
4. **Gallery check:** extend the Icons section to show every icon at every size, beside text, on light, dark and glass
   backdrops (over the busiest wallpaper), with its label hidden for the metaphor test, its duotone with the secondary
   layer hidden, and its animation with and without Reduce Motion. The Liquid Glass section's Icon test already does
   the glass part for four test icons; new icons can be dropped into it.
5. **Replace the Zen placeholders** in one change, together with their MPL notice, and limit `Icon::size` to the fixed
   scale.

## 11. The set as built (2026-12-05)

The redesign followed section 10. What exists now, and how to work with it:

### Files

- **Drawings:** `Meta/icons/interface.py` (one function per interface meaning) and `Meta/icons/spaces.py` (the space
  set), drawn with the kit in `Meta/icons/iconkit.py` and the shared parts in `Meta/icons/shapes.py` (frames,
  arrowheads, the badge, the slash). Every drawing is in a 24-unit design space; a function gets a `Grid` and may
  draw differently at 12px (`g.small`).
- **Written files:** `Meta/icons/build.py` writes `Base/res/icons/{ui,spaces}/{12,16,20,32}/<name>.svg` and the Rust
  table `UI/Freya/src/ui/kit/icon_table.rs`. Each size is written on its own pixel grid: lines at that size's weight
  (1.25, 1.5, 1.75, 2.5px), gaps at its minimum, straight edges snapped to whole pixels. The files render on their
  own in any viewer (gaps and cut-outs are masks); `--sheet DIR` renders contact sheets.
- **Layers:** `primary`, `secondary` (duotone's faint area), `front` (parted by the gap), `cut` (cut out in mono,
  drawn at full strength in duotone; only on secondary areas) and `hole` (always cut out). Lines stay centre lines
  with round caps, so code can draw them on and off. Layers an animation moves are named (`slash`, `star`, `waves`,
  `bar0`..`bar4`, `eyes`, `arrow`, `book1`..`book3`).
- **Checks:** `build.py --check` (run by `zendia.py check`) fails if a written file is stale, or if the code asks
  for an icon that isn't a meaning: an `Icon::new`, `IconButton::new`, `.icon(...)` and the like must name an
  interface meaning; `icon:` and `favicon:` fields may name a meaning or a space icon. Unit tests parse every file
  at every size, check that secondary layers are areas and that synonyms point at meanings. At run time an unknown
  name draws a box and is reported once on stderr.

### In code

- `Icon::new("meaning").size(IconSize::Regular)`: `IconSize` is `Small`, `Regular`, `Large` or `Display(px)` (32 and
  up); there is no other size. `IconSize::fit(px)` maps a size asked for from outside (an agent's declared UI, an
  extension's slot) onto the scale. `.role()` or `.color()`, `.duotone(true)` (drawn only at 20px and up, off
  glass), `.on_glass(true)` (a quarter pixel heavier, mono), `.progress(Some(share))`, `.halo(colour, px)` (an
  outline, for the Vim hint pointer over any page).
- `SpaceIcon::new(name)` draws the space set; old space names (`selectable/rocket`, `media-play`, ...) map to the
  space icon that replaced them. `favicon_glyph(name, size, colour)` draws a tab's stand-in: a meaning, else a space
  icon, else `globe`.
- `AnimatedIcon::new(name)`: give it a new name and it morphs (a slash or a star draws on when the new drawing is
  the old one plus that layer; otherwise the old shrinks and fades as the new grows). `.confirm(trigger, "check")`,
  `.active(bool)` (activity loops), `.animation(IconAnimation::Event { .. })` (`Drop`, `Bounce`),
  `IconAnimation::Hover` (the library button only), `.progress(..)`. Timing uses the motion tokens
  (`PICKER_CURSOR`, `HOVER`, `FLOAT_IN`); Reduce Motion (the glass appearance's setting, provided near the root)
  makes state changes and confirmations cross-fade and stops loops, events and hover.
- On glass, `GlassIcon::new("meaning")` (and the glass tab bar's items) draw the same set in the glass's own colour.
- Duotone's strength is the theme's `icon_secondary` (35%); Increase Contrast hides secondary layers.

Wired in: reload becomes `stop` while a page loads, the agent button's eyes move while it works, tab audio waves
spread while sound plays and mute morphs to the slash, media controls morph play and pause, site permissions show
the Slash variant when blocked (the slash draws on), the site panel's bookmark draws its star in, copy confirms with
a check, dictation's bars move while it listens, the library button's books lean on hover (the Zen sprite is gone).

Agent icons (2026-12-22, the user's choice): the agent is a round helmet with a visor and two eyes. `agent` is the
helmet alone (one agent to chat with), `new-agent` is the helmet under the plus badge, and `agents` is a board of
tiles with the helmet as one of them: all your agents and their chats, running or open. `web-chat` is a browser
window with a bubble in front. The helmet's parts are in `shapes.py` (`helmet`, `small_helmet`, `visor`), and its
eyes are the named layer that moves while an agent works. The panel layout pictures come in both sides
(`float` / `float-left`, `panel-right` / `panel-left`, `panel-beside` / `panel-beside-left`) and `swap-sides` moves a
panel across; `split` (pages side by side) is a different meaning and keeps its drawing.

Download panel icons (2026-12-22): `connections`, `file-check`, `activity-log`, `command-line`, `open-file`, `choose`,
`by-type`, `playlist`, `look-up-video`, `trim`, `chapters`, `cover-art` and `skip-sponsors`. Two events were added for
them, for icons on a control tile: `IconEvent::Swing` (`ICON_SWING`, the bell) and `IconEvent::Enable` (`ICON_ENABLE`,
the drawing puts itself together: chapters in a row, the record out of its sleeve, the hop over the sponsor). They play
when a control comes on, never on hover or at rest. `look-up-video`'s lens moves only while a video is looked up.

The add, torrent and archive panels (2026-12-22) added `numbered-links`, `link-list`, `upload`, `peers`, `tracker`,
`pieces`, `in-order`, `find-peers`, `archive-locked`, `show-text` and `hide-text`. `find-peers` draws pieces to its
magnet while a file list is asked for. `tracker` (it calls), `pieces` (they land), `in-order` and `upload` play
`IconEvent::Enable`; a `RoundAction` plays its icon once a press with `.plays()`.

Settings and the space colour picker (2026-12-23) added `tint`, `blur`, `transparency`, `adaptive-glass`, `frame-rate`,
`swipe`, `pinch`, `edge-hover`, `flash-toolbar`, `slide-sidebar`, `media-keys`, `recent-tabs`, `sleeping-tab`,
`container`, `new-tab-top`, `video-out`, `add-color`, `remove-color`, `harmony` and `texture`. Three kinds of layer move
for them in `IconEvent::Enable`: `level` rises (the drop fills), `glide` slides in from the side it comes from, and
`finger0` / `finger1` spread or swipe. A tile's icon plays when its setting comes on, and a disc of `PageHead` when it
lands.

### Menus

Every row of every menu has an icon, in submenus as well (user decisions, 2026-12-10 for the top level and 2026-12-22
for submenus, over the macOS 27 advice in section 5). That includes the generic commands (`undo`, `cut`, `copy`,
`print`, `quit`) and rows that only say something, such as "No recently closed windows" (`info`).

- **One table.** `ui/chrome/menus/row_icon.rs` picks and draws the icon for the app menu and the context menus alike, so
  a row looks the same in both.
- **On/off rows** keep their icon and show their check at the end of the row, before the shortcut.
- **Rows that name something** have that thing's icon: a space's or a folder's own, a chat site's logo, an extension's
  icon, a device's kind. A language has its code (EN, ID) in the icon's place.
- **Colour.** The secondary text colour, fainter on a row that is off limits. The labels line up behind the icon column.

Two tests hold every menu to it (`context_menu.rs`, `every_menu_item_has_an_icon` and `every_menu_icon_is_drawn`), over
every menu in every state that changes its rows (`BrowserCore/src/menu_samples.rs`): a menu that is added goes in there.
Submenus are marked with `chevron-right`.

### Adding an icon

1. Name the meaning and check it isn't taken (the gallery's Icon Table has a search box).
2. Draw it in `interface.py`: `@icon("name", "What it means", duotone=..., motion=..., aliases=(synonyms only))`.
3. Run `Meta/icons/build.py --sheet /tmp/sheet`, look at it at every size, then
   `zendia.py gallery -- --section icons` to see it beside text, on dark and on glass.

### The gallery

`zendia.py gallery -- --section icons`: **Interface Icons** (every meaning at 12, 16, 20 and 32px with its meaning,
and a settings panel: size, light, dark or glass over a busy wallpaper, colour, duotone, Increase Contrast, labels
hidden for the metaphor test, beside text, Reduce Motion, duotone strength and progress), **Animated Icons** (every
motion playing on its own), **Space Icons** and **Synonyms**.

## Sources

- Apple HIG: Icons, SF Symbols, Menus, Toolbars, Materials (read through developer.apple.com's JSON data)
- Apple WWDC25: "Meet Liquid Glass" (219), "Get to know the new design system" (356), "What's new in SF Symbols 7"
  (337), "Say hello to the new look of app icons" (220), "Create icons with Icon Composer" (361):
  https://developer.apple.com/videos/play/wwdc2025/
- Nikita Prokopov, "It's hard to justify Tahoe icons": https://tonsky.me/blog/tahoe-icons/
- TidBITS, "How Tahoe's Menu Icons Undermine Usability":
  https://tidbits.com/2026/01/06/how-tahoes-menu-icons-undermine-usability/
- Rogue Amoeba, "Removing Tahoe's unwanted menu icons":
  https://weblog.rogueamoeba.com/2026/01/10/removing-tahoes-unwanted-menu-icons/
- MacRumors, "macOS 27 Golden Gate reverses a divisive Tahoe design choice":
  https://macrumors.com/2026/06/11/macos-27-golden-gate-menu-items/
- Daring Fireball, "macOS 27 Golden Gate removes the dumb icons from menu items":
  https://daringfireball.net/2026/06/macos_27_golden_gate_removes_the_dumb_icons_from_menu_items
- Font Awesome, "Duotone Icons": https://docs.fontawesome.com/web/style/duotone
- Telerik Design System, iconography styles and guidelines:
  https://www.telerik.com/design-system/docs/foundation/iconography/styles-and-guidelines/
- NN/g, "Executing UX Animations: Duration and Motion Characteristics": https://www.nngroup.com/articles/animation-duration/
- NN/g, "The Role of Animation and Motion in UX": https://www.nngroup.com/articles/animation-purpose-ux/
- WCAG 2.2: 1.4.11 Non-text Contrast, 2.2.2 Pause, Stop, Hide, 2.5.8 Target Size (Minimum)

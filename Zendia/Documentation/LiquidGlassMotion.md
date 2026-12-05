# Liquid Glass: motion and physics (research)

How Liquid Glass moves: the press, the bounce, the gel-like stretch, materializing, morphing and merging, and the
spring maths underneath. This builds on `LiquidGlassResearch.md` (where glass goes and how it stays legible) and
`LiquidGlassPort.md` (the material). Research done 2026-12-05.

**Short version.** Apple publishes the *behaviour* (WWDC25) and the *spring model* (WWDC23), but no constants for
Liquid Glass itself. Our module had the right engine (exact springs that keep their speed when retargeted) and
glisse's tuned numbers; what it lacked was mostly about **gesture velocity**: handing the pointer's speed to the
spring on release, rubber-banding at the ends, picking by projection, stretching the lens with speed, and morphing one
shape into another. All of it is now built (section 9, 2026-12-05) and shown in the gallery's Physics state.

## 1. What Apple says glass does when it moves

Quotes are from the WWDC25 transcripts (219 "Meet Liquid Glass", 323 "Build a SwiftUI app with the new design",
284 "Build a UIKit app with the new design", 356 "Get to know the new design system").

| Behaviour | Apple's words | Source |
| --- | --- | --- |
| Press | "Liquid Glass responds to interaction by instantly flexing and energizing with light." It has "an inherent gel-like flexibility" | 219, 1:29 |
| Press light | "The material illuminates from within … Starting right under your fingertips, the glow spreads throughout the element", and onto nearby glass | 219, 10:31 |
| Interactive glass | "Glass reacts to user interaction by scaling, bouncing, and shimmering" (`.glassEffect(.regular.interactive())`); "When tapping the button, it scales and bounces" | 323, 19:21; 284, 19:15 |
| Lift while touched | "Elements can even lift up into Liquid Glass temporarily … This lets the resting state stay visually quiet, while it comes to life on touch." Toggles, segmented pickers and sliders "transform into liquid glass during interaction" | 219, 1:29; 323, 0:00 |
| Sliders | Sliders "preserve momentum and stretch when they are moved" | 284, 17:24 |
| Appear / disappear | "Instead of fading, Liquid Glass objects materialize in and out by gradually modulating the light bending and lensing." In UIKit: animate `effect` to/from nil, "Always prefer setting the effect property over the alpha"; fade the content on the glass separately | 219, 1:29; 284, 19:15 |
| Merge | "As long as there is space between them, they appear as two separate views. Only if they get closer, they start merging like small droplets of water." The container's `spacing` sets the distance. "When animating into an overlapping frame, glass views combine into a single shape" | 284, 19:15 |
| Split | "First, add them to the same position without animation. Then, animate them out together!" Badges expand with "fluid morphing" and are "re-absorbed gracefully" (`glassEffectID` in one `GlassEffectContainer`) | 284; 323, 19:51 |
| Morph between states | "As you go between states in an app, Liquid Glass dynamically morphs between the controls in each context" | 219, 1:29 |
| Menus, popovers, sheets | "When showing a menu, the bubble simply pops open to reveal the content contained within … keeps everything right where you just tapped." "The button morphs into the overlay." Sheets and dialogs "morph out of the buttons that present them"; an action sheet "springs from the action itself" | 219; 284, 13:31; 323; 356, 6:16 |
| Sheets as they grow | Dragged upward, glass "subtly recedes, becoming more opaque and gently growing in size"; at full height it becomes "opaque and anchoring to the edge of the screen" | 356, 6:16; 323 |
| Tab bar | Can "minimize on scroll" down and "re-expands when scrolling in the opposite direction"; its accessory animates down inline | 323, 5:07; 284, 1:55 |
| Adapting while content moves | Glass changes "from light to dark" as you scroll; "As text scrolls underneath, shadows become more prominent"; small glass flips, large glass doesn't | 323, 0:00; 219, 6:00 / 10:31 |
| Lights | "On interactions, such as locking and unlocking your phone, these lights move in space"; sometimes they follow device motion | 219, 10:31 |
| Focus | When the window loses focus, glass "shifts its appearance and visually recedes" | 219, 10:31 |
| Reduce Motion | "Decreases the intensity of some effects and disables any elastic properties for the material" | 219, 10:31 |

`glassEffectTransition` has three options, `matchedGeometry` (the default: morph by shared ID), `materialize` and
`identity` (none). This is from SwiftUI's API listing; no session explains it further.

**Not published anywhere:** durations, curves, spring constants, scale amounts or stretch limits for any of the
above. No WWDC26 session or report says iOS 27 / macOS 27 changed the motion (the changes were transparency and
contrast). Everything numeric below comes from Apple's general spring model, glisse, or other people's
recreations, and is labelled as such.

## 2. The physics: Apple's spring model

Since iOS 17 a spring is SwiftUI's default animation. Apple describes a spring by two numbers people can reason
about rather than by mass, stiffness and damping (WWDC23 "Animate with springs"; SwiftUI `Spring` docs).

- **Duration** (perceptual): how fast it feels. It is "chosen to be predictable and not move around, even as the
  other parameters of a spring change." It is *not* the settling time; for bouncy springs it is roughly the period
  of one oscillation.
- **Bounce**, from -1 to 1: 0 is critically damped (no overshoot), 1 oscillates forever, negative is overdamped.
  Apple's guide: 0 is smooth, about 0.15 is "a little more brisk", about 0.3 is noticeably bouncy, above about 0.4
  "may feel too exaggerated for a UI element". "When you're not sure, use a spring with bounce 0."

Converting (mass 1; the talk's slide is garbled in the transcript, this is the form Flutter's
`SpringDescription.withDurationAndBounce` implements to match SwiftUI, and it agrees with the Fluid Interfaces
sample code):

```
stiffness k    = (2π / duration)²
damping ratio ζ = 1 − bounce            (bounce ≥ 0)
                = 1 / (1 + bounce)      (bounce < 0)
damping c      = 2 ζ √k   =  4π ζ / duration
```

The older `response` / `dampingFraction` pair is the same thing: **response = duration, dampingFraction = 1 − bounce.**
Apple's documented defaults:

| Animation | response (duration) | damping ratio | Notes |
| --- | --- | --- | --- |
| `.default` (iOS 17+) | 0.55 s | 1.0 | Before iOS 17 it was ease-in-out |
| `.spring()` | 0.5 s | 0.825 | `blendDuration` 0 |
| `.interactiveSpring()` | 0.15 s | 0.86 | `blendDuration` 0.25: for values driven by a finger |
| `Spring()` | 0.5 s | bounce 0 | |
| `.smooth`, `.snappy`, `.bouncy` | not published | | Docs say only: no bounce, "small amount of bounce", "higher amount of bounce" |

Three rules from the same talk matter more than the numbers:

1. **Retargeting keeps velocity.** "A spring animation uses the velocity it had when it was retargeted as the initial
   velocity towards its new destination." This is what makes interrupted motion feel smooth.
2. **Gestures hand their velocity to the spring.** SwiftUI "will now automatically track velocities any time a
   gesture is changing properties."
3. **Finish on the perceptual duration, not the settling time.** "You shouldn't wait for the settling duration for
   user-facing changes"; completions fire at the perceptual duration.

## 3. The physics: fluid gestures (WWDC18 "Designing Fluid Interfaces")

The talk behind all of Apple's gesture motion since iPhone X:

- **Instant response, 1:1 tracking, redirectable at any time.** "Everything needs to respond instantly"; "we built a
  fully redirectable interface."
- **Bounce only when the gesture has momentum.** A tap with no direction lands critically damped; a flick may
  overshoot (the talk's examples: 100% damping for a tap, 80% for swipe-to-dismiss).
- **Avoid "duration" for elastic behaviour**: think in damping and response.
- **Rubber-banding** "softly indicates boundaries": past an edge, movement is resisted rather than stopped.
- **Projection**: on release, find where the object *would* come to rest, then pick the target nearest that point.
  The sample code (Pip.swift):

  ```
  project(v, rate) = (v / 1000) · rate / (1 − rate)      v in points per second
  ```

  `UIScrollView.DecelerationRate.normal` = 0.998 (loses 0.2% of its speed each millisecond) and `.fast` = 0.99,
  so the projected distance is about v × 0.5 s (normal) or v × 0.1 s (fast).
- **Rubber band formulas.** The sample code uses `offset^0.7`. The formula usually quoted as UIScrollView's
  (reverse-engineered by Grant Paul, not confirmed from a primary source here) is
  `f(x) = (1 − 1 / (x·c/d + 1)) · d`, with c = 0.55 and d the view's size: the further past the edge, the less
  it moves, never more than d.
- The sample's springs: snapping after a flick `damping 1, response 0.4` with the gesture's velocity; a flick's
  continuation `damping 0.8, response 0.3`, velocity relative to the distance left (`|v| / distance`, capped at 30);
  rubber-band release `damping 0.6, response 0.3`.

## 4. How others recreate the gel and the bounce

None of these claims to have measured Apple's values; they are tuned by eye. They show the usual building blocks.

| Source | Press | Drag deformation | Lens / jelly |
| --- | --- | --- | --- |
| glisse (our port, `press.rs`) | Grows 6 px on the longer side; light under the pointer, in at once, out over 220 ms | Stretches along the drag and squashes across it (rubber term `1 − 1/(1 + len/h/(5·aspect))`, up to 6 px), follows the pointer up to 8 px | Tab lens lifts on its own spring; slider thumb lifts into a lens |
| Kyant, AndroidLiquidGlass (`LiquidButton.kt`) | Scale `1 + 4dp / height` | Follows the drag `max · tanh(0.05 · offset / max)` (max = the smaller side); stretch up to `4dp / height` along the drag angle | |
| Teodor Avadani, web tab bar (dev.to) | | | Lens follows on a spring (k 380, c 26, ζ ≈ 0.67); widens with speed `66 + min(92, v/9)` px and thins `52 − min(10, v/90)`: not area-preserving; label magnified 1.42× |
| kizaki-R, Compose tab bar | Lens lifts to 1.42 × 1.40 | | Tap slide spring (0.85, 450), jelly stretch 0.75 limited to 0.2 |
| Material 3 (for comparison) | | | Springs split into *spatial* (position, size, shape) and *effects* (colour, opacity); see below |

Material 3's springs are a useful outside reference because they separate what may bounce from what may not:

| M3 token | Standard ζ / k | Expressive ζ / k | As Apple duration / bounce (standard; expressive) |
| --- | --- | --- | --- |
| Spatial fast | 0.9 / 1400 | 0.6 / 800 | 0.17 s / 0.1; 0.22 s / 0.4 |
| Spatial default | 0.9 / 700 | 0.8 / 380 | 0.24 s / 0.1; 0.32 s / 0.2 |
| Spatial slow | 0.9 / 300 | 0.8 / 200 | 0.36 s / 0.1; 0.44 s / 0.2 |
| Effects fast / default / slow | 1.0 / 3800, 1600, 800 | same | 0.10, 0.16, 0.22 s / 0 |

**Effects never bounce.** Colour, opacity, blur, tint and light overshooting reads as flicker. Only geometry
(position, size, scale, shape) gets bounce.

## 5. Our springs in Apple's terms

All of these came from glisse. Converted with section 2 (duration = 2π/√k, bounce = 1 − c / (2√k)):

| Spring | k / c | Duration | Bounce | Comparable to |
| --- | --- | --- | --- | --- |
| Tab lens slide, at rest (`REST`) | 1024 / 58.9 | 0.20 s | 0.08 | M3 standard spatial fast |
| Tab lens lift, at rest | 676 / 47.8 | 0.24 s | 0.08 | |
| Tab lens slide, dragging (`DRAG`) | 2500 / 94 | 0.13 s | 0.06 | `.interactiveSpring` (0.15 s, ζ 0.86) |
| Tab lens lift, dragging | 576 / 44.2 | 0.26 s | 0.08 | |
| Press, pressing (`POINTER.press`) | 417.6 / 29.2 | 0.31 s | **0.29** | Apple's "noticeably bouncy" |
| Press, releasing (`POINTER.release`) | 230 / 23.7 | 0.41 s | **0.22** | |
| Slider thumb lift | 2000 / 80 | 0.14 s | 0.11 | |
| Materialize (`use_presence`, a curve, not a spring) | | in 0.38 s, out 0.26 s | | `cubic-bezier(.2,.8,.2,1)` in, `(.4,0,1,1)` out |

So glisse already follows Apple's rule: **movement between places barely bounces (0.06–0.11); only the gel answer to
a press is bouncy (0.22–0.29).** That is the "flex" in "instantly flexing". It is a sound base to keep.

`spring.rs` already does the hard parts right: it solves the spring exactly for the time since the last frame (so it
moves the same at 60, 144 or 240 Hz), and a retargeted spring keeps its velocity (rule 1).

## 6. What a gel needed (the analysis; section 9 says how it was built)

### 6.1 Release velocity

No gesture in the module measured the pointer's speed. The press's springs already kept their own speed when let go
(they chase the pointer, and retargeting keeps velocity), but the tab lens settled from its drag spring's lag, and the
slider thumb, which followed the pointer exactly, stopped dead: a flick felt the same as a slow drag.

Needed: a **velocity tracker** (pointer samples from the last ~100 ms, speed from a least-squares fit; nothing if the
pointer stood still before release) and passing that velocity to the spring (`Spring::set(target, false, Some(v))`).
For springs on a 0..1 value, pass `v / distance`.

### 6.2 Rubber band at the ends

The tab lens is clamped hard at the first and last tab (`clamp(0.0, last)` in `tab_bar.rs`), and the slider thumb
stops dead at its ends. Past the end the lens should move with resistance (`f(x) = (1 − 1/(x·0.55/d + 1))·d`, d
about one tab width) and spring back on release with bounce ~0.3: the one place a bounce is called for, because
the gesture has momentum and the bounce tells you there's nothing further.

### 6.3 Projection when picking

On release the tab bar picks the tab under the lens (`(position / slot).round()`). A quick flick toward the next
tab that lets go short of the halfway point falls back. Picking the tab nearest `position + project(v)` fixes that.
Use the *fast* rate (0.99, about v × 0.1 s): the normal 0.998 projects half a second ahead, which overshoots a
three-tab bar. The same applies to segmented controls and to sheets/panels that snap between detents (those can use
the normal rate).

### 6.4 Stretch with speed, and the jelly wobble

Apple's tab lens and slider "stretch when they are moved". Today our lens keeps its shape while it slides; only
the press stretches it, and only against where the press began.

A recipe that matches the look and keeps the glass from looking like rubber:

```
s       = 0.22 · (1 − 1 / (1 + |v| / 1400))     // stretch share: half its most at 1400 px/s, levelling off at 22%
along   = 1 + stretch.value                    // in the direction of travel
across  = 1 / along                            // keep the area: glass is a liquid, not a balloon
stretch = spring(target = s, duration 0.3 s, bounce 0.3)
```

The stretch runs on **its own underdamped spring** whose target follows the speed. When the lens stops, the target
drops to 0 and the spring overshoots a little below it: the lens squashes once and settles. That is the jelly; no
separate wobble term is needed. Keep the area constant (unlike the dev.to recreation): a lens that grows while it
moves reads as a bug. The cap and divisor are starting points to tune in the gallery, not measured values.

### 6.5 Morphing one shape into another

`GlassGroup` merges shapes with a smooth minimum as they come within `spacing`: the droplet merge is done. What is
missing is Apple's `glassEffectID` / `matchedGeometry`: one piece of glass that *becomes* another (a button into its
menu, a toolbar item into a popover, badges absorbed into a button).

Apple publishes no timings for this. A design that fits what Apple shows:

- One glass shape animates its rect (x, y, width, height) and corner radius from the source's to the destination's,
  on spatial springs (open ~0.35 s with bounce ~0.15; close ~0.3 s with no bounce). Corners follow the concentric
  rule as the size changes (`corners.rs`).
- The content does not morph. The source's content fades out over the first ~30% of the morph; the destination's
  fades in over the last ~50%, effects-spring style (no bounce). The menu "pops open to reveal the content".
- The glass's light, tint and adaptation don't animate with the shape (in a `GlassGroup` all shapes share one
  material), so the colour never overshoots while the shape bounces.
- Split and absorb come for free once positions are springs inside a `GlassGroup`: start the pieces at the same spot
  (merged into one shape by the smooth minimum) and spring them apart; reverse to absorb.
- With Reduce Motion: no shape morph. The destination materializes as a fade in place.

### 6.6 Smaller items

- **Completion at the perceptual duration.** `Spring` had no "done" signal; things like removing a closed menu need
  one, and it should fire at the duration, not when the tail settles (rule 3).
- **One spec type.** Springs were written as raw stiffness/damping pairs in each file. A `SpringSpec { duration,
  bounce }` that converts once (section 2), with Reduce Motion applied in one place (bounce → 0, stretch and drift
  off), would make the whole UI tunable from one table.
- **Materialize** stays a curve (it is a pure effect, and the asymmetric in/out timing is right).
- **Sheets and panels** that grow (Zendia's site panel, downloads popover): opacity and size should follow the
  gesture's position, not a timer, as Apple's sheet does when dragged.
- **Minimizing on scroll** (tab bar collapsing): the earlier research found that controls that move or hide hurt
  usability (`LiquidGlassResearch.md` §6.5). If Zendia ever does it, opt-in, smooth (bounce 0), and never for the
  address field.

## 7. Rules for Zendia

1. **Only geometry bounces; effects never do.** Light, tint, opacity, blur, colour, adaptation: critically damped
   or a curve.
2. **Bounce follows momentum.** A click lands with ≤ 0.1 bounce. A drag or flick released with speed, or a rubber
   band past an end, may use up to ~0.3. Nothing above 0.4.
3. **Press answers at once** (light in on the same frame, gel flex on the press spring); release eases out.
4. **Every gesture hands its velocity to the spring on release**, and every target change mid-flight keeps the
   current velocity.
5. **Pick by projection, resist at the ends.**
6. **Nothing moves at rest.** No idle shimmer, pulse or wobble (NN/g: "motion for motion's sake is not usability").
   True of the module: nothing redraws once settled.
7. **Reduce Motion** removes elasticity (bounce 0, no stretch, no drift, no lift, no throw, no rubber band, no shape
   morph; materialize becomes a fade) but keeps the light, so presses are still acknowledged.
8. **Frame-rate independent.** Keep solving springs exactly per frame; never step them with a fixed dt.

## 8. Gap table and suggested order

| # | What | State | Where |
| --- | --- | --- | --- |
| 1 | Exact springs, retargeting keeps velocity | Done | `spring.rs` |
| 2 | Press: light, gel flex and stretch, follows the pointer | Done (glisse) | `press.rs` |
| 3 | Tab lens and slider thumb lift into glass while held | Done (glisse) | `tab_bar.rs`, `slider.rs` |
| 4 | Materialize / dematerialize | Done | `glass.rs` `use_presence` |
| 5 | Droplet merge, press light spreading to neighbours | Done | `group.rs` |
| 6 | Reduce Motion | Done for press, tab lens, slider, materialize | `appearance.rs` + each control |
| 7 | `SpringSpec { duration, bounce }`, motion tokens in one table, Reduce Motion applied centrally | Done | `motion.rs` |
| 8 | Velocity tracker; velocity handed to springs on release | Done | `motion.rs`, `tab_bar.rs`, `slider.rs`, `sheet.rs` |
| 9 | Rubber band past the ends | Done | `tab_bar.rs`, `slider.rs`, `sheet.rs` |
| 10 | Projection when picking a tab or detent | Done | `tab_bar.rs`, `slider.rs`, `sheet.rs` |
| 11 | Stretch with speed + jelly settle (area-preserving) | Done | `spring.rs` (`Spring::jelly`), `tab_bar.rs`, `slider.rs` |
| 12 | Morph between shapes (`glassEffectID`), menus/popovers popping out of their button, split/absorb | Done | `group.rs` (`GroupShape::out_of`) |
| 13 | Completion at perceptual duration | Done | `spring.rs` (`Spring::arrived`) |
| 14 | Sheet/panel glass following the drag position | Done | `sheet.rs` (`GlassSheet`) |

## 9. As built (2026-12-05)

**`motion.rs`** holds everything tunable. `SpringSpec::new(duration, bounce)` or `SpringSpec::physics(k, c)` (glisse's
springs stay byte-exact), converted as in section 2; `.motion(reduce_motion)` takes the bounce out. The tokens:

| Token | Spring | Used for |
| --- | --- | --- |
| `SELECT`, `SELECT_LIFT`, `TRACK`, `TRACK_LIFT` | glisse's REST/DRAG | Tab lens |
| `PRESS`, `RELEASE`, `THUMB_LIFT` | glisse's | Press flex, group press growth, slider lift |
| `FOLLOW` | 0.07 s, bounce 0 | A thumb or sheet following the pointer (stiff enough to feel attached, smooth enough to have a speed) |
| `GLIDE` | 0.45 s, 0.1 | A thrown slider thumb gliding to rest |
| `REBOUND` | 0.4 s, 0.3 | Springing back from past an end |
| `JELLY` | 0.3 s, 0.3 | The stretch with speed and the squash as it stops |
| `MORPH_OPEN`, `MORPH_CLOSE`, `MOVE` | 0.38 s / 0.15; 0.3 s / 0; 0.35 s / 0.1 | Shapes growing out of / back into others; moving in a group |
| `DETENT` | 0.42 s, 0.08 | A sheet settling on a height |

Also there: `STRETCH_MOST` 0.22 and `STRETCH_HALF_SPEED` 1400 px/s, `RUBBER` 0.55, `DRAG_SLOP` 6 px,
`CONTENT_FADE` 0.2 s; `project`, `rubber_band` / `rubber_clamp`, `pick_detent`, `stretch_for`; and `VelocityTracker`.
The tracker measures a release by adding the release itself as a sample (`release(x, y)`): a pointer held still before
letting go then has only that sample in its last tenth of a second and throws nothing. Measuring "time since the last
move" at release instead fails whenever a frame is slow, because events are handled late.

**Controls.**

- Tab bar: past the first or last tab the lens rubber-bands (against half a tab); let go, it picks the tab nearest
  where it would come to rest (fast rate), carries the pointer's speed into `SELECT`, or `REBOUND` if it was pulled past
  an end; the lens stretches along its travel with its speed (`Spring::jelly`), keeping its area.
- Slider: the thumb follows the pointer on `FOLLOW`, rubber-bands past the ends (against half a thumb), and when let
  go glides on to where the throw would stop (fast rate), and the value is set there at once; it stretches with speed.
- `GlassGroup`: `GroupShape::out_of(key)` makes a shape grow out of another when added and go back into it when
  removed; a shape removed while another is added out of it turns into that one (More into its menu). Content keeps
  its own size, centred on the morphing glass and clipped to it, fading out over the first 35% of a leave and in over
  the second half of an arrival. A shape brought back before it had gone morphs out again. `animate_layout(true)`
  springs shapes to new places; off by default, for callers that move shapes themselves. The press growth now runs on
  the press springs. With Reduce Motion, shapes swap in place and the new content fades in over 0.2 s.
- `GlassSheet::new(detents)`: dragged anywhere on it; its inset (8 → 0 px), corners (28 → 18) and tint (its Regular
  glass → an opaque surface) follow its height; rubber-bands past the top and bottom (against 120 px); let go, it picks
  a height by projection (normal rate) and settles on `DETENT` or `REBOUND`.
- Press (`press.rs`): unchanged, now named from the tokens.
- Slow motion: `set_time_scale(0.1)` or `ZENDIA_SLOW_MOTION=10` slows every spring and transition (the Physics
  state has a switch).

**QA (2026-12-05).** Unit tests: SwiftUI's conversion (Apple's example `Spring(duration: 0.5, bounce: 0.3)` = k 157.9,
c 17.6), glisse's springs in Apple's terms, Reduce Motion never bounces, projection and rubber band, the tracker
(including a late release and a held one), the spring against its closed-form solution at 60, 144 and 240 Hz, the jelly
stretching and squashing once, arrival at the perceptual duration, the morph bookkeeping (open, revived mid-leave,
close, split, absorb, Reduce Motion) and the sheet's rise and tint. Under Xvfb (software rendering, release build),
driven with XTEST, screenshots at 10× slow motion: the menu grows out of More (glass first, content late) and back;
badges split as one blob and are absorbed; the tab lens and the lab's pill stretch and squash; a 28 px flick picks the
next tab, a press without moving keeps its tab, a drag past the last tab rubber-bands and bounces back; the slider
glides on after a throw and gives past its end; the sheet rubber-bands past its top and bottom and settles on its
heights, opaque at the top; with Reduce Motion the lens slides without stretching. All ten Liquid Glass states clicked
through twice in one run without a panic; at rest afterwards the gallery used 1 CPU tick in 5 s (nothing redraws once
settled).

**Not verified here.** Flicking the *sheet*: under software rendering a full-width glass face takes ~0.3 s a frame, so
the release is handled long after the last move and reads as a held pointer (the tracker's tests cover the logic, and
the tab bar's flick worked). Check it on real hardware. Apple's own numbers remain unmeasured (no iOS device on Linux);
the new tokens are tuned by eye in the Physics state.

## Sources

- Apple, WWDC25 "Meet Liquid Glass" (219): https://developer.apple.com/videos/play/wwdc2025/219/
- Apple, WWDC25 "Build a SwiftUI app with the new design" (323): https://developer.apple.com/videos/play/wwdc2025/323/
- Apple, WWDC25 "Build a UIKit app with the new design" (284): https://developer.apple.com/videos/play/wwdc2025/284/
- Apple, WWDC25 "Get to know the new design system" (356): https://developer.apple.com/videos/play/wwdc2025/356/
- Apple, WWDC23 "Animate with springs" (10158): https://developer.apple.com/videos/play/wwdc2023/10158/
- Apple, WWDC18 "Designing Fluid Interfaces" (803): https://developer.apple.com/videos/play/wwdc2018/803/
- SwiftUI docs: `Animation.default`, `spring(response:dampingFraction:blendDuration:)`, `interactiveSpring`,
  `Spring.init(duration:bounce:)`, `smooth` / `snappy` / `bouncy` (developer.apple.com/documentation/swiftui, read as `.md`)
- Flutter, `SpringDescription.withDurationAndBounce`:
  https://api.flutter.dev/flutter/physics/SpringDescription/SpringDescription.withDurationAndBounce.html
- Nathan Gitter, fluid-interfaces sample code (Pip.swift, Momentum.swift, Rubberbanding.swift, Spring.swift):
  https://github.com/nathangitter/fluid-interfaces
- UIScrollView deceleration rates: https://teletype.in/@swift-discipline/uiscrollview-deceleration
- Android Compose Material 3 motion tokens (`ExpressiveMotionTokens.kt`, `StandardMotionTokens.kt`):
  https://github.com/androidx/androidx/tree/androidx-main/compose/material3/material3/src/commonMain/kotlin/androidx/compose/material3/tokens
- Kyant, AndroidLiquidGlass `LiquidButton.kt`: https://github.com/Kyant0/AndroidLiquidGlass
- Teodor Avadani, "A liquid glass tab bar: the magnifying lens is a scaled copy of the bar":
  https://dev.to/teodoravadani/a-liquid-glass-tab-bar-the-magnifying-lens-is-a-scaled-copy-of-the-bar-2g65
- kizaki-R, LiquidGlassTabBar-Android: https://github.com/kizaki-R/LiquidGlassTabBar-Android
- conorluddy, LiquidGlassReference (`glassEffectTransition` options): https://github.com/conorluddy/LiquidGlassReference
- glisse (our material's source): https://github.com/0kzh/glisse

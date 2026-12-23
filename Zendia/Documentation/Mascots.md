# Mascots

A mascot sits in the corner and shows the vim mode. There are three, and people choose one in Settings › Vim Mode:

| Mascot | What it is |
| --- | --- |
| Pip (default) | The logo with eyes: a disc in a glass bowl. The glass becomes what each mode needs: a bowl, a cursor, a shelf |
| Duo | Two halves, one of them glass, that move as a pair |
| Drop | A drop of glass with a warm heart inside |

They replaced the six-cell flower, of which only the letters are left (`mascot_data.rs`).

## How it works

- The choice is `BrowserModel::statusline.mascot`. The command `statusline.set_mascot` and the setting `vim.mascot` change
  it, and `<profile>/vim.conf` keeps it as `mascot=pip`. It works with vim mode off, so it can be chosen before vim is.
- A character is seven poses in `UI/Freya/src/ui/vim/mascot.rs`, one for each mode. A pose is twenty numbers: a coloured body,
  a piece of glass and the eyes. Springs move the numbers.
- The glass is Zendia's Liquid Glass, not a drawing of it (`ui/liquid_glass/field_glass.rs`, which merging shapes use too).
  It frosts and bends the body and the page behind it, thickens over dark pages, and follows the transparency, Reduce
  Transparency and Increase Contrast settings. It is washed with the mode's colour and has no bright line around it.
- The letters are the flower's own (`mascot_data.rs`), with a `w` drawn to match for window mode.
- Settings has the same `VimStatusline`, over its page and not over its list of pages. That window handles its own keys, so
  it says which mode and keys to show with `VimStatusline::input`. Don't draw a bare `VimMascot` in a corner: it would do
  none of what is below.

## Movement

- Changing mode, popping in and out, resting small, blinking, and a bounce for each key of a chord.
- While it is awake its eyes follow the pointer, and it moves a little in its mode's way for up to six
  seconds.
- The glass circles every 8.5 seconds while an agent works, and the mascot hops when one finishes.
- It dozes off after 90 seconds without a key or a pointer movement.
- It is never in the way: it steps aside to the other corner of the page when the pointer reaches it, and ducks while the
  page scrolls.
- Beside it stands the name of the profile for two seconds, when somebody arrives from another profile's window
  ([Profiles.md](Profiles.md)).
- With Reduce Motion it changes pose at once and does none of the rest.

At rest it asks for no frames, apart from a blink every few seconds. Keep it that way: an animation that never stops keeps
the whole window drawing.

## Onboarding

Onboarding ([Onboarding.md](Onboarding.md)) draws the mascot on its own stage with `MascotFigure`, the same character without
the element around it: whoever holds it says when it moves, hops and blinks. Pip offers to show people around, and whoever
keeps the keys meets their mascot there and can take another.

## Adding a character

Add it to `Mascot` in `Libraries/BrowserCore/src/input_state.rs` with its name and description, and its poses to
`mascot.rs`. The picker, the setting and the command take it from there. The gallery shows each one under
`vim-statusline`.

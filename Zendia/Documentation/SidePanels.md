# Side panels: when a sliding panel hides

The agent panel, the Agents panel, web chat and extension panels share one frame (`UI/Freya/src/ui/panels/mod.rs`) and
three layouts: Float, Slide and Split. Slide is the one that hides itself. Its rules are in
`UI/Freya/src/ui/panels/auto_hide.rs`.

**A panel hides for a pointer that left it, never for one that hasn't arrived yet.**

| How it opened | It stays until |
|---|---|
| A key, a button, a command, a drop, a captured region, an agent | The pointer has been in it and left again, or the page is clicked |
| The pointer resting on its edge stick | The pointer leaves, or the page is clicked |
| Asked for again while open, or moved to the other side | As if it had just been opened |

What counts as leaving:

- The panel, the gap to its window edge and 24 px of the page beside it are all "in". Hiding waits another 400 ms, and
  coming back cancels it.
- The place is where the panel rests, not where its animation has got to.
- Panels stacked on one side count as one. Hiding the outer one would pull the others from under the pointer. (Opening one
  of the built-in panels replaces another on its side; moving one there stacks them.)
- While a mouse button pressed in the panel is still down, nothing hides: a text selection may run past the edge.

What holds it open with the pointer away:

- **Writing**: the agent's composer has the keyboard and holds text or an attachment, or the web chat was typed into. A
  click on the page still hides it, and the draft is kept.
- **Being busy** (`panel_is_busy`): an open menu, dictation, a question from the agent, a file dialog, resizing. Here a
  click on the page doesn't hide it either.
- **Dragging**: while anything is dragged, from Zendia, a page or another application, no panel hides (`DragWatch`). The
  same holds while the button is down since a press on the page. When the drag is dropped or given up, the pointer's
  place then counts: outside a panel it had been in, that panel hides.

Dragging something onto a closed panel's stick, or within 16 px of it, opens the panel so it can be dropped there. The
Agents panel takes no drops and stays closed. On Wayland the compositor has the pointer during a drag and Zendia gets no
pointer events, so both follow the drag's own position. A tab dragged there doesn't bring back a floating sidebar on the
same side.

A click on the page is a press and release within 6 px. Selecting text or dragging a picture there is often meant for
the panel, so neither hides it. A panel that had the keyboard gives it back to the page when it hides.

**The click that leaves a focused panel isn't the website's.** While a sliding panel has the keyboard, a left click on the
page only takes the focus away and hides the panel, so no link or button is hit by mistake. The next click is an ordinary
one.

- `DockHostState::hold_page_press` decides this when the button goes down. `PageSurfaceTracker::hold_press` keeps the
  press back, and gives it to the page once the pointer has moved more than 6 px, so a selection or a drag works on the
  first try.
- Links in Reader View follow the same rule.
- A text field keeps a press to itself, so it reports it to the panel around it (`FieldPressListener`). Without that, a
  click into the composer would leave the panel without the focus.
- It doesn't apply to the other mouse buttons, to a sliding panel without the focus, or to Float and Split. Those two stay
  open beside the page while both are used, so there every click counts.

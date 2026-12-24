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

A click on the page is a press and release within 6 px. Selecting text or dragging a picture there is often meant for
the panel, so neither hides it. A panel that had the keyboard gives it back to the page when it hides.

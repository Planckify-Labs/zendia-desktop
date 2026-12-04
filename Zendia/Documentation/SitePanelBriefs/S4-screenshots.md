# S4: the screenshot tool

Owns `SP-52`. Read the parity doc's "Screenshots" and look at `08-screenshot-dark.png` to `11-screenshot-region-dark.png`.
The fork's tool is Firefox Screenshots: `modules/ScreenshotsUtils.sys.mjs`, the overlay in
`chrome/browser/content/screenshots/` (`overlay/`, `screenshots-preview.mjs`) and `localization/en-US/browser/
screenshots.ftl` in the installed build's `omni.ja`. Read them for every state, string, size and file name.

Today `site.screenshot` prints a stub line.

## Build

Drawn natively in Freya over the page view (not injected into the page):

1. **Select:** the page dims. A face icon, "Drag or click on the page to select a region. Press ESC to cancel." and a
   Cancel button in the middle. "Save visible" and "Save full page" at the top right. Hovering highlights the element
   under the pointer (its box, from the page; the automation world can answer "element box at point"); a click selects
   that box.
2. **Region:** dragging draws a dashed box with eight round handles and a size label ("600 × 300"), and ✕ / Copy /
   Download under it. Handles resize, dragging inside moves, the size label follows.
3. **Preview:** after Save visible or Save full page, the framed preview with Retry, ✕, Copy and Download.
4. **Copy** puts the PNG on the clipboard and shows Firefox's "Copied" confirmation; **Download** saves it as a
   download with Firefox's file name pattern; read both from the sources. Escape cancels at any step.

Capture through the Hub: `view_take_and_save_screenshot` and `view_save_screenshot` exist; full-page capture needs the
whole document, not the viewport (check what the WebContent side offers before adding a seam). The clipboard must take
an image; check `answer_clipboard_item` and what Freya's clipboard can do.

Started from the site panel's Screenshot tile (which closes the panel), from `site.screenshot`, and from the fork's
shortcut if it has one (Ctrl+Shift+S in Firefox).

## Acceptance

Side by side with the fork on `https://example.com/`: the select state, element hover, a dragged region resized from a
corner handle, Save visible's preview, Save full page on a long page (the whole page, not the viewport); Copy then paste
into an image editor; Download produces the file in the downloads list with the right name; Escape from each state.

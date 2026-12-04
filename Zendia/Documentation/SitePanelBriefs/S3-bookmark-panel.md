# S3: the bookmark panel

Owns `SP-02` and `SP-40`. Read the parity doc's "Bookmark panel" and look at `12-bookmark-click-dark.png`,
`13-panel-bookmarked-dark.png` and `14-bookmark-edit-dark.png`. The fork's panel is Firefox's edit-bookmark panel
(`StarUI` in `browser-places.js`, markup `#editBookmarkPanel` in `browser.xhtml`, the editor in
`places/content/editBookmark.js` in `omni.ja`) with Zen's Spaces row added (`~/zendia/src/zen/` search
`workspacesSelector`).

Today the panel's Bookmark tile calls `site.bookmark.toggle` and keeps the panel open.

## Build

- Clicking Bookmark closes the site panel and opens the bookmark panel anchored to the site button, with the fork's
  open motion.
- **Not bookmarked yet:** the bookmark is saved at once, and the panel reads "Add bookmark": a preview tile on the left
  (the page's thumbnail; the fork shows a placeholder when it has none), Name (prefilled with the page title, all
  selected, focused), Location (a dropdown: Bookmarks Toolbar, Bookmarks Menu, Other Bookmarks, recent folders,
  "Choose…", plus an expander button that shows the folder tree with "New Folder"), Spaces (the spaces the bookmark
  belongs to, with an expander that lists them as checkboxes), Cancel and Save. Cancel removes the bookmark again.
  Save (or Enter) keeps the edits and shows the toast "Saved to bookmarks".
- **Already bookmarked:** "Edit bookmark", the same fields, "Remove bookmark" and Save.
- Escape or a click outside closes it, keeping the edits made so far (read `StarUI` for the exact rule).
- The core owns bookmarks: folders, the bookmark's folder and spaces are model fields with commands
  (`bookmark.update`, `bookmark.remove`, folder creation). The Library's Bookmarks section must show the same data.
  Check what the model already has (`Bookmark` in `model.rs`, `library` code) and extend it.
- Ctrl+D opens the same panel in the fork; wire it if the port's Ctrl+D bookmarks today.

## Acceptance

Side by side with the fork: Bookmark on a new page shows "Add bookmark" with the title selected; changing the name and
folder then Save shows the toast and the Library lists it in that folder; Cancel on a new bookmark removes it; on a
bookmarked page the tile is filled and the panel reads "Edit bookmark"; Remove bookmark removes it and unfills the tile.

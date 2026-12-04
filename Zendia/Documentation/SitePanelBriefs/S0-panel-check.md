# S0: check the panel fixes against the fork

Owns the rows of `SitePanelParity.md` already marked ✓: SP-01, 03, 04, 05, 06, 07, 09, 10, 11, 12, 13, 14, 17, 18, 22,
23, 29. They were fixed on 2026-12-02 and pass the BrowserCore tests, but nobody has looked at them in the running
window yet. Your job is that look, and fixing whatever does not match.

What changed (read the diff of these files against the last commit before you start):

- `UI/Freya/src/ui/chrome/address_bar/site_panel.rs`: Share copies the URL (`address_bar.copy_current_url`) and is
  enabled only for `http`/`https`; Bookmark is always enabled with a fixed tooltip; `+` and "Add Extensions" run
  `site.get_extensions`; the `+` tile has no tooltip; "Manage" and "More" are invisible at rest and 50 % while their
  section is hovered; permission rows come first and Tracking Protection last with the filled shield; the cookies row,
  the internal-page note and "Extension Options" are gone; the Settings section hides when empty; the footer hides on
  internal pages; the pill is red unless "Secure"; rows are 42 px with a 32 px circle that alone dims to 60 % and
  scales; the vim navigation slots follow all of that.
- `Libraries/BrowserCore/src/site_info.rs`: 21 permission kinds with the fork's names and icons; pill labels "Secure",
  "Not Secure", "Extension"; `about:blank` counts as a local page; `GET_EXTENSIONS_URL`.
- `Libraries/BrowserCore/src/commands.rs`, `stub.rs`: `site.get_extensions` (switch to a tab on the store or open one).
- `UI/Freya/src/ui/chrome/toolbar.rs`: the site button is hidden on the empty tab.
- `UI/Freya/src/ui/kit/icons.rs` and `Base/res/icons/zen/`: eight `*-fill` permission icons.

## Do

1. Run the port in the real window under Xvfb (`AgentGuide.md` "The real window, with the Hub") and the fork with
   `.sppanel/ref/tools/`, same size, same sidebar side and width.
2. For each page in the parity doc's "Page states" table, open the panel on both and compare: which controls show,
   which are enabled, the pill's text, icon and colour, the sections shown.
3. Click each ✓ control on both and compare the result: Share's toast and clipboard, `+` opening or switching to the
   store tab, Manage and More fading in on section hover, the extension menu's items.
4. Set the permissions of `18-permissions-dark.png` in the port (`site.permission.set` from the palette or a test
   hook) and compare rows, order, names, icons, circle dimming and row spacing pixel for pixel; toggle a row on both.
5. Both themes. Motion: hover and press on the rows' circles, the links' fade.
6. Fix every difference you find in these rows. Anything that belongs to a later brief (S1 to S7), note and leave.

## Report

As the preamble says, plus a side-by-side pair of shots for every page state and every ✓ row. Keep or correct each
✓ in the parity doc according to what you saw.

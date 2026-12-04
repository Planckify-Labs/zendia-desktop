# S2: the extension tile's menu

Owns `SP-24` to `SP-28`. Read the parity doc's "Extension menu" and look at `23-ext-context-dark.png`,
`24-ext-context-mv3-dark.png` and `25-ext-remove-prompt-dark.png`. The fork builds the menu in Firefox's
`gUnifiedExtensions.updateContextMenu` (`browser-addons.js:2844-3010` in the installed build's `omni.ja`) and
`ExtensionsUI.originControlsMenu` (`modules/ExtensionsUI.sys.mjs`); read both.

The port's menu (`ext_menu_popup` in `site_panel.rs`) has Pin to Toolbar, Manage Extension and Remove Extension.
Extensions run in the sandboxed ExtensionServer (`Zendia/Services/ExtensionServer`, cgx-webext); the core's side is
`Libraries/BrowserCore/src/modules.rs` and `stub/settings_modules.rs`.

## Build

The menu, top to bottom, hiding what does not apply:

1. **The extension's own items** (SP-24): items it created with the `menus` / `contextMenus` API for the
   `browser_action` / `action` context, with their checkboxes, radios, separators, icons and submenus; then a
   separator. Clicking one fires the extension's `onClicked` with the right info. The ExtensionServer has to send
   these items to the core; the menu reads them from the model.
2. **Site access** (SP-25), for MV3 extensions with host permissions that match the page: a disabled header
   "Extension Can Read and Change Data:", then radio items "Only When Clicked" and "Always Allow on <host>" (and the
   other wordings Firefox uses for other cases: read `originControlsMenu`), then a separator. Choosing one grants or
   withholds the host permission for that site in the ExtensionServer, persisted.
3. **Pin to Toolbar**, shown as a checkbox (unchecked here, since pinned extensions leave the panel).
4. **Move Up / Move Down** (SP-26): reorder the panel's tiles. Move Up is hidden on the first tile and Move Down on the
   last. The order is core state, persisted. Choosing them keeps the site panel open.
5. Separator, **Manage Extension**, **Remove Extension**, **Report Extension** (SP-27).

Every item except Move Up and Move Down closes the site panel, as the fork's do.

**Remove Extension** (SP-28) asks first, in a native dialog styled like the fork's (`25-ext-remove-prompt-dark.png`):
title "Remove <name>?", a checkbox "Report this extension to Planckify Labs", buttons Cancel and Remove. Remove is
disabled in the menu for extensions that cannot be uninstalled. With the checkbox ticked, removal is followed by the
report page.

**Report Extension** opens `https://addons.mozilla.org/en-US/firefox/feedback/addon/<id>/` in a new tab for
extensions from addons.mozilla.org. The fork never had Chrome Web Store extensions; for those, open the item's store
page and list this in the report as a choice for the user to confirm.

Keep the panel's vim navigation in step: the extension menu's rows are a sub-list there (`ext_ctx_menu`).

## Acceptance

Install the two test extensions from `.sppanel/ref/tools/testext/` in the port (and in the fork
for the side-by-side): the MV2 one shows "Custom Action Item" first and clicking it reaches its `menus.onClicked`; the
MV3 one shows the site access block for `example.com`, and switching to "Only When Clicked" stops its content access
on that site until clicked; Move Up/Down reorder and survive a restart; Remove asks, Cancel keeps it, Remove removes it;
Report opens the right page.

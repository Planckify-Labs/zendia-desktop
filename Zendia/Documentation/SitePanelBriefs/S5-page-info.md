# S5: Page Info

Owns `SP-08`, `SP-50`, `SP-64`. Needs S1's permission store. Read the parity doc's "Page Info" and look at
`04-pageinfo-security-dark.png` and the three `05-pageinfo-*` shots. The fork's window is Firefox's Page Info:
`chrome/browser/content/pageinfo/` (`pageInfo.xhtml`, `pageInfo.js`, `permissions.js`, `security.js`) and
`localization/en-US/browser/pageInfo.ftl` in the installed build's `omni.ja`. Read them for every row, string and rule.

## Build

A second OS window like the Settings window (see how `UI/Freya` opens Settings as its own window sharing the core),
titled "Page Info — <url>", about 682×550, with four tabs drawn natively in the fork's layout. One window per page: a
second request for the same page focuses it and switches tab (check `BrowserCommands.pageInfo` for the rule).

- **General:** Title, Address, Type, Render Mode, Text Encoding, Size, Modified; "Meta (N tags)" with a Name / Content
  table.
- **Media:** the page's images and media (Address, Type, Size, Alternate Text, Count columns; the column picker), a
  preview, Location / Type / Size / Dimensions / Associated Text, "Select All" and "Save As…" (saves through the
  downloads system).
- **Permissions:** "Permissions for: <origin>", then one row per permission in the fork's order, each with "Use
  Default" and its radios (the parity doc lists all twenty). Reads and writes S1's store: "Use Default" is Prompt.
  Changes show in the site panel at once, and the other way round.
- **Security:** Website Identity (Website, Owner, Verified by, View Certificate), Privacy & History (visited before
  today from history; storing information from the engine, with "Clear Cookies and Site Data" calling S6's command and
  disabled when nothing is stored; saved passwords, with "View Saved Passwords" opening the port's passwords view),
  Technical Details (connection text from S7's TLS seam if it exists by then, otherwise from what the engine gives
  now, and say what is missing in the report).
- A Help button on every tab opening the fork's help page.

Engine seam (SP-64): the page's MIME type, render mode (quirks or standards), encoding, size, last modified, meta tags
and media list. Use the automation world where the page can answer (meta tags, images, alt text, dimensions) and one
generic Hub seam for what only the engine knows.

Open it from the site panel's "More" (Permissions tab; the site panel stays open), the actions menu's "All Site
Settings" (Permissions tab), and a `page_info.open` command with a `tab` argument (S7's "More information" uses the
Security tab).

## Acceptance

Side by side with the fork on `https://example.com/` and on a page with images: every tab, every field; change a
permission in Page Info and see the panel row change, and the reverse; "Use Default" removes the row from the panel;
Save As saves an image.

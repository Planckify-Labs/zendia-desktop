# QA: the site panel against the fork

After S1 to S7 are merged. Do not write features; file what you find.

## Read

`Zendia/Documentation/SitePanelParity.md` (all), every report in `.sppanel/reports/`, `AgentGuide.md` "Verifying".

## Do

1. Run the fork (`00-preamble.md` "The fork") and the port side by side under Xvfb, same window size, same pages:
   `https://example.com/`, a plain `http://` page from a local server, `file:///etc/hostname`, `about:blank`, a long
   article in reader view, an internal page, the empty tab.
2. For each page, open the site panel and compare with the "Page states" table and the fork's shot. Then click every
   control in "The fork, control by control", in both themes, and compare what opens, its text, its position and its
   motion (frame series for open and close, hover and press).
3. With the two test extensions from `.sppanel/ref/tools/testext/` installed on both sides, run
   the extension tiles, badges, popups and the whole extension menu.
4. Set the permissions from `18-permissions-dark.png` on both sides and compare rows, order, icons and toggling.
5. Restart the port and check that permissions, Tracking Protection exceptions, extension order and bookmarks survived.
6. Keyboard: Tab and Enter through the panel and everything it opens; with vim mode on, `j`/`k`/Enter/Escape through
   the panel and its menus.

## Report

`.sppanel/reports/QA.md`: every `SP-` row with pass or fail (steps, expected, actual, both screenshots), findings
ranked, and the rows of `SitePanelParity.md` corrected to match what you found.

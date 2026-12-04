# S6: clearing cookies and site data

Owns `SP-51` and `SP-62`. Read the parity doc's "Actions menu" and look at `07-clear-data-dialog-dark.png`. The fork
calls `gIdentityHandler.clearSiteData` (`browser-siteIdentity.js:463` in `omni.ja`), which calls
`SiteDataManager.promptSiteDataRemoval` and `SiteDataManager.remove` (`modules/SiteDataManager.sys.mjs`) with the
dialog `chrome/browser/content/preferences/dialogs/siteDataRemoveSelected.xhtml`. Read them.

Today `site.clear_data` zeroes a counter in the stub model and clears nothing.

## Build

- **The dialog:** native, modal to the window, about 500×129, styled like the fork's: the question icon, "Removing
  cookies and site data may log you out of websites. Are you sure you want to remove cookies and site data for
  **<base domain>**?", Cancel and Remove. Window title "Removing Cookies and Site Data". The site panel stays open
  behind it.
- **The base domain** is the eTLD+1 of the page's host (`example.co.uk` for `www.example.co.uk`). Use the engine's
  public suffix data (search LibURL for public suffix) rather than a new list.
- **Remove** clears, for the base domain and all its subdomains: cookies, localStorage, sessionStorage of open pages,
  IndexedDB, Cache API, service workers, and the HTTP cache entries, as `SiteDataManager.remove` does. The page is not
  reloaded. Today the engine only clears by time range (`Application::clear_browsing_data`); add one generic seam that
  clears by domain (SP-62), listed in `FORK.md`.
- `site.clear_data` opens the dialog; add a second command for the confirmed removal so Page Info's button (S5) and
  scripts can reuse it.
- A query "does this base domain store anything" for Page Info's "Is this website storing information on my
  computer?" row and its button's disabled state.

## Acceptance

On a local page that sets a cookie, localStorage and an IndexedDB database, and on a page of another domain that does
the same: Clear from the actions menu, Cancel changes nothing; Remove, reload: the first site's data is gone, the other
site's is intact, subdomains of the first are cleared too. Side by side with the fork's dialog.

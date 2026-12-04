# S7: the identity popup

Owns `SP-16`, `SP-30`, `SP-63`. Needs S5's Page Info. Read the parity doc's "Identity popup" and look at
`02-security-click-dark.png` and `03-identity-subview-dark.png`. The fork's popup is Firefox's `#identity-popup`:
`browser-siteIdentity.js` (all of it: every identity mode and its strings), the markup in `browser.xhtml`, and
`localization/en-US/browser/browser.ftl` (`identity-*` strings) in the installed build's `omni.ja`.

Today the site panel's security pill toggles an inline drawer with a sentence the fork does not have.

## Build

- Clicking the security pill closes the site panel and opens the identity popup, anchored where the fork anchors it
  (the identity icon, which takes the site button's place while the popup is open), with the fork's motion.
- **Main view:** "Site information for <host>", then the connection row (lock and "Connection secure", or the matching
  text for each mode Firefox has: not secure, mixed content, certificate exception, file, extension, internal page,
  HTTPS-only error) with a `>` arrow. Include the clear-data footer and the other rows Firefox shows in some modes
  (read the source for when).
- **Security subview:** back arrow and "Connection security for <host>"; "You are securely connected to this site."
  (or the mode's text); "Verified by: <issuer organisation>"; "More information", which opens Page Info on its
  Security tab (S5's `page_info.open`).
- Remove the inline drawer from `site_panel.rs` and its slot behaviour in the panel's vim navigation.

Engine seam (SP-63): for a view's top-level page, whether the connection is TLS, the protocol version, cipher suite,
key size, the certificate's issuer organisation and subject, validity, and whether Certificate Transparency checks
passed. Find where RequestServer holds the TLS session and expose it through one generic Hub message, listed in
`FORK.md`. Page Info's Security tab uses the same data; fill its Technical Details if S5 left them partial.

## Acceptance

Side by side with the fork on `https://example.com/`, a plain `http://` page, `file:///etc/hostname` and an extension
page: the pill's text, the popup's main view, the subview, and "More information" opening Page Info on Security with
the same issuer and connection details the fork shows.

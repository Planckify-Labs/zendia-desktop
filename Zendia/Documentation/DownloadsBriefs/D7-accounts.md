# D7: Debrid accounts

After D1 and D6.

## Read

MDM: `docs/debrid.md`, `docs/options.md` "Accounts". The services' own public API docs (Real-Debrid, AllDebrid,
Premiumize, TorBox, Mega-Debrid). Plan: the "Accounts" row.

## Build

- One module per service in `DownloadEngine/src/unlock/`: sign in (API token or the service's device-code flow),
  account status (premium until, traffic left), supported hosts list (cached), unlock a file host's link into a direct
  link, add a magnet or `.torrent` to the service and download its files when ready (poll with backoff), errors named
  for the person (expired premium, host not supported, limit reached).
- In the core: accounts with an order of preference; which hosts go through which account; per-link "download
  directly instead"; tokens in the system keychain, the core keeps handles; a token passed to DownloadServer only with
  the download that needs it.
- Torrents can be sent to a debrid account instead of TorrentServer (setting and per torrent).

## UI

Accounts settings page (add account sheet with the device-code flow: the code and a "copy and open" button, then a
waiting state that turns into the account card), account cards with premium and traffic, per-row "via <service>"
badge with a menu to download directly.

## Check

Tests against fakes of each API in the lab (copy the API shapes from the public docs). If the user gives a real test
account, one real unlock; otherwise say it was not tested live.

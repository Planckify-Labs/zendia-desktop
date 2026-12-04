# Debrid accounts

Real-Debrid, AllDebrid, Premiumize, TorBox and Mega-Debrid are paid services that fetch files from file-hosting sites
for you and return a plain link to their own copy, so the hosting site's waiting pages, slow free speeds and captchas
no longer apply. Once an account is in Zendia, a link to a site its service handles is unlocked through it and then
downloaded like any other file, on several connections, with pause and resume.

## Adding an account

Open **Settings → Downloads → Accounts → Add an account** and choose the service.

- **Sign in in the browser** (Real-Debrid, AllDebrid, TorBox): Zendia displays a short code. **Copy and open** puts the
  code on the clipboard and opens the service's approval page; enter it there and approve. Zendia sees the approval by
  itself.
- **API token**: paste the token from the service's site (**Find my token** opens the right page), then **Use the
  token**. This is the only way for Premiumize.
- **Mega-Debrid**: your user name and password; Zendia stores both because Mega-Debrid ends a session whenever the
  account signs in elsewhere, and Zendia then signs in again. An application key (made under **My Account → API Key**)
  works too, and spares Zendia from storing the password.

Before saving it, Zendia checks the account: its name, its premium status and the number of sites its service handles.
Accounts are tried from the top of the list; **Up** and **Down** change the order.

## How links are handled

- A link whose site one of your services handles goes through that account, and the list shows **via Real-Debrid**
  (or the service in question) on its row. The row's menu can switch that one download to the site directly, and back.
- Downloads the browser had already begun stay as they are.
- Zendia never displays or copies the service's link, since the services do not allow passing it on. An expired one is
  simply requested again.
- When the service cannot give a link, the row explains: sign in again, premium needed, the site is down for now (tried
  later), the file no longer exists. AllDebrid may take up to ten minutes to prepare a link, TorBox up to an hour to
  fetch the file to its servers first ("40% at TorBox").

## Torrents through the service

With **Let the account fetch torrents and magnet links (no peers)** on, a magnet link is handed to the top account whose
service accepts torrents (Mega-Debrid does not), and a `.torrent` file is handed over once the add dialog has read it.
The service downloads the torrent while the row shows its progress ("45% at Real-Debrid"); then Zendia fetches the
files over HTTP into the Torrents folder and clears the torrent from the account. Your computer never talks to the
torrent's peers.

## Your account and your sign-in

Keep the account to yourself: the services' terms forbid sharing an account or its links, and can suspend it. A service
receives only the links you download through it, along with your sign-in, sent in a request header or body. Sign-ins
are stored in the system keychain (or a private file in your profile when there is no keychain); the settings hold only
a reference to them.

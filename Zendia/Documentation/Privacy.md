# Privacy

Zendia has no telemetry and no analytics. There is no Zendia account and no Zendia server that your browsing goes
through. Your history, bookmarks, tabs, passwords and settings are kept on your computer, in your profile. Saved
passwords are encrypted, and their key is in your system's keychain, or in a private file if there is no keychain.

Like every browser, Zendia sends requests to the websites you visit, and they see your IP address. This page lists
what Zendia itself contacts, and how to stop it. It is about version 0.2.0.

## Without you asking

| What | Who is contacted | How to stop it |
| --- | --- | --- |
| Search suggestions: what you type into the address bar when it isn't an address. Off in private windows. | Your search engine. Google, unless you choose another. | Settings > Search: "Show search suggestions" |
| Updates: whether there is a new version, every 12 hours. | GitHub | It can't be turned off yet. Settings > General decides whether updates install by themselves. |
| uBlock Origin: it is installed on the first start, and updated. | addons.mozilla.org | Turn off the Shield |
| Lists of ads and trackers to block, once a day. | The lists' own servers, such as easylist.to | Settings > Privacy & Security: "Built-in content blocker" |
| Known password breaches: one public list, once a day. It is compared with your passwords on your computer, so nothing about them is sent. | Mozilla | Settings > Passwords and Autofill: "Show alerts about passwords for breached websites" |
| The programs that download videos: yt-dlp, ffmpeg and deno, when they are missing. For yt-dlp, also whether there is a new version. | GitHub | The video settings of Downloads |
| Widevine, when a site first asks to play protected video, then updates once a day. | Google | Settings, by searching for "DRM" |

Each of these servers sees your IP address and that a browser asked. Only search suggestions hold something you typed.

## When you ask

- **Firefox Sync.** If you sign in, Zendia syncs through Mozilla's servers. What is synced is encrypted on your computer
  first. Mozilla's own privacy notice applies.
- **Agents.** Agents are programs that you installed and signed in to, such as Claude Code or Codex. What you
  ask, and the pages an agent reads for you, go to the company behind that agent.
- **Web chats** in the sidebar are ordinary websites, with their own rules.
- **Extensions** can see what their permissions allow. Their makers decide what they do with it.
- **Crash reports and website reports.** Zendia never sends one by itself. If you choose to report something, it opens a
  GitHub issue with the text filled in. Issues are public. You can change the text, and nothing is posted until you
  submit it there.
- **Location, camera, microphone and screen.** A website gets them only after you allow it. Your system's own location
  service finds where you are.

## What websites are told

Zendia asks websites not to sell or share your data (Global Privacy Control). You can turn that off in Settings.

## Removing your data

Settings can clear your history, cookies and site data. On Windows, removing Zendia keeps your profile unless you
choose to delete it too.

## Questions

Open an issue at <https://github.com/Planckify-Labs/zendia-desktop/issues>. Issues are public, so leave out anything
private.

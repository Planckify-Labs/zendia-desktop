# Downloading videos, sound and galleries

Zendia downloads videos and sound from the sites [yt-dlp](https://github.com/yt-dlp/yt-dlp) reads (about 1,700, and
any page that embeds a common player) and picture galleries from the sites
[gallery-dl](https://github.com/mikf/gallery-dl) reads. There is no list of sites in Zendia: these programs decide.
This page says what opens, when, and what each part does.

## It works right away

The first time the download server starts, Zendia installs what video needs and the computer lacks, by itself:
**yt-dlp**, **ffmpeg** (to put a video and its sound together) and a **JavaScript runtime** (deno, for YouTube's
checks). **gallery-dl** is installed the first time a gallery needs it. Each one is checked before it is used: yt-dlp
against the signature its developers publish, the others against the digests Zendia ships. Copies already on the
computer (on `PATH`) are used as they are.

If you open a video before yt-dlp is in, the panel says **Getting yt-dlp ready (first time only)…** with its progress
and goes on by itself when it is ready.

yt-dlp updates itself in the background, since sites keep changing. Some failures point to a yt-dlp too old for the
site (*Unable to extract*, *Sign in to confirm you're not a bot*, *HTTP Error 403*, *Requested format is not
available*); after one of those, Zendia checks for a newer release straight away and, with it installed, tries the
page again.

To decide yourself: **Settings → Downloads → Helpers → Install and update helpers by themselves** (on by default).
The same page shows each helper's version and where it comes from, installs or updates one, goes back to the
previous version, or uses your own copy.

## The button over videos

Point at a video (or a sound player) on any page and a **Download video** button appears inside its top right corner,
or in the next free corner when the page has its own buttons there (a player's full screen button); it keeps that
corner while the player shows and hides its controls. It shows whole, then turns faint so it does not cover the
picture; it comes back whole when you point at it.

- As it appears, Zendia looks the page up, and the button names the best quality: **Download video · 1080p**.
- **Click it** and that quality downloads at once (no window). Clicking while it is still looking takes the best as
  soon as it is known. The button then says **Added · 1080p**.
- **The arrow** opens a menu: every quality with its size (Best, the heights the video has, Audio, MP3, M4A, Opus) and
  **All qualities and subtitles…**, which opens the video panel.
- **✕** hides it on that video.
- When the player streams an ordinary file rather than a stream, nothing is looked up: the button names the file's
  height, and a click hands that file to the add dialog.
- A music player that plays sound while it shows album art instead of a picture (YouTube Music's songs, for one)
  gets **Download sound** over the art; a click downloads the best sound.
- A copy-protected (DRM) video shows **Protected video · can't be saved**: no tool may save it.
- Over a small player (under 360 pixels wide) the button is only its icon, the arrow and ✕.
- It follows the page's look: dark over a dark page, light over a light one.

## The video panel

Opens from the button's **All qualities and subtitles…**, from **Download Video…** in the right-click menu of any web
page (or of a link to a page), and from the add dialog when the address is a web page.

1. **Asking**: the panel in outline, with the site's name, while yt-dlp looks the page up.
2. **The video**: its picture, title, channel and length. **Video** or **Sound**, then the qualities as tiles with their
   sizes (Best, 4K, 1440p, 1080p, 720p, 480p; Audio, MP3, M4A, Opus; only those the video has). Three tiles open a
   drawer: **Subtitles** (languages, those made by a machine marked Auto), **Trim** (drag both ends, or type the times;
   the marks are the chapters) and **Format** (each format with its codec and size). Three switch on and off:
   **Chapters**, **Cover art** and **Skip sponsors** (SponsorBlock). Then the folder and the name the file will get.
   The Download button says about how much comes down.
3. **A playlist**: a quality for all of it, and its entries with ticks; each ticked one becomes a download. A video
   opened from a playlist has **This video** and **Playlist** to switch between the two.
4. **Download** starts it, **Later** puts it in Download later.

The picture comes from the address yt-dlp gives. It isn't fetched while a proxy is set by hand or by a script, as that
request would go around it.

How the video comes down: Zendia's own engine fetches the streams (several connections, HLS and DASH pieces) and
ffmpeg puts picture and sound together. yt-dlp downloads by itself what needs it (converting the sound, embedding,
SponsorBlock, live streams, encrypted streams) and the download's log says why. If the engine cannot fetch a stream,
yt-dlp takes over, and the log says that too.

**Live streams** are recorded by yt-dlp; **Stop and keep** on the row ends the recording and keeps it as an MP4.

**Signed in?** The site's cookies from Zendia go with each look-up and download (written to a private file for that run
and deleted after), so videos you can watch signed in can be downloaded. **Settings → Downloads → Helpers → Send the
site's cookies from the browser** turns this off.

## Galleries of pictures

When yt-dlp finds no video on a page, Zendia asks gallery-dl whether it reads the address as a gallery (it answers
from the address alone, without going online). If it does, the panel becomes **Download Gallery**: where the gallery's
own folder goes, and **Files at most** (the first ones the site lists; on most sites the newest). The pictures go into
a folder named after the gallery. Start it again later and only the new pictures come down.

If neither yt-dlp nor gallery-dl reads a page that came from the add dialog, the add dialog comes back to save the page
as a file.

## Media on this page

**Media on This Page…** in a page's right-click menu puts what the page has loaded in the link grabber: the files of
its video and sound players, links to media files, and the HLS and DASH playlists its players fetched. A playlist
starts as a video download (yt-dlp reads it, the engine fetches its pieces), sent with the page as its referrer and
named after the page. **Download All Images…** does the same for pictures.

## Settings

- **Downloads → Video**: what every video download starts with: quality, subtitles, post-processing, SponsorBlock,
  file names (yt-dlp's output template), speed limit, fragments at once, recording live streams from their start.
  Options that could run programs, read local files or skip certificate checks always ask first.
- **Downloads → Helpers**: the helpers, their updates, your own copies, automatic installs, Zendia's engine for
  streams, the site's cookies.

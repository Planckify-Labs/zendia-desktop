# Where downloads go

Zendia sorts new downloads into folders inside your downloads folder (`~/Downloads` unless you chose another):

```
~/Downloads/
├── Video/
│   ├── A talk.mp4
│   └── Mix - Rumah Ke Rumah/        a playlist: its own folder, entries numbered in its order
│       ├── 001 - Rumah Ke Rumah.m4a
│       └── 002 - Teh Hijau.m4a
├── Music/                           songs and anything downloaded as sound
├── Documents/
├── Compressed/
├── Programs/
├── Images/
├── Torrents/                        a torrent of several files gets a folder of its name inside
├── Galleries/
│   └── Category - Birds of Asia/
└── (files of no known type)
```

- **The folder follows the file type**: Settings → Downloads → Categories lists each category and the folder it goes
  to. **Edit** a category to give it a folder of your own (absolute, like `/media/films`, or inside the downloads
  folder, like `Films`).
- **Videos and songs**: a video goes to Video. A song (a site such as YouTube Music, SoundCloud or Bandcamp describes
  it as a track of an album, or offers only sound) starts on its sound as M4A and goes to Music; choosing a sound
  quality for any video moves it to Music too. The folder in the video panel shows where it goes, and changing it
  there keeps your choice.
- **Playlists** get a folder named after the playlist, entries numbered `01 - Title` (`001` for a hundred or more).
  The panel says where: "Saved in Video/Mix - Rumah Ke Rumah, numbered 001, 002, …".
- **Names** are the title alone (`A talk.mp4`); when a file of that name is already there, the new one becomes
  `A talk (2).mp4`; nothing is ever replaced. A file name template in Settings → Downloads → Video changes it.
- **Work files** (partial streams and the copy of a site's cookies a download needs) stay in Zendia's profile, never
  in your downloads folder, and are removed when the download ends. Leftovers of a download that was cut off (a
  crash, a forced close, a full disk) are removed the next time Zendia starts.

**Settings → Downloads → Categories → Sort downloads into folders** turns this off: everything then goes straight
into the downloads folder, and playlists are not given folders or numbers. Files already downloaded are never moved.

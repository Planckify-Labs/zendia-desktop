# Widevine (plan, decided 2026-12-12)

The old Zendia played Spotify, Netflix, Disney+ and Prime Video because it was Firefox: Firefox downloads Google's
Widevine Content Decryption Module (CDM) on first use and runs it in a sandbox, under Mozilla's licence from Google.
The new Zendia has Encrypted Media Extensions with Clear Key only (`FORK.md`, "Encrypted media with Clear Key"), so
sites that need Widevine fail (Spotify: `PlayerAPIClientError: No such device`).

**Decision (user, 2026-12-12): option 2.** Zendia downloads the Widevine CDM Google publishes and loads it itself, without
a licence of its own, and everything the old Zendia had around it is ported. Expected: Spotify and most sites play
(Widevine L3, software). Sites that require a browser signed by Google (VMP: Netflix in high resolution, possibly
others) may still refuse; only a licence (option 1) gives a signed build. Shipping the CDM path in public releases
without a licence is the user's call: the packaging switch below keeps it out of release builds until then.

## What the old Zendia had (the specification)

From Firefox and Zen (`~/zendia`, the omni.ja of the installed old build):

| Feature | Old Zendia | Source |
| --- | --- | --- |
| EME on | `media.eme.enabled = true` | Zen's `prefs/zen/media.yaml` |
| Widevine built in | `--enable-eme=widevine` | `configs/*/mozconfig` |
| CDM download | On first use (or at startup when EME is on), the GMP manager downloads Widevine from Google (`media.gmp-widevinecdm.*`, `media.gmp-manager.url`), checks it, unpacks it into the profile's `gmp-widevinecdm/<version>/`, and updates it later | Firefox `GMPInstallManager.sys.mjs`, `GMPProvider.sys.mjs` |
| "Installing" bar | While it downloads: a notification bar on the tab, "Installing components needed to play the audio or video on this page" | `EncryptedMediaParent.sys.mjs` (`drmContentCDMInstalling`) |
| "Enable DRM" bar | A site asks for Widevine while DRM is off: "To play video/audio on this page, you need to enable DRM", button **Enable DRM**, and a link to learn more | `EncryptedMediaParent.sys.mjs` (`drmContentDisabled`), Zen's test `browser_enable_DRM_prompt.js` |
| "Playing DRM content" doorhanger | **Never shown** in the old Zendia (Zen patch: `|| true`) | `src/browser/actors/EncryptedMediaParent-sys-mjs.patch` |
| Setting | Settings → General → Digital Rights Management (DRM) Content: "Play DRM-controlled content" (learn more) | Firefox preferences, `media.eme.enabled` |
| Add-ons → Plugins | "Widevine Content Decryption Module provided by Google Inc.": version, last updated, "Always Activate" / "Never Activate", automatic updates, "Check for updates" | `GMPProvider.sys.mjs`, about:addons |
| Crash bar | "The Widevine Content Decryption Module provided by Google Inc. has crashed." with reload | Firefox's plugin crash infobar (Zen test `browser_globalplugin_crashinfobar.js`) |
| about:support | Media → Content Decryption Modules: key system, version, capabilities | `aboutSupport` |
| Clearing data | "Forget about this site" and Clear Data remove the site's CDM storage (persistent licences, origin ids) | Firefox `ClearDataService` (`EMEUtils`, GMP storage) |
| Private windows | Widevine works; nothing persistent is kept (`persistentState` not allowed) | Firefox EME in private browsing |
| Picture-in-picture | Protected video plays in PiP | Firefox PiP |

## How Zendia does it

**Engine (Ladybird, a seam listed in `FORK.md`).**

1. **The CDM interface.** The Widevine CDM is a shared library exporting Chromium's CDM API
   (`content_decryption_module.h`: `INITIALIZE_CDM_MODULE`, `CreateCdmInstance`, `cdm::ContentDecryptionModule_10`
   and `_11`, with a `cdm::Host_10`/`_11` the browser implements). Zendia adds a CDM host that implements the host side
   (timers, `OnResolveNewSessionPromise`, `OnSessionMessage`, `OnSessionKeysChange`, storage through `cdm::FileIO`,
   platform verification answered "unavailable") and drives the CDM.
2. **Where it runs.** A sandboxed process of its own (`ladybird-cdm`), like the media and image processes: the CDM is
   closed-source code and must not run in WebContent or the media process. It gets only its storage folder (per
   origin and profile) and IPC; no network, no files beyond its folder.
3. **EME.** `requestMediaKeySystemAccess("com.widevine.alpha", ...)` answers from the CDM's capabilities (codecs,
   `cenc`/`cbcs`, `temporary` and `persistent-license` sessions where allowed). `MediaKeys` and `MediaKeySession`
   (already in Rust for Clear Key) gain a Widevine backend that forwards `generateRequest`, `update`, `load`, `close`
   and `remove` to the CDM process, and fires `message` and `keystatuseschange` from its answers. Clear Key stays as it
   is.
4. **Decryption.** The media process asks the CDM process to decrypt each protected sample (`Decrypt`, decrypt-only),
   in place of Clear Key's local AES in `DecryptingDemuxer`; the decoders stay Zendia's. Audio is decrypt-only in
   Firefox too. **To check early:** whether Widevine on Linux decrypts video samples alone or only decrypts and decodes
   them together; if the latter, the CDM process also decodes video and returns frames.
5. **Storage.** The CDM's files live in the profile's `cdm/widevine/<origin id>/`, with a per-origin salt; private
   windows give it memory only. Clearing a site's data removes its folder.

**Download and updates (Zendia's core, a service like the updater).** The CDM comes from Google's published Widevine
packages (the component Chrome downloads; also listed at `https://dl.google.com/widevine-cdm/`), checked by SHA-256
from the same source, unpacked into `<profile data>/widevine/<version>/` with its manifest. It is fetched when EME is
on and a site first asks for Widevine (the "Installing" bar shows meanwhile), then checked for updates every 24 hours,
as Firefox does. Settings → Extensions and Plugins lists it as Firefox's Plugins did (version, last updated, activate
always/never, automatic updates, check now).

**Zendia's UI (Freya), following `LiquidGlassEverywhere.md`.** The setting, the two bars (Installing, Enable DRM) as
glass page bars, the plugin row, the crash bar, the about:support entry (`zendia://support` or the internal pages), and
the clearing paths. The "Playing DRM content" doorhanger is not shown, as in the old Zendia.

**Packaging switch.** `ZENDIA_WIDEVINE` (build-time, default on for local builds, off for release builds) decides
whether the CDM path exists at all. Turning it on in releases is the user's licence decision.

## Status (2026-12-14)

Implemented and verified end-to-end on Linux (`ladybird-cdm` with Landlock + Seccomp, Google Omaha v3 JSON download &
SHA-256/CRX3 verification, EME `com.widevine.alpha` + direct `MediaServer` → `CdmServer` decrypt IPC, per-origin CDM
storage & clearing, `about:support`, Settings → General DRM toggle, Settings → Plugins Widevine card, and Liquid Glass
Installing / Enable DRM / Crash notification bars).

- Confirmed early that Linux `libwidevinecdm.so` (v4.10.3112.0) supports decrypt-only `Decrypt()` for both audio and
  video keys, so Zendia keeps its own decoders and PiP works automatically.
- Note: `https://dl.google.com/widevine-cdm/current.txt` returns 404; Zendia queries Google's official Omaha v3 JSON
  component updater (`https://update.googleapis.com/service/update2/json`, appid `oimompecagnajdejgnnjijobebaeigek`),
  strips the CRX3 header after SHA-256 verification, and unpacks the read-only CDM binary into the shared per-user
  cache `$XDG_DATA_HOME/zendia/widevine/<version>/` (so new profiles reuse it without re-downloading, while per-origin
  CDM license/storage data remains strictly isolated per profile). First launch pre-fetches silently after 1 s when no
  CDM is cached yet.

## Checks

- Unit: `TestLibMedia "*cdm_host*"` (2/2 passing against `FakeCdm`), `TestLibMedia "*cenc*"` (3/3 passing), and
  `cargo test -p zendia-browser-core drm::tests` (5/5 passing).
- Gallery: `media-pip` states `drm-bars` and `widevine-plugin` screenshotted and verified in both dark and light themes.
- Live: `.rport/qa-harness/qa_widevine.py` verified real Google Omaha CDM download, the live Liquid Glass Installing
  bar, `requestMediaKeySystemAccess("com.widevine.alpha")`, Shaka Angel One Widevine encrypted stream playback past the
  10 s clear lead (real video frames decoded), per-origin CDM storage, `SIGKILL` crash bar + `session.closed`, and the
  Enable DRM bar when `media.eme.enabled` is off.
- Spotify (a real account): confirmed working live (user, 2026-12-15).

# Changelog

## 0.2.1 (2026-12-11)

### New

- **Windows installer** (`torust-setup-0.2.1-x64.exe`): installs the desktop app and `torust.exe` together, with a Start menu entry, `torust` on PATH, and magnet / `.torrent` handling (each a checkbox; magnet: is handed back on uninstall only if torust still owns it). Installs for the current user without an admin prompt; admins can choose all users. Uninstall from Settings → Apps. The portable zips are still there.
- The desktop app has its icon in the title bar and taskbar (Windows, Linux) and on `torust-gui.exe` itself.

Android is unchanged from 0.2.0 (the 0.2.0 APKs are attached again).

## 0.2.0 (2026-12-11)

### New

- **Desktop app** (`torust-gui`, macOS / Windows / Linux): search, downloads, seeding and history in a window, with live speed graphs, batch download from search results, and web-link downloads in the same list as torrents. An Integration page installs the browser extension's native host per browser and can make torust the default app for `magnet:` links, `.torrent` files and `torust://` links. Links opened from outside always ask "Add download?" first; a second launch hands its links to the running app.
- **Android app**: the same Rust engine (through UniFFI) behind a Jetpack Compose interface. Search, batch download, swipe to pause or remove, seeding, history, a progress notification, Wi-Fi-only and low-battery pausing, Export to Downloads, and magnet / `.torrent` links open torust. Direct web-link downloads too (paste a link or share one from the browser): segmented, resumable, with a size and free-space check before starting. Per-ABI APKs plus a universal one.
- **Direct downloads** (`torust get <url>`): segmented, resumable HTTP/HTTPS downloads over up to 32 connections, with saved progress, ETag / Last-Modified checks and SHA-256 verification.
  - Zero-RTT start: the first ranged requests go out alongside the probe and are kept only when the server confirms the same file.
  - Slow connections are reconnected once they have had time to ramp up; the last piece is split by time to finish; 503 / 429 on extra connections hands the piece back instead of failing.
  - `--bond auto` (or `--bond en0,en7`, `"httpBond": true`) spreads connections over several network links at once.
  - Servers that cap connections or requests per second (429 / 503, like the Hetzner speed-test mirrors) no longer drop a download to one connection with pauses between pieces: the count grows back once refusals stop, a refusal right after a piece ends is retried shortly, and refused ranges are merged so each accepted request covers as much as possible (about 2× faster on such a server).
- **Browser extension** (Chrome, Edge, Brave, Chromium, Firefox): sends downloads and magnet links to torust with the site's referrer and cookies (exact host only), through `torust browser install`.

### Changed

- The core crate builds without the terminal UI (`--no-default-features`), which the Android build uses.
- Release jobs use least-privilege tokens and pinned actions; `install.sh` refuses non-HTTPS downloads and glibc older than 2.35.
- CI also builds the CLI and desktop app on Windows.

### Fixed

- Desktop app: text no longer clips mid-word at narrow widths (download cards, search results, the storage card, the Speed tab).
- Many review fixes in the desktop app (settings saved during start-up, pause/resume races) and the Android app (rule pauses survive process death, Android 15 background time limit, intents re-delivered from Recents, clipboard read only on Paste).

## 0.1.0 (2026-12-10)

- First release: Rust port of torlink, a terminal torrent finder and downloader.

# Changelog

## Unreleased

### Changed

- **Search uses only the indexers you add.** The built-in search list is now off by default, so a fresh install searches nothing until you add your own feeds under `"indexers"` in config.json (`torust help config`). The TUI, desktop app, phone app, `torust search` and `torust mcp` say so instead of showing an empty list. To search the old built-in list again, set `"builtinIndexers": true` in config.json, or `TORUST_BUILTIN_INDEXERS=1` (`0` turns it off over the config). Magnets, info hashes, `.torrent` files and web links work as before.

## 0.5.0 (2026-12-11)

### New

- **Download progress on the app icon** (desktop app): one bar for every unfinished torrent and direct download. On macOS the Dock icon fills with color from the bottom, a badge counts the downloads running, and the icon bounces once when everything has finished. On Windows the taskbar button shows the bar: yellow when everything left is paused, red when nothing downloads and a download failed. On Linux docks that read the Unity launcher API (Ubuntu dock, KDE, Plank) show the bar and the count.
- **Install and update on Windows with one line**: `irm https://mhdibrahimcn.github.io/torust/install.ps1 | iex` in PowerShell (or the `powershell -Command` form from cmd) installs the desktop app and `torust` on your PATH, per user, no admin, after checking the SHA-256. Run it again to update; `TORUST_CLI=1` installs only `torust.exe`.
- **Scoop**: `scoop bucket add torust https://github.com/mhdibrahimcn/torust`, then `scoop install torust/torust`. The release workflow updates the manifest with each release, so `scoop update torust` gets new versions.
- **Right-click a download** (desktop app, torrents and direct downloads): Pause or Resume, Speed limit…, Open folder, Copy magnet or link, Remove. Esc or a click outside closes it.
- **A torrent's own speed cap shows on its row** as a small tag, for example "↓ 2 MB/s ↑ 256 KB/s" (only the directions it caps).
- **Motion effects** (Settings > System, on by default): turn off the motion below; numbers and bars still update.
- **AI agents (MCP)**: `torust mcp` (and `torust-gui mcp`, for installs without the CLI) lets Claude Desktop, Claude Code, Cursor, Codex and other MCP apps search torrents, add downloads (magnets, `.torrent` links, web links), list them with progress and per-file percent, pause, resume, remove and set speed limits. The downloads run in the torust app, so they keep going after the agent's chat ends; the app is started if it isn't running. Integration > AI agents has the setup commands for your install with Copy buttons, a switch for each kind of request (all on by default), and "Allow AI agents" to turn it all off.
- **Richer download notifications** (desktop app, Settings > System): "Download finished" has **Open** (the file, or a multi-file torrent's folder) and **Show in folder** (selects it in Finder, Explorer or the file manager) buttons on Windows, Linux and macOS (on macOS one "Open" button with a menu; buttons show on alerts or on hover). The text says how big it was, how long it took and the average speed, for example "5.91 GB in 4m 12s · 24 MB/s avg"; a failed one says how far it got. Clicking the notification itself still brings torust to the front.
- **"Even while torust is in front"** (off by default) notifies while the window is focused too, and **"With sound"** (on by default) plays the system's notification sound, for finished and failed downloads alike.
- **Progress per file** (desktop app, torrent details > Files): every file of the torrent with its size, its own bar and percent; files left out when adding say "Skipped". Long lists scroll inside the tab; a torrent with more than 200 files lists the first 200 and "+N more". It is read only while the tab is open.

### Faster

- **Feels faster** (desktop app): a light glint runs along a downloading bar, quicker the faster it goes. Speed, percent and time left roll to each new value, and the time left follows a smoothed speed instead of jumping. Loading placeholders (the file list, search) shimmer. Every button sinks while pressed.
- **Adding shows at once**: the dialog closes and the new row slides in at the top ("Starting…") until the engine lists it, then swaps in place.
- **A finished download** turns green, its check pops in and the row flashes once before it moves to History.
- **Resume never looks stuck**: until the first bytes arrive, a resumed, newly added or restarted download shows "Connecting · 9 peers found" with the logo's network lighting one spoke per connected peer, and an orange blob searching the empty part of the bar. Peers found counts what DHT and trackers turned up, connected or not.
- **Resumes reconnect sooner** after a speed-limit or tracker change: the peers a torrent was connected to are remembered and dialled first.
- **Pause, Resume and Remove** show at once; a resume starts as Downloading when a slot is free. If the engine refuses, the row goes back and says so.

## 0.4.0 (2026-12-11)

### New

- **Speed limits for torrents** (desktop app, TUI, daemon): a global download and upload limit in Settings, `config.json` (`downloadLimit`, `uploadLimit`), `TORUST_DOWNLOAD_LIMIT` / `TORUST_UPLOAD_LIMIT` or `--down-limit` / `--up-limit`. Changes apply at once, without a restart. Direct (web-link) downloads keep their own limit.
- **Alternative speed limits** with a weekly schedule: "Alt speed" in the status bar switches to a second pair of limits by hand; a schedule (days, from and to, past midnight works) switches by itself. The alternative download limit also caps direct downloads while it is on.
- **Per-torrent speed limits** (desktop app, torrent details): on top of the global ones, kept across restarts. Changing one restarts that torrent without hashing its data again.
- **Stop seeding at a share ratio** (Settings, `seedRatio`, `--seed-ratio`), next to the seed time. The ratio counts upload since the torrent last started (the torrent library keeps no lifetime total).
- **Listening port and UPnP** in Settings (`peerPort`, `upnp`, `--no-upnp`). Empty port = automatic, as before.
- **Recheck files** (desktop app, `recheck` in the serve API): hash every piece on disk again.
- **Refresh link** (desktop app): a direct download whose link expired (HTTP 401, 403, 404, 410) takes a new link and continues in the same partial file when the server sends the same file (same size and ETag or Last-Modified).
- **When all downloads finish** (desktop app): quit, sleep or shut down, after a 30-second countdown you can cancel.
- **Open at login** (desktop app, Settings > System): a LaunchAgent on macOS, the Run key on Windows, an autostart entry on Linux. By default a login start opens to the tray without a window (`torust-gui --minimized`).
- **Tray / menu bar icon** (desktop app): total speeds in the tooltip, and Show torust, Pause all, Resume all, Alternative speed and Quit. The close button can hide the window to the tray: on by default on Windows and Linux, off on macOS, where the Dock icon brings the window back. On Linux the icon needs a StatusNotifierItem tray (KDE, most other desktops; GNOME with the AppIndicator extension).
- **Notifications** (desktop app) when a download finishes or fails while torust is in the background. Clicking one opens torust. Direct downloads under 10 MB don't notify unless you turn that on.
- **Keep the computer awake while downloading** (desktop app, on by default): no idle sleep while anything downloads. The display can still sleep.

### Faster

- **More peers, sooner**: the listening port stays the same across restarts (picked once at random), public torrents also get six public trackers (`"defaultTrackers": false` turns that off), and two more DHT starting points help a cold start.
- **Faster peers**: up to 500 requests in flight per peer (was 128), a 5 s connect timeout, and more threads for checking data on disk.
- **The app opens at once**: saved downloads, seeds and history show while the engine starts, and adds or pauses made meanwhile run once it is ready.
- **Less disk work**: queue, history and seed lists are saved at most once a second, in compact form.
- **Big web downloads on Windows** use sparse files, so the partial file isn't filled with zeros first.
- **Search results** keep their order cached, and moving the mouse over them no longer redraws the list.

### Fixed

- **Private torrents announced only to their own tracker again.** In 0.3.0 the trackers from Settings applied to the whole session, and the torrent library also added them to private torrents that list one tracker, so a private torrent could be announced to public trackers. Trackers from Settings are now added to each public torrent only. Editing them still keeps saved progress: a torrent is re-added without hashing its data again.
- **The download limit holds while offline or while checking files.** A download stuck at 0 B/s for a minute still frees its slot, but not while there is no network (for example a VPN-bound connection that dropped), and not while existing data is being checked. Before, the whole queue could start at once when the network came back.

## 0.3.0 (2026-12-11)

### New

- **Choose files before a torrent starts** (desktop app): every magnet or `.torrent` opens a "Choose files" window first, with a folder tree, checkboxes, sizes, the save folder with its free space, and a "Change…" button. Nothing downloads until you confirm. While a magnet's file list loads, a plain spinner and placeholder rows show. Empty files that were not picked are deleted once the download ends.
- **New look** (desktop app): pure black (AMOLED) theme with rounded corners, logo D (the swarm gear) as the app icon on macOS, Windows and Linux, and in the sidebar. Orange is kept for the main action and the selected download; states are a dot and a word instead of chips; the speed chart is a flat line.

### Faster

- **Web-link downloads**, measured on a Linux box against axel (MB/s):

  | Test | axel | 0.2.1 | 0.3.0 |
  |---|---|---|---|
  | Local 1 GB | 316 | 191 | **649** |
  | 120 ms delay | 225 | 176 | **339** |
  | Server without resume support | 327 | 252 | **747** |
  | 8 connections per IP | 229 | 282 | **1398** |

  The file is no longer flushed to disk in one go at the end, writes to one file don't wait on each other, and the last piece isn't fetched twice. Progress is still saved every 2 seconds.
- **Editing trackers no longer re-checks every torrent.** The trackers from Settings now apply to the whole session, so a change restarts the session with saved progress instead of re-adding each torrent and hashing all its data again.
- **Dead magnets don't block the queue.** A download slower than 2 KiB/s for a minute stops holding one of the download slots, so the next queued torrent starts. It keeps trying in the background.
- **More peers when the app is opened from Finder or the Dock**: the open-file limit goes from 256 to the system maximum.
- **Lighter desktop app**: progress animates at 30 frames a second, only on the Downloads screen and only while the window is focused.
- **Idle terminal app** uses 4–5× less CPU.
- **Browser hand-off**: a fixed 50 ms wait is gone, the helper checks for the app every 15 ms instead of every 100 ms, and "Download all links" sends one batch instead of one message per link.
- **Release builds**: link-time optimised with a faster memory allocator, and about 20% smaller.

### Fixed

- Changing the download folder in Settings is kept. Before, a picked folder was lost unless you scrolled down and pressed Save.
- Magnet links sent from the browser extension reach the app and stay queued until the app takes them.
- The terminal app draws its first screen at once instead of after up to a second.

### Changed

- The download details panel has Pause, Resume and Retry buttons.
- Actions on Seeding and History rows show while the pointer is over the row.
- Demo mode starts only with `--demo`.
- Trackers added in Settings are announced for every public torrent, including ones added before.

Android is unchanged from 0.2.0 (the 0.2.0 APKs are attached again).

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

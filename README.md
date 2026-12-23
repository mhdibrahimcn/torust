# torust

```
      ✦
 ▀█▀ █▀█ █▀█ █ █ █▀▀ ▀█▀
  █  █▄█ █▀▄ █▄█ ▄▄█  █
```

**A fast, resumable download manager for Mac, Linux, Windows and Android. Open source, written in Rust.**

Paste a link, or let the browser extension hand downloads over with the site's cookies. torust splits each file across up to 16 connections, swaps out slow ones, and carries on after a crash or Ctrl-C. On a bad network it can use Wi-Fi, Ethernet and a phone tether at once (`--bond auto`).

- **Fastest where networks misbehave.** In our tests it beat aria2 and axel with slow, dropped or limited connections (650 vs 274 MB/s when a server allows only 8 connections). It is behind axel on a clean fast link; the [full table](#direct-downloads-compared-with-aria2-and-axel) has both.
- **One 16 MB binary.** Desktop app, terminal app, Android app, and a browser extension for Chrome, Edge, Brave and Firefox.
- **It also downloads torrents** (engine: [librqbit](https://github.com/ikatson/rqbit)), with search over feed-based indexers.

Early project (v0.5.0). The builds are not signed, so the first launch needs one extra click.

torust is a Rust port of [torlink](https://github.com/baairon/torlink) by bairon (MIT). The same features, keys and JSON output as torlink, apart from the known gaps listed below. The download engine is [librqbit](https://github.com/ikatson/rqbit) instead of WebTorrent, and the interface is [ratatui](https://ratatui.rs) instead of ink.

**Website:** https://mhdibrahimcn.github.io/torust/

## How much faster than torlink

Measured on one MacBook Pro (2018, Intel), torlink 1.12.0 against torust 0.1.0, same 2 GB file, downloaded over localhost. Both copies were checked byte for byte. Results will vary by machine and network. We have not compared torust's torrent engine against qBittorrent, Transmission or rqbit; its web-link downloader is compared with aria2 and axel [below](#direct-downloads-compared-with-aria2-and-axel).

| Test | torlink (TypeScript) | torust (Rust) | Change |
| --- | --- | --- | --- |
| Download 2 GB from the same seeder | 72.6 s (28 MB/s) | 20.1 s (102 MB/s) | 3.6× faster |
| Search all sources (average of 3) | 4.9 s | 1.7 s | 2.9× faster |
| Create a torrent (hash 2 GB) | 8.0 s | 3.0 s | 2.7× faster |
| Startup | 0.56 s | 0.01 s | about 50× faster |
| Memory while downloading | 268 MB | 13 MB | 95% less |
| Memory while searching | 117 MB | 12 MB | 90% less |
| CPU time per search | 0.95 s | 0.11 s | 88% less |
| Install | Node 22 + node_modules | one 16 MB binary | no Node runtime |

On the real internet, peers and your own connection usually cap download speed, so expect the biggest gains in CPU, memory and startup.

## Desktop app

`torust-gui` has the same search, downloads, seeding and history as the terminal app, in a window: a grey-and-orange layout with live speed graphs, batch download from search results, and web-link downloads in the same list as torrents. An Integration page connects the browser extension and can make torust the default app for `magnet:` links, `.torrent` files and `torust://` links. Links opened from outside always ask "Add download?" first. It can open at login into the tray or menu bar, show total speeds and quick controls (pause all, resume all, alternative speed) there, notify when a download finishes or fails, and keep the computer from idle-sleeping while something downloads.

Download the `.dmg` (macOS, Apple Silicon + Intel), `torust-setup-*-x64.exe` (Windows installer, also puts `torust` on your PATH; a portable `.zip` is there too) or `.AppImage` (Linux) from [Releases](https://github.com/mhdibrahimcn/torust/releases). The builds are not signed, so the first launch needs one extra click (see the release notes).

## Android app

The same Rust engine runs on Android (arm64, armv7, x86_64) behind a Jetpack Compose interface: search your indexers, download several results at once, swipe to pause or remove, seeding and history, a progress notification, Wi-Fi-only and low-battery pausing, and "Export to Downloads". Tapping a magnet link or a `.torrent` file opens torust. Get `torust-android-*.apk` from [Releases](https://github.com/mhdibrahimcn/torust/releases) and sideload it (Android 8 and newer). Paste a web link, or share one to torust from the browser, and it downloads over up to 32 connections with pause, resume and Export, in the same list as torrents.

## Install

macOS and Linux:

```sh
curl -fsSL https://mhdibrahimcn.github.io/torust/install.sh | sh
torust
```

The script downloads the latest release binary for your OS and CPU, checks its SHA-256, and installs it to `~/.local/bin` (no sudo). Set `TORUST_INSTALL_DIR` to change that, or `TORUST_VERSION` to pin a release.

Windows, in PowerShell (run it again to update):

```powershell
irm https://mhdibrahimcn.github.io/torust/install.ps1 | iex
```

From cmd: `powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://mhdibrahimcn.github.io/torust/install.ps1 | iex"`. It installs the desktop app and `torust` on your PATH for your user (no admin), the same as `torust-setup-*-x64.exe` from [Releases](https://github.com/mhdibrahimcn/torust/releases), after checking its SHA-256. `TORUST_CLI=1` installs only `torust.exe`; `TORUST_VERSION` pins a release.

Or with [Scoop](https://scoop.sh) (portable, no installer):

```powershell
scoop bucket add torust https://github.com/mhdibrahimcn/torust
scoop install torust/torust
scoop update torust   # later, to update
```

From source (needs [Rust](https://rustup.rs)):

```sh
cargo install --locked --git https://github.com/mhdibrahimcn/torust torust
```

## Use

torust opens to a search bar. Search, paste a magnet link or a bare info hash, drag a `.torrent` file onto the window, or press Enter on an empty box to browse. Arrow to a result and press `d` to download it, `space` to mark several, `shift+d` to pick a folder. `?` lists every key.

Finished downloads keep seeding; the Seeding tab pauses or stops them. Folders with several videos or tracks get a `playlist.m3u` (turn off with `--no-playlist`).

## Language

The desktop app and the terminal app speak English and Brazilian
Portuguese. Pick under Settings, System, Language in the desktop app, or
set `"language": "pt-BR"` in config.json (`"en"` for English). Without a
choice, torust follows the system locale. Android and the browser
extension are English for now.

## Sources

Search uses indexers you add yourself: any feed-based (RSS or Atom) search URL, listed under `indexers` in `config.json`. `torust help config` shows the format and where the file is. With none set up, search says so; magnets, info hashes, `.torrent` files and web links work without any.

Versions before this one shipped a built-in list of search sources. It is off now; set `"builtinIndexers": true` in `config.json` (or `TORUST_BUILTIN_INDEXERS=1`) to turn it back on.

## Headless

```
torust search "<query>" [--category games|movies|tv|anime]   JSON results
torust seed <path>     share files you already have
torust watch <dir>     download anything dropped into a folder
torust serve           HTTP API to add and control torrents (:9161)
torust files           serve finished downloads over HTTP (:9160)
torust attach          keep the TUI alive in tmux across ssh sessions
torust mcp             MCP server for AI agents (see AI agents below)
```

Add `--daemon` to keep `seed`, `watch`, `serve` or `files` running after you log out. `--interface <name>` binds every connection to one interface, such as a VPN. `torust --help` lists everything.

Settings use `TORUST_*` environment variables (`TORUST_MAX_DOWNLOADS`, `TORUST_INTERFACE`, `TORUST_PEER_PORT`, `TORUST_STATE_DIR`, …).

## Direct downloads

```
torust get <url> [--dir D] [--connections N] [--out NAME] [--sha256 HEX] [--limit 5MB]
```

`torust get` downloads a plain HTTP or HTTPS link. When the server accepts byte ranges, the file is split over up to 16 connections (32 at most). A connection that finishes early takes over half of the largest piece still left. Progress is saved next to the file in `<name>.part.torust`. After Ctrl-C, a crash or a restart, the same command carries on where each piece stopped. If the file changed on the server (new ETag or Last-Modified), the download starts over from the beginning.

An existing file is never replaced: the new one is saved as `name (1).ext`. Set `"httpConnections"` and `"httpSpeedLimit"` in `config.json` to change the defaults (`torust help get`).

What makes it fast:

- **Zero-RTT start.** The first ranged requests go out on every connection at the same moment as the probe, instead of after it. A piece is kept only if the server confirms it is the same file (same size, URL and strong ETag / Last-Modified); anything else is thrown away and fetched normally. `TORUST_SPEC=0` turns this off.
- **Slow connections are replaced.** Each connection's speed is tracked; one running well below the others is reconnected (a fresh TCP connection often lands on a faster path), but only after it has had time to ramp up.
- **The last piece is split by time, not size**, so all connections finish together instead of one straggler holding the download.
- **Connection limits are respected.** When a server answers 503 or 429 to extra connections, torust hands that piece back and carries on with fewer instead of failing.
- **Several network links at once.** `--bond auto` (or `--bond en0,en7`, or `"httpBond": true`) spreads connections over Wi-Fi, Ethernet and a phone tether together, which no single-link downloader can do.

### Direct downloads compared with aria2 and axel

Medians of 3 runs each (MB/s) from one run of the whole table (torust 0.2.0, aria2c and axel back to back for every scenario) against a local test server that imitates real-world conditions, 16 connections, 1 GiB file unless noted. Linux box, also busy with other work, so treat small differences as noise. IDM runs only on Windows and is not in the table; torust uses the same techniques IDM does (segmenting, dynamic splitting, connection reuse) plus the ones above.

| Scenario | aria2c 1.37 | axel 2.17 | torust 0.2 |
| --- | --- | --- | --- |
| 20 MiB file, 80 ms latency (slow start) | 14.9 | 18.1 | **26.5** |
| 25% of connections slow | 33.9 | 43.4 | **59.2** |
| Same, 32 connections | – | 75.2 | **100.9** |
| 2% of connections dropped | 201.9 | 364.9 | **466.8** |
| Server allows only 8 connections | 273.5 | 324.4 | **649.9** |
| Real Debian ISO from the internet (2 runs) | 17.2 | 14.2 | **20.4** |
| Server without Range support | 204.2 | **405.6** | 379.9 |
| 120 ms latency | 178.5 | **226.2** | 184.6 |
| No limits (localhost, CPU and disk bound) | 353.6 | **550.0** | 254.5 |
| 2 MB/s cap per connection | 31.9 | 32.0 | 31.9 (the limit) |

torust is fastest where servers or networks misbehave (slow, dropped or limited connections, short files on slow links) and behind axel on a clean localhost link and at 120 ms latency (not yet tracked down). Every run of every tool finished with a correct SHA-256. Peak memory: torust about 40 MB, aria2c about 25 MB, axel about 11 MB.

## Browser integration

```
torust browser install [--chrome] [--chromium] [--edge] [--brave] [--firefox]
torust browser status
torust browser uninstall
```

`install` registers torust as the browser's native messaging host (`dev.mhdibrahimcn.torust`). The torust extension then hands each download to `torust native-host`, which puts it in torust's inbox. The running app downloads it with the referrer and cookies of the site the link came from. Cookies are sent only to that exact host, the referrer only within the same site (full Public Suffix List), and nothing goes from https to http. When torust is not running and can't be started, the extension is told so and the browser keeps the download. Files fetched this way are marked as downloaded from the internet (quarantine on macOS, Mark-of-the-Web on Windows).

When no app is running, the host starts `torust-gui` if it is installed. Otherwise the link waits in the inbox. On Windows, `install` prints the `reg add` lines to run.

## AI agents (MCP)

AI apps that speak MCP (Claude Desktop, Claude Code, Cursor, Codex and others) can search, add, watch and control torust's downloads. Downloads run in the torust app (or a `torust serve` daemon), so they keep going after the agent's chat ends.

The desktop app's Integration page has the exact command for your install, with Copy buttons. With the `torust` CLI on your PATH:

```
claude mcp add torust -- torust mcp
codex mcp add torust -- torust mcp
```

Claude Desktop and Cursor take a JSON entry in their MCP settings file:

```json
{ "mcpServers": { "torust": { "command": "torust", "args": ["mcp"] } } }
```

The macOS app has no `torust` CLI: use `/Applications/torust.app/Contents/MacOS/torust-gui` with `mcp`. It runs the same server without opening a window.

Tools:

| Tool | What it does |
| --- | --- |
| `search_torrents` | `query`, `source?` (movies, tv, anime, games or a source id), `limit?`: name, size, seeders, leechers, source, magnet. With no indexers set up it says how to add some |
| `add_download` | `link` (magnet, info hash, `.torrent` URL or any http(s) link), `folder?` |
| `list_downloads` | `status?` (all, active, queued, paused, failed, seeding, finished): id, name, status, percent, speeds, ETA, peers, size. Direct downloads included |
| `download_details` | `id`: also each file's progress, trackers and the torrent's own limits |
| `pause`, `resume` | `id` |
| `remove` | `id`, `delete_files?` (default false: files stay) |
| `set_speed_limit` | `id?` (none = the global torrent limits), `down?`, `up?` ("2MB", "500KB", bytes per second, "off") |

Search runs inside `torust mcp`. Everything else goes to the running app over a local API on 127.0.0.1 (a random port and token, written to `agent-api.json` in torust's data folder, readable only by you). When the app isn't running, `torust mcp` uses a `torust serve` daemon (`TORUST_API_PORT`, `TORUST_API_TOKEN`), or starts the app if it is installed.

In the app, Integration > AI agents has a switch for each kind of request: search, add, see, pause and resume, remove, delete files on remove, speed limits. All are on by default. A request whose switch is off fails with a message the agent passes on. "Allow AI agents" turns the local API off entirely.

## Known gaps

- `--daemon` is not supported on Windows yet.
- On Windows, only the installer is tested (a silent install, check and uninstall on GitHub's Windows runners for every push). The desktop app and its link handling have not been tried by hand on a real Windows machine.
- Android: the detail sheet's Files, Peers and Trackers tabs show summaries only, there is no folder picker, and the speed-limit and encryption settings are saved but not applied yet.
- Desktop on Linux: the tray icon needs a StatusNotifierItem host (GNOME needs the AppIndicator extension), and on Wayland the window can't be hidden, so closing quits and a login start shows the window. Keep-awake uses a logind idle lock, which GNOME's own automatic suspend may not follow.
- The desktop app can't tell whether its listening port is reachable from outside: the torrent library reports no incoming connections.
- Tracker error messages don't show on rows yet, and the incoming-peer count always reads 0.
- In a localhost test, WebTorrent (torlink) could not download from a torust seeder. Under investigation.

## Use it lawfully

torust is a general-purpose BitTorrent client. Only download and share what you have the right to. Seeding uploads data and shows your IP address to other peers; use `--interface` with a VPN if that matters to you.

## How it was made

Ported in about a day with T3 Code and Claude: four Claude Opus agents ported the search sources, the download engine, the terminal UI and the CLI in parallel (about 12k lines of TypeScript), then the pieces were merged, tested and benchmarked.

## License

MIT. See [LICENSE](LICENSE). Original work © bairon.dev; Rust port © Muhammed ibrahim CN.

//! Help card and topic pages (ports cli/help.ts verbatim). Generated from
//! the TS literals; keep every line within 80 columns.

pub const HELP_TEXT: &str = r#"torust, terminal-native torrent search

usage
  torust                   open the search TUI
  torust "magnet:?xt=..."  start a download on launch (quote the link)
  torust <file>.torrent    open a .torrent file on launch
  torust search <query>    print search results as JSON
  torust seed <path>       share files you already have
  torust watch <dir>       download torrents dropped into <dir>
  torust serve             HTTP add API on :9161
  torust files             serve downloads over HTTP on :9160
  torust get <url>         download a file over HTTP(S), resumable
  torust browser install   let the browser extension hand downloads to torust
  torust mcp               let AI agents (Claude, Cursor, Codex) use torust
  torust attach            TUI in a persistent tmux session (ctrl-b d detaches)
  torust update            update to the latest release, restart any daemon
  torust --version         print the version

in the TUI
  keys                     type to search every source at once, enter to run,
                           arrows to move, d to download, ? for the rest
  already open             a magnet or .torrent passed to torust is added to
                           that window

flags
  --category <name>        search: games, movies, tv or anime
  --timeout <dur>          search: cap the whole search (default 45s)
  --to <dir>               watch, serve: where files land
  --seed-time <dur>        seed, watch, serve: stop seeding a torrent that long
                           after it finishes (1h, 30m, 90s, 2d)
  --delete-files           with --seed-time: delete the files too
  --daemon                 seed, watch, serve, files: run in the background
  --port <n>               serve, files: default 9161, 9160
  --host <addr>            serve, files: default 127.0.0.1
  --token <secret>         serve, files: needed for a public --host
  --dir <dir>              files: folder to serve
  --no-playlist            TUI, watch, serve: no playlist.m3u for finished
                           downloads (or TORUST_NO_PLAYLIST=1)
  --interface <name|ip>    bind every connection to one interface (a VPN)
  --peer-port <n>          fixed listen port, the one to forward
  --dht-port <n>           fixed DHT port
  --force                  update: even when already current

more
  torust help <command>    search, seed, watch, serve, files or mcp in detail
  torust help network      a VPN, ports, speed limits, seed ratio
  torust help config       your own indexers, square corners
  torust help get          direct downloads (help browser: the extension)
"#;

const SEED_LIMIT: &str = r#"  --seed-time <dur>        stop seeding a torrent that long after it finishes
                           (1h, 30m, 90s, 2d); files are kept
  --delete-files           with --seed-time, also delete the downloaded data"#;
const DAEMON: &str = r#"  --daemon                 run in the background, so you can log out and it
                           keeps running; prints the pid and log path"#;
const NO_PLAYLIST: &str = r#"  --no-playlist            skip the playlist.m3u (or set TORUST_NO_PLAYLIST=1)"#;
const NETWORK_FLAGS: &str = r#"  network flags            --interface, --peer-port, --dht-port: torust help
                           network"#;
const PLAYLISTS: &str = r#"playlists
  playlist.m3u             written to each folder of a finished download
                           holding 2 or more audio or video files, in natural
                           filename order
  existing playlists       kept"#;

pub const HELP_TOPICS: [&str; 10] = ["search", "seed", "watch", "serve", "files", "network", "config", "get", "browser", "mcp"];

/// The topic's canonical name, when it is one.
pub fn is_help_topic(name: &str) -> Option<&'static str> {
    HELP_TOPICS.iter().copied().find(|t| *t == name)
}

fn topic_page(topic: &str) -> String {
    match topic {
        "search" => r#"torust search <query>

flags
  --category <name>        games, movies, tv or anime
  --timeout <dur>          cap the whole search (default 45s; 20s, 2m)
  --interface <name|ip>    bind the search to one interface: torust help
                           network

output
  stdout                   one JSON document, with a report per source under
                           "sources"
  past --timeout           a source is reported with code "timeout" and the
                           others still print
  exit 1                   only when no source answered
"#.to_string(),
        "seed" => format!(
            r#"torust seed <path>

  torust seed ./album      turns the folder into a torrent, saves album.torrent
                           next to it, prints the magnet and starts sharing

flags
{SEED_LIMIT}
{DAEMON}
{NETWORK_FLAGS}
"#,
            SEED_LIMIT = SEED_LIMIT, DAEMON = DAEMON, NETWORK_FLAGS = NETWORK_FLAGS
        ),
        "watch" => format!(
            r#"torust watch <dir>

  drop into <dir>          a .torrent, or a .magnet/.txt holding a magnet, an
                           info hash or a link to a .torrent
  each one                 downloads, then seeds
  handled files            move to <dir>/.processed (or /.failed)

flags
  --to <dir>               where files land
{SEED_LIMIT}
{DAEMON}
{NO_PLAYLIST}
{NETWORK_FLAGS}

{PLAYLISTS}
"#,
            SEED_LIMIT = SEED_LIMIT, DAEMON = DAEMON, NO_PLAYLIST = NO_PLAYLIST, NETWORK_FLAGS = NETWORK_FLAGS, PLAYLISTS = PLAYLISTS
        ),
        "serve" => format!(
            r#"torust serve

api
  POST /add                {{"magnet":"..."}}     a magnet or info hash
                           {{"torrent":"<b64>"}}  base64 or a data: URI
                           {{"link":"..."}}       the "link" a search row printed
                           "seedTime":"30d"     optional, that torrent's own
                                                seed limit (0 = never stop)
  POST /control            {{"id":"...","action":"pause"}}
                           actions: pause, resume, start-seed, stop-seed,
                           remove, delete, seed-time, recheck
                           seed-time takes "seedTime":"30d" ("" = inherit)
  GET  /downloads          active downloads and seeds
  GET  /health             liveness (no auth)
  GET  /network            address, online, listen port, incoming peers
  POST /network            {{"interface":..,"peerPort":..,"dhtPort":..}}
                           changes them in place, no restart; null clears a
                           field

flags
  --port <n>               default 9161
  --host <addr>            default 127.0.0.1
  --token <secret>         needed for a public --host (or TORUST_API_TOKEN)
  --to <dir>               where files land
{SEED_LIMIT}
  per torrent              a "seedTime" set over the api wins over --seed-time
{DAEMON}
{NO_PLAYLIST}
{NETWORK_FLAGS}

{PLAYLISTS}
"#,
            SEED_LIMIT = SEED_LIMIT, DAEMON = DAEMON, NO_PLAYLIST = NO_PLAYLIST, NETWORK_FLAGS = NETWORK_FLAGS, PLAYLISTS = PLAYLISTS
        ),
        "files" => format!(
            r#"torust files

api (read-only)
  GET /                    list the folder (JSON)
  GET /<path>              stream a file (supports Range for seeking and
                           resuming)

flags
  --port <n>               default 9160
  --host <addr>            default 127.0.0.1
  --token <secret>         needed for a public --host (or TORUST_FILES_TOKEN)
  --dir <dir>              folder to serve (default: your downloads folder)
{DAEMON}
"#,
            DAEMON = DAEMON
        ),
        "get" => r#"torust get <url>

  torust get https://host/file.iso
                           downloads into your downloads folder over up to 16
                           connections, with a one-line progress bar
  ctrl-c                   stops and keeps the progress: the same command
                           again continues where it stopped
  the name                 --out, else the server's Content-Disposition, else
                           the URL; an existing file is never replaced, the
                           new one becomes "name (1).ext"
  a changed file           (new ETag or Last-Modified) starts over cleanly

flags
  --dir <dir>              where the file lands (default: downloads folder)
  --connections <n>        1-32 (default 16); servers without byte ranges
                           always get one
  --out <name>             file name
  --sha256 <hex>           check the finished file (or a #sha256=<hex> URL
                           fragment)
  --limit <rate>           cap the speed: 800k, 5MB (per second)
  --interface <name|ip>    bind to one interface: torust help network
  --bond <auto|if,if>      spread the connections over several links at
                           once (Wi-Fi + Ethernet or a phone tether): auto
                           picks every connected one, or name them (en0,en7)

config.json
  "httpConnections": 16    default connections for the app and torust get
  "httpBond": true         always bond (or "en0,en7"; default off)
  "httpSpeedLimit": "5MB"  global cap for direct downloads (default off)
"#.to_string(),
        "browser" => r#"torust browser install|uninstall|status

  install                  writes the native messaging manifest
                           dev.mhdibrahimcn.torust for each browser, so the
                           torust extension can hand it downloads
  uninstall                removes them
  status                   what is installed, and the extension id

flags (install, uninstall; none = all)
  --chrome --chromium --edge --brave --firefox

how it works
  the extension            catches a download and sends the link, file name,
                           referrer and that site's cookies to `torust
                           native-host`, which drops it in torust's inbox
  the app                  picks it up; when it isn't running, torust-gui is
                           started if installed, else the link waits there
  cookies                  go only to that site and redirects within it
  Windows                  install prints the reg add lines to run
  TORUST_EXTENSION_ID      overrides the Chrome extension id (a dev build)
"#.to_string(),
        "mcp" => r#"torust mcp

  an MCP server on stdio for AI agents: Claude Desktop, Claude Code, Cursor,
  Codex, any MCP client. They search, add, watch and control downloads.

setup
  Claude Code              claude mcp add torust -- torust mcp
  Codex                    codex mcp add torust -- torust mcp
  Claude Desktop, Cursor   {"mcpServers": {"torust": {"command": "torust",
                           "args": ["mcp"]}}}
  app only (no CLI)        the same with the app's own exe: torust-gui mcp
                           (the app's Integration page shows the full path)

tools
  search_torrents          query, source?, limit?
  add_download             link (magnet, info hash, .torrent or http(s) URL),
                           folder?
  list_downloads           status?: all, active, queued, paused, failed,
                           seeding, finished
  download_details         id: per-file progress, trackers, its limits
  pause, resume            id
  remove                   id, delete_files? (default false: files stay)
  set_speed_limit          id? (none = global), down?, up? ("2MB", "off")

how it works
  search                   runs in torust mcp, on torust's own sources
  the rest                 goes to the running app over a local API
                           (127.0.0.1, a random port and token in
                           agent-api.json), so downloads keep going after the
                           agent's session ends
  app not running          a torust serve daemon is used instead
                           (TORUST_API_PORT, TORUST_API_TOKEN), else the app
                           is started if installed
  switches                 the app's Integration page: one per kind of
                           request, all on by default, and Allow AI agents
                           to turn the local API off
"#.to_string(),
        "network" => r#"network, binding to a VPN or interface

flags (TUI, seed, watch, serve; search takes --interface only)
  --interface <name|ip>    bind every peer, tracker, DHT and search socket to
                           one interface (wg0, tun0, NordLynx, utun4) or its
                           IPv4 address
  --peer-port <n>          fixed TCP/uTP listen port, the one to forward for
                           incoming peers (random otherwise)
  --dht-port <n>           fixed DHT UDP port (must differ from --peer-port)
  environment              TORUST_INTERFACE, TORUST_PEER_PORT,
                           TORUST_DHT_PORT; flags win

speed and seeding (TUI, seed, watch, serve)
  --down-limit <rate>      torrent download cap (800k, 5MB; 0 = unlimited),
                           or TORUST_DOWNLOAD_LIMIT
  --up-limit <rate>        torrent upload cap, or TORUST_UPLOAD_LIMIT
  --seed-ratio <n>         stop seeding at this upload/size ratio (1, 2.5)
  --no-upnp                no UPnP port forwarding on the router

bound to an interface
  it drops                 downloads and seeds pause instead of taking another
                           route, and resume on their own when it is back, on
                           its new address if that changed
  stays off                UPnP, NAT-PMP and WebRTC peers: whoever owns the
                           interface's gateway owns the port map
  not bound                DNS lookups (the OS resolver) and the git/npm
                           processes torust update spawns
  IPv6                     no, IPv4 only
  Linux, macOS             sets the source address, so use a VPN that routes
                           all traffic (a full tunnel, the usual default)
  Windows                  also pins the exit interface
  loopback indexers        one of yours at 127.0.0.1 or localhost is reached
                           directly while the interface is up; nothing sent
                           there leaves this machine
  torust update            a daemon it restarts keeps its flags, not its
                           environment
  torust serve             GET /network reads the state, POST /network changes
                           it in place: torust help serve
"#.to_string(),
        "config" => format!(
            r#"config, torust's config file

  {config_file}
  edits                    apply on the next start
  "corners": "square"      square box corners in the TUI, in place of round
  "language": "pt-BR"      interface language ("en" for English; absent
                           follows the system locale)
  "indexers": [...]        your own search feeds: what the TUI, desktop app,
                           phone app and torust search look in
  "builtinIndexers": true  also search the built-in list earlier versions
                           searched by default (off unless set);
                           TORUST_BUILTIN_INDEXERS=1 or 0 wins over it
  "downloadLimit": "5MB"   torrent download cap ("uploadLimit" for upload);
                           TORUST_DOWNLOAD_LIMIT / TORUST_UPLOAD_LIMIT and
                           --down-limit / --up-limit win over it
  "altDownloadLimit"       alternative caps ("altUploadLimit"), on with
                           "altSpeed": true or by "altSchedule": {{"enabled":
                           true, "days": 31, "fromMin": 1320, "toMin": 420}}
                           (days: Monday = 1, Tuesday = 2, ... Sunday = 64)
  "seedRatio": 2           stop seeding at this upload/size ratio
  "peerPort": 51413        fixed listen port (absent = a saved random one)
  "upnp": false            no UPnP port forwarding

indexers
  {{"indexers": [{{"name": "mine", "url": "https://host/search?q={{query}}",
                 "categories": ["movies", "tv"]}}]}}
  name                     the tag its results carry
  url                      any address that answers a search with an RSS or
                           Atom feed; {{query}} becomes what you searched for,
                           and the rest (a key, a category filter) is sent as
                           written
  categories               the tabs it feeds (games, movies, tv, anime); with
                           none it shows under All only
  a row needs              a magnet link, its .torrent file (an enclosure, or a
                           link ending in .torrent) or an info hash
  also read                seeders, leechers and size, when the feed carries
                           them
  .torrent files           fetched only when you add the row
  private torrents         keep to their own trackers, with no DHT, peer
                           exchange or local discovery; a tracker's refusal
                           shows on the row
  client lists             torust announces as rqbit (librqbit), and a
                           tracker that only lets listed clients in will
                           refuse it
  keys                     an indexer's url, a row's "link" and a private
                           magnet can hold yours; torust search prints them,
                           so keep its output to yourself
  logins                   torust never signs in: a site that needs one goes
                           behind something of yours that holds it and answers
                           at a URL, on this machine or another
  torust search            reports each indexer's rows as "read" and "skipped",
                           prints why an entry was left out, and gives a row
                           added through its .torrent file a "link" where the
                           magnet would be
"#,
            config_file = crate::config::config_file().display()
        ),
        _ => HELP_TEXT.to_string(),
    }
}

pub fn help_text(topic: Option<&str>) -> String {
    if crate::i18n::current() == crate::i18n::Lang::PtBr {
        return super::help_pt::help_text(topic);
    }
    match topic {
        Some(t) => topic_page(t),
        None => HELP_TEXT.to_string(),
    }
}

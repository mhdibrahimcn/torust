//! Links handed to the app from outside: command-line arguments, a second
//! launch (single-instance hand-off), macOS Apple Events. Parsing is strict
//! because a deep link can come from any web page; nothing a link carries
//! starts a download without the "Add download?" sheet.
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use torust::sources::magnet::{self, ParsedMagnet};

/// Same cap as an inbox URL.
pub const MAX_LINK: usize = torust::http::MAX_URL_LEN;
/// Links taken from one hand-off message; the rest are dropped.
pub const MAX_PER_MESSAGE: usize = 20;
const MAX_MESSAGE_BYTES: usize = 64 * 1024;

/// What an opened link asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    Magnet(ParsedMagnet),
    /// A local .torrent (argv, a Finder "Open with", file:// URL).
    TorrentFile(PathBuf),
    /// An http(s) URL whose path ends in .torrent: fetched, then a torrent.
    TorrentUrl(String),
    /// Any other http(s) URL: a direct download.
    Http(String),
}

/// An http(s) link to a .torrent file (judged by the path, not the query).
pub fn is_torrent_url(u: &url::Url) -> bool {
    u.path().to_ascii_lowercase().ends_with(".torrent")
}

fn web_link(raw: &str) -> Result<Link, String> {
    let u = torust::http::validate_url(raw).map_err(|e| e.to_string())?;
    Ok(if is_torrent_url(&u) { Link::TorrentUrl(raw.to_string()) } else { Link::Http(raw.to_string()) })
}

fn magnet_link(raw: &str) -> Result<Link, String> {
    if !raw.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("magnet:")) {
        return Err(torust::i18n::tr("not a magnet link").into());
    }
    magnet::parse_input(raw).map(Link::Magnet).ok_or_else(|| torust::i18n::tr("this magnet link has no valid info hash").into())
}

/// `torust://add?url=<http(s)>` or `torust://add?magnet=<magnet>`. Any other
/// host or parameter is refused, so a page can't smuggle in a save path or
/// an auto-start flag.
fn torust_link(raw: &str) -> Result<Link, String> {
    let u = url::Url::parse(raw).map_err(|e| torust::i18n::trf("invalid torust link: {e}", &[&e]))?;
    if u.host_str().map(|h| h.to_ascii_lowercase()).as_deref() != Some("add") || !matches!(u.path(), "" | "/") {
        return Err(torust::i18n::tr("torust links look like torust://add?url=…").into());
    }
    let mut target: Option<(String, String)> = None;
    for (k, v) in u.query_pairs() {
        match k.as_ref() {
            "url" | "magnet" if target.is_none() => target = Some((k.into_owned(), v.into_owned())),
            "url" | "magnet" => return Err(torust::i18n::tr("a torust link carries one url or magnet").into()),
            other => return Err(torust::i18n::trf("unknown parameter '{}' in a torust link", &[&(torust::util::format::truncate(other, 24))])),
        }
    }
    match target {
        Some((k, v)) if k == "magnet" => magnet_link(v.trim()),
        Some((_, v)) => {
            let v = v.trim();
            if v.len() > MAX_LINK {
                return Err(torust::i18n::tr("link longer than 8 KB").into());
            }
            web_link(v)
        }
        None => Err(torust::i18n::tr("this torust link has nothing to add").into()),
    }
}

/// Classify one opened link or command-line argument.
pub fn parse_link(raw: &str) -> Result<Link, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err(torust::i18n::tr("empty link").into());
    }
    if t.len() > MAX_LINK {
        return Err(torust::i18n::tr("link longer than 8 KB").into());
    }
    let scheme = t.split_once(':').map(|(s, _)| s.to_ascii_lowercase()).unwrap_or_default();
    match scheme.as_str() {
        "magnet" => magnet_link(t),
        "torust" => torust_link(t),
        "http" | "https" => web_link(t),
        s if s != "file" && t.contains("://") => Err(format!("{} links can't be opened", torust::util::format::truncate(s, 12))),
        _ => match torust::sources::resolve_torrent_path(t) {
            Some(p) => Ok(Link::TorrentFile(p)),
            None if scheme == "file" => Err(torust::i18n::tr("only .torrent files can be opened").into()),
            None => Err(torust::i18n::tr("not a magnet, .torrent or torust:// link").into()),
        },
    }
}

/// The file name an http(s) URL points at ("download" when it has none).
pub fn url_name(raw: &str) -> String {
    url::Url::parse(raw)
        .ok()
        .and_then(|u| torust::http::names::name_from_url(&u))
        .unwrap_or_else(|| "download".into())
}

pub fn url_host(raw: &str) -> String {
    url::Url::parse(raw).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default()
}

/// Control characters and bidi overrides out, for showing a name a web page
/// chose.
pub fn display_safe(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && !matches!(*c as u32, 0x200e | 0x200f | 0x202a..=0x202e | 0x2066..=0x2069)).collect()
}

impl Link {
    /// What the sheet shows as the title.
    pub fn title(&self) -> String {
        let s = match self {
            Link::Magnet(m) => m.name.clone().filter(|n| *n != m.info_hash).unwrap_or_else(|| m.info_hash.clone()),
            Link::TorrentFile(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            Link::TorrentUrl(u) | Link::Http(u) => url_name(u),
        };
        display_safe(&s)
    }
    /// The kind of download, for the sheet.
    pub fn kind(&self) -> &'static str {
        match self {
            Link::Magnet(_) => torust::i18n::tr("Magnet link"),
            Link::TorrentFile(_) => ".torrent file",
            Link::TorrentUrl(_) => ".torrent link",
            Link::Http(_) => torust::i18n::tr("Direct download"),
        }
    }
    /// Where it comes from: the web host, the folder or the info hash.
    pub fn origin(&self) -> String {
        match self {
            Link::Magnet(m) => m.info_hash.clone(),
            Link::TorrentFile(p) => p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
            Link::TorrentUrl(u) | Link::Http(u) => url_host(u),
        }
    }
    /// Same download? (a burst of identical links shows one sheet)
    pub fn same(&self, o: &Link) -> bool {
        match (self, o) {
            (Link::Magnet(a), Link::Magnet(b)) => a.info_hash == b.info_hash,
            _ => self == o,
        }
    }
}

/// Command-line arguments that are links (flags and macOS's -psn_ are not).
pub fn links_in_args(args: &[String]) -> Vec<String> {
    args.iter().filter(|a| !a.starts_with('-')).take(MAX_PER_MESSAGE).cloned().collect()
}

// ---- bus ------------------------------------------------------------------------------------

/// Every way a link reaches the app ends here; the app's subscription reads
/// it. An empty batch means "a second launch with nothing to open": the
/// window comes to the front. Sent before the subscription starts, batches
/// wait in the channel, so cold-launch links are not lost.
type Bus = (UnboundedSender<Posted>, Mutex<Option<UnboundedReceiver<Posted>>>);

/// What reaches the bus.
#[derive(Debug, Clone, PartialEq)]
pub enum Posted {
    Links(Vec<String>),
    /// A magnet from the browser extension (via the inbox); its inbox file
    /// is deleted only once the app has taken it.
    Inbox(String, InboxAck),
}

/// An inbox claim, finished (`done`) once the app took the link. Dropped
/// unfinished, the request stays in the inbox and is read again later.
#[derive(Clone)]
pub struct InboxAck(std::sync::Arc<Mutex<Option<torust::http::inbox::Claim>>>);

impl InboxAck {
    pub fn new(c: torust::http::inbox::Claim) -> Self {
        Self(std::sync::Arc::new(Mutex::new(Some(c))))
    }
    pub fn done(&self) {
        if let Some(c) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            c.done();
        }
    }
}

impl std::fmt::Debug for InboxAck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InboxAck")
    }
}

impl PartialEq for InboxAck {
    fn eq(&self, o: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &o.0)
    }
}
static BUS: LazyLock<Bus> = LazyLock::new(|| {
    let (tx, rx) = unbounded_channel();
    (tx, Mutex::new(Some(rx)))
});

pub fn post(links: Vec<String>) {
    let _ = BUS.0.send(Posted::Links(links));
}

/// A browser-extension magnet; see `InboxAck`.
pub fn post_claim(c: torust::http::inbox::Claim) {
    let url = c.request.url.trim().to_string();
    let _ = BUS.0.send(Posted::Inbox(url, InboxAck::new(c)));
}

pub fn take_receiver() -> Option<UnboundedReceiver<Posted>> {
    BUS.1.lock().unwrap_or_else(|e| e.into_inner()).take()
}

// ---- single instance -------------------------------------------------------------------

fn encode(links: &[String]) -> Vec<u8> {
    serde_json::json!({ "links": links }).to_string().into_bytes()
}

/// The hand-off message -> links (bounded; anything else is ignored).
pub fn decode(body: &[u8]) -> Option<Vec<String>> {
    if body.len() > MAX_MESSAGE_BYTES {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let a = v.get("links")?.as_array()?;
    Some(a.iter().filter_map(|x| x.as_str()).filter(|s| s.len() <= MAX_LINK).take(MAX_PER_MESSAGE).map(String::from).collect())
}

#[cfg(unix)]
pub fn endpoint() -> PathBuf {
    torust::config::paths().data.join("gui.sock")
}

#[cfg(windows)]
fn pipe_name() -> String {
    let user: String = std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).take(32).collect();
    format!(r"\\.\pipe\torust-gui-{user}")
}

/// Give `links` to an app that is already running. True when one took them
/// (this process should then exit).
#[cfg(unix)]
pub fn send_to_running(links: &[String]) -> bool {
    send_to(&endpoint(), links)
}

#[cfg(unix)]
pub fn send_to(ep: &Path, links: &[String]) -> bool {
    use std::io::Write;
    let Ok(mut s) = std::os::unix::net::UnixStream::connect(ep) else { return false };
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    s.write_all(&encode(links)).is_ok() && s.shutdown(std::net::Shutdown::Write).is_ok()
}

#[cfg(windows)]
pub fn send_to_running(links: &[String]) -> bool {
    use std::io::Write;
    match std::fs::OpenOptions::new().write(true).open(pipe_name()) {
        Ok(mut f) => f.write_all(&encode(links)).is_ok(),
        Err(_) => false,
    }
}

#[cfg(not(any(unix, windows)))]
pub fn send_to_running(_links: &[String]) -> bool {
    false
}

#[cfg(any(unix, windows))]
async fn read_message<R: tokio::io::AsyncRead + Unpin>(mut r: R) -> Option<Vec<String>> {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let read = async {
        let mut chunk = [0u8; 4096];
        loop {
            let n = r.read(&mut chunk).await.ok()?;
            if n == 0 {
                return Some(());
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() > MAX_MESSAGE_BYTES {
                return None;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), read).await.ok()??;
    decode(&buf)
}

/// Accept hand-offs from later launches until the app exits. Returns at
/// once when another live app owns the endpoint.
#[cfg(unix)]
pub async fn serve() {
    serve_at(endpoint()).await
}

#[cfg(unix)]
pub async fn serve_at(ep: PathBuf) {
    if let Some(dir) = ep.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let listener = match tokio::net::UnixListener::bind(&ep) {
        Ok(l) => l,
        Err(_) if std::os::unix::net::UnixStream::connect(&ep).is_ok() => return,
        Err(_) => {
            // A socket a crashed run left behind.
            let _ = std::fs::remove_file(&ep);
            match tokio::net::UnixListener::bind(&ep) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("torust-gui: link hand-off unavailable: {e}");
                    return;
                }
            }
        }
    };
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&ep, std::fs::Permissions::from_mode(0o600));
    }
    loop {
        let Ok((sock, _)) = listener.accept().await else { continue };
        tokio::spawn(async move {
            if let Some(links) = read_message(sock).await {
                post(links);
            }
        });
    }
}

#[cfg(windows)]
pub async fn serve() {
    use tokio::net::windows::named_pipe::ServerOptions;
    let name = pipe_name();
    let Ok(mut server) = ServerOptions::new().first_pipe_instance(true).reject_remote_clients(true).create(&name) else { return };
    loop {
        if server.connect().await.is_err() {
            continue;
        }
        let Ok(next) = ServerOptions::new().reject_remote_clients(true).create(&name) else { return };
        let conn = std::mem::replace(&mut server, next);
        tokio::spawn(async move {
            if let Some(links) = read_message(conn).await {
                post(links);
            }
        });
    }
}

#[cfg(not(any(unix, windows)))]
pub async fn serve() {}

// ---- extension folder ------------------------------------------------------------------------

/// The unpacked browser extension (`extension/` in the repository, or a copy
/// shipped next to the app). TORUST_EXTENSION_DIR wins.
pub fn extension_dir() -> Option<PathBuf> {
    let ok = |d: &Path| d.join("chrome").join("manifest.json").is_file();
    if let Some(d) = std::env::var_os("TORUST_EXTENSION_DIR").map(PathBuf::from).filter(|d| ok(d)) {
        return Some(d);
    }
    let exe = std::env::current_exe().ok().and_then(|e| e.canonicalize().ok());
    for a in exe.iter().flat_map(|e| e.ancestors().skip(1).take(6)) {
        for c in [a.join("extension"), a.join("Resources").join("extension"), a.join("share").join("torust").join("extension")] {
            if ok(&c) {
                return Some(c);
            }
        }
    }
    let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("extension");
    ok(&dev).then(|| dev.canonicalize().unwrap_or(dev))
}

// ---- OS link handlers ----------------------------------------------------------------------

/// Make this app the handler for magnet:, torust:// and .torrent where the
/// OS lets an app do that itself. Returns what happened, for a toast.
pub fn register_handlers() -> Result<String, String> {
    platform::register()
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2_foundation::NSString;
    use std::ffi::c_void;

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn LSSetDefaultHandlerForURLScheme(scheme: *const c_void, bundle_id: *const c_void) -> i32;
        fn LSSetDefaultRoleHandlerForContentType(content_type: *const c_void, role: u32, bundle_id: *const c_void) -> i32;
    }
    const BUNDLE_ID: &str = "dev.mhdibrahimcn.torust";
    const ROLES_ALL: u32 = 0xFFFF_FFFF;

    pub fn register() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let bundle = exe.ancestors().find(|a| a.extension().is_some_and(|e| e == "app"));
        let Some(bundle) = bundle else {
            return Err(torust::i18n::tr("Run torust.app (not the bare binary) to open links: the app bundle declares magnet:, torust:// and .torrent").into());
        };
        let lsregister = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
        let _ = std::process::Command::new(lsregister).arg("-f").arg(bundle).status();
        // NSString is toll-free bridged to CFString.
        let id = NSString::from_str(BUNDLE_ID);
        let id_ptr = &*id as *const NSString as *const c_void;
        let mut failed = vec![];
        for scheme in ["magnet", "torust"] {
            let s = NSString::from_str(scheme);
            // SAFETY: both arguments are live CFString-compatible NSStrings.
            let r = unsafe { LSSetDefaultHandlerForURLScheme(&*s as *const NSString as *const c_void, id_ptr) };
            if r != 0 {
                failed.push(format!("{scheme}: ({r})"));
            }
        }
        let uti = NSString::from_str("org.bittorrent.torrent");
        // SAFETY: as above.
        let r = unsafe { LSSetDefaultRoleHandlerForContentType(&*uti as *const NSString as *const c_void, ROLES_ALL, id_ptr) };
        if r != 0 {
            failed.push(format!(".torrent ({r})"));
        }
        if failed.is_empty() {
            Ok(torust::i18n::tr("torust now opens magnet:, torust:// links and .torrent files").into())
        } else {
            Err(torust::i18n::trf("macOS refused: {}", &[&(failed.join(", "))]))
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use std::process::Command;

    pub const MIME: [&str; 3] = ["x-scheme-handler/magnet", "x-scheme-handler/torust", "application/x-bittorrent"];

    /// The .desktop entry pointing at this binary (or the AppImage).
    pub fn desktop_entry(exec: &str) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName=torust\nGenericName=Download Manager\nComment=Torrents and direct downloads\nExec=\"{}\" %u\nIcon=torust\nTerminal=false\nCategories=Network;FileTransfer;P2P;\nMimeType={};\nStartupWMClass=torust-gui\n",
            exec.replace('"', "\\\""),
            MIME.join(";")
        )
    }

    pub fn register() -> Result<String, String> {
        let exec = std::env::var("APPIMAGE")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()))
            .ok_or(torust::i18n::tr("can't find this program's path"))?;
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| torust::config::home().join(".local/share"));
        let apps = data.join("applications");
        std::fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
        std::fs::write(apps.join("torust.desktop"), desktop_entry(&exec)).map_err(|e| e.to_string())?;
        let _ = Command::new("update-desktop-database").arg(&apps).status();
        let mut ok = true;
        for m in MIME {
            ok &= Command::new("xdg-mime").args(["default", "torust.desktop", m]).status().is_ok_and(|s| s.success());
        }
        if ok {
            Ok(torust::i18n::tr("torust now opens magnet:, torust:// links and .torrent files").into())
        } else {
            Err(torust::i18n::tr("Wrote torust.desktop, but xdg-mime is missing: pick torust in your desktop's default apps").into())
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::process::Command;

    fn reg_add(key: &str, name: Option<&str>, value: &str) -> bool {
        let mut c = Command::new("reg");
        c.arg("add").arg(format!(r"HKCU\{key}"));
        match name {
            Some(n) => {
                c.args(["/v", n]);
            }
            None => {
                c.arg("/ve");
            }
        }
        c.args(["/t", "REG_SZ", "/d", value, "/f"]);
        c.status().is_ok_and(|s| s.success())
    }

    fn command(exe: &str) -> String {
        format!("\"{exe}\" \"%1\"")
    }

    /// `torust://` only: torust's own scheme, safe to claim without asking.
    pub fn register_own_scheme() {
        let Ok(exe) = std::env::current_exe() else { return };
        let exe = exe.to_string_lossy().into_owned();
        let exists = Command::new("reg").args(["query", r"HKCU\Software\Classes\torust\shell\open\command"]).status().is_ok_and(|s| s.success());
        if !exists {
            scheme("torust", &exe);
        }
    }

    fn scheme(name: &str, exe: &str) -> bool {
        let base = format!(r"Software\Classes\{name}");
        reg_add(&base, None, &format!("URL:{name}"))
            && reg_add(&base, Some("URL Protocol"), "")
            && reg_add(&format!(r"{base}\shell\open\command"), None, &command(exe))
    }

    pub fn register() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?.to_string_lossy().into_owned();
        let mut ok = scheme("magnet", &exe) && scheme("torust", &exe);
        ok &= reg_add(r"Software\Classes\torust.torrent", None, torust::i18n::tr("BitTorrent file"))
            && reg_add(r"Software\Classes\torust.torrent\shell\open\command", None, &command(&exe))
            && reg_add(r"Software\Classes\.torrent\OpenWithProgids", Some("torust.torrent"), "");
        // Default Programs: Windows lets the user, not the app, pick the default.
        let caps = r"Software\torust\Capabilities";
        ok &= reg_add(caps, Some("ApplicationName"), "torust")
            && reg_add(caps, Some("ApplicationDescription"), torust::i18n::tr("Torrents and direct downloads"))
            && reg_add(&format!(r"{caps}\URLAssociations"), Some("magnet"), "magnet")
            && reg_add(&format!(r"{caps}\URLAssociations"), Some("torust"), "torust")
            && reg_add(&format!(r"{caps}\FileAssociations"), Some(".torrent"), "torust.torrent")
            && reg_add(r"Software\RegisteredApplications", Some("torust"), caps);
        if !ok {
            return Err(torust::i18n::tr("Could not write the registry keys").into());
        }
        let _ = Command::new("cmd").args(["/C", "start", "", "ms-settings:defaultapps"]).status();
        Ok(torust::i18n::tr("Registered. Pick torust for magnet links in Default apps").into())
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    pub fn register() -> Result<String, String> {
        Err(torust::i18n::tr("not supported on this system").into())
    }
}

/// First run on Windows: claim torust:// (our own scheme) so torust:// links
/// work without a visit to the Integration panel.
pub fn first_run() {
    #[cfg(windows)]
    platform::register_own_scheme();
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn magnets() {
        let l = parse_link(&format!("magnet:?xt=urn:btih:{HASH}&dn=Big%20Buck%20Bunny")).unwrap();
        assert!(matches!(&l, Link::Magnet(m) if m.info_hash == HASH));
        assert_eq!(l.title(), "Big Buck Bunny");
        assert_eq!(l.kind(), "Magnet link");
        assert!(parse_link(&format!("MAGNET:?xt=urn:btih:{HASH}")).is_ok());
        assert!(parse_link("magnet:?dn=nohash").is_err());
        // a bare info hash is fine in the add field, not as a link
        assert!(parse_link(HASH).is_err());
    }

    #[test]
    fn web_links_split_into_torrent_and_direct() {
        assert_eq!(parse_link("https://ex.org/a/b.TORRENT").unwrap(), Link::TorrentUrl("https://ex.org/a/b.TORRENT".into()));
        assert_eq!(parse_link("https://ex.org/f.zip?x=.torrent").unwrap(), Link::Http("https://ex.org/f.zip?x=.torrent".into()));
        let l = parse_link("http://cdn.example.com/isos/ubuntu.iso").unwrap();
        assert_eq!(l, Link::Http("http://cdn.example.com/isos/ubuntu.iso".into()));
        assert_eq!(l.title(), "ubuntu.iso");
        assert_eq!(l.origin(), "cdn.example.com");
        assert!(parse_link("https://").is_err());
    }

    #[test]
    fn torust_links_are_strict() {
        let l = parse_link("torust://add?url=https%3A%2F%2Fex.org%2Ffile.bin").unwrap();
        assert_eq!(l, Link::Http("https://ex.org/file.bin".into()));
        let l = parse_link("torust://add?url=https://ex.org/x.torrent").unwrap();
        assert_eq!(l, Link::TorrentUrl("https://ex.org/x.torrent".into()));
        let m = format!("torust://add?magnet=magnet%3A%3Fxt%3Durn%3Abtih%3A{HASH}");
        assert!(matches!(parse_link(&m).unwrap(), Link::Magnet(_)));
        // only http(s) inside, one target, no extra knobs, host add only
        assert!(parse_link("torust://add?url=file:///etc/passwd").is_err());
        assert!(parse_link("torust://add?url=javascript:alert(1)").is_err());
        assert!(parse_link("torust://add?url=https://a/b&dir=/tmp").is_err());
        assert!(parse_link("torust://add?url=https://a/b&url=https://c/d").is_err());
        assert!(parse_link("torust://remove?url=https://a/b").is_err());
        assert!(parse_link("torust://add").is_err());
        assert!(parse_link("torust://add?magnet=https://a/b").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn torrent_files_and_junk() {
        assert_eq!(parse_link("/tmp/x/a.torrent").unwrap(), Link::TorrentFile("/tmp/x/a.torrent".into()));
        assert_eq!(parse_link("file:///tmp/x/My%20File.torrent").unwrap(), Link::TorrentFile("/tmp/x/My File.torrent".into()));
        assert!(parse_link("file:///etc/passwd").is_err());
        assert!(parse_link("ftp://a/b.torrent").is_err());
        assert!(parse_link("javascript:alert(1)").is_err());
        assert!(parse_link("").is_err());
        assert!(parse_link(&format!("https://a/{}", "x".repeat(MAX_LINK))).is_err());
    }

    #[test]
    fn names_from_pages_are_made_safe() {
        assert_eq!(display_safe("evil\u{202e}gpj.exe\n"), "evilgpj.exe");
    }

    #[test]
    fn args_skip_flags() {
        let a = vec!["--demo".to_string(), "-psn_0_123".into(), "magnet:?xt=urn:btih:x".into()];
        assert_eq!(links_in_args(&a), vec!["magnet:?xt=urn:btih:x".to_string()]);
    }

    #[test]
    fn handoff_message_roundtrip_and_bounds() {
        let links = vec!["magnet:?a".to_string(), "https://x/y".into()];
        assert_eq!(decode(&encode(&links)), Some(links));
        assert_eq!(decode(b"{\"links\":[]}"), Some(vec![]));
        assert_eq!(decode(b"nope"), None);
        let many: Vec<String> = (0..50).map(|i| format!("https://x/{i}")).collect();
        assert_eq!(decode(&encode(&many)).unwrap().len(), MAX_PER_MESSAGE);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn second_launch_hands_links_to_the_first() {
        let dir = std::env::temp_dir().join(format!("torust-gui-ho-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let ep = dir.join("gui.sock");
        let _ = std::fs::remove_file(&ep);
        let mut rx = take_receiver().expect("receiver");
        let server = tokio::spawn(serve_at(ep.clone()));
        let mut sent = false;
        for _ in 0..50 {
            let ep2 = ep.clone();
            if tokio::task::spawn_blocking(move || send_to(&ep2, &["magnet:?xt=urn:btih:abc".to_string()])).await.unwrap() {
                sent = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(sent, "first app never listened");
        let got = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await.unwrap().unwrap();
        assert_eq!(got, Posted::Links(vec!["magnet:?xt=urn:btih:abc".to_string()]));
        // a second server sees the live one and steps aside
        tokio::time::timeout(Duration::from_secs(2), serve_at(ep.clone())).await.expect("returns at once");
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

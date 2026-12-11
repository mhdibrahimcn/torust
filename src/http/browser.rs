//! `torust browser install|uninstall|status`: the native messaging host
//! manifests that let the torust extension reach `torust native-host`.
//!
//! Browsers start the host by path with their own arguments, so the
//! manifest points at a small launcher next to the queue data that runs
//! `<this torust> native-host "$@"`. On Windows it points at this exe
//! itself (a .bat costs a cmd.exe start per message); the exe knows the
//! browsers' arguments (`native::is_host_args`).
use super::{FIREFOX_EXTENSION_ID, NATIVE_HOST_NAME};
use std::path::{Path, PathBuf};

/// The public key in extension/chrome/manifest.json ("key"). It pins the
/// Chrome extension id; the private key is kept outside the repository.
pub const EXTENSION_PUBLIC_KEY: &str = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAoqNNmg5aF2rOXGc88ATk0PeAu2o3NfQ//lNAjkteVpdNT3l0gbbt5Oghl+5k+if10UIl7bsn+BSona9+DBjr0UDvYSWESUloih3Bk5EWmnC5SB/T2PpPLZYle6EbPG9B/OIftXxJTKwereWqIcHBu9wW1z8+GzWZq7WY77aJNdj/9O5Ni1FCLKmGNGskF68fzeW8rmNiapbT3Qw8bM2quL+FTJifUA9Xm9cvKuAv8bKEw1Byw42Iccf9L3CQbjGTI+j11l7z1lppPjzg7MnWFRW3u8XItOGXfqcG4qrZwdwLRTI0MapaiitYZNOsApkwZ9yUse3j4hMk+Pw3YwPzLQIDAQAB";
/// The id that key gives (packaging/browser/EXTENSION_ID).
pub const EXTENSION_ID: &str = "pifnkoklaalmjkpehgeiggnbnchbjhjm";

/// Chrome's extension id for a manifest "key": the first 16 bytes of the
/// SHA-256 of the DER public key, as hex with 0-f written a-p.
pub fn extension_id_from_key(b64: &str) -> Option<String> {
    use base64::Engine;
    use sha2::Digest;
    let der = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    let h = sha2::Sha256::digest(&der);
    Some(hex::encode(&h[..16]).bytes().map(|b| (if b.is_ascii_digit() { b - b'0' } else { b - b'a' + 10 } + b'a') as char).collect())
}

/// The Chromium-family extension id: TORUST_EXTENSION_ID, else the one the
/// committed key gives.
pub fn chrome_extension_id() -> String {
    extension_id_override().unwrap_or_else(|| EXTENSION_ID.to_string())
}

/// A valid TORUST_EXTENSION_ID that differs from the published id (for a
/// development build of the extension). Callers warn when it is set.
pub fn extension_id_override() -> Option<String> {
    std::env::var("TORUST_EXTENSION_ID")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b)))
        .filter(|s| s != EXTENSION_ID)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browser {
    Chrome,
    Chromium,
    Edge,
    Brave,
    Firefox,
}

pub const ALL: [Browser; 5] = [Browser::Chrome, Browser::Chromium, Browser::Edge, Browser::Brave, Browser::Firefox];

impl Browser {
    pub fn flag(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome",
            Browser::Chromium => "chromium",
            Browser::Edge => "edge",
            Browser::Brave => "brave",
            Browser::Firefox => "firefox",
        }
    }
    pub fn from_flag(s: &str) -> Option<Self> {
        ALL.into_iter().find(|b| b.flag() == s)
    }
    pub fn label(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome",
            Browser::Chromium => "Chromium",
            Browser::Edge => "Edge",
            Browser::Brave => "Brave",
            Browser::Firefox => "Firefox",
        }
    }

    /// Per-user NativeMessagingHosts folder (macOS, Linux). On Windows the
    /// manifest lives with torust's data and a registry key points to it.
    pub fn manifest_dir(self) -> PathBuf {
        let home = crate::config::home();
        if cfg!(target_os = "macos") {
            let base = home.join("Library/Application Support");
            match self {
                Browser::Chrome => base.join("Google/Chrome/NativeMessagingHosts"),
                Browser::Chromium => base.join("Chromium/NativeMessagingHosts"),
                Browser::Edge => base.join("Microsoft Edge/NativeMessagingHosts"),
                Browser::Brave => base.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
                Browser::Firefox => base.join("Mozilla/NativeMessagingHosts"),
            }
        } else if cfg!(windows) {
            crate::config::paths().data.join("native-host").join(self.flag())
        } else {
            let cfg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
            match self {
                Browser::Chrome => cfg.join("google-chrome/NativeMessagingHosts"),
                Browser::Chromium => cfg.join("chromium/NativeMessagingHosts"),
                Browser::Edge => cfg.join("microsoft-edge/NativeMessagingHosts"),
                Browser::Brave => cfg.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
                Browser::Firefox => home.join(".mozilla/native-messaging-hosts"),
            }
        }
    }

    pub fn manifest_path(self) -> PathBuf {
        self.manifest_dir().join(format!("{NATIVE_HOST_NAME}.json"))
    }

    /// The HKCU key Windows browsers read.
    pub fn registry_key(self) -> String {
        let base = match self {
            Browser::Chrome | Browser::Brave => r"Software\Google\Chrome",
            Browser::Chromium => r"Software\Chromium",
            Browser::Edge => r"Software\Microsoft\Edge",
            Browser::Firefox => r"Software\Mozilla",
        };
        format!(r"HKCU\{base}\NativeMessagingHosts\{NATIVE_HOST_NAME}")
    }
}

/// The manifest JSON for one browser.
pub fn manifest_json(b: Browser, launcher: &Path, chrome_id: &str) -> serde_json::Value {
    let mut m = serde_json::json!({
        "name": NATIVE_HOST_NAME,
        "description": "torust: hands browser downloads to torust",
        "path": launcher.to_string_lossy(),
        "type": "stdio",
    });
    if b == Browser::Firefox {
        m["allowed_extensions"] = serde_json::json!([FIREFOX_EXTENSION_ID]);
    } else {
        m["allowed_origins"] = serde_json::json!([format!("chrome-extension://{chrome_id}/")]);
    }
    m
}

/// `<data>/native-host/torust-native-host` (on Windows the `.bat` older
/// versions wrote; removed on install).
pub fn launcher_path() -> PathBuf {
    let name = if cfg!(windows) { "torust-native-host.bat" } else { "torust-native-host" };
    crate::config::paths().data.join("native-host").join(name)
}

fn launcher_script(exe: &Path) -> String {
    let q = exe.to_string_lossy().replace('\'', r"'\''");
    format!("#!/bin/sh\nexec '{q}' native-host \"$@\"\n")
}

/// `\\?\C:\x` (what canonicalize gives on Windows) -> `C:\x`.
fn plain_path(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p,
    }
}

/// What the manifests start: this exe on Windows, the launcher elsewhere.
fn write_launcher() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    if cfg!(windows) {
        // A .bat from an older install is no longer used.
        let _ = std::fs::remove_file(launcher_path());
        return Ok(plain_path(exe));
    }
    let p = launcher_path();
    std::fs::create_dir_all(p.parent().expect("parent"))?;
    std::fs::write(&p, launcher_script(&exe))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(p)
}

/// Install for `browsers` (all when empty). Returns the report lines.
pub fn install(browsers: &[Browser]) -> anyhow::Result<Vec<String>> {
    let list: Vec<Browser> = if browsers.is_empty() { ALL.to_vec() } else { browsers.to_vec() };
    let launcher = write_launcher()?;
    let id = chrome_extension_id();
    let mut out = vec![format!("launcher  {}", launcher.display())];
    for b in list {
        let path = b.manifest_path();
        std::fs::create_dir_all(path.parent().expect("parent"))?;
        let body = serde_json::to_vec_pretty(&manifest_json(b, &launcher, &id))?;
        std::fs::write(&path, body)?;
        out.push(format!("{:<9} {}", b.label(), path.display()));
        if cfg!(windows) {
            out.push(format!("          reg add \"{}\" /ve /t REG_SZ /d \"{}\" /f", b.registry_key(), path.display()));
        }
    }
    Ok(out)
}

pub fn uninstall(browsers: &[Browser]) -> Vec<String> {
    let list: Vec<Browser> = if browsers.is_empty() { ALL.to_vec() } else { browsers.to_vec() };
    let mut out = vec![];
    for b in &list {
        let p = b.manifest_path();
        if std::fs::remove_file(&p).is_ok() {
            out.push(format!("{:<9} removed {}", b.label(), p.display()));
        } else {
            out.push(format!("{:<9} not installed", b.label()));
        }
        if cfg!(windows) {
            out.push(format!("          reg delete \"{}\" /f", b.registry_key()));
        }
    }
    if browsers.is_empty() || ALL.iter().all(|b| !b.manifest_path().exists()) {
        let _ = std::fs::remove_file(launcher_path());
    }
    out
}

/// Whether one browser can reach the native host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostState {
    NotInstalled,
    Installed,
    /// The manifest points at a launcher that is gone.
    LauncherMissing,
    /// The manifest allows another extension id.
    OtherExtension,
    Unreadable,
}

impl HostState {
    pub fn describe(self) -> &'static str {
        match self {
            HostState::NotInstalled => "not installed",
            HostState::Installed => "installed",
            HostState::LauncherMissing => "installed, launcher missing: run torust browser install",
            HostState::OtherExtension => "installed for another extension id: run torust browser install",
            HostState::Unreadable => "unreadable manifest",
        }
    }
}

/// Is `b`'s manifest installed and pointing at a working launcher for the
/// torust extension?
pub fn host_state(b: Browser) -> HostState {
    let p = b.manifest_path();
    match crate::config::read_json::<serde_json::Value>(&p) {
        None if p.exists() => HostState::Unreadable,
        None => HostState::NotInstalled,
        Some(m) => {
            let path_ok = m.get("path").and_then(|v| v.as_str()).map(PathBuf::from).is_some_and(|x| x.is_file());
            let origin_ok = if b == Browser::Firefox {
                m["allowed_extensions"].as_array().is_some_and(|a| a.iter().any(|v| v == FIREFOX_EXTENSION_ID))
            } else {
                let want = format!("chrome-extension://{}/", chrome_extension_id());
                m["allowed_origins"].as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some(want.as_str())))
            };
            match (path_ok, origin_ok) {
                (true, true) => HostState::Installed,
                (false, _) => HostState::LauncherMissing,
                (_, false) => HostState::OtherExtension,
            }
        }
    }
}

/// One line per browser: installed and pointing at a working launcher?
pub fn status() -> Vec<String> {
    let launcher = if cfg!(windows) { std::env::current_exe().map(plain_path).unwrap_or_else(|_| launcher_path()) } else { launcher_path() };
    let id = chrome_extension_id();
    let mut out = vec![];
    for b in ALL {
        out.push(format!("{:<9} {}", b.label(), host_state(b).describe()));
    }
    out.push(format!("extension id  {id}"));
    out.push(format!("launcher      {}{}", launcher.display(), if launcher.is_file() { "" } else { " (missing)" }));
    out
}

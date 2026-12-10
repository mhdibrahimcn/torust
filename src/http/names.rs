//! File names: Content-Disposition (RFC 6266 + RFC 8187 `filename*`), names
//! from URLs and MIME types, sanitizing, and "name (1).ext" collisions.
use std::path::{Path, PathBuf};

/// Longest name we hand out, in bytes. Leaves room for " (99)" and the
/// ".part.torust" sidecar suffix inside the usual 255-byte limit.
pub const MAX_NAME_BYTES: usize = 200;

/// The file name a Content-Disposition header carries, if any.
/// `filename*` wins over `filename`; raw non-UTF-8 bytes are read as
/// Windows-1252.
pub fn parse_content_disposition(raw: &[u8]) -> Option<String> {
    let text = match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(raw).0.into_owned(),
    };
    let mut plain: Option<String> = None;
    let mut extended: Option<String> = None;
    for param in split_params(&text).into_iter().skip(1) {
        let Some((k, v)) = param.split_once('=') else { continue };
        let key = k.trim().to_ascii_lowercase();
        let value = v.trim();
        match key.as_str() {
            "filename*" => {
                if let Some(s) = decode_ext_value(&unquote(value)) {
                    if !s.trim().is_empty() {
                        extended = Some(s);
                    }
                }
            }
            "filename" => {
                let s = unquote(value);
                let s = maybe_percent_decoded(&s);
                if !s.trim().is_empty() {
                    plain = Some(s);
                }
            }
            _ => {}
        }
    }
    extended.or(plain)
}

/// Split on `;` outside quoted strings.
fn split_params(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_q = false;
    let mut esc = false;
    for c in s.chars() {
        if esc {
            cur.push(c);
            esc = false;
            continue;
        }
        match c {
            '\\' if in_q => {
                cur.push(c);
                esc = true;
            }
            '"' => {
                in_q = !in_q;
                cur.push(c);
            }
            ';' if !in_q => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// `"a \"b\""` -> `a "b"`; unquoted values come back trimmed.
fn unquote(v: &str) -> String {
    let v = v.trim();
    let Some(inner) = v.strip_prefix('"') else { return v.to_string() };
    let inner = inner.strip_suffix('"').unwrap_or(inner);
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// RFC 8187 `charset'lang'pct-encoded`.
fn decode_ext_value(v: &str) -> Option<String> {
    let mut parts = v.splitn(3, '\'');
    let charset = parts.next()?.trim().to_ascii_lowercase();
    let _lang = parts.next()?;
    let encoded = parts.next()?;
    let bytes = percent_bytes(encoded);
    match charset.as_str() {
        "utf-8" | "utf8" | "" => Some(String::from_utf8(bytes.clone()).unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned())),
        "iso-8859-1" | "latin1" | "us-ascii" => Some(encoding_rs::WINDOWS_1252.decode(&bytes).0.into_owned()),
        other => {
            let enc = encoding_rs::Encoding::for_label(other.as_bytes())?;
            Some(enc.decode(&bytes).0.into_owned())
        }
    }
}

fn percent_bytes(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex_val(b[i + 1]), hex_val(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn hex_val(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// Some servers percent-encode a plain `filename=`; decode it when that
/// gives valid UTF-8.
fn maybe_percent_decoded(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    match String::from_utf8(percent_bytes(s)) {
        Ok(d) => d,
        Err(_) => s.to_string(),
    }
}

/// The last path segment of a URL, percent-decoded.
pub fn name_from_url(url: &url::Url) -> Option<String> {
    let seg = url.path_segments()?.filter(|s| !s.is_empty()).last()?;
    let bytes = percent_bytes(seg);
    let s = String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    (!s.trim().is_empty()).then_some(s)
}

/// A file extension for a MIME type we know.
pub fn ext_for_mime(mime: &str) -> Option<&'static str> {
    let m = mime.split(';').next()?.trim().to_ascii_lowercase();
    Some(match m.as_str() {
        "application/pdf" => "pdf",
        "application/zip" | "application/x-zip-compressed" => "zip",
        "application/x-bittorrent" => "torrent",
        "application/json" => "json",
        "application/gzip" | "application/x-gzip" => "gz",
        "application/x-tar" => "tar",
        "application/x-7z-compressed" => "7z",
        "application/vnd.rar" | "application/x-rar-compressed" => "rar",
        "application/x-xz" => "xz",
        "application/x-bzip2" => "bz2",
        "application/x-iso9660-image" => "iso",
        "application/x-apple-diskimage" => "dmg",
        "application/vnd.debian.binary-package" => "deb",
        "application/x-rpm" => "rpm",
        "application/x-msdownload" | "application/vnd.microsoft.portable-executable" => "exe",
        "application/x-msi" => "msi",
        "application/vnd.android.package-archive" => "apk",
        "application/epub+zip" => "epub",
        "text/plain" => "txt",
        "text/html" => "html",
        "text/csv" => "csv",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/x-matroska" => "mkv",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "audio/wav" | "audio/x-wav" => "wav",
        _ => return None,
    })
}

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A safe single path component: no directories, no `..`, no control or
/// reserved characters, no Windows device names, no trailing dots or spaces,
/// at most MAX_NAME_BYTES. Empty input becomes "download".
pub fn sanitize_filename(input: &str) -> String {
    // Keep only the last component of anything path-like.
    let last = input.rsplit(['/', '\\']).next().unwrap_or("");
    // A drive prefix ("C:name").
    let last = match last.as_bytes() {
        [d, b':', ..] if d.is_ascii_alphabetic() => &last[2..],
        _ => last,
    };
    let mut s: String = last
        .chars()
        .filter(|c| {
            let cp = *c as u32;
            !(cp < 0x20 || cp == 0x7f || (0x80..=0x9f).contains(&cp) || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        })
        .collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']).to_string();
    let mut s = if s.is_empty() { "download".to_string() } else { s };
    let stem_upper = s.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    if RESERVED.contains(&stem_upper.as_str()) {
        s = format!("_{s}");
    }
    cap_bytes(&s, MAX_NAME_BYTES)
}

/// Cut to `max` bytes on a char boundary, keeping a short extension.
fn cap_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let (stem, ext) = split_ext(s);
    let ext = if ext.len() <= 16 { ext } else { "" };
    let room = max.saturating_sub(ext.len());
    let mut cut = room.min(stem.len());
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    let out = format!("{}{}", stem[..cut].trim_end_matches(['.', ' ']), ext);
    if out.is_empty() { "download".into() } else { out }
}

/// ("archive", ".tar.gz"), ("movie", ".mkv"), ("README", "").
pub fn split_ext(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for double in [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst"] {
        if lower.ends_with(double) && name.len() > double.len() {
            let i = name.len() - double.len();
            return (&name[..i], &name[i..]);
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 16 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// Pick the display name: browser's filename, then Content-Disposition, then
/// the final URL's path, plus an extension from the MIME type when the name
/// has none.
pub fn choose_name(
    requested: Option<&str>,
    disposition: Option<&str>,
    final_url: Option<&url::Url>,
    mime: Option<&str>,
) -> String {
    let picked = requested
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .or_else(|| disposition.map(String::from))
        .or_else(|| final_url.and_then(name_from_url))
        .or_else(|| final_url.and_then(|u| u.host_str().map(String::from)));
    let mut name = sanitize_filename(picked.as_deref().unwrap_or("download"));
    if split_ext(&name).1.is_empty() {
        if let Some(ext) = mime.and_then(ext_for_mime) {
            name = sanitize_filename(&format!("{name}.{ext}"));
        }
    }
    name
}

/// "name.ext", then "name (1).ext", "name (2).ext", ... for which `taken`
/// says no.
pub fn numbered(name: &str, n: u32) -> String {
    if n == 0 {
        return name.to_string();
    }
    let (stem, ext) = split_ext(name);
    format!("{stem} ({n}){ext}")
}

/// The first "name (n).ext" in `dir` with no file, no `.part` and no sidecar.
pub fn unique_name(dir: &Path, name: &str, reserved: impl Fn(&Path) -> bool) -> String {
    for n in 0..10_000 {
        let cand = numbered(name, n);
        let p = dir.join(&cand);
        if !p.exists() && !part_path(&p).exists() && !sidecar_path(&p).exists() && !reserved(&p) {
            return cand;
        }
    }
    format!("{}-{}", crate::util::format::now_unix_ms(), name)
}

pub fn part_path(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

pub fn sidecar_path(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_owned();
    s.push(".part.torust");
    PathBuf::from(s)
}

/// `dir/name`, refusing anything that would land outside `dir`.
pub fn safe_join(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let clean = sanitize_filename(name);
    if clean != name {
        anyhow::bail!("unsafe file name");
    }
    let p = dir.join(&clean);
    if p.parent() != Some(dir) {
        anyhow::bail!("file name escapes the download folder");
    }
    Ok(p)
}

/// Rename the finished `.part` to `dir/name`, never replacing a file: a
/// taken name moves on to "name (n).ext". Returns the final path.
pub fn finalize_rename(part: &Path, dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    for n in 0..10_000 {
        let target = dir.join(numbered(name, n));
        if target.exists() {
            continue;
        }
        // A hard link fails when the target exists, so it cannot clobber.
        match std::fs::hard_link(part, &target) {
            Ok(()) => {
                std::fs::remove_file(part)?;
                return Ok(target);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                // Filesystems without hard links (exFAT, some network mounts).
                if target.exists() {
                    continue;
                }
                std::fs::rename(part, &target)?;
                return Ok(target);
            }
        }
    }
    Err(std::io::Error::other("no free file name"))
}

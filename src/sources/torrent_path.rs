//! Port of sources/torrentPath.ts: a dragged/pasted .torrent path, however the
//! terminal escaped it, back to a plain path.
use std::path::PathBuf;

/// Strip one matching pair of surrounding quotes (and surrounding whitespace).
pub fn unquote(input: &str) -> String {
    let s = input.trim();
    let b = s.as_bytes();
    if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] {
        return s[1..s.len() - 1].trim().to_string();
    }
    s.to_string()
}

/// file:///x -> /x (and /C:/x -> C:/x for a Windows path). None if not a file URI
/// or the escapes are broken.
pub fn from_file_url(input: &str, windows: bool) -> Option<String> {
    let lower = input.to_ascii_lowercase();
    let rest = if lower.starts_with("file://localhost/") {
        &input["file://localhost".len()..]
    } else if lower.starts_with("file:///") {
        &input["file://".len()..]
    } else {
        return None;
    };
    let mut p = decode_uri_component(rest)?;
    let pb = p.as_bytes();
    if windows && pb.len() >= 3 && pb[0] == b'/' && pb[1].is_ascii_alphabetic() && pb[2] == b':' {
        p = p[1..].to_string();
    }
    Some(p)
}

fn decode_uri_component(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// path.posix/win32.normalize, enough for absolute and ~ paths.
fn normalize(p: &str, windows: bool) -> String {
    let sep = if windows { '\\' } else { '/' };
    let unified: String = if windows { p.replace('/', "\\") } else { p.to_string() };
    let (prefix, body) = if windows && unified.len() >= 2 && unified.as_bytes()[1] == b':' {
        unified.split_at(2)
    } else {
        ("", unified.as_str())
    };
    let absolute = body.starts_with(sep);
    let mut parts: Vec<&str> = Vec::new();
    for seg in body.split(sep) {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            s => parts.push(s),
        }
    }
    let mut out = String::from(prefix);
    if absolute {
        out.push(sep);
    }
    out.push_str(&parts.join(&sep.to_string()));
    if out.is_empty() {
        out.push('.');
    }
    out
}

fn expand_home(input: &str, home: &str, windows: bool) -> String {
    let t = input.trim();
    if t == "~" {
        return home.to_string();
    }
    if let Some(rest) = t.strip_prefix("~/").or_else(|| t.strip_prefix("~\\")) {
        let sep = if windows { "\\" } else { "/" };
        return format!("{}{sep}{rest}", home.trim_end_matches(['/', '\\']));
    }
    t.to_string()
}

/// resolveTorrentPath with an explicit platform and home (for tests).
pub fn resolve_torrent_path_with(raw: &str, windows: bool, home: &str) -> Option<String> {
    let unquoted = unquote(raw);
    if unquoted.is_empty() {
        return None;
    }
    let url = from_file_url(&unquoted, windows);
    let bare = match &url {
        Some(u) => u.clone(),
        None if windows => unquoted.clone(),
        None => {
            // POSIX: `\x` is an escaped x.
            let mut out = String::new();
            let mut chars = unquoted.chars().peekable();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(n) = chars.next() {
                        out.push(n);
                        continue;
                    }
                }
                out.push(c);
            }
            out
        }
    };
    if !bare.to_ascii_lowercase().ends_with(".torrent") {
        return None;
    }
    let expanded = match url {
        Some(u) => u,
        None => expand_home(&bare, home, windows),
    };
    Some(normalize(&expanded, windows))
}

/// Raw input text -> a .torrent path to read, or None (a search query, a magnet).
/// Existence is not checked.
pub fn resolve_torrent_path(raw: &str) -> Option<PathBuf> {
    let home = crate::config::home();
    resolve_torrent_path_with(raw, cfg!(windows), &home.to_string_lossy()).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    const WH: &str = "C:\\Users\\u";
    const NH: &str = "/home/u";

    #[test]
    fn unquote_and_urls() {
        assert_eq!(unquote("\"C:\\Users\\u\\a.torrent\" "), "C:\\Users\\u\\a.torrent");
        assert_eq!(unquote("'/home/u/a.torrent'"), "/home/u/a.torrent");
        assert_eq!(unquote("\"/home/u/a.torrent"), "\"/home/u/a.torrent");
        assert_eq!(from_file_url("file:///home/u/My%20Show.torrent", false).as_deref(), Some("/home/u/My Show.torrent"));
        assert_eq!(from_file_url("file:///C:/Users/u/a.torrent", true).as_deref(), Some("C:/Users/u/a.torrent"));
        assert_eq!(from_file_url("file://localhost/home/u/a.torrent", false).as_deref(), Some("/home/u/a.torrent"));
        assert_eq!(from_file_url("/home/u/a.torrent", false), None);
        assert_eq!(from_file_url("file:///home/u/100%.torrent", false), None);
    }

    #[test]
    fn resolves() {
        let w = |s: &str| resolve_torrent_path_with(s, true, WH);
        let n = |s: &str| resolve_torrent_path_with(s, false, NH);
        assert_eq!(w("\"C:\\Users\\u\\Downloads\\My Show.torrent\" ").as_deref(), Some("C:\\Users\\u\\Downloads\\My Show.torrent"));
        assert_eq!(w("C:\\Users\\u\\a.torrent").as_deref(), Some("C:\\Users\\u\\a.torrent"));
        assert_eq!(n("/home/u/My\\ Show\\ \\(2024\\).torrent").as_deref(), Some("/home/u/My Show (2024).torrent"));
        assert_eq!(n("file:///home/u/My%20Show.torrent").as_deref(), Some("/home/u/My Show.torrent"));
        assert_eq!(n("~/Downloads/a.torrent").as_deref(), Some("/home/u/Downloads/a.torrent"));
        assert_eq!(n("/home/u/A.TORRENT").as_deref(), Some("/home/u/A.TORRENT"));
        assert_eq!(n("the matrix 1999"), None);
        assert_eq!(n(&format!("magnet:?xt=urn:btih:{}", "a".repeat(40))), None);
        assert_eq!(n("   "), None);
        assert_eq!(w("\"C:\\Users\\u\\holiday.mp4\""), None);
    }
}

//! Human formatting helpers (ports util/format.ts and util/duration.ts).

pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".into();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut n = bytes as f64;
    let mut i = 0;
    while n >= 1024.0 && i < UNITS.len() - 1 {
        n /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n:.0} {}", UNITS[i]) } else { format!("{n:.2} {}", UNITS[i]) }
}

/// "1.4 GiB" / "700 MB" etc. in free text -> bytes.
pub fn parse_size(s: &str) -> u64 {
    let re = regex_lite();
    let Some(c) = re.captures(s) else { return 0 };
    let n: f64 = c[1].parse().unwrap_or(0.0);
    let mult: f64 = match c[2].to_ascii_uppercase().as_str() {
        "KIB" => 1024.0,
        "MIB" => 1024f64.powi(2),
        "GIB" => 1024f64.powi(3),
        "TIB" => 1024f64.powi(4),
        "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => 1.0,
    };
    (n * mult).round() as u64
}

fn regex_lite() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?i)([\d.]+)\s*([KMGT]?I?B)").unwrap())
}

pub fn format_bytes_per_sec(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    const UNITS: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut n = bytes as f64;
    let mut i = 0;
    while n >= 1024.0 && i < UNITS.len() - 1 {
        n /= 1024.0;
        i += 1;
    }
    if n < 10.0 && i > 0 { format!("{n:.1} {}", UNITS[i]) } else { format!("{n:.0} {}", UNITS[i]) }
}

pub fn format_count(n: u64) -> String {
    if n == 0 {
        return "0".into();
    }
    if n < 10_000 {
        return n.to_string();
    }
    let k = (n as f64 / 1000.0).round() as u64;
    if k < 1000 {
        return format!("{k}k");
    }
    let m = n as f64 / 1e6;
    if m < 10.0 {
        let s = format!("{m:.1}");
        format!("{}m", s.trim_end_matches(".0"))
    } else {
        format!("{}m", m.round() as u64)
    }
}

pub fn now_unix_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn now_unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn format_relative(unix_seconds: Option<i64>) -> String {
    let Some(t) = unix_seconds.filter(|t| *t > 0) else { return String::new() };
    let diff = now_unix_secs() - t;
    if diff < 60 {
        return "now".into();
    }
    let m = diff / 60;
    if m < 60 {
        return format!("{m}m ago");
    }
    let h = m / 60;
    if h < 24 {
        let rm = m % 60;
        return if rm > 0 { format!("{h}hr {rm}m ago") } else { format!("{h}hr ago") };
    }
    let d = h / 24;
    if d < 30 {
        let rh = h % 24;
        return if rh > 0 { format!("{d}d {rh}hr ago") } else { format!("{d}d ago") };
    }
    let mo = d / 30;
    if mo < 12 { format!("{mo}mo ago") } else { format!("{}y ago", mo / 12) }
}

pub fn format_eta_short(sec: Option<u64>) -> String {
    let Some(total) = sec else { return String::new() };
    let (d, h, m, s) = (total / 86400, (total % 86400) / 3600, (total % 3600) / 60, total % 60);
    if d > 0 {
        let mut parts = vec![format!("{d}d")];
        if h > 0 { parts.push(format!("{h}hr")); }
        if m > 0 { parts.push(format!("{m}m")); }
        return parts.join(" ");
    }
    if h > 0 {
        return if m > 0 { format!("{h}hr {m}m") } else { format!("{h}hr") };
    }
    if m > 0 {
        return if s > 0 { format!("{m}m {s}s") } else { format!("{m}m") };
    }
    format!("{s}s")
}

fn is_junk(cp: u32) -> bool {
    cp < 0x20
        || cp == 0x7f
        || cp == 0xfffd
        || (0x200b..=0x200f).contains(&cp)
        || (0x2028..=0x202e).contains(&cp)
        || cp == 0x2060
        || cp == 0xfeff
        || cp == 0x200d
        || cp == 0xfe0f
        || cp == 0x20e3
        || (0x2600..=0x27bf).contains(&cp)
        || (0x2b00..=0x2bff).contains(&cp)
        || (0x1f000..=0x1ffff).contains(&cp)
}

/// Strip junk code points, collapse whitespace; "Untitled" if empty.
pub fn clean_text(s: &str) -> String {
    let kept: String = s.chars().filter(|c| !is_junk(*c as u32)).collect();
    let out = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() { "Untitled".into() } else { out }
}

/// Remove terminal control chars (C0, DEL, C1) but keep everything else.
pub fn strip_control(s: &str) -> String {
    s.chars().filter(|c| { let cp = *c as u32; !(cp <= 0x1f || cp == 0x7f || (0x80..=0x9f).contains(&cp)) }).collect()
}

pub fn truncate(s: &str, max: usize) -> String {
    let len = s.chars().count();
    if max <= 1 {
        return s.chars().take(max).collect();
    }
    if len <= max { s.to_string() } else { format!("{}…", s.chars().take(max - 1).collect::<String>()) }
}

/// "1h", "30m", "90s", "2d"; bare number = seconds. -> milliseconds.
pub fn parse_duration(input: &str) -> Option<u64> {
    let s = input.trim().to_ascii_lowercase();
    let (num, unit) = match s.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
        Some((i, _)) => (&s[..i], &s[i..]),
        None => (s.as_str(), "s"),
    };
    if num.is_empty() { return None; }
    let n: u64 = num.parse().ok()?;
    let mult = match unit { "s" => 1000, "m" => 60_000, "h" => 3_600_000, "d" => 86_400_000, _ => return None };
    Some(n * mult)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basics() {
        assert_eq!(format_bytes(1536), "1.50 KB");
        assert_eq!(parse_size("1.5 GiB"), 1610612736);
        assert_eq!(parse_duration("2d"), Some(172_800_000));
        assert_eq!(parse_duration("90"), Some(90_000));
        assert_eq!(parse_duration("x"), None);
        assert_eq!(format_count(12_345), "12k");
        assert_eq!(format_eta_short(Some(3725)), "1hr 2m");
        assert_eq!(clean_text("  a\u{200b}  b "), "a b");
    }
}

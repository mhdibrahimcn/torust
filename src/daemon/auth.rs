//! Shared request guards for the headless HTTP servers (serve, files): a
//! bearer token and, when tokenless, a loopback-only Host header.

pub const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "::1", "localhost"];

pub fn is_loopback_host(host: &str) -> bool {
    LOOPBACK_HOSTS.contains(&host)
}

/// Don't leak length via early exit on a common prefix.
fn token_matches(expected: &str, provided: &str) -> bool {
    let (a, b) = (expected.as_bytes(), provided.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

pub fn is_authorized(token: Option<&str>, auth_header: Option<&str>) -> bool {
    let Some(token) = token.filter(|t| !t.is_empty()) else { return true };
    let Some(h) = auth_header else { return false };
    let h = h.trim();
    let provided = match h.get(..6) {
        Some(p) if p.eq_ignore_ascii_case("bearer") && h[6..].starts_with(char::is_whitespace) && !h[6..].trim().is_empty() => {
            h[6..].trim()
        }
        _ => h,
    };
    token_matches(token, provided)
}

/// DNS rebinding defence: a tokenless server wants a loopback Host header.
pub fn host_header_ok(host_header: Option<&str>) -> bool {
    let Some(h) = host_header else { return false };
    let raw = h.trim().to_ascii_lowercase();
    let name = if let Some(rest) = raw.strip_prefix('[') {
        match rest.find(']') {
            Some(end) => rest[..end].to_string(),
            None => return false,
        }
    } else {
        raw.split(':').next().unwrap_or("").to_string()
    };
    is_loopback_host(&name)
}

/// Browsers stamp a no-cors POST with Origin; curl and scripts never do.
pub fn local_request_ok(host_header: Option<&str>, origin: Option<&str>) -> bool {
    host_header_ok(host_header) && origin.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorized() {
        assert!(is_authorized(None, None));
        assert!(is_authorized(Some("s3cret"), Some("Bearer s3cret")));
        assert!(is_authorized(Some("s3cret"), Some("bearer   s3cret ")));
        assert!(is_authorized(Some("s3cret"), Some("s3cret")));
        assert!(!is_authorized(Some("s3cret"), None));
        assert!(!is_authorized(Some("s3cret"), Some("Bearer nope")));
        assert!(!is_authorized(Some("s3cret"), Some("s3cret-plus-suffix")));
        assert!(!is_authorized(Some("s3cret"), Some("s3cre")));
    }

    #[test]
    fn host_header() {
        for ok in ["127.0.0.1", "127.0.0.1:9161", "localhost:9160", "LOCALHOST", "[::1]:9161", "[::1]"] {
            assert!(host_header_ok(Some(ok)), "{ok}");
        }
        for bad in ["attacker.example", "attacker.example:9161", "192.168.1.20:9161", "localhost.attacker.example", "", "[::1"] {
            assert!(!host_header_ok(Some(bad)), "{bad}");
        }
        assert!(!host_header_ok(None));
    }

    #[test]
    fn local_request() {
        assert!(local_request_ok(Some("127.0.0.1:9161"), None));
        assert!(!local_request_ok(Some("127.0.0.1:9161"), Some("https://attacker.example")));
        assert!(!local_request_ok(Some("127.0.0.1:9161"), Some("null")));
        assert!(!local_request_ok(Some("attacker.example"), None));
    }
}

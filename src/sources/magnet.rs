//! OWNER: sources agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMagnet {
    /// lowercase hex
    pub info_hash: String,
    pub name: Option<String>,
    pub magnet: String,
    pub trackers: Vec<String>,
}

/// Magnet URI, bare 40-hex or 32-base32 info hash. None otherwise.
pub fn parse_input(input: &str) -> Option<ParsedMagnet> {
    let _ = input;
    todo!()
}

pub fn build_magnet(info_hash: &str, name: Option<&str>, trackers: &[String]) -> String {
    let _ = (info_hash, name, trackers);
    todo!()
}

pub fn normalize_info_hash(raw: &str) -> Option<String> {
    let _ = raw;
    todo!()
}

//! Single-window handoff (ports cli/handoff.ts): the running TUI listens on a
//! unix socket; a later `torlnk <magnet|file.torrent>` connects, writes one
//! JSON message (`{"magnet":..}` or `{"torrent":"/abs/path"}`) and exits.
//! A successful connect is the liveness check, so there is no pidfile.
use super::state::{Handoff, Msg};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_BYTES: usize = 64 * 1024;
const SEND_TIMEOUT: Duration = Duration::from_secs(2);

pub fn encode(msg: &Handoff) -> String {
    match msg {
        Handoff::Magnet(m) => serde_json::json!({ "magnet": m }).to_string(),
        Handoff::Torrent(t) => serde_json::json!({ "torrent": t }).to_string(),
    }
}

pub fn parse_handoff(text: &str) -> Option<Handoff> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let o = v.as_object()?;
    if let Some(m) = o.get("magnet").and_then(|m| m.as_str()).filter(|m| !m.is_empty()) {
        return Some(Handoff::Magnet(m.to_string()));
    }
    if let Some(t) = o.get("torrent").and_then(|m| m.as_str()).filter(|m| !m.is_empty()) {
        return Some(Handoff::Torrent(t.to_string()));
    }
    None
}

/// Connect, deliver `msg` if any, close. True when something was listening.
#[cfg(unix)]
pub async fn send(msg: Option<&Handoff>, endpoint: &Path) -> bool {
    use tokio::io::AsyncWriteExt;
    let fut = async {
        let mut s = tokio::net::UnixStream::connect(endpoint).await.ok()?;
        if let Some(m) = msg {
            let _ = s.write_all(encode(m).as_bytes()).await;
        }
        let _ = s.shutdown().await;
        Some(())
    };
    matches!(tokio::time::timeout(SEND_TIMEOUT, fut).await, Ok(Some(())))
}

#[cfg(not(unix))]
pub async fn send(_msg: Option<&Handoff>, _endpoint: &Path) -> bool {
    false
}

/// The listening side. Dropping it stops accepting and removes the socket.
pub struct Inbox {
    path: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
fn listen(endpoint: &Path, tx: tokio::sync::mpsc::UnboundedSender<Msg>) -> Option<Inbox> {
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::UnixListener::bind(endpoint).ok()?;
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { continue };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let read = async {
                    let mut chunk = [0u8; 4096];
                    loop {
                        let n = sock.read(&mut chunk).await.ok()?;
                        if n == 0 {
                            return Some(());
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.len() > MAX_BYTES {
                            return None;
                        }
                    }
                };
                if let Ok(Some(())) = tokio::time::timeout(Duration::from_secs(5), read).await {
                    if let Some(m) = parse_handoff(&String::from_utf8_lossy(&buf)) {
                        let _ = tx.send(Msg::Handoff(m));
                    }
                }
            });
        }
    });
    Some(Inbox { path: endpoint.to_path_buf(), task })
}

/// Become the handoff owner. None when another live TUI already owns the
/// endpoint (or listening is impossible).
#[cfg(unix)]
pub async fn claim(endpoint: &Path, tx: tokio::sync::mpsc::UnboundedSender<Msg>) -> Option<Inbox> {
    if let Some(dir) = endpoint.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Some(i) = listen(endpoint, tx.clone()) {
        return Some(i);
    }
    if send(None, endpoint).await {
        return None;
    }
    // A socket file a crashed run left behind.
    let _ = std::fs::remove_file(endpoint);
    listen(endpoint, tx)
}

#[cfg(not(unix))]
pub async fn claim(_endpoint: &Path, _tx: tokio::sync::mpsc::UnboundedSender<Msg>) -> Option<Inbox> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn wire_format() {
        let m = Handoff::Magnet("magnet:?xt=urn:btih:abc".into());
        assert_eq!(parse_handoff(&encode(&m)), Some(m));
        assert_eq!(parse_handoff(r#"{"torrent":"/a.torrent"}"#), Some(Handoff::Torrent("/a.torrent".into())));
        assert_eq!(parse_handoff("nope"), None);
    }
    #[tokio::test]
    async fn roundtrip_over_socket() {
        let dir = std::env::temp_dir().join(format!("torlink-ho-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let ep = dir.join("h.sock");
        let _ = std::fs::remove_file(&ep);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = claim(&ep, tx.clone()).await.expect("listen");
        // A second claimer sees a live owner.
        assert!(claim(&ep, tx).await.is_none());
        let m = Handoff::Magnet("magnet:?xt=urn:btih:abc".into());
        assert!(send(Some(&m), &ep).await);
        let got = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(got, Msg::Handoff(Handoff::Magnet(_))));
        drop(inbox);
        assert!(!send(None, &ep).await);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! `torust seed <path>`: make a torrent out of files you have and share them
//! (ports daemon/seed.ts). The engine's `seed_path` creates the .torrent,
//! saves it beside the data and seeds it from the file (so data verifies
//! locally instead of waiting on an empty swarm for metadata).
use super::files::resolve_path;
use super::runtime::*;
use std::path::{Path, PathBuf};

/// The content's parent: the directory a client must point at for existing
/// data to verify. A trailing slash does not change it.
pub fn seed_root_for(target: &str) -> PathBuf {
    let abs = resolve_path(Path::new(target));
    abs.parent().map(Path::to_path_buf).unwrap_or(abs)
}

pub async fn run_seed(target: &str, mut opts: RuntimeOptions) -> anyhow::Result<()> {
    let abs = resolve_path(Path::new(target));
    if !abs.exists() {
        anyhow::bail!("no such file or folder: {}", abs.display());
    }
    let root = seed_root_for(target);
    // The data stays where it is; no playlist written into the user's folder
    // (it would change the next run's magnet).
    opts.download_dir = Some(root.to_string_lossy().into_owned());
    opts.playlist = Some(false);
    let rt = start_runtime(opts).await?;
    log_network("seed", &rt.queue);
    log("seed", &format!("hashing {}", abs.display()));
    let (magnet, torrent_path) = rt.queue.seed_path(abs.clone(), None).await?;
    log("seed", &format!("wrote {}", torrent_path.display()));
    let name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    log("seed", &format!("seeding {name} from {}", root.display()));
    // The magnet alone on the last line, so `torust seed x | tail -1` works.
    println!("{magnet}");
    wait_for_shutdown().await;
    shutdown_queue(&rt.queue).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_parent() {
        let media = resolve_path(Path::new("srv/media"));
        let album = media.join("album");
        assert_eq!(seed_root_for(&album.to_string_lossy()), media);
        assert_eq!(seed_root_for(&media.join("film.mkv").to_string_lossy()), media);
        assert_eq!(seed_root_for("./album"), std::env::current_dir().unwrap());
        assert_eq!(seed_root_for(&format!("{}/", album.display())), media);
    }
}

//! Queue-level tests on a real librqbit session (DHT/LSD/UPnP off).
use super::*;
use std::time::Duration;

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "torlink-engine-{tag}-{}-{}",
        std::process::id(),
        crate::util::format::now_unix_ms()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn quiet() -> EngineTuning {
    EngineTuning { dht: false, lsd: false, upnp: false, utp: false, peer_limit: 50 }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn pseudo_random(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

async fn wait_for<F: Fn() -> bool>(secs: u64, f: F) -> bool {
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    while tokio::time::Instant::now() < end {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    f()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn safe_mode_restores_paused() {
    let root = tmp("safe");
    let dirs = StateDirs::under(&root);
    let id = "c".repeat(40);
    let item = QueueItem {
        id: id.clone(),
        name: "x".into(),
        source: None,
        magnet: meta::build_magnet(&id, Some("x"), &[]),
        dir: root.join("dl").to_string_lossy().into_owned(),
        status: DownloadStatus::Downloading,
        progress: 0.0,
        total_bytes: 0,
        downloaded_bytes: 0,
        speed: 9,
        peers: 9,
        eta: None,
        files: None,
        error: None,
        added_at: 1,
        seed_time_ms: None,
        private: None,
        tracker_error: None,
    };
    persist::save_queue(&dirs.queue_file, &[item]).unwrap();
    persist::arm_boot_marker(&dirs);
    let q = Queue::start_with(
        QueueOptions { restore: true, ..Default::default() },
        StartConfig { dirs: Some(dirs.clone()), tuning: quiet() },
    )
    .await
    .unwrap();
    let items = q.items();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].status, DownloadStatus::Paused);
    assert_eq!(items[0].speed, 0);
    // persisted as paused, and the marker is armed until the boot settles
    assert_eq!(persist::load_queue(&dirs.queue_file)[0].status, DownloadStatus::Paused);
    q.shutdown().await;
    assert!(!persist::was_boot_interrupted(&dirs));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cap_queues_and_invalid_input() {
    let root = tmp("cap");
    let q = Queue::start_with(
        QueueOptions { max_downloads: 1, ..Default::default() },
        StartConfig { dirs: Some(StateDirs::under(&root)), tuning: quiet() },
    )
    .await
    .unwrap();
    let dl = root.join("dl");
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    // A "peer" that accepts and never answers: metadata resolution just hangs.
    let tar = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tar_port = tar.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((c, _)) = tar.accept().await {
            held.push(c);
        }
    });
    let add = |id: &str| AddInput {
        id: id.into(),
        name: id[..4].into(),
        magnet: format!("{}&x.pe=127.0.0.1:{tar_port}", meta::build_magnet(id, None, &[])),
        ..Default::default()
    };
    assert_eq!(q.add(add(&a), dl.clone()).await, AddOutcome::Added);
    assert_eq!(q.add(add(&b), dl.clone()).await, AddOutcome::Added);
    assert_eq!(q.add(AddInput { id: "nope".into(), ..Default::default() }, dl.clone()).await, AddOutcome::Invalid);
    assert_eq!(q.add(AddInput { torrent_bytes: Some(b"junk".to_vec()), ..Default::default() }, dl.clone()).await, AddOutcome::Invalid);
    let st = |id: &str| q.items().into_iter().find(|i| i.id == id).map(|i| i.status);
    assert_eq!(st(&b), Some(DownloadStatus::Queued));
    assert_eq!(st(&a), Some(DownloadStatus::Downloading));
    assert_eq!(q.add(add(&a), dl.clone()).await, AddOutcome::Duplicate);
    q.pause(&a).await;
    assert_eq!(st(&a), Some(DownloadStatus::Paused));
    // the freed slot went to b
    assert_eq!(st(&b), Some(DownloadStatus::Downloading));
    q.resume(&a).await;
    assert_eq!(st(&a), Some(DownloadStatus::Queued));
    q.cancel(&b).await;
    assert!(!q.has(&b));
    assert!(q.remove(&a, false).await);
    assert!(!q.remove(&a, false).await);
    q.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

/// Create a torrent from a temp dir, seed it from queue A on a fixed port,
/// download it in queue B over localhost (seeder passed as a BEP 9 x.pe peer).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "network: two librqbit sessions over localhost (~10s); run with --ignored"]
async fn seed_and_download_over_localhost() {
    let root = tmp("e2e");
    let album = root.join("src").join("Album");
    std::fs::create_dir_all(album.join("extra")).unwrap();
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("01 One.mp3", pseudo_random(300_000, 1)),
        ("02 Two.mp3", pseudo_random(450_123, 2)),
        ("extra/data.bin", pseudo_random(1_234_567, 3)),
    ];
    for (rel, data) in &files {
        std::fs::write(album.join(rel), data).unwrap();
    }

    let port = free_port();
    let qa = Queue::start_with(
        QueueOptions {
            restore: true,
            playlist: true,
            network: NetworkOptions { peer_port: Some(port), ..Default::default() },
            ..Default::default()
        },
        StartConfig { dirs: Some(StateDirs::under(&root.join("A"))), tuning: quiet() },
    )
    .await
    .unwrap();
    assert_eq!(qa.network_status().listen_port, Some(port));
    let (magnet, tpath) = qa.seed_path(album.clone(), Some(0)).await.unwrap();
    assert_eq!(tpath, root.join("src").join("Album.torrent").canonicalize().unwrap());
    let id = meta::magnet_hash(&magnet).unwrap();
    assert!(
        wait_for(30, || qa.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding)).await,
        "A never started seeding: {:?} {:?}",
        qa.items(),
        qa.seeds()
    );
    // seed_path never writes a playlist into the user's folder
    assert!(!album.join("playlist.m3u").exists());

    let qb = Queue::start_with(
        QueueOptions { restore: true, playlist: true, ..Default::default() },
        StartConfig { dirs: Some(StateDirs::under(&root.join("B"))), tuning: quiet() },
    )
    .await
    .unwrap();
    let mut rx = qb.subscribe();
    let dl = root.join("dl");
    let m = format!("{magnet}&x.pe=127.0.0.1:{port}");
    assert_eq!(qb.add(AddInput { magnet: m, ..Default::default() }, dl.clone()).await, AddOutcome::Added);
    let done = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            match rx.recv().await {
                Ok(QueueEvent::Completed { id: done, .. }) if done == id => return Ok(()),
                Ok(QueueEvent::Failed { error, .. }) => return Err(error),
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    })
    .await;
    assert!(matches!(done, Ok(Ok(()))), "download did not complete: {done:?} items={:?}", qb.items());

    for (rel, data) in &files {
        let got = std::fs::read(dl.join("Album").join(rel)).unwrap();
        assert!(got == *data, "{rel} differs");
    }
    assert!(qb.items().is_empty());
    assert_eq!(qb.history()[0].id, id);
    assert_eq!(qb.history()[0].name, "Album");
    assert!(qb.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding));
    assert!(wait_for(5, || dl.join("Album/playlist.m3u").exists()).await);
    let pl = std::fs::read_to_string(dl.join("Album/playlist.m3u")).unwrap();
    assert_eq!(pl, "#EXTM3U\n./01 One.mp3\n./02 Two.mp3\n");
    assert!(qb.export_torrent_file(&id).await.is_some());

    // persistence: B restarts and resumes seeding from its stored metadata
    qb.shutdown().await;
    let qb2 = Queue::start_with(
        QueueOptions { restore: true, ..Default::default() },
        StartConfig { dirs: Some(StateDirs::under(&root.join("B"))), tuning: quiet() },
    )
    .await
    .unwrap();
    assert_eq!(qb2.history().len(), 1);
    assert!(wait_for(20, || qb2.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding)).await);
    qb2.stop_seeding(&id).await;
    assert_eq!(qb2.seeds()[0].status, SeedStatus::Paused);
    qb2.shutdown().await;
    qa.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

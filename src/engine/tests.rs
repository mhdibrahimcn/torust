//! Queue-level tests on a real librqbit session (DHT/LSD/UPnP off).
use super::*;
use std::time::Duration;

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "torust-engine-{tag}-{}-{}",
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
        peers_found: 0,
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
    // Peer hints a preview left for an attach that never ran (queued).
    let hint: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let hints = |id: &str| q.inner.st.lock().seen_peers.contains_key(id);
    q.inner.st.lock().seen_peers.insert(a.clone(), vec![hint]);
    q.cancel(&a).await;
    assert!(!q.has(&a) && !hints(&a), "cancel drops the hints");
    assert_eq!(q.add(add(&a), dl.clone()).await, AddOutcome::Added);
    assert_eq!(st(&a), Some(DownloadStatus::Queued));
    q.inner.st.lock().seen_peers.insert(a.clone(), vec![hint]);
    assert!(q.remove(&a, false).await);
    assert!(!hints(&a), "remove drops the hints");
    assert_eq!(q.add(add(&a), dl.clone()).await, AddOutcome::Added);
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

/// A multi-file .torrent built from a temp folder (no network).
async fn make_torrent(root: &Path) -> (PathBuf, Vec<u8>) {
    let album = root.join("src").join("Pack");
    std::fs::create_dir_all(album.join("sub")).unwrap();
    std::fs::write(album.join("a.mkv"), pseudo_random(200_000, 1)).unwrap();
    std::fs::write(album.join("b.nfo"), pseudo_random(100_000, 2)).unwrap();
    std::fs::write(album.join("sub/c.mkv"), pseudo_random(300_000, 3)).unwrap();
    let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
    let created = librqbit::create_torrent(
        &album,
        CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16 * 1024) },
        &spawner,
    )
    .await
    .unwrap();
    (album, created.as_bytes().unwrap().to_vec())
}

fn idx(p: &TorrentPreview, path: &str) -> usize {
    p.files.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} not in {:?}", p.files)).index
}

async fn live_only_files(q: &Queue, id: &str) -> Option<Option<Vec<usize>>> {
    let ok = wait_for(15, || q.inner.st.lock().handles.contains_key(id)).await;
    if !ok {
        return None;
    }
    let h = q.inner.st.lock().handles.get(id).cloned()?;
    Some(h.only_files().map(|mut v| {
        v.sort_unstable();
        v
    }))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn preview_bytes_then_add_selected_survives_restart() {
    let root = tmp("pick");
    let (_, bytes) = make_torrent(&root).await;
    let dirs = StateDirs::under(&root.join("Q"));
    let start = || {
        Queue::start_with(
            QueueOptions { restore: true, ..Default::default() },
            StartConfig { dirs: Some(dirs.clone()), tuning: quiet() },
        )
    };
    let q = start().await.unwrap();
    let p = q
        .preview(PreviewSource::Bytes(bytes.clone()), Duration::from_secs(5), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(p.name, "Pack");
    assert_eq!(p.folder, "Pack");
    assert!(p.multi_file);
    assert_eq!(p.files.len(), 3);
    assert_eq!(p.total_bytes, 600_000);
    assert_eq!(p.existing, None);
    assert_eq!(p.files.iter().find(|f| f.path == "sub/c.mkv").unwrap().size, 300_000);
    // A magnet of the same hash now previews from memory (no peers needed).
    let m = q
        .preview(PreviewSource::from_input(&p.magnet), Duration::from_secs(2), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(m.files, p.files);
    // A garbage .torrent / text is Invalid.
    assert!(matches!(
        q.preview(PreviewSource::Bytes(b"junk".to_vec()), Duration::from_secs(1), CancellationToken::new()).await,
        Err(PreviewError::Invalid(_))
    ));
    assert!(matches!(
        q.preview(PreviewSource::from_input("hello"), Duration::from_secs(1), CancellationToken::new()).await,
        Err(PreviewError::Invalid(_))
    ));

    let a = idx(&p, "a.mkv");
    let c = idx(&p, "sub/c.mkv");
    let dl = root.join("dl");
    let input = || AddInput {
        id: p.info_hash.clone(),
        name: p.name.clone(),
        magnet: p.magnet.clone(),
        torrent_bytes: Some(p.torrent_bytes.clone()),
        ..Default::default()
    };
    // Empty or unknown selections are refused.
    assert_eq!(q.add_selected(input(), dl.clone(), Some(vec![])).await, AddOutcome::Invalid);
    assert_eq!(q.add_selected(input(), dl.clone(), Some(vec![999])).await, AddOutcome::Invalid);
    assert!(!q.has(&p.info_hash));

    assert_eq!(q.add_selected(input(), dl.clone(), Some(vec![c, a, a])).await, AddOutcome::Added);
    let it = q.items().into_iter().find(|i| i.id == p.info_hash).unwrap();
    assert_eq!(it.total_bytes, 500_000);
    assert_eq!(it.files, Some(2));
    assert_eq!(it.dir, dl.to_string_lossy());
    let mut want = vec![a, c];
    want.sort_unstable();
    assert_eq!(q.selection(&p.info_hash), Some(want.clone()));
    let saved: HashMap<String, Vec<usize>> = persist::load_selections(&dirs.selections_file());
    assert_eq!(saved.get(&p.info_hash), Some(&want));
    // librqbit got the selection.
    assert_eq!(live_only_files(&q, &p.info_hash).await, Some(Some(want.clone())));
    // The details panel's files: torrent order, the left-out one marked, none started.
    let fl = q.file_progress(&p.info_hash).unwrap();
    assert_eq!(fl.total, 3);
    assert_eq!(fl.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), p.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>());
    assert!(fl.files.iter().all(|f| f.done == 0 && f.selected == (f.path != "b.nfo")), "{fl:?}");
    assert_eq!(q.file_progress(&"0".repeat(40)), None);
    // A second add is a duplicate and keeps the folder + selection.
    assert_eq!(q.add_selected(input(), root.join("other"), None).await, AddOutcome::Duplicate);
    assert_eq!(q.selection(&p.info_hash), Some(want.clone()));
    // The preview now reports it.
    let again = q
        .preview(PreviewSource::Bytes(bytes.clone()), Duration::from_secs(5), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(again.existing.as_deref(), Some("downloading"));
    q.shutdown().await;

    // Restart: the selection comes back and is applied again.
    let q2 = start().await.unwrap();
    assert_eq!(q2.selection(&p.info_hash), Some(want.clone()));
    assert_eq!(q2.items()[0].total_bytes, 500_000);
    assert_eq!(live_only_files(&q2, &p.info_hash).await, Some(Some(want.clone())));
    // Cancel forgets the selection.
    q2.cancel(&p.info_hash).await;
    assert_eq!(q2.selection(&p.info_hash), None);
    assert!(persist::load_selections(&dirs.selections_file()).is_empty());
    q2.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selecting_every_file_stores_none_and_failed_readd_moves() {
    let root = tmp("all");
    let (_, bytes) = make_torrent(&root).await;
    let q = Queue::start_with(
        QueueOptions::default(),
        StartConfig { dirs: Some(StateDirs::under(&root.join("Q"))), tuning: quiet() },
    )
    .await
    .unwrap();
    let p = q.preview(PreviewSource::Bytes(bytes), Duration::from_secs(5), CancellationToken::new()).await.unwrap();
    let all: Vec<usize> = p.files.iter().map(|f| f.index).collect();
    // Only the hash: the bytes come from the preview cache.
    let input = AddInput { id: p.info_hash.clone(), ..Default::default() };
    assert_eq!(q.add_selected(input.clone(), root.join("one"), Some(all)).await, AddOutcome::Added);
    assert_eq!(q.selection(&p.info_hash), None);
    let it = &q.items()[0];
    assert_eq!((it.total_bytes, it.files, it.name.as_str()), (600_000, Some(3), "Pack"));
    assert!(q.inner.dirs.torrent_meta(&p.info_hash).exists());
    // Mark it failed, then re-add into another folder with a subset.
    {
        let mut s = q.inner.st.lock();
        let it = s.items.get_mut(&p.info_hash).unwrap();
        it.status = DownloadStatus::Failed;
        s.take_handle(&p.info_hash);
    }
    let b = idx(&p, "b.nfo");
    assert_eq!(q.add_selected(input, root.join("two"), Some(vec![b])).await, AddOutcome::Added);
    let it = &q.items()[0];
    assert_eq!(it.dir, root.join("two").to_string_lossy());
    assert_eq!((it.total_bytes, it.files), (100_000, Some(1)));
    assert_eq!(q.selection(&p.info_hash), Some(vec![b]));
    assert_eq!(live_only_files(&q, &p.info_hash).await, Some(Some(vec![b])));
    q.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn magnet_preview_times_out_cancels_and_fails_fast() {
    let root = tmp("pvto");
    let q = Queue::start_with(
        QueueOptions::default(),
        StartConfig { dirs: Some(StateDirs::under(&root)), tuning: quiet() },
    )
    .await
    .unwrap();
    // A "peer" that accepts and never answers.
    let tar = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tar.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((c, _)) = tar.accept().await {
            held.push(c);
        }
    });
    let id = "d".repeat(40);
    let magnet = format!("{}&x.pe=127.0.0.1:{port}", meta::build_magnet(&id, None, &[]));
    let t0 = Instant::now();
    let r = q.preview(PreviewSource::Text(magnet.clone()), Duration::from_millis(800), CancellationToken::new()).await;
    assert_eq!(r, Err(PreviewError::Timeout));
    assert!(t0.elapsed() < Duration::from_secs(5));
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        c2.cancel();
    });
    let r = q.preview(PreviewSource::Text(magnet), Duration::from_secs(60), cancel).await;
    assert_eq!(r, Err(PreviewError::Cancelled));
    // No DHT, no trackers, no peers: fails right away rather than hanging.
    let r = q.preview(PreviewSource::Text(id.clone()), Duration::from_secs(30), CancellationToken::new()).await;
    assert!(r.is_err(), "{r:?}");
    // Nothing was queued or written.
    assert!(q.items().is_empty());
    assert!(!q.inner.dirs.torrent_meta(&id).exists());
    q.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

/// Seed a folder from queue A; queue B previews its magnet over localhost,
/// downloads two of three files, and only those complete.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "network: two librqbit sessions over localhost (~10s); run with --ignored"]
async fn preview_magnet_and_download_selected_over_localhost() {
    let root = tmp("pick-e2e");
    // 16 KiB pieces (seed_path would pick 2 MiB: one piece for everything).
    let (album, bytes) = make_torrent(&root).await;
    let port = free_port();
    let qa = Queue::start_with(
        QueueOptions { network: NetworkOptions { peer_port: Some(port), ..Default::default() }, ..Default::default() },
        StartConfig { dirs: Some(StateDirs::under(&root.join("A"))), tuning: quiet() },
    )
    .await
    .unwrap();
    let info = meta::parse_torrent(&bytes).unwrap();
    let id = info.info_hash.clone();
    let magnet = meta::build_magnet(&id, Some("Pack"), &[]);
    let seed_in = AddInput { torrent_bytes: Some(bytes.clone()), seed_time_ms: Some(0), ..Default::default() };
    assert_eq!(qa.add(seed_in, root.join("src")).await, AddOutcome::Added);
    assert!(
        wait_for(30, || qa.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding)).await,
        "A never started seeding: {:?}",
        qa.items()
    );

    let dirs_b = StateDirs::under(&root.join("B"));
    let qb = Queue::start_with(
        QueueOptions { restore: true, ..Default::default() },
        StartConfig { dirs: Some(dirs_b.clone()), tuning: quiet() },
    )
    .await
    .unwrap();
    let m = format!("{magnet}&x.pe=127.0.0.1:{port}");
    let p = qb.preview(PreviewSource::Text(m.clone()), Duration::from_secs(30), CancellationToken::new()).await.unwrap();
    assert_eq!(p.info_hash, id);
    assert_eq!(p.files.len(), 3);
    // the preview wrote nothing to disk
    assert!(!dirs_b.torrent_meta(&id).exists());
    let a = idx(&p, "a.mkv");
    let c = idx(&p, "sub/c.mkv");
    let mut rx = qb.subscribe();
    let dl = root.join("picked");
    let input = AddInput { id: id.clone(), magnet: m, ..Default::default() };
    assert_eq!(qb.add_selected(input, dl.clone(), Some(vec![a, c])).await, AddOutcome::Added);
    let done = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            match rx.recv().await {
                Ok(QueueEvent::Completed { id: d, .. }) if d == id => return Ok(()),
                Ok(QueueEvent::Failed { error, .. }) => return Err(error),
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    })
    .await;
    assert!(matches!(done, Ok(Ok(()))), "download did not complete: {done:?} items={:?}", qb.items());
    assert_eq!(std::fs::read(dl.join("Pack/a.mkv")).unwrap(), std::fs::read(album.join("a.mkv")).unwrap());
    assert_eq!(std::fs::read(dl.join("Pack/sub/c.mkv")).unwrap(), std::fs::read(album.join("sub/c.mkv")).unwrap());
    // b.nfo may exist as a partial file (shared piece) but is never complete.
    let b_full = std::fs::read(dl.join("Pack/b.nfo")).ok() == Some(std::fs::read(album.join("b.nfo")).unwrap());
    assert!(!b_full, "unselected file was downloaded");
    // librqbit counts whole pieces: the selected files plus the edges of
    // pieces they share with b.nfo.
    let size = qb.history()[0].size_bytes;
    assert!((500_000..520_000).contains(&size), "{size}");
    assert_eq!(qb.selection(&id), Some({
        let mut v = vec![a, c];
        v.sort_unstable();
        v
    }));
    // Per-file progress: the picked files complete, the left-out one marked.
    let fl = qb.file_progress(&id).unwrap();
    assert_eq!(fl.files.len(), 3);
    for f in &fl.files {
        assert!(if f.path == "b.nfo" { !f.selected } else { f.selected && f.done == f.size }, "{f:?}");
    }
    // The seed keeps the selection, so it stays a healthy seed (no stray).
    assert!(wait_for(20, || qb.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding)).await);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(qb.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding), "{:?}", qb.seeds());
    qb.shutdown().await;
    qa.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

/// A tracker edit makes a restored torrent re-add itself (to announce there)
/// but keeps librqbit's fastresume bitfield: no full re-hash.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tracker_edit_readds_without_full_recheck() {
    let root = tmp("trk");
    let (album, bytes) = make_torrent(&root).await;
    let dirs = StateDirs::under(&root.join("Q"));
    let start = |trackers: Vec<String>| {
        Queue::start_with(
            QueueOptions { restore: true, trackers, ..Default::default() },
            StartConfig { dirs: Some(dirs.clone()), tuning: quiet() },
        )
    };
    let q = start(vec![]).await.unwrap();
    let info = meta::parse_torrent(&bytes).unwrap();
    let id = info.info_hash.clone();
    let input = AddInput { id: id.clone(), torrent_bytes: Some(bytes.clone()), ..Default::default() };
    // The data is already there: it checks, completes and seeds.
    assert_eq!(q.add(input, album.parent().unwrap().to_path_buf()).await, AddOutcome::Added);
    assert!(
        wait_for(30, || q.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding)).await,
        "never seeded: {:?}",
        q.items()
    );
    let bitv = q.inner.bitv_file(&id).unwrap();
    assert!(wait_for(10, || bitv.exists()).await, "no fastresume file at {bitv:?}");
    q.shutdown().await;

    // Drop the first byte of pieces from the saved bitfield (a valid
    // under-claim). A full re-hash would find them again; fastresume won't.
    let mut b = std::fs::read(&bitv).unwrap();
    b[0] = 0;
    std::fs::write(&bitv, &b).unwrap();

    let tr = "udp://127.0.0.1:9/announce".to_string();
    let q2 = start(vec![tr.clone(), "not a tracker".into()]).await.unwrap();
    let h = {
        let ok = wait_for(20, || {
            q2.inner.st.lock().handles.get(&id).is_some_and(|h| h.shared().trackers.iter().any(|u| u.as_str() == tr))
        })
        .await;
        assert!(ok, "not re-added with the new tracker");
        q2.inner.st.lock().handles.get(&id).cloned().unwrap()
    };
    assert!(wait_for(20, || h.stats().total_bytes > 0 && !matches!(h.stats().state, TorrentStatsState::Initializing { .. })).await);
    let st = h.stats();
    assert!(
        st.progress_bytes < st.total_bytes,
        "fastresume was dropped: a full re-hash found every piece ({} of {})",
        st.progress_bytes,
        st.total_bytes
    );
    q2.shutdown().await;

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn listen_port_is_kept_across_restarts() {
    let root = tmp("port");
    let dirs = StateDirs::under(&root);
    let start = || {
        Queue::start_with(QueueOptions::default(), StartConfig { dirs: Some(dirs.clone()), tuning: quiet() })
    };
    let q = start().await.unwrap();
    let p = q.network_status().listen_port.unwrap();
    assert!((persist::LISTEN_PORT_MIN..=persist::LISTEN_PORT_MAX).contains(&p), "{p}");
    assert_eq!(persist::load_listen_port(&dirs.listen_port_file()), Some(p));
    q.shutdown().await;
    let q = start().await.unwrap();
    assert_eq!(q.network_status().listen_port, Some(p));
    // Someone else took it: a new port is picked and saved.
    q.shutdown().await;
    let _hold = std::net::TcpListener::bind(("::", p)).or_else(|_| std::net::TcpListener::bind(("0.0.0.0", p))).unwrap();
    let q = start().await.unwrap();
    let p2 = q.network_status().listen_port.unwrap();
    assert_ne!(p2, p);
    assert_eq!(persist::load_listen_port(&dirs.listen_port_file()), Some(p2));
    q.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

fn bare_item(id: &str, status: DownloadStatus, added_at: i64) -> QueueItem {
    QueueItem {
        id: id.into(),
        name: id.into(),
        source: None,
        magnet: meta::build_magnet(id, None, &[]),
        dir: "/tmp/torust-slots".into(),
        status,
        progress: 0.0,
        total_bytes: 0,
        downloaded_bytes: 0,
        speed: 0,
        peers: 0,
        peers_found: 0,
        eta: None,
        files: None,
        error: None,
        added_at,
        seed_time_ms: None,
        private: None,
        tracker_error: None,
    }
}

#[test]
fn slow_downloads_free_their_slot() {
    let now = Instant::now();
    let mut s = State::default();
    let (a, b, c) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
    for id in [&a, &b, &c] {
        s.items.insert(id.clone(), bare_item(id, DownloadStatus::Downloading, 1));
    }
    // c was never timed (restored before this field existed): it counts
    assert_eq!(s.active_count_at(now), 3);
    s.last_active.insert(a.clone(), now);
    s.last_active.insert(b.clone(), now);
    assert_eq!(s.active_count_at(now + SLOT_GRACE - Duration::from_secs(1)), 3);
    assert_eq!(s.active_count_at(now + SLOT_GRACE), 1, "a and b went quiet for the whole window");
    s.items.get_mut(&c).unwrap().status = DownloadStatus::Paused;
    assert_eq!(s.active_count_at(now), 2);
}

/// A download stuck at 0 B/s for a minute lets the next queued one start
/// on the next poll.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tick_promotes_past_a_stalled_download() {
    let root = tmp("slots");
    let q = Queue::start_with(
        QueueOptions { max_downloads: 1, ..Default::default() },
        StartConfig { dirs: Some(StateDirs::under(&root)), tuning: quiet() },
    )
    .await
    .unwrap();
    let (stuck, next) = ("d".repeat(40), "e".repeat(40));
    {
        let mut s = q.inner.st.lock();
        s.items.insert(stuck.clone(), bare_item(&stuck, DownloadStatus::Downloading, 1));
        s.items.insert(next.clone(), bare_item(&next, DownloadStatus::Queued, 2));
        s.last_active.insert(stuck.clone(), Instant::now());
    }
    q.inner.tick(1).await;
    assert_eq!(q.items().iter().find(|i| i.id == next).unwrap().status, DownloadStatus::Queued, "slot still held");
    q.inner.st.lock().last_active.insert(stuck.clone(), Instant::now() - SLOT_GRACE - Duration::from_secs(1));
    q.inner.tick(1).await;
    let st = q.items().iter().find(|i| i.id == next).unwrap().status;
    assert_ne!(st, DownloadStatus::Queued, "the queued download did not start");
    assert_eq!(q.items().iter().find(|i| i.id == stuck).unwrap().status, DownloadStatus::Downloading, "the slow one keeps running");
    q.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

/// Offline (no session) nothing can move: the stall clock stops, so going
/// offline for minutes does not promote the whole queue past max_downloads.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_downloads_keep_their_slot() {
    let root = tmp("slots-off");
    let q = Queue::start_with(
        QueueOptions { max_downloads: 1, ..Default::default() },
        StartConfig { dirs: Some(StateDirs::under(&root)), tuning: quiet() },
    )
    .await
    .unwrap();
    let (held, next) = ("f".repeat(40), "0".repeat(40));
    let long_ago = Instant::now() - SLOT_GRACE - Duration::from_secs(1);
    {
        let mut s = q.inner.st.lock();
        s.items.insert(held.clone(), bare_item(&held, DownloadStatus::Downloading, 1));
        s.items.insert(next.clone(), bare_item(&next, DownloadStatus::Queued, 2));
        s.last_active.insert(held.clone(), long_ago);
    }
    let sess = q.inner.session.lock().take();
    q.inner.tick(1).await;
    q.inner.tick(2).await;
    assert_eq!(q.items().iter().find(|i| i.id == next).unwrap().status, DownloadStatus::Queued, "promoted while offline");
    assert!(q.inner.st.lock().last_active[&held] > long_ago, "the stall clock ran while offline");
    *q.inner.session.lock() = sess;
    q.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn default_trackers_are_opt_out_and_follow_user_ones() {
    let mut s = State { trackers: vec!["udp://mine.example:1/announce".into(), DEFAULT_TRACKERS[0].into()], ..Default::default() };
    assert_eq!(s.extra_trackers(), s.trackers);
    s.default_trackers = true;
    let all = s.extra_trackers();
    assert_eq!(all[0], "udp://mine.example:1/announce");
    assert_eq!(all.len(), 1 + DEFAULT_TRACKERS.len(), "no duplicates");
    assert!(DEFAULT_TRACKERS.iter().all(|t| all.iter().any(|x| x == t)));
    assert!(DEFAULT_TRACKERS.iter().all(|t| url::Url::parse(t).is_ok()));
}

#[test]
fn saved_lists_read_what_restore_would() {
    let root = tmp("saved");
    let dirs = StateDirs::under(&root);
    assert_eq!(saved_lists(&dirs), (vec![], vec![], vec![]));
    let (a, b) = ("a".repeat(40), "b".repeat(40));
    let mut old = bare_item(&a, DownloadStatus::Downloading, 1);
    old.speed = 99;
    let new = bare_item(&b, DownloadStatus::Paused, 2);
    let done = bare_item(&"c".repeat(40), DownloadStatus::Completed, 3);
    persist::save_queue(&dirs.queue_file, &[old, new, done]).unwrap();
    let h = HistoryItem {
        id: "f".repeat(40),
        name: "F".into(),
        source: None,
        magnet: String::new(),
        dir: "/tmp".into(),
        size_bytes: 1,
        files: None,
        completed_at: 1,
        seed_time_ms: None,
        private: None,
    };
    persist::save_history(&dirs.history_file, std::slice::from_ref(&h)).unwrap();
    persist::save_seeds(
        &dirs.seeds_file,
        &[
            persist::SeedRecord { id: h.id.clone(), status: persist::PersistedSeedStatus::Seeding },
            persist::SeedRecord { id: "9".repeat(40), status: persist::PersistedSeedStatus::Seeding },
        ],
    )
    .unwrap();
    let (items, seeds, history) = saved_lists(&dirs);
    assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), [b.as_str(), a.as_str()], "newest first, completed dropped");
    assert_eq!(items[1].speed, 0);
    assert_eq!(seeds.len(), 1, "seed without history skipped");
    assert_eq!((seeds[0].id.as_str(), seeds[0].status), (h.id.as_str(), SeedStatus::Seeding));
    assert_eq!(history, vec![h]);
    let _ = std::fs::remove_dir_all(root);
}

/// Changes are written once per poll (compact JSON); adds / removals and
/// shutdown write at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn state_files_are_coalesced_and_compact() {
    let root = tmp("coalesce");
    let dirs = StateDirs::under(&root);
    let q = Queue::start_with(QueueOptions::default(), StartConfig { dirs: Some(dirs.clone()), tuning: quiet() }).await.unwrap();
    let id = "a".repeat(40);
    for _ in 0..50 {
        q.inner.st.lock().items.insert(id.clone(), bare_item(&id, DownloadStatus::Paused, 1));
        q.inner.persist();
    }
    assert!(persist::load_queue(&dirs.queue_file).is_empty(), "written before the poll");
    q.inner.tick(1).await;
    assert!(wait_for(5, || persist::load_queue(&dirs.queue_file).len() == 1).await);
    let raw = std::fs::read_to_string(&dirs.queue_file).unwrap();
    assert!(!raw.contains('\n'), "compact: {raw}");
    // removal: on disk at once
    assert!(q.remove(&id, false).await);
    assert!(persist::load_queue(&dirs.queue_file).is_empty());
    q.inner.st.lock().items.insert(id.clone(), bare_item(&id, DownloadStatus::Paused, 1));
    q.inner.persist();
    q.shutdown().await;
    assert_eq!(persist::load_queue(&dirs.queue_file).len(), 1, "shutdown flushes");
    let _ = std::fs::remove_dir_all(root);
}

fn seed_rec(id: &str, size: u64, uploaded: u64) -> (SeedItem, HistoryItem) {
    let seed = SeedItem {
        id: id.into(),
        name: format!("n{}", &id[..4]),
        source: None,
        magnet: meta::build_magnet(id, None, &[]),
        dir: "/nonexistent".into(),
        size_bytes: size,
        status: SeedStatus::Seeding,
        upload_speed: 0,
        uploaded,
        peers: 0,
        tracker_error: None,
    };
    let hist = HistoryItem {
        id: id.into(),
        name: seed.name.clone(),
        source: None,
        magnet: seed.magnet.clone(),
        dir: seed.dir.clone(),
        size_bytes: size,
        files: None,
        completed_at: crate::util::format::now_unix_ms(),
        seed_time_ms: None,
        private: None,
    };
    (seed, hist)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seed_ratio_stops_seeding_files_kept() {
    let root = tmp("ratio");
    let q = Queue::start_with(QueueOptions::default(), StartConfig { dirs: Some(StateDirs::under(&root)), tuning: quiet() })
        .await
        .unwrap();
    let (a, b) = ("a".repeat(40), "b".repeat(40));
    {
        let mut s = q.inner.st.lock();
        for (sd, h) in [seed_rec(&a, 1000, 2000), seed_rec(&b, 1000, 900)] {
            s.seeds.push(sd);
            s.history.push(h);
        }
    }
    // No ratio limit (the default): nothing stops.
    q.inner.reap().await;
    assert!(q.seeds().iter().all(|s| s.status == SeedStatus::Seeding));
    q.set_seed_ratio(Some(0.0));
    assert_eq!(q.seed_ratio(), None, "0 is no limit");
    q.set_seed_ratio(Some(1.0));
    q.inner.reap().await;
    let st = |id: &str| q.seeds().into_iter().find(|s| s.id == id).unwrap().status;
    assert_eq!(st(&a), SeedStatus::Paused, "ratio 2.0 >= 1.0 stops");
    assert_eq!(st(&b), SeedStatus::Seeding, "ratio 0.9 keeps seeding");
    assert_eq!(q.history().len(), 2, "history is kept");
    q.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn global_and_alternative_limits_apply_live() {
    use bandwidth::{AltSchedule, Bandwidth, SpeedLimits};
    let root = tmp("bw");
    let q = Queue::start_with(QueueOptions::default(), StartConfig { dirs: Some(StateDirs::under(&root)), tuning: quiet() })
        .await
        .unwrap();
    let http = crate::http::HttpManager::start(crate::http::HttpConfig::under(&root.join("http")));
    q.link_http(&http);
    let sess_limits = |q: &Queue| {
        let s = q.inner.session().unwrap();
        (s.ratelimits.get_download_bps().map(|n| n.get()), s.ratelimits.get_upload_bps().map(|n| n.get()))
    };
    // Defaults: unlimited, as before.
    assert_eq!(q.bandwidth_status().limits, SpeedLimits::default());
    assert_eq!(sess_limits(&q), (None, None));
    let bw = Bandwidth {
        normal: SpeedLimits { down: Some(4 << 20), up: Some(1 << 20) },
        alt: SpeedLimits { down: Some(256 << 10), up: Some(64 << 10) },
        ..Default::default()
    };
    q.set_bandwidth(bw);
    assert_eq!(sess_limits(&q), (Some(4 << 20), Some(1 << 20)));
    assert_eq!(http.effective_speed_limit(), None, "normal limits leave direct downloads alone");
    q.set_alt_speed(true);
    let st = q.bandwidth_status();
    assert!(st.alt_active && !st.scheduled);
    assert_eq!(sess_limits(&q), (Some(256 << 10), Some(64 << 10)));
    assert_eq!(http.effective_speed_limit(), Some(256 << 10), "the alternative download limit caps direct downloads");
    // A rebuilt session (network change) keeps the limits in force.
    q.inner.restart_session().await.unwrap();
    assert_eq!(sess_limits(&q), (Some(256 << 10), Some(64 << 10)));
    q.set_alt_speed(false);
    assert_eq!(sess_limits(&q), (Some(4 << 20), Some(1 << 20)));
    assert_eq!(http.effective_speed_limit(), None);
    // A schedule covering the whole week turns the alternative limits on by itself.
    q.set_bandwidth(Bandwidth { schedule: AltSchedule { enabled: true, days: bandwidth::EVERY_DAY, from_min: 0, to_min: 0 }, ..bw });
    assert!(q.bandwidth_status().scheduled);
    // The manual "off" a moment ago was made outside the schedule: the schedule wins now.
    assert!(q.bandwidth_status().alt_active);
    // Turning it off by hand holds while the schedule stays on.
    q.set_alt_speed(false);
    q.inner.apply_bandwidth();
    assert!(!q.bandwidth_status().alt_active);
    assert_eq!(sess_limits(&q), (Some(4 << 20), Some(1 << 20)));
    q.shutdown().await;
    http.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn session_rebuild_forgets_applied_caps() {
    let mut s = State::default();
    let id = "a".repeat(40);
    s.applied_limits.insert(id.clone(), bandwidth::SpeedLimits { down: Some(100 << 10), up: None });
    s.drop_session();
    // librqbit restores the torrent uncapped: the next attach must not keep it.
    assert!(s.applied_limits.is_empty());
    assert!(!s.handles.contains_key(&id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn torrent_limits_readd_and_survive_restart() {
    use bandwidth::SpeedLimits;
    let root = tmp("tlim");
    let (album, bytes) = make_torrent(&root).await;
    let dirs = StateDirs::under(&root.join("Q"));
    let start = || {
        Queue::start_with(QueueOptions { restore: true, ..Default::default() }, StartConfig { dirs: Some(dirs.clone()), tuning: quiet() })
    };
    let q = start().await.unwrap();
    let id = meta::parse_torrent(&bytes).unwrap().info_hash;
    let input = AddInput { id: id.clone(), torrent_bytes: Some(bytes.clone()), ..Default::default() };
    assert_eq!(q.add(input, album.parent().unwrap().to_path_buf()).await, AddOutcome::Added);
    assert!(wait_for(30, || q.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding)).await);
    assert!(wait_for(10, || q.inner.st.lock().handles.contains_key(&id)).await);
    let old = q.inner.st.lock().handles.get(&id).cloned().unwrap();
    assert!(!q.set_torrent_limits(&"f".repeat(40), SpeedLimits { down: Some(1), up: None }), "unknown id");
    let lim = SpeedLimits { down: Some(100 << 10), up: Some(50 << 10) };
    assert!(q.set_torrent_limits(&id, lim));
    assert_eq!(q.torrent_limits(&id), lim);
    // librqbit takes per-torrent caps at add time: the seed is re-added.
    let readded = wait_for(20, || {
        let s = q.inner.st.lock();
        s.applied_limits.get(&id) == Some(&lim) && s.handles.get(&id).is_some_and(|h| !Arc::ptr_eq(h, &old))
    })
    .await;
    assert!(readded, "not re-added with its caps");
    assert!(q.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding));
    // A session rebuild (UPnP, port, VPN interface, network back) restores
    // the torrent from librqbit's saved state without caps: the stale entry
    // must go, so the attach re-adds it with them.
    let upnp = q.upnp();
    q.set_upnp(!upnp).await.unwrap();
    assert!(wait_for(20, || {
        let s = q.inner.st.lock();
        s.applied_limits.get(&id) == Some(&lim) && s.handles.contains_key(&id)
    })
    .await, "not re-added with its caps after the rebuild");
    assert!(q.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding));
    q.set_upnp(upnp).await.unwrap();
    q.shutdown().await;
    assert!(dirs.torrent_limits_file().exists());

    let q2 = start().await.unwrap();
    assert_eq!(q2.torrent_limits(&id), lim, "kept across a restart");
    // librqbit restored it without caps: the first attach re-adds it with them.
    assert!(wait_for(20, || q2.inner.st.lock().applied_limits.get(&id) == Some(&lim)).await);
    assert!(q2.set_torrent_limits(&id, SpeedLimits::default()));
    assert!(wait_for(20, || q2.inner.st.lock().applied_limits.get(&id) == Some(&SpeedLimits::default())).await);
    q2.shutdown().await;
    assert!(!dirs.torrent_limits_file().exists(), "no caps left: no file");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn force_recheck_hashes_every_piece() {
    let root = tmp("recheck");
    let (album, bytes) = make_torrent(&root).await;
    let dirs = StateDirs::under(&root.join("Q"));
    let start = || {
        Queue::start_with(QueueOptions { restore: true, ..Default::default() }, StartConfig { dirs: Some(dirs.clone()), tuning: quiet() })
    };
    let q = start().await.unwrap();
    let id = meta::parse_torrent(&bytes).unwrap().info_hash;
    let input = AddInput { id: id.clone(), torrent_bytes: Some(bytes.clone()), ..Default::default() };
    assert_eq!(q.add(input, album.parent().unwrap().to_path_buf()).await, AddOutcome::Added);
    assert!(wait_for(30, || q.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding)).await);
    let bitv = q.inner.bitv_file(&id).unwrap();
    assert!(wait_for(10, || bitv.exists()).await);
    q.shutdown().await;
    // Under-claim in the fastresume bitfield: only a full hash finds those pieces.
    let mut b = std::fs::read(&bitv).unwrap();
    b[0] = 0;
    std::fs::write(&bitv, &b).unwrap();

    let q2 = start().await.unwrap();
    let settled = |h: &Arc<ManagedTorrent>| h.stats().total_bytes > 0 && !matches!(h.stats().state, TorrentStatsState::Initializing { .. });
    assert!(wait_for(20, || q2.inner.st.lock().handles.get(&id).is_some_and(settled)).await);
    let old = q2.inner.st.lock().handles.get(&id).cloned().unwrap();
    assert!(old.stats().progress_bytes < old.stats().total_bytes, "fastresume was trusted");
    assert!(!q2.force_recheck(&"f".repeat(40)).await, "unknown id");
    assert!(q2.force_recheck(&id).await);
    let new = {
        let ok = wait_for(30, || q2.inner.st.lock().handles.get(&id).is_some_and(|h| !Arc::ptr_eq(h, &old) && settled(h))).await;
        assert!(ok, "never re-added");
        q2.inner.st.lock().handles.get(&id).cloned().unwrap()
    };
    let st = new.stats();
    assert_eq!(st.progress_bytes, st.total_bytes, "the recheck found every piece on disk");
    assert!(q2.seeds().iter().any(|s| s.id == id && s.status == SeedStatus::Seeding));
    assert!(!q2.inner.st.lock().recheck.contains(&id));
    q2.shutdown().await;
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn remembered_peers_parse_dedupe_and_cap() {
    let keys: Vec<String> = vec!["1.2.3.4:6881".into(), "[2001:db8::1]:51413".into(), "not a peer".into(), "5.6.7.8:0".into()];
    let addrs = peer_addrs(&keys);
    assert_eq!(addrs.len(), 3, "garbage skipped");
    assert_eq!(addrs[1], "[2001:db8::1]:51413".parse::<SocketAddr>().unwrap());
    let many: Vec<String> = (0..200).map(|i| format!("10.0.{}.{}:6881", i / 250, i % 250)).collect();
    assert_eq!(peer_addrs(&many).len(), KEEP_PEERS);
    // merged without duplicates; the oldest go past the cap
    let mut kept = addrs.clone();
    merge_peers(&mut kept, addrs.clone());
    assert_eq!(kept, addrs);
    merge_peers(&mut kept, peer_addrs(&many));
    assert_eq!(kept.len(), KEEP_PEERS);
    assert!(!kept.contains(&addrs[0]), "oldest dropped first");
    assert_eq!(kept.last(), peer_addrs(&many).last());
}

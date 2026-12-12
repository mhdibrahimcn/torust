# torust-mobile

UniFFI bindings (namespace `torust`, Kotlin package `dev.mhdibrahimcn.torust.ffi`)
over the torust core, built with `torust` `default-features = false` (no TUI,
CLI or daemon).

## Build

On a Linux box with the Android NDK, `cargo-ndk` and the Android rustup targets:

```sh
mobile/build-android.sh <out-dir>   # ABIS="arm64-v8a armeabi-v7a x86_64", ANDROID_API=26
```

This writes `<out-dir>/jniLibs/<abi>/libtorust_mobile.so` (copy it into the app's
`src/main/jniLibs`) and `<out-dir>/kotlin/.../torust.kt`. A copy of the
generated Kotlin is kept in `kotlin-out/`. The app needs
`net.java.dev.jna:jna:<ver>@aar` and `kotlinx-coroutines`.

Tests (host): `cargo test -p torust-mobile`.

## API

`TorustEngine(dataDir, downloadDir)`: returns at once and starts the queue in
the background. Async methods are Kotlin `suspend` functions that run on the
engine's own tokio runtime.

| Call | Notes |
| --- | --- |
| `sources()` | custom indexers from `config.json` (built-ins first only with `"builtinIndexers": true`); empty when none are set up |
| `search(query, category?, SearchListener) -> Subscription` | streams `Results` / `SourceDone` / `Finished`; a new search cancels the previous one; `cancelSearch()` |
| `add(input, dir?) -> AddResult` | magnet, info hash or http(s) `.torrent` link |
| `addTorrentBytes(bytes, name?)` | `.torrent` contents (e.g. a `content://` uri read by the app) |
| `pause / resume / retry / stopSeeding / startSeeding(id)`, `remove(id, deleteFiles)` | |
| `snapshot() -> Snapshot{downloads, seeds, history}` | non-blocking |
| `subscribe(SnapshotListener) -> Subscription` | snapshot at once, then at most 2x/s; also `onCompleted` / `onFailed` |
| `settings()`, `updateSettings(Settings)` | stored in `<dataDir>/config/config.json`; a `maxDownloads` or `seedMinutes` change restarts the queue, keeping its state |
| `shutdown()` | persists state; call from `onDestroy` of the owning service |

Android behaviour: LSD and UPnP are off (multicast needs a `MulticastLock`) and
there is no interface binding (`SO_BINDTODEVICE` needs root). `wifiOnly` is only
stored: the app watches connectivity and pauses or resumes.

//! Restart `--daemon` processes (after an update) from their run descriptors
//! (ports daemon/restart.ts).
use super::daemonize::{spawn_daemon, RunDescriptor};
use std::path::Path;
use std::time::Duration;

/// kill(pid, 0): alive if we may signal it, or EPERM (someone else's).
pub fn is_alive(pid: i64) -> bool {
    if pid <= 0 || pid > i32::MAX as i64 {
        return false;
    }
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks for existence.
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub fn terminate(pid: i64) {
    #[cfg(unix)]
    // SAFETY: plain signal send.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    #[cfg(not(unix))]
    let _ = pid;
}

pub fn list_run_descriptors(dir: &Path) -> Vec<RunDescriptor> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    files.sort();
    files
        .into_iter()
        .filter(|p| p.to_string_lossy().ends_with(".run.json"))
        .filter_map(|p| serde_json::from_slice::<RunDescriptor>(&std::fs::read(p).ok()?).ok())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartResult {
    pub new_pid: Option<u32>,
    pub still_running: bool,
}

pub struct RestartImpl<'a> {
    pub alive: &'a dyn Fn(i64) -> bool,
    pub kill: &'a dyn Fn(i64),
    pub spawn: &'a dyn Fn(&RunDescriptor) -> u32,
    pub wait: Duration,
    pub grace: Duration,
}

/// Stop and relaunch from the recorded command. Never spawns while the old
/// process lives: two daemons must not contend for ports and state.
pub async fn restart_daemon_with(desc: &RunDescriptor, imp: &RestartImpl<'_>) -> RestartResult {
    if !(imp.alive)(desc.pid) {
        return RestartResult { new_pid: None, still_running: false };
    }
    (imp.kill)(desc.pid);
    let mut waited = Duration::ZERO;
    while waited < imp.grace && (imp.alive)(desc.pid) {
        tokio::time::sleep(imp.wait).await;
        waited += imp.wait;
    }
    if (imp.alive)(desc.pid) {
        return RestartResult { new_pid: None, still_running: true };
    }
    let pid = (imp.spawn)(desc);
    RestartResult { new_pid: (pid != 0).then_some(pid), still_running: false }
}

pub async fn restart_daemon(desc: &RunDescriptor) -> RestartResult {
    let spawn = |d: &RunDescriptor| spawn_daemon(&d.name, &d.argv, Path::new(&d.cwd));
    restart_daemon_with(
        desc,
        &RestartImpl {
            alive: &is_alive,
            kill: &terminate,
            spawn: &spawn,
            wait: Duration::from_millis(100),
            grace: Duration::from_secs(10),
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::Mutex;

    fn desc(pid: i64) -> RunDescriptor {
        RunDescriptor { name: "watch".into(), pid, argv: vec!["watch".into(), "/srv".into()], cwd: "/srv".into(), started_at: 1 }
    }
    fn block<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(f)
    }

    #[test]
    fn alive() {
        assert!(is_alive(std::process::id() as i64));
        assert!(!is_alive(1 << 30));
        assert!(!is_alive(0));
        assert!(!is_alive(-1));
    }

    #[test]
    fn descriptors() {
        let dir = std::env::temp_dir().join(format!("torlink-restart-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a-watch.run.json"), r#"{"name":"watch","pid":111,"argv":["watch"],"cwd":"/srv","startedAt":5}"#).unwrap();
        std::fs::write(dir.join("b-serve.run.json"), r#"{"name":"serve","pid":222,"argv":[],"cwd":"/"}"#).unwrap();
        std::fs::write(dir.join("c.run.json"), "{broken").unwrap();
        std::fs::write(dir.join("serve.log"), "x").unwrap();
        let got = list_run_descriptors(&dir);
        assert_eq!(got.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["watch", "serve"]);
        assert_eq!((got[0].pid, got[0].cwd.as_str()), (111, "/srv"));
        assert_eq!(got[1].started_at, 0);
        assert!(list_run_descriptors(&dir.join("nope")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restart_paths() {
        block(async {
            assert_eq!(restart_daemon(&desc(1 << 30)).await, RestartResult { new_pid: None, still_running: false });

            let killed = Mutex::new(vec![]);
            let r = restart_daemon_with(
                &desc(4242),
                &RestartImpl {
                    alive: &|_| true,
                    kill: &|p| killed.lock().unwrap().push(p),
                    spawn: &|_| panic!("must not spawn"),
                    wait: Duration::from_millis(1),
                    grace: Duration::from_millis(5),
                },
            )
            .await;
            assert_eq!(r, RestartResult { new_pid: None, still_running: true });
            assert_eq!(*killed.lock().unwrap(), [4242]);

            let checks = Cell::new(0);
            let spawned = Mutex::new(vec![]);
            let r = restart_daemon_with(
                &desc(4242),
                &RestartImpl {
                    alive: &|_| {
                        checks.set(checks.get() + 1);
                        checks.get() < 4
                    },
                    kill: &|_| {},
                    spawn: &|d| {
                        spawned.lock().unwrap().push(d.name.clone());
                        5151
                    },
                    wait: Duration::from_millis(1),
                    grace: Duration::from_secs(1),
                },
            )
            .await;
            assert_eq!(r, RestartResult { new_pid: Some(5151), still_running: false });
            assert_eq!(*spawned.lock().unwrap(), ["watch"]);
        });
    }
}

//! `--daemon`: re-spawn this exact command detached (own session, stdio to a
//! log file), write a pidfile + run descriptor, print where, exit the parent
//! (ports daemon/daemonize.ts). The descriptor lets `torlnk update` relaunch it.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MARKER: &str = "TORLINK_DAEMONIZED";

pub fn log_path_for(name: &str) -> PathBuf {
    crate::config::logs_dir().join(format!("{name}.log"))
}
pub fn pid_path_for(name: &str) -> PathBuf {
    crate::config::logs_dir().join(format!("{name}.pid"))
}
pub fn run_path_for(name: &str) -> PathBuf {
    crate::config::logs_dir().join(format!("{name}.run.json"))
}

/// argv (arguments after the program) and cwd; not env.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDescriptor {
    pub name: String,
    pub pid: i64,
    pub argv: Vec<String>,
    pub cwd: String,
    #[serde(default)]
    pub started_at: i64,
}

/// Spawn the current executable detached with `argv`, stdio to the log.
/// Returns the child's pid (0 on failure).
pub fn spawn_daemon(name: &str, argv: &[String], cwd: &Path) -> u32 {
    let logs = crate::config::logs_dir();
    let _ = std::fs::create_dir_all(&logs);
    let Ok(exe) = std::env::current_exe() else { return 0 };
    let Ok(out) = std::fs::OpenOptions::new().create(true).append(true).open(log_path_for(name)) else { return 0 };
    let Ok(err) = out.try_clone() else { return 0 };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(argv)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(err)
        .env(MARKER, "1");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe; runs in the child before exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    let Ok(child) = cmd.spawn() else { return 0 };
    let pid = child.id();
    let _ = std::fs::write(pid_path_for(name), format!("{pid}\n"));
    let desc = RunDescriptor {
        name: name.into(),
        pid: pid as i64,
        argv: argv.to_vec(),
        cwd: cwd.to_string_lossy().into_owned(),
        started_at: crate::util::format::now_unix_ms(),
    };
    if let Ok(s) = serde_json::to_string_pretty(&desc) {
        let _ = std::fs::write(run_path_for(name), format!("{s}\n"));
    }
    pid
}

/// In the parent: fork a detached child and exit. In the child: return.
pub fn daemonize(name: &str) {
    if std::env::var(MARKER).as_deref() == Ok("1") {
        return;
    }
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let pid = spawn_daemon(name, &argv, &cwd);
    if pid == 0 {
        eprintln!("error: could not start the {name} daemon");
        std::process::exit(1);
    }
    println!("torlink {name} daemon started (pid {pid}).");
    println!("  logs: {}", log_path_for(name).display());
    println!("  stop: kill {pid}   (or: kill $(cat {}))", pid_path_for(name).display());
    std::process::exit(0);
}

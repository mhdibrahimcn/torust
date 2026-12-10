//! Panic hook that appends to logs_dir()/crash.log (ports util/crashlog.ts;
//! lives here because util/ is not this module's to edit).
use std::io::Write;
use std::path::PathBuf;

pub fn crash_log_file() -> PathBuf {
    crate::config::logs_dir().join("crash.log")
}

/// One timestamped entry; false when even logging failed.
pub fn log_crash(kind: &str, detail: &str) -> bool {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(crate::config::logs_dir())?;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(crash_log_file())?;
        let stamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        writeln!(f, "{stamp} [{kind}] {detail}")
    };
    write().is_ok()
}

/// Log every panic (any thread) and then run the previous hook. `echo`
/// mirrors one line to stderr for headless runs.
pub fn install(echo: bool) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        log_crash("panic", &format!("{info}\n{bt}"));
        if echo {
            eprintln!("[torlnk] {info}");
        }
        prev(info);
    }));
}

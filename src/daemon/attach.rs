//! `torlnk attach`: the TUI inside a persistent tmux session (ports
//! daemon/attach.ts). Detach with ctrl-b d, re-run to reattach.
pub const SESSION: &str = "torlink";

pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// What tmux runs (via sh -c): this executable, no args = the plain TUI.
pub fn tui_command(exe: &str) -> String {
    sh_quote(exe)
}

pub fn has_tmux() -> bool {
    std::process::Command::new("tmux")
        .arg("-V")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn run_attach() -> ! {
    if !has_tmux() {
        eprintln!("torlink attach needs tmux (for detach/reattach). Install tmux, or just run `torlnk`.");
        std::process::exit(1);
    }
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "torlnk".into());
    let status = std::process::Command::new("tmux").args(["new-session", "-A", "-s", SESSION, &tui_command(&exe)]).status();
    std::process::exit(status.ok().and_then(|s| s.code()).unwrap_or(0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(tui_command("/usr/local/bin/torlnk"), "'/usr/local/bin/torlnk'");
        assert_eq!(tui_command("/us'r/a b/torlnk"), r"'/us'\''r/a b/torlnk'");
        assert_eq!(SESSION, "torlink");
    }
}

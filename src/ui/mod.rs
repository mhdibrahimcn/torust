//! ratatui TUI. OWNER: ui agent.
use crate::engine::Queue;

pub struct LaunchArgs {
    /// Magnet / infohash / .torrent path given on the command line.
    pub initial_input: Option<String>,
    pub playlist: bool,
}

pub async fn run(queue: Queue, args: LaunchArgs) -> anyhow::Result<()> {
    let _ = (queue, args);
    todo!("ui agent")
}

mod cli;
mod config;
mod daemon;
mod engine;
mod sources;
mod types;
mod ui;
mod util;

fn main() -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(cli::main())
}

fn main() -> anyhow::Result<()> {
    // Before any socket: peers are file descriptors.
    torust::util::rlimit::raise_nofile();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(torust::cli::main())
}

//! torust core: search sources, librqbit download queue, config, plus the
//! terminal UI and CLI. The desktop app (`gui/`) depends on this crate.
//!
//! The terminal UI, CLI and daemon sit behind the default `tui` feature;
//! `--no-default-features` builds only the core (engine, sources, config),
//! which is what the mobile bindings (`mobile/`) use.
#[cfg(feature = "tui")]
pub mod cli;
pub mod config;
#[cfg(feature = "tui")]
pub mod daemon;
pub mod engine;
pub mod http;
pub mod i18n;
#[cfg(feature = "tui")]
pub mod mcp;
pub mod sources;
pub mod types;
#[cfg(feature = "tui")]
pub mod ui;
pub mod util;

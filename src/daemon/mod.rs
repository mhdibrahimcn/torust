//! Headless modes: seed, watch, serve, files, attach, daemonize, update, and
//! the AI agents' control API (`agent`).
pub mod agent;
pub mod attach;
pub mod auth;
pub mod crashlog;
pub mod daemonize;
pub mod files;
pub mod restart;
pub mod runtime;
pub mod seed;
pub mod serve;
pub mod update;
pub mod watch;

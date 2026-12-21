//! crewup: a local crew of Claude Code, Codex and Antigravity agents. The `crew` and `crewup`
//! binaries are the same program; both call `cli::main`.
mod bridge;
pub mod cli;
mod config;
mod discover;
mod dispatch;
mod probe;
mod providers;
mod server;
mod setup;
mod store;
mod tui;

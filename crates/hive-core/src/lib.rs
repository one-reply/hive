//! Hive domain and adapters. No UI framework in here: everything is plain Rust,
//! `serde`-serializable, and runtime-agnostic (blocking fns the caller runs on a
//! background executor). This is what a future backend will share as its proto.

#[cfg(any(feature = "desktop", feature = "remote-helper"))]
pub mod agent;
pub mod code_navigation;
pub mod command;
pub mod completion;
pub mod symbols;

#[cfg(feature = "desktop")]
pub mod commit_message;
#[cfg(feature = "desktop")]
pub mod dictation;
pub mod files;
pub mod formatting;
pub mod git;
pub mod host;
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
pub mod identity;
pub mod installer;
#[cfg(feature = "desktop")]
pub mod keychain;
#[cfg(feature = "desktop")]
pub mod language_service;
pub mod line_edit;
#[cfg(feature = "desktop")]
pub mod llm;
#[cfg(feature = "desktop")]
pub mod local_pty;
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
pub mod pipeline;
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
pub mod projects;
#[cfg(feature = "desktop")]
pub mod release_notes;
#[cfg(feature = "desktop")]
pub mod settings;
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
pub mod state;
#[cfg(feature = "desktop")]
pub mod terminal;
#[cfg(feature = "desktop")]
pub mod usage;
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
pub mod worktree;

#[cfg(any(feature = "desktop", feature = "remote-helper"))]
mod package_manager;
mod path_encoding;
#[path = "terminal/program_status.rs"]
pub mod program_status;
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
mod pty_server;
pub mod remote;
#[cfg(any(feature = "desktop", feature = "remote-helper"))]
#[path = "terminal/activity.rs"]
mod terminal_activity;

#[cfg(feature = "desktop")]
pub mod package_lens;

//! Internal library target for the `rcrs` CLI binary and integration test suite.
//!
//! This crate is not published (`publish = false`) and is not a general-purpose
//! multithreaded Rust embedding API. `core::Shell` and
//! `unix::fork_single_threaded` require a process-wide single-threaded execution
//! model during shell evaluation. The `--lsp` and `--analyze` CLI modes are
//! separate entry points; the LSP reader thread never shares a process with
//! shell evaluation.

mod actions;
pub mod analysis;
pub mod completion;
pub mod core;
pub mod data;
pub mod editor;
pub mod help_catalog;
pub mod history;
mod inspection;
pub mod jobs;
pub mod themes;
#[doc(hidden)]
pub mod unix;

//! UI-independent core of FetchFerret.
//!
//! This crate must not depend on Tauri: it will also back the v2 CLI and MCP server.

pub mod http;
pub mod model;
pub mod project;
pub mod runner;
pub mod script;
pub mod stream;
pub mod vars;
pub mod yaml;

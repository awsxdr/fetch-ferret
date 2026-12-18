//! UI-independent core of FetchFerret.
//!
//! This crate must not depend on Tauri: it will also back the v2 CLI and MCP server.

pub mod collection;
pub mod cookies;
pub mod curl;
pub mod history;
pub mod http;
pub mod model;
pub mod network;
pub mod oauth;
pub mod postman;
pub mod project;
pub mod runner;
pub mod script;
pub mod stream;
pub mod vars;
pub mod yaml;

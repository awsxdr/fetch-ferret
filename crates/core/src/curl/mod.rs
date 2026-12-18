//! Reading and writing curl commands.
//!
//! A command can be pasted to make a request, and a request can be copied as a command. Both
//! work for Bash, PowerShell and Windows' Command Prompt, because curl is used from all of them
//! and each quotes differently.

mod export;
mod import;
mod words;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::model::HttpRequest;

pub use export::export;
pub use import::import;

/// A shell whose quoting a command is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub enum CurlShell {
    /// Bash, zsh and the like.
    Bash,
    /// PowerShell 7.3 and newer.
    PowerShell,
    /// Windows PowerShell 5.1, and PowerShell before 7.3, which loses double quotes in what
    /// they pass to programs.
    WindowsPowerShell,
    /// Windows' Command Prompt.
    Cmd,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct CurlImport {
    pub request: HttpRequest,
    /// What was changed, ignored or couldn't be read, for telling the user.
    pub notes: Vec<String>,
    /// How the command was read.
    pub shell: CurlShell,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct CurlExport {
    pub command: String,
    /// The environment variables the command reads, which hold the secrets left out of it.
    pub variables: Vec<String>,
    pub notes: Vec<String>,
}

#[cfg(test)]
mod tests;

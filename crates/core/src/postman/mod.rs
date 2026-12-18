//! Imports a Postman collection (v2.0 or v2.1), and the environments and globals exported
//! with it, as a new project.
//!
//! Folders, requests, bodies, auth and variables map directly. Postman scripts aren't imported,
//! because they use `pm.*`, which FetchFerret doesn't have. Their code is kept in the request's
//! docs so that it can be translated by hand. Everything that can't be converted, or that had
//! to be changed, is listed in a report. Nothing is dropped without saying so.
//!
//! Secrets are never written into the project. A secret in the collection becomes a secret
//! variable with no value.

mod convert;

use std::{fs, path::Path};

use serde::Serialize;
use ts_rs::TS;

use crate::project;

pub use convert::convert;

/// How a line of the report matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub enum PostmanReportKind {
    /// Something that couldn't be imported.
    Skipped,
    /// Imported, but not as it was.
    Changed,
    /// Worth knowing.
    Note,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct PostmanReportItem {
    pub kind: PostmanReportKind,
    /// What it's about: a request, folder or environment, or empty for the whole collection.
    pub subject: String,
    pub message: String,
    /// More, such as a script's code, for copying.
    pub detail: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ImportFile {
    /// Relative to the project folder.
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct PostmanImport {
    pub name: String,
    #[serde(skip)]
    #[ts(skip)]
    pub files: Vec<ImportFile>,
    pub report: Vec<PostmanReportItem>,
    pub requests: usize,
    pub folders: usize,
    pub environments: usize,
    pub variables: usize,
    /// Declared as secrets, with no value.
    pub secrets: usize,
}

/// Writes what was converted into `root`, which has to be a folder that doesn't exist yet or is
/// empty, and opens it.
pub fn write(root: &Path, converted: &PostmanImport) -> Result<project::Project, String> {
    if root.exists() {
        let empty = fs::read_dir(root)
            .map_err(|e| format!("couldn't read {}: {e}", root.display()))?
            .next()
            .is_none();
        if !empty {
            return Err(format!(
                "{} isn't empty. Choose a new or empty folder for the project",
                root.display()
            ));
        }
    }
    fs::create_dir_all(root).map_err(|e| format!("couldn't create {}: {e}", root.display()))?;
    project::create(root, &converted.name)?;
    for file in &converted.files {
        let full = root.join(&file.path);
        if let Some(dir) = full.parent() {
            fs::create_dir_all(dir)
                .map_err(|e| format!("couldn't create {}: {e}", dir.display()))?;
        }
        fs::write(&full, &file.content)
            .map_err(|e| format!("couldn't write {}: {e}", full.display()))?;
    }
    project::open(root)
}

#[cfg(test)]
mod tests;

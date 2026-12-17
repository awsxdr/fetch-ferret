//! A project is a folder on disk. This module is the only thing that reads or writes one.

use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

use serde::Serialize;
use ts_rs::TS;

use crate::{model::HttpRequest, yaml};

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub name: String,
    pub root: String,
    pub tree: Vec<TreeNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Folder,
    Http,
    Sse,
    Ws,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct TreeNode {
    pub name: String,
    /// Relative to the project's `requests/` folder, with `/` separators.
    pub path: String,
    pub kind: NodeKind,
    /// HTTP method, when the file could be read.
    pub method: Option<String>,
    pub children: Vec<TreeNode>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct LoadedRequest {
    pub request: HttpRequest,
    /// The file's exact text. Passed back when saving, to detect changes made elsewhere.
    pub source: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SaveResult {
    Saved {
        source: String,
    },
    /// The file is no longer what the caller loaded. `disk` is null if it was deleted.
    Conflict {
        disk: Option<String>,
    },
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

pub fn open(root: &Path) -> Result<Project, String> {
    let file = root.join("project.yaml");
    if !file.is_file() {
        return Err("this folder doesn't contain a project.yaml".into());
    }
    let text = fs::read_to_string(&file).map_err(io(&file))?;
    let name = yaml::read_name(&text).map_err(|e| format!("project.yaml: {e}"))?;
    let requests = root.join("requests");
    Ok(Project {
        name: name.unwrap_or_else(|| {
            root.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into()
        }),
        root: root.to_string_lossy().into(),
        tree: if requests.is_dir() {
            scan(&requests, "")?
        } else {
            vec![]
        },
    })
}

fn scan(dir: &Path, prefix: &str) -> Result<Vec<TreeNode>, String> {
    let mut out = vec![];
    for entry in fs::read_dir(dir).map_err(io(dir))? {
        let entry = entry.map_err(io(dir))?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        // Doesn't follow symlinks, so a link can't create a cycle.
        let kind = entry.file_type().map_err(io(dir))?;
        let path = if prefix.is_empty() {
            file_name.clone()
        } else {
            format!("{prefix}/{file_name}")
        };
        if file_name.starts_with('.') {
            continue;
        } else if kind.is_dir() {
            out.push(TreeNode {
                children: scan(&entry.path(), &path)?,
                name: file_name,
                path,
                kind: NodeKind::Folder,
                method: None,
            });
        } else if kind.is_file() {
            let found = [
                (".http.yaml", NodeKind::Http),
                (".sse.yaml", NodeKind::Sse),
                (".ws.yaml", NodeKind::Ws),
            ]
            .into_iter()
            .find_map(|(suffix, kind)| Some((file_name.strip_suffix(suffix)?.to_string(), kind)));
            let Some((name, kind)) = found else { continue };
            let method = (kind == NodeKind::Http)
                .then(|| {
                    fs::read_to_string(entry.path())
                        .ok()
                        .and_then(|s| yaml::read_request(&s).ok())
                })
                .flatten()
                .map(|r| r.method);
            out.push(TreeNode {
                name,
                path,
                kind,
                method,
                children: vec![],
            });
        }
    }
    out.sort_by_cached_key(|n| (n.kind != NodeKind::Folder, n.name.to_lowercase()));
    Ok(out)
}

pub fn create(root: &Path, name: &str) -> Result<Project, String> {
    if root.join("project.yaml").exists() {
        return Err("this folder is already a project".into());
    }
    for dir in ["requests", "environments"] {
        fs::create_dir_all(root.join(dir)).map_err(io(root))?;
    }
    let ignore = root.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, ".env\n.env.*\n").map_err(io(&ignore))?;
    }
    let file = root.join("project.yaml");
    fs::write(&file, yaml::new_project(name)).map_err(io(&file))?;
    open(root)
}

/// Resolves a path inside `requests/`, refusing anything that could escape it.
fn resolve(root: &Path, path: &str) -> Result<PathBuf, String> {
    let rel = Path::new(path);
    if path.contains('\\')
        || path.contains(':')
        || !rel.components().all(|c| matches!(c, Component::Normal(_)))
        || !path.ends_with(".http.yaml")
    {
        return Err(format!("`{path}` isn't a valid request path"));
    }
    Ok(root.join("requests").join(rel))
}

pub fn load(root: &Path, path: &str) -> Result<LoadedRequest, String> {
    let file = resolve(root, path)?;
    let source = fs::read_to_string(&file).map_err(io(&file))?;
    let request = yaml::read_request(&source).map_err(|e| format!("{path}: {e}"))?;
    Ok(LoadedRequest { request, source })
}

/// `base` is the text the caller loaded, or `None` to recreate a file that was deleted.
pub fn save(
    root: &Path,
    path: &str,
    base: Option<&str>,
    request: &HttpRequest,
) -> Result<SaveResult, String> {
    let file = resolve(root, path)?;
    let disk = match fs::read_to_string(&file) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(&file)(e)),
    };
    if disk.as_deref() != base {
        return Ok(SaveResult::Conflict { disk });
    }
    let source = match base {
        Some(base) => yaml::update_request(base, request)?,
        None => yaml::new_request(request)?,
    };
    if Some(source.as_str()) != base {
        // Write beside the target and rename over it, so a crash can't leave half a file.
        let dir = file.parent().expect("request files have a parent");
        let mut tmp = tempfile::Builder::new()
            .prefix(".fetchferret-")
            .tempfile_in(dir)
            .map_err(io(dir))?;
        tmp.write_all(source.as_bytes()).map_err(io(&file))?;
        tmp.persist(&file).map_err(|e| io(&file)(e.error))?;
    }
    Ok(SaveResult::Saved { source })
}

/// Saves `request` as a new file, never replacing an existing one.
/// `name` may include folders: `orders/create-order`.
pub fn create_request(root: &Path, name: &str, request: &HttpRequest) -> Result<String, String> {
    let name = name.trim();
    let bad = |s: &str| {
        s.is_empty()
            || s.starts_with('.')
            || s.ends_with(['.', ' '])
            || s.contains(['<', '>', ':', '"', '\\', '|', '?', '*'])
    };
    if name.split('/').any(bad) {
        return Err("use letters, numbers, spaces, - or _, with / between folders".into());
    }
    let path = format!("{name}.http.yaml");
    let file = resolve(root, &path)?;
    let text = yaml::new_request(request)?;
    let dir = file.parent().expect("request files have a parent");
    fs::create_dir_all(dir).map_err(io(dir))?;
    let mut f = fs::File::create_new(&file).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("`{name}` already exists"),
        _ => io(&file)(e),
    })?;
    f.write_all(text.as_bytes()).map_err(io(&file))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> HttpRequest {
        HttpRequest {
            method: "GET".into(),
            ..Default::default()
        }
    }

    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        create(dir.path(), "Orders: API").unwrap();
        let root = dir.path().to_path_buf();
        (dir, root)
    }

    #[test]
    fn a_new_project_can_be_opened() {
        let (_d, root) = project();
        assert_eq!(open(&root).unwrap().name, "Orders: API");
        assert_eq!(
            fs::read_to_string(root.join(".gitignore")).unwrap(),
            ".env\n.env.*\n"
        );
    }

    #[test]
    fn tree_lists_folders_first_and_ignores_other_files() {
        let (_d, root) = project();
        create_request(&root, "zebra", &blank()).unwrap();
        create_request(&root, "orders/create", &blank()).unwrap();
        fs::write(root.join("requests/notes.txt"), "").unwrap();
        fs::write(root.join("requests/orders/live.ws.yaml"), "url: x").unwrap();
        let tree = open(&root).unwrap().tree;
        assert_eq!(
            tree.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
            ["orders", "zebra"]
        );
        assert_eq!(tree[0].children[0].path, "orders/create.http.yaml");
        assert_eq!(tree[0].children[0].method.as_deref(), Some("GET"));
        assert_eq!(tree[0].children[1].kind, NodeKind::Ws);
    }

    #[test]
    fn save_round_trip() {
        let (_d, root) = project();
        let path = create_request(&root, "a", &blank()).unwrap();
        let mut loaded = load(&root, &path).unwrap();
        loaded.request.url = "https://example.com".into();
        let SaveResult::Saved { source } =
            save(&root, &path, Some(&loaded.source), &loaded.request).unwrap()
        else {
            panic!()
        };
        assert_eq!(load(&root, &path).unwrap().source, source);
        assert_eq!(
            fs::read_dir(root.join("requests")).unwrap().count(),
            1,
            "no temp files left behind"
        );
    }

    #[test]
    fn save_refuses_to_overwrite_a_change_made_elsewhere() {
        let (_d, root) = project();
        let path = create_request(&root, "a", &blank()).unwrap();
        let mut loaded = load(&root, &path).unwrap();
        fs::write(root.join("requests/a.http.yaml"), "url: from-git-pull\n").unwrap();
        loaded.request.url = "mine".into();
        let result = save(&root, &path, Some(&loaded.source), &loaded.request).unwrap();
        assert!(
            matches!(result, SaveResult::Conflict { disk: Some(d) } if d == "url: from-git-pull\n")
        );
    }

    #[test]
    fn save_reports_a_deleted_file() {
        let (_d, root) = project();
        let path = create_request(&root, "a", &blank()).unwrap();
        let loaded = load(&root, &path).unwrap();
        fs::remove_file(root.join("requests/a.http.yaml")).unwrap();
        assert!(matches!(
            save(&root, &path, Some(&loaded.source), &loaded.request).unwrap(),
            SaveResult::Conflict { disk: None }
        ));
    }

    #[test]
    fn a_deleted_file_can_be_recreated() {
        let (_d, root) = project();
        let path = create_request(&root, "a", &blank()).unwrap();
        let loaded = load(&root, &path).unwrap();
        fs::remove_file(root.join("requests/a.http.yaml")).unwrap();
        assert!(matches!(
            save(&root, &path, None, &loaded.request).unwrap(),
            SaveResult::Saved { .. }
        ));
    }

    #[test]
    fn paths_cannot_escape_the_project() {
        let (_d, root) = project();
        for p in [
            "../x.http.yaml",
            "a/../../x.http.yaml",
            "/x.http.yaml",
            "C:/x.http.yaml",
            "..\\x.http.yaml",
            "x.txt",
        ] {
            assert!(
                load(&root, p).unwrap_err().contains("valid request path"),
                "{p}"
            );
        }
        assert!(create_request(&root, "../escape", &blank()).is_err());
    }

    #[test]
    fn a_new_request_is_created_with_its_contents() {
        let (_d, root) = project();
        let request = HttpRequest {
            url: "https://example.com".into(),
            ..blank()
        };
        let path = create_request(&root, "users/list", &request).unwrap();
        assert_eq!(load(&root, &path).unwrap().request, request);
    }

    #[test]
    fn creating_a_request_never_overwrites_one() {
        let (_d, root) = project();
        create_request(&root, "a", &blank()).unwrap();
        assert!(
            create_request(&root, "a", &blank())
                .unwrap_err()
                .contains("already exists")
        );
    }
}

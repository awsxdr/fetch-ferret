//! A project is a folder on disk. This module is the only thing that reads or writes one.

use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

use serde::Serialize;
use ts_rs::TS;

use crate::{
    collection::Collection,
    model::{Document, HttpRequest, RequestKind, ScopeConfig},
    vars::valid_environment_name,
    yaml,
};

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub name: String,
    pub root: String,
    pub environments: Vec<String>,
    /// The names of the files in `collections/`.
    pub collections: Vec<String>,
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
    /// The file contains git conflict markers.
    pub conflicted: bool,
    pub children: Vec<TreeNode>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct LoadedRequest {
    pub request: HttpRequest,
    /// The file's exact text. Passed back when saving, to detect changes made elsewhere.
    pub source: String,
    /// The file contains git conflict markers, so `request` is empty.
    pub conflicted: bool,
}

/// A `project.yaml`, `_folder.yaml` or environment file.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct LoadedScope {
    pub config: ScopeConfig,
    /// Null if the file doesn't exist yet.
    pub source: Option<String>,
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
    // A conflicted project.yaml shouldn't stop you opening the project to look around.
    let name = if yaml::has_conflict_markers(&text) {
        None
    } else {
        yaml::read_name(&text).map_err(|e| format!("project.yaml: {e}"))?
    };
    let requests = root.join("requests");
    Ok(Project {
        name: name.unwrap_or_else(|| {
            root.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into()
        }),
        root: root.to_string_lossy().into(),
        environments: environments(root)?,
        collections: collections(root)?,
        tree: if requests.is_dir() {
            scan(&requests, "")?
        } else {
            vec![]
        },
    })
}

fn environments(root: &Path) -> Result<Vec<String>, String> {
    let dir = root.join("environments");
    if !dir.is_dir() {
        return Ok(vec![]);
    }
    let mut names = vec![];
    for entry in fs::read_dir(&dir).map_err(io(&dir))? {
        let entry = entry.map_err(io(&dir))?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if let Some(name) = file_name.strip_suffix(".yaml")
            && valid_environment_name(name)
            && entry.path().is_file()
        {
            names.push(name.to_string());
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names)
}

/// The collections, by name, which is their file's name without `.yaml`.
fn collections(root: &Path) -> Result<Vec<String>, String> {
    let dir = root.join("collections");
    if !dir.is_dir() {
        return Ok(vec![]);
    }
    let mut names = vec![];
    for entry in fs::read_dir(&dir).map_err(io(&dir))? {
        let entry = entry.map_err(io(&dir))?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if let Some(name) = file_name.strip_suffix(".yaml")
            && valid_environment_name(name)
            && entry.path().is_file()
        {
            names.push(name.to_string());
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names)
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
            let settings = fs::read_to_string(entry.path().join("_folder.yaml"));
            out.push(TreeNode {
                children: scan(&entry.path(), &path)?,
                name: file_name,
                path,
                kind: NodeKind::Folder,
                method: None,
                conflicted: settings.is_ok_and(|s| yaml::has_conflict_markers(&s)),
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
            let text = fs::read_to_string(entry.path()).unwrap_or_default();
            let conflicted = yaml::has_conflict_markers(&text);
            let method = (kind != NodeKind::Ws && !conflicted)
                .then(|| yaml::read_request(&text).ok())
                .flatten()
                .map(|r| r.method);
            out.push(TreeNode {
                name,
                path,
                kind,
                method,
                conflicted,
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

/// The file of a collection. Names are like environments': letters, numbers, spaces, - and _.
fn collection_file(root: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_environment_name(name) {
        return Err("use letters, numbers, spaces, - or _".into());
    }
    Ok(root.join("collections").join(format!("{name}.yaml")))
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct LoadedCollection {
    pub collection: Collection,
    /// The file's exact text, passed back when saving to detect changes made elsewhere.
    pub source: String,
}

pub fn load_collection(root: &Path, name: &str) -> Result<LoadedCollection, String> {
    let file = collection_file(root, name)?;
    let source = fs::read_to_string(&file).map_err(io(&file))?;
    if yaml::has_conflict_markers(&source) {
        return Err(format!(
            "the collection {name} has merge conflicts. Resolve them in git first"
        ));
    }
    Ok(LoadedCollection {
        collection: yaml::read(&source).map_err(|e| format!("collections/{name}.yaml: {e}"))?,
        source,
    })
}

pub fn save_collection(
    root: &Path,
    name: &str,
    base: Option<&str>,
    collection: &Collection,
) -> Result<SaveResult, String> {
    write(&collection_file(root, name)?, base, collection)
}

/// Makes an empty collection, never replacing one that's there.
pub fn create_collection(root: &Path, name: &str) -> Result<(), String> {
    let name = name.trim();
    let file = collection_file(root, name)?;
    let dir = file.parent().expect("collection files have a parent");
    fs::create_dir_all(dir).map_err(io(dir))?;
    fs::File::create_new(&file).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("`{name}` already exists"),
        _ => io(&file)(e),
    })?;
    Ok(())
}

/// Renames a collection, never replacing another.
pub fn rename_collection(root: &Path, name: &str, new_name: &str) -> Result<String, String> {
    let new_name = new_name.trim();
    let (from, to) = (
        collection_file(root, name)?,
        collection_file(root, new_name)?,
    );
    if new_name == name {
        return Ok(new_name.to_string());
    }
    // On a case-insensitive disk, `Smoke` "exists" when renaming `smoke` to it.
    if to.exists() && !name.eq_ignore_ascii_case(new_name) {
        return Err(format!("`{new_name}` already exists"));
    }
    fs::rename(&from, &to).map_err(io(&to))?;
    Ok(new_name.to_string())
}

pub fn collection_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    collection_file(root, name)
}

/// Resolves a path inside `requests/`, refusing anything that could escape it.
fn resolve(root: &Path, path: &str) -> Result<PathBuf, String> {
    let rel = Path::new(path);
    if path.contains('\\')
        || path.contains(':')
        || !rel.components().all(|c| matches!(c, Component::Normal(_)))
        || RequestKind::of_path(path).is_none()
    {
        return Err(format!("`{path}` isn't a valid request path"));
    }
    Ok(root.join("requests").join(rel))
}

pub fn load(root: &Path, path: &str) -> Result<LoadedRequest, String> {
    let file = resolve(root, path)?;
    let source = fs::read_to_string(&file).map_err(io(&file))?;
    let conflicted = yaml::has_conflict_markers(&source);
    let kind = RequestKind::of_path(path).unwrap_or_default();
    let request = if conflicted {
        HttpRequest {
            kind,
            ..HttpRequest::default()
        }
    } else {
        yaml::read_request_as(&source, kind).map_err(|e| format!("{path}: {e}"))?
    };
    Ok(LoadedRequest {
        request,
        source,
        conflicted,
    })
}

/// `base` is the text the caller loaded, or `None` to create a file that doesn't exist.
fn write<T: Document>(file: &Path, base: Option<&str>, doc: &T) -> Result<SaveResult, String> {
    let disk = match fs::read_to_string(file) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(file)(e)),
    };
    if disk.as_deref() != base {
        return Ok(SaveResult::Conflict { disk });
    }
    let source = match base {
        Some(base) => yaml::update(base, doc)?,
        None => yaml::create(doc)?,
    };
    if Some(source.as_str()) != base {
        // Write beside the target and rename over it, so a crash can't leave half a file.
        let dir = file.parent().expect("project files have a parent");
        let mut tmp = tempfile::Builder::new()
            .prefix(".fetchferret-")
            .tempfile_in(dir)
            .map_err(io(dir))?;
        tmp.write_all(source.as_bytes()).map_err(io(file))?;
        tmp.persist(file).map_err(|e| io(file)(e.error))?;
    }
    Ok(SaveResult::Saved { source })
}

pub fn save(
    root: &Path,
    path: &str,
    base: Option<&str>,
    request: &HttpRequest,
) -> Result<SaveResult, String> {
    write(&resolve(root, path)?, base, request)
}

/// Only `project.yaml`, a folder's `_folder.yaml` and environment files can be addressed.
fn resolve_scope(root: &Path, file: &str) -> Result<PathBuf, String> {
    let plain = !file.contains(['\\', ':'])
        && Path::new(file)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
    let environment = file
        .strip_prefix("environments/")
        .and_then(|f| f.strip_suffix(".yaml"))
        .is_some_and(valid_environment_name);
    let folder = file.starts_with("requests/") && file.ends_with("/_folder.yaml");
    if plain && (file == "project.yaml" || environment || folder) {
        Ok(root.join(file))
    } else {
        Err(format!(
            "`{file}` isn't a project, folder or environment file"
        ))
    }
}

pub fn load_scope(root: &Path, file: &str) -> Result<LoadedScope, String> {
    let full = resolve_scope(root, file)?;
    let source = match fs::read_to_string(&full) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LoadedScope {
                config: ScopeConfig::default(),
                source: None,
            });
        }
        Err(e) => return Err(io(&full)(e)),
    };
    if yaml::has_conflict_markers(&source) {
        return Err(format!(
            "{file} has merge conflicts. Resolve them in git first"
        ));
    }
    Ok(LoadedScope {
        config: yaml::read(&source).map_err(|e| format!("{file}: {e}"))?,
        source: Some(source),
    })
}

pub fn save_scope(
    root: &Path,
    file: &str,
    base: Option<&str>,
    config: &ScopeConfig,
) -> Result<SaveResult, String> {
    for decl in &config.vars {
        if decl.secret && decl.value.is_some() {
            return Err(format!(
                "`{}` is a secret, so it can't have a value in the file",
                decl.name
            ));
        }
    }
    write(&resolve_scope(root, file)?, base, config)
}

/// One file's worth of changes in [`save_scopes`].
#[derive(Debug, Clone, serde::Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct ScopeChange {
    pub file: String,
    pub base: Option<String>,
    pub config: ScopeConfig,
}

/// Saves edits that span several files, such as renaming a variable in every environment.
/// Every file is checked before any is written, so a conflict in one leaves them all alone.
pub fn save_scopes(root: &Path, changes: &[ScopeChange]) -> Result<(), String> {
    for change in changes {
        let full = resolve_scope(root, &change.file)?;
        let disk = fs::read_to_string(&full).ok();
        if disk != change.base {
            return Err(format!(
                "{} changed on disk while you were editing",
                change.file
            ));
        }
        match &change.base {
            Some(base) => yaml::update(base, &change.config)?,
            None => yaml::create(&change.config)?,
        };
    }
    for change in changes {
        let saved = save_scope(root, &change.file, change.base.as_deref(), &change.config)?;
        if let SaveResult::Conflict { .. } = saved {
            return Err(format!(
                "{} changed on disk while you were editing",
                change.file
            ));
        }
    }
    Ok(())
}

pub fn create_environment(root: &Path, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("default") {
        return Err("there's always a Default environment. Choose another name".into());
    }
    if !valid_environment_name(name) {
        return Err("use letters, numbers, spaces, - or _".into());
    }
    let dir = root.join("environments");
    fs::create_dir_all(&dir).map_err(io(&dir))?;
    let file = dir.join(format!("{name}.yaml"));
    fs::File::create_new(&file).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("`{name}` already exists"),
        _ => io(&file)(e),
    })?;
    Ok(())
}

/// `.env` files in the project that git would not ignore. Empty if this isn't a git repository
/// or git isn't available.
pub fn unignored_dotenv(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root) else {
        return vec![];
    };
    let mut found = vec![];
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let dotenv = name == ".env" || (name.starts_with(".env.") && !name.ends_with(".example"));
        if !dotenv || !entry.path().is_file() {
            continue;
        }
        let mut git = std::process::Command::new("git");
        git.arg("-C")
            .arg(root)
            .args(["check-ignore", "-q", "--", &name]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            git.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        // Exit code 1 means "not ignored". 128 means this isn't a repository.
        if git.output().is_ok_and(|o| o.status.code() == Some(1)) {
            found.push(name);
        }
    }
    found.sort();
    found
}

/// The file behind a request, for operations the caller performs itself (like moving it to the bin).
pub fn request_file(root: &Path, path: &str) -> Result<PathBuf, String> {
    resolve(root, path)
}

fn check_name(name: &str) -> Result<(), String> {
    let bad = |s: &str| {
        s.is_empty()
            || s.starts_with('.')
            || s.ends_with(['.', ' '])
            || s.contains(['<', '>', ':', '"', '\\', '|', '?', '*'])
    };
    if name.split('/').any(bad) {
        return Err("use letters, numbers, spaces, - or _, with / between folders".into());
    }
    Ok(())
}

/// Renames or moves a request, never replacing another. Returns the new path.
pub fn rename_request(root: &Path, path: &str, new_name: &str) -> Result<String, String> {
    let new_name = new_name.trim();
    check_name(new_name)?;
    let from = resolve(root, path)?;
    // It stays the kind it was.
    let suffix = RequestKind::of_path(path).unwrap_or_default().suffix();
    let new_path = format!("{new_name}{suffix}");
    let to = resolve(root, &new_path)?;
    if new_path == path {
        return Ok(new_path);
    }
    // On a case-insensitive disk, `Login` "exists" when renaming `login` to it.
    let only_case_changed = new_path.to_lowercase() == path.to_lowercase();
    if to.exists() && !only_case_changed {
        return Err(format!("`{new_name}` already exists"));
    }
    let dir = to.parent().expect("request files have a parent");
    fs::create_dir_all(dir).map_err(io(dir))?;
    fs::rename(&from, &to).map_err(io(&from))?;
    Ok(new_path)
}

/// Saves `request` as a new file, never replacing an existing one.
/// `name` may include folders: `orders/create-order`.
pub fn create_request(root: &Path, name: &str, request: &HttpRequest) -> Result<String, String> {
    let name = name.trim();
    check_name(name)?;
    let path = format!("{name}{}", request.kind.suffix());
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
    fn rename_moves_the_file_and_keeps_its_contents() {
        let (_d, root) = project();
        let path = create_request(&root, "a", &blank()).unwrap();
        let before = load(&root, &path).unwrap().source;
        let new = rename_request(&root, &path, "users/b").unwrap();
        assert_eq!(new, "users/b.http.yaml");
        assert_eq!(load(&root, &new).unwrap().source, before);
        assert!(load(&root, &path).is_err());
    }

    #[test]
    fn rename_never_replaces_another_request() {
        let (_d, root) = project();
        let a = create_request(&root, "a", &blank()).unwrap();
        create_request(&root, "b", &blank()).unwrap();
        assert!(
            rename_request(&root, &a, "b")
                .unwrap_err()
                .contains("already exists")
        );
        assert!(rename_request(&root, &a, "../b").is_err());
    }

    #[test]
    fn conflicted_requests_are_flagged() {
        let (_d, root) = project();
        let text = "<<<<<<< HEAD\nurl: a\n=======\nurl: b\n>>>>>>> theirs\n";
        fs::write(root.join("requests/c.http.yaml"), text).unwrap();
        assert!(open(&root).unwrap().tree[0].conflicted);
        assert!(load(&root, "c.http.yaml").unwrap().conflicted);
    }

    #[test]
    fn environments_are_listed() {
        let (_d, root) = project();
        create_environment(&root, "staging").unwrap();
        create_environment(&root, "local").unwrap();
        assert_eq!(open(&root).unwrap().environments, ["local", "staging"]);
    }

    #[test]
    fn a_folder_file_is_created_on_first_save() {
        let (_d, root) = project();
        create_request(&root, "orders/a", &blank()).unwrap();
        let file = "requests/orders/_folder.yaml";
        let mut scope = load_scope(&root, file).unwrap();
        assert!(scope.source.is_none());
        scope.config.auth = Some(crate::model::Auth::new("bearer", &[("token", "{{t}}")]));
        save_scope(&root, file, None, &scope.config).unwrap();
        assert_eq!(load_scope(&root, file).unwrap().config, scope.config);
    }

    #[test]
    fn a_secret_with_a_value_cannot_be_saved() {
        let (_d, root) = project();
        let config = ScopeConfig {
            vars: vec![crate::model::VarDecl {
                name: "key".into(),
                value: Some("hunter2".into()),
                secret: true,
                env: None,
            }],
            ..Default::default()
        };
        assert!(save_scope(&root, "environments/x.yaml", None, &config).is_err());
        assert!(!root.join("environments/x.yaml").exists());
    }

    #[test]
    fn a_conflict_in_one_file_stops_all_of_them_being_saved() {
        let (_d, root) = project();
        create_environment(&root, "local").unwrap();
        let change = |file: &str, base: &str| ScopeChange {
            file: file.into(),
            base: Some(base.into()),
            config: ScopeConfig {
                vars: vec![crate::model::VarDecl {
                    name: "a".into(),
                    value: Some("1".into()),
                    ..Default::default()
                }],
                ..Default::default()
            },
        };
        let project_before = fs::read_to_string(root.join("project.yaml")).unwrap();
        let changes = [
            change("project.yaml", &project_before),
            change("environments/local.yaml", "stale"),
        ];
        assert!(
            save_scopes(&root, &changes)
                .unwrap_err()
                .contains("local.yaml")
        );
        assert_eq!(
            fs::read_to_string(root.join("project.yaml")).unwrap(),
            project_before
        );
    }

    #[test]
    fn default_is_a_reserved_environment_name() {
        let (_d, root) = project();
        assert!(create_environment(&root, "Default").is_err());
    }

    #[test]
    fn only_scope_files_can_be_addressed() {
        let (_d, root) = project();
        for f in [
            "../project.yaml",
            "secrets.yaml",
            "environments/../x.yaml",
            ".env",
            "requests/a.http.yaml",
        ] {
            assert!(load_scope(&root, f).is_err(), "{f}");
        }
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
    #[test]
    fn requests_keep_their_kind_through_create_load_save_and_rename() {
        let (_d, root) = project();
        for (kind, suffix) in [
            (RequestKind::Http, ".http.yaml"),
            (RequestKind::Sse, ".sse.yaml"),
            (RequestKind::Ws, ".ws.yaml"),
        ] {
            let request = HttpRequest {
                kind,
                method: "GET".into(),
                url: "http://x".into(),
                ..Default::default()
            };
            let path = create_request(&root, "a/live", &request).unwrap();
            assert_eq!(path, format!("a/live{suffix}"));
            let loaded = load(&root, &path).unwrap();
            assert_eq!(loaded.request.kind, kind);

            let edited = HttpRequest {
                url: "http://y".into(),
                ..loaded.request
            };
            assert!(matches!(
                save(&root, &path, Some(&loaded.source), &edited).unwrap(),
                SaveResult::Saved { .. }
            ));
            let renamed = rename_request(&root, &path, "b/moved").unwrap();
            assert_eq!(renamed, format!("b/moved{suffix}"));
            let again = load(&root, &renamed).unwrap().request;
            assert_eq!((again.kind, again.url.as_str()), (kind, "http://y"));
        }
    }

    #[test]
    fn requests_of_different_kinds_can_share_a_name() {
        let (_d, root) = project();
        let make = |kind| HttpRequest {
            kind,
            method: "GET".into(),
            ..Default::default()
        };
        create_request(&root, "events", &make(RequestKind::Http)).unwrap();
        create_request(&root, "events", &make(RequestKind::Sse)).unwrap();
        assert!(create_request(&root, "events", &make(RequestKind::Sse)).is_err());
    }

    #[test]
    fn the_tree_lists_every_kind_and_only_http_like_ones_have_a_method() {
        let (_d, root) = project();
        let requests = root.join("requests");
        fs::write(requests.join("a.http.yaml"), "method: POST\nurl: x\n").unwrap();
        fs::write(requests.join("b.sse.yaml"), "method: POST\nurl: x\n").unwrap();
        fs::write(requests.join("c.ws.yaml"), "url: ws://x\n").unwrap();
        let tree = open(&root).unwrap().tree;
        let found: Vec<_> = tree
            .iter()
            .map(|n| (n.name.as_str(), n.kind, n.method.as_deref()))
            .collect();
        assert_eq!(
            found,
            [
                ("a", NodeKind::Http, Some("POST")),
                ("b", NodeKind::Sse, Some("POST")),
                ("c", NodeKind::Ws, None),
            ]
        );
    }
}

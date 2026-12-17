//! The selected environment, and secrets typed in this session.
//!
//! The selected environment is persisted in the app's data folder. Typed secrets are only
//! ever held in memory.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use fetchferret_core::{
    model::HttpRequest,
    vars::{Context, Values, VariableInfo},
};
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct ProjectData {
    environment: Option<String>,
}

#[derive(Default)]
struct Inner {
    projects: HashMap<String, ProjectData>,
    /// Typed secrets, by project and environment (None is Default). Never serialised.
    secrets: HashMap<(String, Option<String>), HashMap<String, String>>,
}

pub struct Store {
    file: PathBuf,
    inner: Mutex<Inner>,
}

fn system_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn key(root: &Path) -> String {
    root.to_string_lossy().into_owned()
}

impl Store {
    pub fn load(dir: &Path) -> Self {
        let file = dir.join("machine.json");
        let projects = fs::read_to_string(&file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self {
            file,
            inner: Mutex::new(Inner {
                projects,
                ..Inner::default()
            }),
        }
    }

    fn persist(&self, inner: &Inner) -> Result<(), String> {
        let fail = |e: std::io::Error| format!("couldn't save to {}: {e}", self.file.display());
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir).map_err(fail)?;
        }
        let text = serde_json::to_string_pretty(&inner.projects).expect("plain data serialises");
        let tmp = self.file.with_extension("json.tmp");
        fs::write(&tmp, text).map_err(fail)?;
        fs::rename(&tmp, &self.file).map_err(fail)
    }

    /// The selected environment if it still exists. None is the Default environment.
    pub fn environment(&self, root: &Path) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        let name = inner.projects.get(&key(root))?.environment.clone()?;
        root.join("environments")
            .join(format!("{name}.yaml"))
            .is_file()
            .then_some(name)
    }

    pub fn set_environment(&self, root: &Path, name: Option<String>) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        inner.projects.entry(key(root)).or_default().environment = name;
        self.persist(&inner)
    }

    fn values(&self, root: &Path, environment: Option<&str>) -> Values {
        let inner = self.inner.lock().unwrap();
        let id = (key(root), environment.map(String::from));
        Values {
            typed: inner.secrets.get(&id).cloned().unwrap_or_default(),
        }
    }

    pub fn prepare(
        &self,
        root: &Path,
        path: Option<&str>,
        request: &HttpRequest,
    ) -> Result<HttpRequest, String> {
        let env = self.environment(root);
        Context::load(root, path, env.as_deref(), &system_env)?
            .prepare(&self.values(root, env.as_deref()), request)
    }

    /// How each variable resolves in the given environment, which needn't be the selected one.
    pub fn describe(
        &self,
        root: &Path,
        environment: Option<&str>,
    ) -> Result<Vec<VariableInfo>, String> {
        let context = Context::load(root, None, environment, &system_env)?;
        Ok(context.describe(&self.values(root, environment)))
    }

    /// Sets or clears a secret for this session. Only variables declared as secret are accepted.
    pub fn set_secret(
        &self,
        root: &Path,
        environment: Option<&str>,
        name: &str,
        value: Option<String>,
    ) -> Result<(), String> {
        if !self
            .describe(root, environment)?
            .iter()
            .any(|v| v.secret && v.name == name)
        {
            return Err(format!("`{name}` isn't a secret variable"));
        }
        let mut inner = self.inner.lock().unwrap();
        let id = (key(root), environment.map(String::from));
        let secrets = inner.secrets.entry(id).or_default();
        match value {
            Some(v) => secrets.insert(name.to_string(), v),
            None => secrets.remove(name),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::write(
            root.join("project.yaml"),
            "vars:\n  port: 5000\n  key:\n    secret: true\n",
        )
        .unwrap();
        fs::write(root.join("environments/local.yaml"), "").unwrap();
        let data = dir.path().join("data");
        (dir, root, data)
    }

    fn has_value(store: &Store, root: &Path, env: Option<&str>) -> bool {
        let infos = store.describe(root, env).unwrap();
        infos
            .iter()
            .find(|v| v.name == "key")
            .unwrap()
            .source
            .is_some()
    }

    #[test]
    fn a_typed_secret_is_never_written_to_disk() {
        let (_d, root, data) = setup();
        let store = Store::load(&data);
        store.set_environment(&root, Some("local".into())).unwrap();
        store
            .set_secret(&root, Some("local"), "key", Some("hunter2".into()))
            .unwrap();
        store.set_environment(&root, Some("local".into())).unwrap();
        assert!(
            !fs::read_to_string(data.join("machine.json"))
                .unwrap()
                .contains("hunter2")
        );
        assert!(!has_value(&Store::load(&data), &root, Some("local")));
    }

    #[test]
    fn a_typed_secret_belongs_to_one_environment() {
        let (_d, root, data) = setup();
        let store = Store::load(&data);
        store
            .set_secret(&root, Some("local"), "key", Some("x".into()))
            .unwrap();
        assert!(has_value(&store, &root, Some("local")));
        assert!(!has_value(&store, &root, None));
    }

    #[test]
    fn only_secrets_can_be_typed() {
        let (_d, root, data) = setup();
        let store = Store::load(&data);
        assert!(
            store
                .set_secret(&root, None, "port", Some("1".into()))
                .is_err()
        );
    }

    #[test]
    fn the_selected_environment_survives_a_restart() {
        let (_d, root, data) = setup();
        Store::load(&data)
            .set_environment(&root, Some("local".into()))
            .unwrap();
        assert_eq!(
            Store::load(&data).environment(&root).as_deref(),
            Some("local")
        );
    }
}

//! The selected environment, and the values held for the session.
//!
//! The selected environment is persisted in the app's data folder. Typed secrets and values set
//! by scripts are only ever held in memory.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use fetchferret_core::{
    cookies::CookieJar,
    history::History,
    model::HttpRequest,
    network::{Network, NetworkSettings},
    oauth::TokenCache,
    runner::SystemEnv,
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
    /// Typed secrets and script-set values, by project and environment (None is Default).
    /// Never serialised.
    session: HashMap<(String, Option<String>), Arc<Mutex<Values>>>,
    /// Cookies, by project and environment. Memory only.
    jars: HashMap<(String, Option<String>), Arc<CookieJar>>,
    /// OAuth 2 tokens, by project and environment. Secrets, so memory only.
    tokens: HashMap<(String, Option<String>), Arc<TokenCache>>,
    /// Request history, by project. Memory only.
    histories: HashMap<String, Arc<History>>,
    /// Proxy, certificates. Saved on this machine, in `settings.json`.
    network: NetworkSettings,
    /// The proxy's password, which is a secret and so is never saved.
    proxy_password: Option<String>,
}

pub struct Store {
    file: PathBuf,
    settings_file: PathBuf,
    inner: Mutex<Inner>,
}

fn system_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub fn system() -> SystemEnv {
    Arc::new(system_env)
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
        let settings_file = dir.join("settings.json");
        let network = fs::read_to_string(&settings_file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self {
            file,
            settings_file,
            inner: Mutex::new(Inner {
                projects,
                network,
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

    pub fn network_settings(&self) -> NetworkSettings {
        self.inner.lock().unwrap().network.clone()
    }

    /// Saves the proxy and certificate settings, and returns anything wrong with them.
    pub fn set_network_settings(&self, settings: NetworkSettings) -> Result<Vec<String>, String> {
        let fail =
            |e: std::io::Error| format!("couldn't save to {}: {e}", self.settings_file.display());
        if let Some(dir) = self.settings_file.parent() {
            fs::create_dir_all(dir).map_err(fail)?;
        }
        let text = serde_json::to_string_pretty(&settings).expect("plain data serialises");
        let tmp = self.settings_file.with_extension("json.tmp");
        fs::write(&tmp, text).map_err(fail)?;
        fs::rename(&tmp, &self.settings_file).map_err(fail)?;
        let problems = settings.problems();
        self.inner.lock().unwrap().network = settings;
        Ok(problems)
    }

    pub fn set_proxy_password(&self, password: Option<String>) {
        self.inner.lock().unwrap().proxy_password = password.filter(|p| !p.is_empty());
    }

    pub fn has_proxy_password(&self) -> bool {
        self.inner.lock().unwrap().proxy_password.is_some()
    }

    pub fn jar(&self, root: &Path, environment: Option<&str>) -> Arc<CookieJar> {
        let mut inner = self.inner.lock().unwrap();
        let id = (key(root), environment.map(String::from));
        inner.jars.entry(id).or_default().clone()
    }

    pub fn tokens(&self, root: &Path, environment: Option<&str>) -> Arc<TokenCache> {
        let mut inner = self.inner.lock().unwrap();
        let id = (key(root), environment.map(String::from));
        inner.tokens.entry(id).or_default().clone()
    }

    pub fn history(&self, root: &Path) -> Arc<History> {
        let mut inner = self.inner.lock().unwrap();
        inner.histories.entry(key(root)).or_default().clone()
    }

    /// The network settings for a request in this environment, with its cookie jar.
    pub fn network(&self, root: &Path, environment: Option<&str>) -> Arc<Network> {
        let jar = self.jar(root, environment);
        let tokens = self.tokens(root, environment);
        let inner = self.inner.lock().unwrap();
        Arc::new(Network {
            settings: inner.network.clone(),
            proxy_password: inner.proxy_password.clone(),
            jar: Some(jar),
            tokens,
            browser: Some(Arc::new(|address: &str| {
                webbrowser::open(address).map_err(|e| e.to_string())
            })),
        })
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

    /// The values held for an environment. Scripts change them while a request is running.
    pub fn session(&self, root: &Path, environment: Option<&str>) -> Arc<Mutex<Values>> {
        let mut inner = self.inner.lock().unwrap();
        let id = (key(root), environment.map(String::from));
        inner.session.entry(id).or_default().clone()
    }

    fn values(&self, root: &Path, environment: Option<&str>) -> Values {
        self.session(root, environment).lock().unwrap().clone()
    }

    /// Whether any script that runs before the request is sent might set variables.
    pub fn has_pre_scripts(
        &self,
        root: &Path,
        path: Option<&str>,
        request: &HttpRequest,
    ) -> Result<bool, String> {
        if !request.scripts.pre.trim().is_empty() {
            return Ok(true);
        }
        let context = Context::load(root, path, None, &system_env)?;
        Ok(context
            .scope_scripts()
            .iter()
            .any(|(_, scripts)| !scripts.pre.trim().is_empty()))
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

    /// The request as it would be sent, for writing as a curl command. Without `reveal`, a
    /// secret is left as the name of its variable, so that the command can read it from the
    /// environment instead.
    pub fn prepare_for_curl(
        &self,
        root: &Path,
        path: Option<&str>,
        request: &HttpRequest,
        reveal: bool,
    ) -> Result<HttpRequest, String> {
        let env = self.environment(root);
        let (real, named) = Context::load(root, path, env.as_deref(), &system_env)?
            .prepare_with_names(&self.values(root, env.as_deref()), request)?;
        Ok(if reveal { real } else { named })
    }

    /// Substitutes variables in some text, such as a WebSocket message about to be sent.
    pub fn expand(&self, root: &Path, text: &str) -> Result<String, String> {
        let env = self.environment(root);
        Context::load(root, None, env.as_deref(), &system_env)?
            .expand_text(&self.values(root, env.as_deref()), text)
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
        let session = self.session(root, environment);
        let mut values = session.lock().unwrap();
        match value {
            Some(v) => values.typed.insert(name.to_string(), v),
            None => values.typed.remove(name),
        };
        Ok(())
    }

    /// Forgets a value that a script set, so the variable goes back to its normal sources.
    pub fn clear_script_value(&self, root: &Path, environment: Option<&str>, name: &str) {
        self.session(root, environment)
            .lock()
            .unwrap()
            .script
            .remove(name);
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

//! `import` support: scripts can import other files from the project's `scripts/` folder, and
//! nothing else.

use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use rquickjs::{
    Ctx, Error, Module, Result,
    loader::{ImportAttributes, Loader, Resolver},
};

const MAX_MODULE_SIZE: u64 = 1024 * 1024;

/// The project-relative name of an import, or `None` if it isn't allowed.
///
/// `base` is the importing module, and `base_is_file` says whether it was loaded from the
/// project's `scripts/` folder. Only those can use relative imports: the scripts written in
/// request files have no folder to be relative to.
pub fn normalise(base: &str, base_is_file: bool, name: &str) -> Option<String> {
    if name.contains('\\') {
        return None;
    }
    let mut parts: Vec<&str> = vec![];
    if name.starts_with("./") || name.starts_with("../") {
        if !base_is_file {
            return None;
        }
        parts.extend(base.split('/'));
        parts.pop();
    }
    for part in name.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    (parts.len() > 1 && parts[0] == "scripts").then(|| parts.join("/"))
}

/// The resolver and the loader are separate objects that share what has been resolved.
#[derive(Clone)]
pub struct ProjectModules {
    pub root: PathBuf,
    resolved: Arc<Mutex<HashSet<String>>>,
}

impl ProjectModules {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            resolved: Arc::default(),
        }
    }
}

impl Resolver for ProjectModules {
    fn resolve<'js>(
        &mut self,
        _: &Ctx<'js>,
        base: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> Result<String> {
        let is_file = self.resolved.lock().unwrap().contains(base);
        let resolved = normalise(base, is_file, name)
            .ok_or_else(|| Error::new_resolving_message(base, name, MESSAGE))?;
        self.resolved.lock().unwrap().insert(resolved.clone());
        Ok(resolved)
    }
}

const MESSAGE: &str = "scripts can only import files from the project's scripts/ folder, \
    for example: import { sign } from \"scripts/signing.js\"";

impl Loader for ProjectModules {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> Result<Module<'js>> {
        let missing = |why: &str| Error::new_loading_message(name, why);
        let scripts = self.root.join("scripts");
        let file = fs::canonicalize(self.root.join(name)).map_err(|_| missing("no such file"))?;
        // A symlink inside scripts/ mustn't be a way out of it.
        let scripts = fs::canonicalize(scripts).map_err(|_| missing("no such file"))?;
        if !file.starts_with(&scripts) || !file.is_file() {
            return Err(missing(MESSAGE));
        }
        let size = fs::metadata(&file)
            .map_err(|_| missing("unreadable"))?
            .len();
        if size > MAX_MODULE_SIZE {
            return Err(missing("the file is larger than 1 MB"));
        }
        let source = fs::read_to_string(&file).map_err(|_| missing("it isn't valid UTF-8 text"))?;
        Module::declare(ctx.clone(), name, source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_the_project_root_are_accepted() {
        assert_eq!(
            normalise("pre", false, "scripts/sign.js").as_deref(),
            Some("scripts/sign.js")
        );
        assert_eq!(
            normalise("request pre", false, "scripts/auth/sign.js").as_deref(),
            Some("scripts/auth/sign.js")
        );
    }

    #[test]
    fn relative_names_work_between_files_in_scripts() {
        assert_eq!(
            normalise("scripts/auth/login.js", true, "./sign.js").as_deref(),
            Some("scripts/auth/sign.js")
        );
        assert_eq!(
            normalise("scripts/auth/login.js", true, "../util.js").as_deref(),
            Some("scripts/util.js")
        );
    }

    #[test]
    fn nothing_outside_scripts_can_be_imported() {
        assert_eq!(normalise("pre", false, "../secrets.js"), None);
        assert_eq!(normalise("pre", false, "./x.js"), None);
        assert_eq!(normalise("pre", false, "project.yaml"), None);
        assert_eq!(normalise("pre", false, "scripts"), None);
        assert_eq!(normalise("pre", false, "scripts/../project.yaml"), None);
        assert_eq!(normalise("scripts/a.js", true, "../.env"), None);
        assert_eq!(normalise("scripts/a.js", true, "../../x.js"), None);
        assert_eq!(normalise("pre", false, "scripts\\sign.js"), None);
        assert_eq!(normalise("pre", false, "lodash"), None);
    }
}

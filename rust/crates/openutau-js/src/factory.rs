//! Port of `OpenUtau.Core/Js/JsPhonemizerFactory.cs`.

use std::path::{Path, PathBuf};

use openutau_core::api::{register_factories, unregister_where, PhonemizerFactory};
use openutau_core::util::path_manager::PathManager;

use crate::package::{entrypoints, installed_entrypoints, is_valid_package_name, InstalledEntrypoint};
use crate::phonemizer::{entry, JsPhonemizer};
use crate::sandbox::JsSandboxError;

pub const LOADER_NAME: &str = "JsPhonemizer";
const ID_PREFIX: &str = "js:";

/// Creates [`JsPhonemizer`]s for an oudep entry point with loader [`LOADER_NAME`].
#[derive(Clone, Debug)]
pub struct JsPhonemizerFactory {
    pub package_id: String,
    pub package_path: PathBuf,
    /// Relative to the package folder, with forward slashes.
    pub entrypoint_path: String,
    pub name: String,
    pub tag: String,
    pub author: Option<String>,
    pub language: Option<String>,
}

impl JsPhonemizerFactory {
    pub fn id(&self) -> String {
        format!("{ID_PREFIX}{}/{}", self.package_id, self.entrypoint_path)
    }

    pub fn create(&self) -> JsPhonemizer {
        JsPhonemizer::new(entry(self.id(), &self.package_path, &self.entrypoint_path))
    }

    /// Evaluates the entry point once to read its exported info.
    pub fn load(ep: &InstalledEntrypoint) -> anyhow::Result<Self> {
        let mut factory = JsPhonemizerFactory {
            package_id: ep.package_id.clone(),
            package_path: ep.package_path.clone(),
            entrypoint_path: ep.path.replace('\\', "/"),
            name: String::new(),
            tag: String::new(),
            author: None,
            language: None,
        };
        let info = factory.create().read_info()?;
        factory.name = info.name;
        factory.tag = info.tag;
        factory.author = info.author;
        factory.language = info.language;
        Ok(factory)
    }

    pub fn to_phonemizer_factory(&self) -> PhonemizerFactory {
        let author = self.author.clone().unwrap_or_default();
        let language = self.language.clone().unwrap_or_default();
        let factory = self.clone();
        PhonemizerFactory::new(&self.id(), &self.name, &self.tag, &author, &language, move || {
            Box::new(factory.create())
        })
    }
}

/// Registers the JavaScript phonemizers of all installed packages, replacing the ones registered before.
pub fn register_all() {
    register_installed_in(&PathManager::inst().dependency_path());
}

pub fn register_installed_in(dependency_path: &Path) {
    unregister_where(|f| f.id.starts_with(ID_PREFIX));
    for ep in installed_entrypoints(dependency_path) {
        if ep.loader != LOADER_NAME {
            continue;
        }
        match JsPhonemizerFactory::load(&ep) {
            Ok(factory) => {
                let factory = factory.to_phonemizer_factory();
                log::info!("Loaded JavaScript phonemizer {factory} from {}", factory.id);
                register_factories([factory]);
            }
            // The script's own error, e.g. a syntax error.
            Err(e) if e.is::<JsSandboxError>() => log::error!("Failed to load JavaScript phonemizer: {e}"),
            Err(e) => log::error!(
                "Failed to load JavaScript phonemizer {} in package {}: {e:#}",
                ep.path,
                ep.package_id
            ),
        }
    }
}

const TEMPLATE_FILES: [(&str, &str); 4] = [
    ("oudep.yaml", include_str!("../../../../OpenUtau.Core/Js/Template/oudep.yaml")),
    ("main.js", include_str!("../../../../OpenUtau.Core/Js/Template/main.js")),
    ("openutau.d.ts", include_str!("../../../../OpenUtau.Core/Js/Template/openutau.d.ts")),
    ("jsconfig.json", include_str!("../../../../OpenUtau.Core/Js/Template/jsconfig.json")),
];

/// Creates a package with a starter JavaScript phonemizer in the Dependencies folder. Returns the package folder.
pub fn create_package(id: &str) -> anyhow::Result<PathBuf> {
    create_package_in(&PathManager::inst().dependency_path(), id)
}

pub fn create_package_in(dependency_path: &Path, id: &str) -> anyhow::Result<PathBuf> {
    if id.trim().is_empty() || !is_valid_package_name(id) {
        anyhow::bail!("Invalid package id: \"{id}\"");
    }
    let dir = dependency_path.join(id);
    if dir.exists() {
        anyhow::bail!("Package {id} already exists: {}", dir.display());
    }
    std::fs::create_dir_all(&dir)?;
    // E.g. "MY JA VCV" for "my_ja_vcv".
    let tag = id.to_uppercase().replace('_', " ");
    for (file, text) in TEMPLATE_FILES {
        std::fs::write(dir.join(file), text.replace("{{id}}", id).replace("{{tag}}", &tag))?;
    }
    Ok(dir)
}

/// The single JavaScript entry point of the package in `dir`, as the C# tests look it up.
pub fn load_package(dir: &Path) -> anyhow::Result<JsPhonemizerFactory> {
    let ep = entrypoints(dir)
        .into_iter()
        .find(|ep| ep.loader == LOADER_NAME)
        .ok_or_else(|| anyhow::anyhow!("No {LOADER_NAME} entry point in {}", dir.display()))?;
    JsPhonemizerFactory::load(&ep)
}

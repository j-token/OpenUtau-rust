//! The parts of `OpenUtau.Core/PackageManager.cs` that find the entry points of installed oudep packages.

use std::path::{Path, PathBuf};

use serde_yaml::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledEntrypoint {
    pub package_id: String,
    pub package_path: PathBuf,
    /// E.g. "JsPhonemizer".
    pub loader: String,
    /// Relative to the package folder.
    pub path: String,
}

/// `PackageManager.GetInstalledEntrypoints` for the packages in `dependency_path`.
pub fn installed_entrypoints(dependency_path: &Path) -> Vec<InstalledEntrypoint> {
    let Ok(entries) = std::fs::read_dir(dependency_path) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    dirs.iter().flat_map(|dir| entrypoints(dir)).collect()
}

/// `PackageManager.GetEntrypoints`: reads the entry points of the package extracted in `dir`.
pub fn entrypoints(dir: &Path) -> Vec<InstalledEntrypoint> {
    let metadata = match read_metadata(dir) {
        Ok(metadata) => metadata,
        Err(e) => {
            log::error!("Failed to read oudep.yaml in {}: {e}", dir.display());
            return Vec::new();
        }
    };
    let scalar = |value: Option<&Value>| match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    };
    let mut package_id = scalar(metadata.get("id"));
    if package_id.is_empty() {
        package_id = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    }
    let entry = |loader: String, path: String| InstalledEntrypoint {
        package_id: package_id.clone(),
        package_path: dir.to_path_buf(),
        loader,
        path,
    };

    let declared = metadata.get("entrypoints").and_then(Value::as_sequence).cloned().unwrap_or_default();
    let mut list = Vec::new();
    for ep in &declared {
        let loader = scalar(ep.get("loader"));
        let path = scalar(ep.get("path"));
        if loader.is_empty() || path.is_empty() {
            log::warn!("Skipping entrypoint in package {package_id} with empty loader or path");
            continue;
        }
        list.push(entry(loader, path));
    }
    let class = scalar(metadata.get("class"));
    if declared.is_empty() && !class.is_empty() {
        list.push(entry(class, String::new()));
    }
    list
}

fn read_metadata(dir: &Path) -> anyhow::Result<Value> {
    let text = std::fs::read_to_string(dir.join("oudep.yaml"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let value: Value = serde_yaml::from_str(text)?;
    Ok(if value.is_null() { Value::Mapping(Default::default()) } else { value })
}

/// `PackageManager.IsValidPackageName`.
pub fn is_valid_package_name(id: &str) -> bool {
    if id.contains("..") || crate::sandbox::is_path_rooted(id) {
        return false;
    }
    let is_invalid_char = |c: char| {
        if cfg!(windows) {
            (c as u32) < 32 || matches!(c, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\' | '/')
        } else {
            c == '\0' || c == '/'
        }
    };
    !id.chars().any(is_invalid_char)
}

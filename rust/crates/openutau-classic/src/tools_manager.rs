//! Discovery of external resamplers and wavtools (C# `ToolsManager`). The built-in tools and the
//! drivers that run these files belong to the render crate, which builds its registry from this list.

use std::path::{Path, PathBuf};

use crate::text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    /// .exe or .bat, run directly on Windows or through wine elsewhere.
    WindowsExecutable,
    /// .sh or extensionless file on macOS and Linux.
    UnixExecutable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalTool {
    pub file_path: PathBuf,
    /// The name shown and stored in projects: the path relative to the tools folder.
    pub name: String,
    pub kind: ToolKind,
}

/// Which kind of driver a file gets, or `None` if it is not a usable tool on this OS.
pub fn tool_kind(file_path: &Path, wine_path: &str) -> Option<ToolKind> {
    if !file_path.is_file() {
        return None;
    }
    let ext = text::extension(&file_path.to_string_lossy()).to_lowercase();
    if (cfg!(windows) || !wine_path.is_empty()) && (ext == ".exe" || ext == ".bat") {
        return Some(ToolKind::WindowsExecutable);
    }
    if !cfg!(windows) && (ext == ".sh" || ext.is_empty()) {
        return Some(ToolKind::UnixExecutable);
    }
    None
}

fn find_tools(base_path: &Path, wine_path: &str) -> std::io::Result<Vec<ExternalTool>> {
    std::fs::create_dir_all(base_path)?;
    let mut files = Vec::new();
    collect_files(base_path, &mut files)?;
    Ok(files
        .into_iter()
        .filter_map(|file_path| {
            let kind = tool_kind(&file_path, wine_path)?;
            let name = text::relative_path(base_path, &file_path);
            Some(ExternalTool { file_path, name, kind })
        })
        .collect())
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect_files(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// External resamplers under `base_path`. Files named like a built-in resampler are skipped,
/// since they would replace it. An error while searching yields an empty list, like the C#.
pub fn find_resamplers(base_path: &Path, wine_path: &str, builtin_names: &[&str]) -> Vec<ExternalTool> {
    match find_tools(base_path, wine_path) {
        Ok(tools) => tools
            .into_iter()
            .filter(|tool| {
                let conflict = builtin_names.contains(&tool.name.as_str());
                if conflict {
                    log::warn!("Skipped resampler {}: name conflict.", tool.file_path.display());
                }
                !conflict
            })
            .collect(),
        Err(e) => {
            log::error!("Failed to search resamplers. {e}");
            Vec::new()
        }
    }
}

pub fn find_wavtools(base_path: &Path, wine_path: &str) -> Vec<ExternalTool> {
    find_tools(base_path, wine_path).unwrap_or_else(|e| {
        log::error!("Failed to search resamplers. {e}");
        Vec::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_executables_recursively_and_skips_builtin_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub").join("moresampler.exe"), "").unwrap();
        std::fs::write(dir.path().join("worldline.exe"), "").unwrap();
        std::fs::write(dir.path().join("readme.txt"), "").unwrap();

        let tools = find_resamplers(dir.path(), "wine", &["worldline.exe"]);

        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        let expected = format!("sub{}moresampler.exe", std::path::MAIN_SEPARATOR);
        assert_eq!(names, vec![expected.as_str()]);
    }
}

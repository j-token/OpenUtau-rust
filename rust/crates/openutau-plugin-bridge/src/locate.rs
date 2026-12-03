use std::path::{Path, PathBuf};

const HOST_DLL: &str = "OpenUtau.PluginHost.dll";
const BUILTIN_DLL: &str = "OpenUtau.Plugin.Builtin.dll";
/// The host targets net10.0 and rolls forward to later majors.
const MIN_RUNTIME_MAJOR: u32 = 10;

fn dotnet_file_name() -> &'static str {
    if cfg!(windows) {
        "dotnet.exe"
    } else {
        "dotnet"
    }
}

/// Finds a `dotnet` muxer with a .NET 10+ runtime: PATH, DOTNET_ROOT, then the default install folders.
/// Checking the runtime folder matters because an older dotnet earlier on PATH cannot run the host.
pub fn find_dotnet() -> Option<PathBuf> {
    dotnet_candidates().into_iter().find(|path| path.is_file() && has_supported_runtime(path))
}

fn dotnet_candidates() -> Vec<PathBuf> {
    let file_name = dotnet_file_name();
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    for var in ["DOTNET_ROOT", "DOTNET_ROOT_X64", "DOTNET_ROOT_ARM64"] {
        if let Some(root) = std::env::var_os(var) {
            dirs.push(PathBuf::from(root));
        }
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(var) {
                dirs.push(PathBuf::from(dir).join("dotnet"));
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Microsoft").join("dotnet"));
        }
    } else {
        for dir in ["/usr/local/share/dotnet", "/usr/share/dotnet", "/usr/lib/dotnet", "/usr/lib64/dotnet", "/opt/dotnet"] {
            dirs.push(PathBuf::from(dir));
        }
    }
    if let Some(home) = home {
        dirs.push(home.join(".dotnet"));
        dirs.push(home.join(".dotnet10"));
    }
    dirs.into_iter().map(|dir| dir.join(file_name)).collect()
}

pub fn has_supported_runtime(dotnet: &Path) -> bool {
    let Some(root) = dotnet.canonicalize().ok().and_then(|p| p.parent().map(Path::to_path_buf)) else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(root.join("shared").join("Microsoft.NETCore.App")) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let major = name.to_string_lossy().split('.').next().and_then(|m| m.parse::<u32>().ok());
        major.is_some_and(|major| major >= MIN_RUNTIME_MAJOR)
    })
}

/// Finds `OpenUtau.PluginHost.dll`: shipped next to the app (or in its `PluginHost` folder),
/// else the development build output under `rust/dotnet`.
pub fn find_host() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        candidates.push(exe_dir.join("PluginHost").join(HOST_DLL));
        candidates.push(exe_dir.join(HOST_DLL));
    }
    let project = dev_host_project_dir();
    for configuration in ["Release", "Debug"] {
        candidates.push(project.join("bin").join(configuration).join("net10.0").join(HOST_DLL));
    }
    candidates.into_iter().find(|path| path.is_file())
}

pub fn dev_host_project_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("dotnet").join("OpenUtau.PluginHost")
}

/// Whether the plugins folder holds any DLL the host would try to load, using the same
/// folder walk as the C# app, so the host is only started when there is something to load.
pub fn has_plugin_dlls(plugins_dir: &Path) -> bool {
    fn search(dir: &Path) -> bool {
        if dir.join("plugin.txt").is_file() {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        let mut subdirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                subdirs.push(path);
                continue;
            }
            let is_dll = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dll"));
            if is_dll && path.file_name().is_some_and(|name| name != BUILTIN_DLL) {
                return true;
            }
        }
        subdirs.iter().any(|dir| search(dir))
    }
    search(plugins_dir)
}

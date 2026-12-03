//! Port of `DawServerFinder.cs`: discovery files, stale-advertisement cleanup and the version
//! verdict (API.md §4, §11).

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::json::{self, null_as_empty};
use crate::messages::{DawApiVersion, DawError};

/// Discovery file contents.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DawServerInfo {
    #[serde(default)]
    pub port: i32,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub name: String,
    #[serde(rename = "apiVersion", default, deserialize_with = "null_as_empty")]
    pub api_version: String,
}

/// A discovered plugin instance: its advertisement plus the version verdict.
#[derive(Clone, Debug)]
pub struct DawServer {
    pub file_path: PathBuf,
    pub info: DawServerInfo,
    /// The default version when `apiVersion` was missing or unreadable.
    pub version: DawApiVersion,
    /// False when `apiVersion` is unreadable or its major differs (§4.2).
    pub is_compatible: bool,
}

impl DawServer {
    pub fn new(file_path: PathBuf, info: DawServerInfo) -> Self {
        let parsed = DawApiVersion::try_parse(&info.api_version);
        DawServer {
            file_path,
            version: parsed.unwrap_or_default(),
            is_compatible: parsed.is_some_and(|v| v.is_compatible_with(DawApiVersion::CURRENT)),
            info,
        }
    }

    pub fn port(&self) -> i32 {
        self.info.port
    }

    pub fn name(&self) -> String {
        if !self.info.name.trim().is_empty() {
            return self.info.name.clone();
        }
        self.file_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

impl std::fmt::Display for DawServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (port {}, api {})", self.name(), self.port(), self.info.api_version)
    }
}

/// Finds plugin servers through the discovery directory. The directory is injectable so tests
/// never touch the real per-user temp path.
///
/// Trust boundary (§11): `%TEMP%` is already private on Windows. On Unix a shared `TMPDIR` would
/// let another user plant an advertisement for a port they listen on, so the directory is
/// tightened to owner-only before scanning or publishing, and refused if that fails.
#[derive(Clone, Debug)]
pub struct DawServerFinder {
    pub directory: PathBuf,
}

impl DawServerFinder {
    /// `%TEMP%/OpenUtau/PluginServers`, the protocol path.
    pub fn default_directory() -> PathBuf {
        std::env::temp_dir().join("OpenUtau").join("PluginServers")
    }

    pub fn new(directory: impl Into<PathBuf>) -> Self {
        DawServerFinder { directory: directory.into() }
    }

    /// Reads every advertisement. With `remove_stale`, files whose port no longer answers are
    /// deleted, which is how the directory recovers from a DAW crash.
    pub fn scan(&self, remove_stale: bool) -> Vec<DawServer> {
        let mut servers = Vec::new();
        if !self.directory.is_dir() || !self.ensure_owner_private_directory() {
            return servers;
        }
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(e) => {
                log::warn!("DAW: cannot list discovery directory '{}': {e}", self.directory.display());
                return servers;
            }
        };
        for path in entries.filter_map(Result::ok).map(|e| e.path()) {
            if !path.is_file() || !has_json_extension(&path) {
                continue;
            }
            let info = match read_server_info(&path) {
                Ok(Some(info)) if (1..=65535).contains(&info.port) => info,
                Ok(_) => {
                    log::warn!("DAW: discovery file '{}' has no usable port, skipped.", path.display());
                    continue;
                }
                Err(e) => {
                    // A half-written file is normal while a plugin is starting.
                    log::warn!("DAW: unreadable discovery file '{}', skipped. {e}", path.display());
                    continue;
                }
            };
            if !is_port_alive(info.port as u16) {
                log::info!("DAW: discovery file '{}' is stale (port {} is free).", path.display(), info.port);
                if remove_stale {
                    try_delete(&path);
                }
                continue;
            }
            servers.push(DawServer::new(path, info));
        }
        servers
    }

    /// Writes an advertisement. Real plugins publish their own; this serves tests and
    /// conformance tooling that play the plugin side.
    pub fn publish(&self, name: &str, port: i32, api_version: &str) -> Result<PathBuf, DawError> {
        fs::create_dir_all(&self.directory)?;
        if !self.ensure_owner_private_directory() {
            return Err(DawError::InvalidOperation(format!(
                "Discovery directory '{}' is not user-private; refusing to publish.",
                self.directory.display()
            )));
        }
        let path = self.directory.join(format!("{name}.json"));
        let info = DawServerInfo { port, name: name.to_string(), api_version: api_version.to_string() };
        // `File.WriteAllText` with `Encoding.UTF8` writes a byte order mark.
        let mut contents = b"\xEF\xBB\xBF".to_vec();
        contents.extend_from_slice(json::to_string(&info).as_bytes());
        fs::write(&path, contents)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(path)
    }

    pub fn remove(&self, path: &Path) {
        try_delete(path);
    }

    #[cfg(windows)]
    fn ensure_owner_private_directory(&self) -> bool {
        true
    }

    /// Tightens the directory to mode 0700. False when it is shared and not ours: its contents
    /// were not placed by this user, so neither scanning nor publishing may trust them.
    #[cfg(not(windows))]
    fn ensure_owner_private_directory(&self) -> bool {
        use std::os::unix::fs::PermissionsExt;
        let tighten = || -> std::io::Result<()> {
            let mode = fs::metadata(&self.directory)?.permissions().mode();
            if mode & 0o077 != 0 {
                fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        };
        match tighten() {
            Ok(()) => true,
            Err(e) => {
                log::warn!(
                    "DAW: discovery directory '{}' is not user-private and could not be tightened; \
                     refusing to touch it (§11). {e}",
                    self.directory.display()
                );
                false
            }
        }
    }
}

impl Default for DawServerFinder {
    fn default() -> Self {
        DawServerFinder::new(DawServerFinder::default_directory())
    }
}

/// `Directory.GetFiles(dir, "*.json")`, which is case-insensitive on Windows only.
fn has_json_extension(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if cfg!(windows) {
        extension.eq_ignore_ascii_case("json")
    } else {
        extension == "json"
    }
}

/// `Ok(None)` is a file holding the JSON literal `null`.
fn read_server_info(path: &Path) -> Result<Option<DawServerInfo>, Box<dyn std::error::Error>> {
    let bytes = fs::read(path)?;
    let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).into_owned();
    Ok(serde_json::from_str(&text)?)
}

/// §4.1 liveness probe: if this process can bind the port, nothing is listening on it.
///
/// The reference client sets `ExclusiveAddressUse` so Windows cannot grant the bind through
/// SO_REUSEADDR; std never sets SO_REUSEADDR on Windows, and on Unix it does not allow binding
/// a port another socket listens on, so a plain bind gives the same answer.
pub fn is_port_alive(port: u16) -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err()
}

fn try_delete(path: &Path) {
    if let Err(e) = fs::remove_file(path) {
        log::warn!("DAW: could not delete discovery file '{}'. {e}", path.display());
    }
}

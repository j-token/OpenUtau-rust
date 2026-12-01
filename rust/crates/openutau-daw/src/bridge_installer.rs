//! Port of `DawBridgeInstaller.cs`: detects and installs the reference bridge plugin (VST3/CLAP)
//! from its GitHub release.
//!
//! Installation downloads the release zip for this OS, locates the bundle inside it and copies
//! it into a folder the DAW scans. On Windows the system-wide folder needs elevation (UAC); when
//! that is declined the per-user folder, which every mainstream host also scans, is used. On
//! macOS and Linux the bundles live in the user's home and no elevation exists.
//!
//! Zip layout as produced by the plugin's CI (release 1.0.0): Windows packs
//! `CLAP/Release/OpenUtau Bridge.clap` (file) and `VST3/OpenUtau Bridge.vst3/...` (bundle);
//! macOS packs both as bundle folders; Linux packs `OpenUtau Bridge.clap` (file) and the VST3
//! folder. Zip extraction drops Unix modes, so installed bundles get executable bits back.

use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::messages::DawError;

pub const REPO_URL: &str = "https://github.com/KakaruHayate/openutau-vst-bridge";
pub const RELEASES_URL: &str = "https://github.com/KakaruHayate/openutau-vst-bridge/releases/latest";
pub const MANUAL_URL: &str = "https://github.com/KakaruHayate/openutau-vst-bridge/blob/main/MANUAL.md";
pub const MANUAL_ZH_URL: &str = "https://github.com/KakaruHayate/openutau-vst-bridge/blob/main/MANUAL.zh-CN.md";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DawBridgeFormat {
    Vst3,
    Clap,
}

/// Where the bundle ended up and how it got there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DawBridgeInstallResult {
    pub target_directory: PathBuf,
    /// The bundle went into the system-wide folder through elevation.
    pub elevated: bool,
    /// Elevation was declined or failed and the per-user folder was used instead.
    pub fell_back: bool,
    /// `None` when elevation succeeded or was never attempted; `"declined"` when the user
    /// cancelled the UAC prompt, otherwise the elevation failure's message.
    pub elevation_error: Option<String>,
}

/// The current release for this OS through GitHub's permanent latest-release asset redirect.
pub fn download_url() -> String {
    let asset = if cfg!(windows) {
        "plugins-windows-latest.zip"
    } else if cfg!(target_os = "macos") {
        "plugins-macos-latest.zip"
    } else {
        "plugins-ubuntu-latest.zip"
    };
    format!("{RELEASES_URL}/download/{asset}")
}

pub fn bundle_name(format: DawBridgeFormat) -> &'static str {
    match format {
        DawBridgeFormat::Vst3 => "OpenUtau Bridge.vst3",
        DawBridgeFormat::Clap => "OpenUtau Bridge.clap",
    }
}

fn env_path(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_default()
}

fn home_dir() -> PathBuf {
    env_path(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
}

fn user_plugin_root() -> PathBuf {
    if cfg!(windows) {
        env_path("LOCALAPPDATA").join("Programs").join("Common")
    } else if cfg!(target_os = "macos") {
        home_dir().join("Library").join("Audio").join("Plug-Ins")
    } else {
        home_dir()
    }
}

/// Candidate install roots, system-wide first. They may not exist yet; installation creates them.
pub fn install_roots(format: DawBridgeFormat) -> Vec<PathBuf> {
    let leaf = match format {
        DawBridgeFormat::Vst3 => "VST3",
        DawBridgeFormat::Clap => "CLAP",
    };
    if cfg!(windows) {
        return vec![env_path("ProgramFiles").join("Common Files").join(leaf), user_plugin_root().join(leaf)];
    }
    if cfg!(target_os = "macos") {
        return vec![user_plugin_root().join(leaf)];
    }
    let hidden = match format {
        DawBridgeFormat::Vst3 => ".vst3",
        DawBridgeFormat::Clap => ".clap",
    };
    vec![user_plugin_root().join(hidden)]
}

/// The installed bundle, probing both the file and the directory form.
pub fn find_installed(format: DawBridgeFormat) -> Option<PathBuf> {
    install_roots(format).into_iter().map(|root| root.join(bundle_name(format))).find(|path| path.exists())
}

/// Downloads the release zip and extracts it into a fresh temp folder, whose root is returned.
/// `progress` receives 0-100 while the size is known.
///
/// The work directory is unique per call: two OpenUtau processes installing at once must not
/// delete each other's download.
pub fn fetch_package(progress: Option<&dyn Fn(i32)>) -> Result<PathBuf, DawError> {
    let work_dir = std::env::temp_dir()
        .join("OpenUtau")
        .join("BridgeInstall")
        .join(uuid::Uuid::new_v4().simple().to_string());
    fs::create_dir_all(&work_dir)?;
    let zip_path = work_dir.join("plugins.zip");

    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5 * 60)))
        .tls_config(ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build())
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut response = agent
        .get(download_url())
        .header("User-Agent", "OpenUtau")
        .call()
        .map_err(|e| DawError::Other(e.to_string()))?;
    let total = response.body().content_length();
    let mut body = response.body_mut().as_reader();
    let mut file = fs::File::create(&zip_path)?;
    let mut buffer = vec![0u8; 81920];
    let mut read_bytes: u64 = 0;
    let mut last_percent = -1;
    loop {
        let read = body.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
        read_bytes += read as u64;
        if let (Some(report), Some(total)) = (progress, total.filter(|t| *t > 0)) {
            let percent = (100 * read_bytes / total) as i32;
            if percent != last_percent {
                last_percent = percent;
                report(percent);
            }
        }
    }
    drop(file);

    if let Some(report) = progress {
        report(100);
    }
    let extract_dir = work_dir.join("extracted");
    extract_zip(&zip_path, &extract_dir)?;
    Ok(extract_dir)
}

fn extract_zip(zip_path: &Path, extract_dir: &Path) -> Result<(), DawError> {
    let mut archive = zip::ZipArchive::new(fs::File::open(zip_path)?).map_err(|e| DawError::Other(e.to_string()))?;
    fs::create_dir_all(extract_dir)?;
    archive.extract(extract_dir).map_err(|e| DawError::Other(e.to_string()))
}

/// Finds the bundle anywhere under the extracted root, breadth first like .NET's recursive
/// enumeration (CI zips nest bundles differently per OS).
pub fn locate_bundle(extracted_root: &Path, format: DawBridgeFormat) -> Option<PathBuf> {
    let name = bundle_name(format);
    let mut queue = VecDeque::from([extracted_root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for path in entries.filter_map(Result::ok).map(|e| e.path()) {
            let is_dir = path.is_dir();
            let name_matches = path.file_name().is_some_and(|n| n == name);
            // A .vst3 bundle is a directory, and on Windows its inner dll shares the name, so
            // only directories count. A .clap is a file on Windows/Linux, a bundle on macOS.
            let is_bundle = name_matches && (is_dir || format == DawBridgeFormat::Clap);
            if is_bundle {
                return Some(path);
            }
            if is_dir {
                queue.push_back(path);
            }
        }
    }
    None
}

/// Installs a located bundle. Windows tries the system-wide folder through UAC and falls back
/// to the per-user folder; macOS and Linux copy into the user's plugin folder.
pub fn install(format: DawBridgeFormat, bundle_path: &Path) -> Result<DawBridgeInstallResult, DawError> {
    let roots = install_roots(format);
    if cfg!(windows) {
        return match elevation::copy_with_elevation(format, bundle_path, &roots[0]) {
            Ok(target) => Ok(DawBridgeInstallResult { target_directory: target, elevated: true, ..Default::default() }),
            Err(failure) => {
                let elevation_error = match failure {
                    ElevationFailure::Declined => {
                        log::warn!("DAW bridge: elevation for {format:?} declined; falling back to per-user folder.");
                        "declined".to_string()
                    }
                    ElevationFailure::Failed(message) => {
                        log::warn!("DAW bridge: elevation for {format:?} failed; falling back to per-user folder. {message}");
                        message
                    }
                };
                Ok(DawBridgeInstallResult {
                    target_directory: copy_plain(format, bundle_path, &roots[1])?,
                    fell_back: true,
                    elevation_error: Some(elevation_error),
                    ..Default::default()
                })
            }
        };
    }
    let target_directory = copy_plain(format, bundle_path, &roots[0])?;
    fix_unix_modes(format, &target_directory);
    Ok(DawBridgeInstallResult { target_directory, ..Default::default() })
}

#[derive(Debug)]
enum ElevationFailure {
    /// ERROR_CANCELLED (1223): the user dismissed the UAC prompt.
    Declined,
    Failed(String),
}

/// Copies into `root` (created if needed), replacing any previous bundle. Returns the root.
pub(crate) fn copy_plain(format: DawBridgeFormat, bundle_path: &Path, root: &Path) -> Result<PathBuf, DawError> {
    fs::create_dir_all(root)?;
    let target_path = root.join(bundle_name(format));
    if bundle_path.is_dir() {
        if target_path.is_dir() {
            fs::remove_dir_all(&target_path)?;
        }
        fs::create_dir_all(&target_path)?;
        for entry in fs::read_dir(bundle_path)? {
            copy_entry(&entry?.path(), &target_path)?;
        }
    } else {
        fs::copy(bundle_path, &target_path)?;
    }
    Ok(root.to_path_buf())
}

fn copy_entry(source: &Path, dest_dir: &Path) -> std::io::Result<()> {
    let dest = dest_dir.join(source.file_name().unwrap_or_default());
    if source.is_dir() {
        fs::create_dir_all(&dest)?;
        for child in fs::read_dir(source)? {
            copy_entry(&child?.path(), &dest)?;
        }
        return Ok(());
    }
    fs::copy(source, &dest).map(|_| ())
}

/// Re-applies 0755 so hosts can load the bundle: the bundle root, its contents and binaries.
#[cfg(unix)]
fn fix_unix_modes(format: DawBridgeFormat, root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fn set_755_recursive(path: &Path) -> std::io::Result<()> {
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        if path.is_dir() {
            for entry in fs::read_dir(path)? {
                set_755_recursive(&entry?.path())?;
            }
        }
        Ok(())
    }
    let bundle = root.join(bundle_name(format));
    if !bundle.exists() {
        return;
    }
    if let Err(e) = set_755_recursive(&bundle) {
        log::warn!("DAW bridge: failed to apply executable bits after install. {e}");
    }
}

#[cfg(not(unix))]
fn fix_unix_modes(_format: DawBridgeFormat, _root: &Path) {}

#[cfg(windows)]
mod elevation {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    use super::{bundle_name, DawBridgeFormat, ElevationFailure};

    fn wide(text: &str) -> Vec<u16> {
        std::ffi::OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect()
    }

    /// robocopy does the copy so one UAC prompt covers one short-lived process; its exit codes
    /// 0-7 are successes.
    pub(super) fn copy_with_elevation(
        format: DawBridgeFormat,
        bundle_path: &Path,
        system_root: &Path,
    ) -> Result<PathBuf, ElevationFailure> {
        let name = bundle_name(format);
        let target_path = system_root.join(name);
        let arguments = match format {
            DawBridgeFormat::Vst3 => {
                format!("\"{}\" \"{}\" /E /NFL /NDL /NJH /NJS /NP", bundle_path.display(), target_path.display())
            }
            DawBridgeFormat::Clap => format!(
                "\"{}\" \"{}\" \"{name}\" /NFL /NDL /NJH /NJS /NP",
                bundle_path.parent().unwrap_or(Path::new("")).display(),
                system_root.display()
            ),
        };
        let verb = wide("runas");
        let file = wide("robocopy.exe");
        let parameters = wide(&arguments);
        // SAFETY: the struct is zero-initialised as the API documents, every pointer refers to
        // a NUL-terminated buffer that outlives the call, and the process handle is closed once.
        unsafe {
            let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOCLOSEPROCESS;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.lpParameters = parameters.as_ptr();
            info.nShow = SW_HIDE;
            if ShellExecuteExW(&mut info) == 0 {
                let error = GetLastError();
                if error == ERROR_CANCELLED {
                    return Err(ElevationFailure::Declined);
                }
                return Err(ElevationFailure::Failed(std::io::Error::from_raw_os_error(error as i32).to_string()));
            }
            if info.hProcess.is_null() {
                return Err(ElevationFailure::Failed("robocopy did not start.".into()));
            }
            WaitForSingleObject(info.hProcess, INFINITE);
            let mut exit_code: u32 = 0;
            let got_exit_code = GetExitCodeProcess(info.hProcess, &mut exit_code) != 0;
            CloseHandle(info.hProcess);
            if !got_exit_code {
                return Err(ElevationFailure::Failed(std::io::Error::last_os_error().to_string()));
            }
            let exit_code = exit_code as i32;
            if !(0..=7).contains(&exit_code) {
                return Err(ElevationFailure::Failed(format!("robocopy exited with {exit_code}.")));
            }
        }
        Ok(system_root.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copying_a_bundle_directory_replaces_the_previous_install() {
        let source = tempfile::tempdir().unwrap();
        let bundle = source.path().join("OpenUtau Bridge.vst3");
        fs::create_dir_all(bundle.join("Contents")).unwrap();
        fs::write(bundle.join("Contents").join("plugin.dll"), b"new").unwrap();
        let target = tempfile::tempdir().unwrap();
        let root = target.path().join("VST3");
        fs::create_dir_all(root.join("OpenUtau Bridge.vst3")).unwrap();
        fs::write(root.join("OpenUtau Bridge.vst3").join("stale.dll"), b"old").unwrap();

        let installed = copy_plain(DawBridgeFormat::Vst3, &bundle, &root).unwrap();

        assert_eq!(installed, root);
        assert_eq!(fs::read(root.join("OpenUtau Bridge.vst3").join("Contents").join("plugin.dll")).unwrap(), b"new");
        assert!(!root.join("OpenUtau Bridge.vst3").join("stale.dll").exists());
    }

    #[test]
    fn copying_a_bundle_file_overwrites_the_previous_install() {
        let source = tempfile::tempdir().unwrap();
        let bundle = source.path().join("OpenUtau Bridge.clap");
        fs::write(&bundle, b"new").unwrap();
        let target = tempfile::tempdir().unwrap();
        let root = target.path().join("CLAP");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("OpenUtau Bridge.clap"), b"old").unwrap();

        copy_plain(DawBridgeFormat::Clap, &bundle, &root).unwrap();

        assert_eq!(fs::read(root.join("OpenUtau Bridge.clap")).unwrap(), b"new");
    }
}

#[cfg(not(windows))]
mod elevation {
    use std::path::{Path, PathBuf};

    use super::{DawBridgeFormat, ElevationFailure};

    pub(super) fn copy_with_elevation(
        _format: DawBridgeFormat,
        _bundle_path: &Path,
        _system_root: &Path,
    ) -> Result<PathBuf, ElevationFailure> {
        Err(ElevationFailure::Failed("Elevation exists only on Windows.".into()))
    }
}

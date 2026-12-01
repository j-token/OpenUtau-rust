//! `DawBridgeInstaller` paths that need no network and no elevation. `fetch_package` and the
//! UAC copy are deliberately never run here.

use std::fs;

use openutau_daw::bridge_installer::{
    bundle_name, download_url, install_roots, locate_bundle, DawBridgeFormat, MANUAL_URL, MANUAL_ZH_URL, RELEASES_URL,
};

#[test]
fn urls_point_at_the_reference_plugin_repository() {
    assert_eq!(RELEASES_URL, "https://github.com/KakaruHayate/openutau-vst-bridge/releases/latest");
    assert_eq!(MANUAL_URL, "https://github.com/KakaruHayate/openutau-vst-bridge/blob/main/MANUAL.md");
    assert_eq!(MANUAL_ZH_URL, "https://github.com/KakaruHayate/openutau-vst-bridge/blob/main/MANUAL.zh-CN.md");
}

#[cfg(windows)]
#[test]
fn download_url_is_the_windows_release_asset() {
    assert_eq!(
        download_url(),
        "https://github.com/KakaruHayate/openutau-vst-bridge/releases/latest/download/plugins-windows-latest.zip"
    );
}

#[test]
fn bundle_names_match_the_plugin_build() {
    assert_eq!(bundle_name(DawBridgeFormat::Vst3), "OpenUtau Bridge.vst3");
    assert_eq!(bundle_name(DawBridgeFormat::Clap), "OpenUtau Bridge.clap");
}

#[cfg(windows)]
#[test]
fn windows_tries_the_system_folder_before_the_per_user_one() {
    let program_files = std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap());
    let local_app_data = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());

    assert_eq!(
        install_roots(DawBridgeFormat::Vst3),
        [program_files.join("Common Files").join("VST3"), local_app_data.join("Programs").join("Common").join("VST3")]
    );
    assert_eq!(
        install_roots(DawBridgeFormat::Clap),
        [program_files.join("Common Files").join("CLAP"), local_app_data.join("Programs").join("Common").join("CLAP")]
    );
}

#[test]
fn vst3_bundle_is_the_directory_not_the_dll_inside_it() {
    let root = tempfile::tempdir().unwrap();
    let bundle = root.path().join("VST3").join("OpenUtau Bridge.vst3");
    let inner = bundle.join("Contents").join("x86_64-win");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("OpenUtau Bridge.vst3"), b"dll").unwrap();

    assert_eq!(locate_bundle(root.path(), DawBridgeFormat::Vst3), Some(bundle));
}

#[test]
fn clap_bundle_may_be_a_nested_file() {
    let root = tempfile::tempdir().unwrap();
    let release = root.path().join("CLAP").join("Release");
    fs::create_dir_all(&release).unwrap();
    fs::write(release.join("OpenUtau Bridge.clap"), b"clap").unwrap();

    assert_eq!(locate_bundle(root.path(), DawBridgeFormat::Clap), Some(release.join("OpenUtau Bridge.clap")));
}

#[test]
fn shallower_match_wins_breadth_first() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("a").join("b").join("OpenUtau Bridge.clap")).unwrap();
    fs::create_dir_all(root.path().join("z")).unwrap();
    fs::write(root.path().join("z").join("OpenUtau Bridge.clap"), b"clap").unwrap();

    assert_eq!(
        locate_bundle(root.path(), DawBridgeFormat::Clap),
        Some(root.path().join("z").join("OpenUtau Bridge.clap"))
    );
}

#[test]
fn missing_bundle_is_none() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("empty")).unwrap();

    assert_eq!(locate_bundle(root.path(), DawBridgeFormat::Vst3), None);
}

//! `PhonemizerInstaller`: a dropped .dll is copied into the plugins folder after the user
//! confirms it.

use std::path::Path;

use anyhow::{Context as _, Result};
use gpui::{App, Window};
use openutau_core::util::path_manager::PathManager;
use openutau_doc::{DocSender, Notification};

use super::message_box::{self, MessageBoxButtons, MessageBoxResult};
use super::widgets::Look;

/// `PhonemizerInstaller.Install`: overwrites a plugin of the same name.
pub fn install(file: &Path, plugins: &Path, sender: &DocSender) -> Result<()> {
    let file_name = file.file_name().context("The file has no name")?;
    std::fs::create_dir_all(plugins)?;
    std::fs::copy(file, plugins.join(file_name)).with_context(|| format!("Failed to copy {}", file.display()))?;
    sender.post(Notification::SingersChanged);
    sender.post(Notification::ProgressBar { progress: 0.0, info: format!("Installed {}", file_name.to_string_lossy()) });
    Ok(())
}

/// The drop of a .dll on the main window: `dialogs.installdll` asks before installing.
pub fn confirm_and_install(owner: &Window, cx: &mut App, look: Look, file: std::path::PathBuf, sender: DocSender) {
    let text = format!("{}{}", look.get("dialogs.installdll.message"), file.display());
    let caption = look.get("dialogs.installdll.caption");
    let on_result = Box::new(move |result, _: &mut App| {
        if result != MessageBoxResult::Ok {
            return;
        }
        if let Err(e) = install(&file, &PathManager::inst().plugins_path(), &sender) {
            log::error!("Failed to install {}: {e:#}", file.display());
            sender.post(Notification::error_with(e.to_string(), &e));
        }
    });
    message_box::show(owner, cx, look, &text, caption, MessageBoxButtons::OkCancel, None, on_result);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dll_lands_in_the_plugins_folder_over_an_older_copy() {
        let source = tempfile::tempdir().unwrap();
        let plugins = tempfile::tempdir().unwrap();
        let dll = source.path().join("MyPhonemizer.dll");
        std::fs::write(&dll, b"new").unwrap();
        std::fs::write(plugins.path().join("MyPhonemizer.dll"), b"old").unwrap();
        let doc = openutau_doc::DocManager::new();

        install(&dll, plugins.path(), &doc.sender()).unwrap();

        assert_eq!(std::fs::read(plugins.path().join("MyPhonemizer.dll")).unwrap(), b"new");
    }
}

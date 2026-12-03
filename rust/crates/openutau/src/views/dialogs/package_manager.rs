//! `PackageManagerDialog` and `PackageManagerViewModel`: the oudep packages in the
//! Dependencies folder, which the dialog installs from files and uninstalls.
//!
//! The original also lists the packages of the online registry and downloads them; this port
//! reads no registry, so it lists the installed packages only.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use gpui::{div, prelude::*, px, App, Context, FocusHandle, KeyDownEvent, Window};
use openutau_core::util::path_manager::PathManager;
use openutau_doc::Notification;
use serde_yaml::Value;

use super::message_box::{self, MessageBoxButtons, MessageBoxResult};
use super::singers::Notify;
use super::widgets::{button, row_label, text_width, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE};
use super::{data_grid, DialogOptions, Placement};
use crate::theme::UiFont;

const SIZE: (f32, f32) = (900.0, 600.0);
const MARGIN: f32 = 10.0;
/// Measured on the original: the rows of its button column are 28 px tall.
const ROW_HEIGHT: f32 = 28.0;
const BUTTON_PADDING_X: f32 = 4.0;
const BUTTON_SPACING: f32 = 6.0;
const FOOTER_TOP: f32 = 8.0;
const STATUS_TOP: f32 = 4.0;
const FOOTER_SPACING: f32 = 10.0;
/// Measured on the original: its footer buttons sit 4 px inside the row, above and below.
const BUTTON_MARGIN_Y: f32 = 4.0;
const OUDEP_EXT: &str = "oudep";
const METADATA_FILE: &str = "oudep.yaml";

/// `FilePicker.OUDEP`.
const OUDEP_FILES: crate::file_dialog::FileType = crate::file_dialog::FileType { name: "OpenUtau dependency", extensions: &[OUDEP_EXT] };

#[derive(Clone, Debug, PartialEq, Eq)]
struct InstalledPackage {
    id: String,
    version: String,
}

/// `PackageManager.GetInstalledAsync`: the packages extracted in `dependency_path`. A folder
/// whose oudep.yaml can't be read is left out.
fn installed_packages(dependency_path: &Path) -> Vec<InstalledPackage> {
    let Ok(entries) = std::fs::read_dir(dependency_path) else {
        return Vec::new();
    };
    let mut packages: Vec<InstalledPackage> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|dir| dir.is_dir())
        .filter_map(|dir| match read_metadata(&dir.join(METADATA_FILE)) {
            Ok(metadata) => {
                let folder_name = dir.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let id = Some(scalar(&metadata, "id")).filter(|id| !id.is_empty()).unwrap_or(folder_name);
                Some(InstalledPackage { id, version: scalar(&metadata, "version") })
            }
            Err(e) => {
                log::error!("Failed to read oudep.yaml in {} {e:#}", dir.display());
                None
            }
        })
        .collect();
    packages.sort_by_key(|package| package.id.to_lowercase());
    packages
}

fn read_metadata(path: &Path) -> anyhow::Result<Value> {
    parse_metadata(&std::fs::read_to_string(path)?)
}

fn parse_metadata(text: &str) -> anyhow::Result<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value = serde_yaml::from_str(text)?;
    Ok(if value.is_null() { Value::Mapping(Default::default()) } else { value })
}

fn scalar(metadata: &Value, key: &str) -> String {
    match metadata.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        _ => String::new(),
    }
}

/// `PackageManager.IsValidRelativePath`.
fn is_valid_relative_path(path: &str) -> bool {
    !path.is_empty() && !path.contains("..") && !Path::new(path).has_root() && !path.contains(':') && !path.chars().any(|c| (c as u32) < 32 || c == '|' || c == '"' || c == '<' || c == '>')
}

/// `PackageManager.InstallFromFileAsync`: checks the archive's oudep.yaml, then replaces the
/// package's folder with the archive's files. Returns the package id.
fn install_from_file(archive_path: &Path, dependency_path: &Path) -> anyhow::Result<String> {
    let mut archive = zip::ZipArchive::new(File::open(archive_path)?)?;
    let metadata = {
        let mut entry = archive.by_name(METADATA_FILE).map_err(|_| anyhow::anyhow!("Missing oudep.yaml"))?;
        let mut text = String::new();
        io::Read::read_to_string(&mut entry, &mut text)?;
        parse_metadata(&text)?
    };
    let id = Some(scalar(&metadata, "id")).filter(|id| !id.is_empty()).unwrap_or_else(|| scalar(&metadata, "name"));
    if id.is_empty() || !openutau_js::is_valid_package_name(&id) {
        anyhow::bail!("Invalid package id");
    }
    let entrypoints = metadata.get("entrypoints").and_then(Value::as_sequence).cloned().unwrap_or_default();
    if entrypoints.is_empty() && scalar(&metadata, "class").is_empty() {
        anyhow::bail!("Missing entrypoints and @class in oudep.yaml");
    }
    for entrypoint in &entrypoints {
        let path = scalar(entrypoint, "path");
        if scalar(entrypoint, "loader").is_empty() {
            anyhow::bail!("Entrypoint is missing 'loader' field: {path}");
        }
        if !is_valid_relative_path(&path) {
            anyhow::bail!("Invalid entrypoint path: {path}");
        }
    }

    let base_path = dependency_path.join(&id);
    if base_path.exists() {
        if let Err(e) = std::fs::remove_dir_all(&base_path) {
            log::error!("Failed to remove old dependency folder {} {e}", base_path.display());
        }
    }
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().to_string();
        if entry.is_dir() || !is_valid_relative_path(&name) {
            continue;
        }
        let Some(relative) = entry.enclosed_name() else {
            continue;
        };
        let file_path = base_path.join(relative);
        if let Some(dir) = file_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        io::copy(&mut entry, &mut File::create(&file_path)?)?;
    }
    Ok(id)
}

/// The `.oudep` branch of `MainWindow.OnDrop`: asks, then installs the dropped package.
pub fn confirm_and_install(owner: &Window, cx: &mut App, look: Look, file: PathBuf, sender: openutau_doc::DocSender) {
    let text = format!("{}{}", look.get("dialogs.installdependency.message"), file.display());
    let caption = look.get("dialogs.installdependency.caption");
    let on_result = Box::new(move |result, _: &mut App| {
        if result != MessageBoxResult::Ok {
            return;
        }
        if let Err(e) = install(&file, &sender) {
            log::error!("Failed to install dependency {}: {e:#}", file.display());
            sender.post(Notification::error_with(format!("Failed to install dependency {}", file.display()), format!("{e:#}")));
        }
    });
    message_box::show(owner, cx, look, &text, caption, MessageBoxButtons::OkCancel, None, on_result);
}

/// `PackageManager.InstallFromFileAsync` with its notifications, into the Dependencies folder.
pub fn install(file: &Path, sender: &openutau_doc::DocSender) -> anyhow::Result<()> {
    sender.post(Notification::ProgressBar { progress: 0.0, info: "Installing dependency".to_string() });
    let id = install_from_file(file, &PathManager::inst().dependency_path())?;
    sender.post(Notification::ProgressBar { progress: 0.0, info: format!("Installed dependency \"{id}\"") });
    sender.post(Notification::PackagesChanged);
    Ok(())
}

/// `PackageManager.UninstallAsync`.
fn uninstall(id: &str, dependency_path: &Path) -> io::Result<()> {
    let base_path = dependency_path.join(id);
    if !base_path.is_dir() {
        return Ok(());
    }
    std::fs::remove_dir_all(base_path)
}

pub fn open(owner: &Window, cx: &mut App, look: Look, notify: Notify) {
    let options = DialogOptions { title: look.get("packages.caption"), size: SIZE, resizable: true, placement: Placement::CenterScreen };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let mut dialog = PackageManagerDialog {
            look,
            focus,
            dependency_path: PathManager::inst().dependency_path(),
            packages: Vec::new(),
            status: String::new(),
            notify,
        };
        dialog.refresh();
        dialog
    });
}

pub struct PackageManagerDialog {
    look: Look,
    focus: FocusHandle,
    dependency_path: PathBuf,
    packages: Vec<InstalledPackage>,
    status: String,
    notify: Notify,
}

impl PackageManagerDialog {
    /// `RefreshAsync` without the registry.
    fn refresh(&mut self) {
        self.packages = installed_packages(&self.dependency_path);
        self.status = self.look.get("packages.status.ready").to_string();
    }

    fn installed_display(&self, package: &InstalledPackage) -> String {
        if package.version.is_empty() {
            self.look.get("packages.unknownversion").to_string()
        } else {
            package.version.clone()
        }
    }

    /// `OnUninstallClick`: asks first.
    fn confirm_uninstall(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let look = self.look;
        let text = look.get("packages.confirm.uninstall.message").replace("{0}", &id);
        let entity = cx.entity().downgrade();
        let dialog = window.window_handle();
        let on_result: message_box::OnResult = Box::new(move |result, cx| {
            if result != MessageBoxResult::Yes {
                return;
            }
            let _ = dialog.update(cx, |_, window, cx| {
                let _ = entity.update(cx, |this, cx| this.uninstall(&id, window, cx));
            });
        });
        message_box::show(window, cx, look, &text, look.get("packages.confirm.uninstall.caption"), MessageBoxButtons::YesNo, None, on_result);
    }

    /// `UninstallAsync`.
    fn uninstall(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let result = uninstall(id, &self.dependency_path);
        (self.notify)(Notification::PackagesChanged, cx);
        match result {
            Ok(()) => {
                self.refresh();
                self.status = self.look.get("packages.status.uninstallfinished").to_string();
            }
            Err(e) => {
                log::warn!("Failed to uninstall dependency {id} {e}");
                self.status = self.look.get("packages.status.uninstallfailed").to_string();
                message_box::show_error(window, cx, self.look, &e.into(), "");
            }
        }
        cx.notify();
    }

    /// `OnInstallFromFile`.
    fn install_from_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = crate::file_dialog::open_file(window, self.look.get("menu.tools.dependency.install"), None, &OUDEP_FILES);
        let entity = cx.entity().downgrade();
        let dialog = window.window_handle();
        cx.spawn(async move |_, cx| {
            let Some(file) = picked.await else {
                return;
            };
            if file.extension().and_then(|e| e.to_str()) != Some(OUDEP_EXT) {
                return;
            }
            let _ = dialog.update(cx, |_, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    (this.notify)(Notification::ProgressBar { progress: 0.0, info: "Installing dependency".to_string() }, cx);
                    match install_from_file(&file, &this.dependency_path) {
                        Ok(id) => {
                            (this.notify)(Notification::ProgressBar { progress: 0.0, info: format!("Installed dependency \"{id}\"") }, cx);
                            (this.notify)(Notification::PackagesChanged, cx);
                            this.refresh();
                        }
                        Err(e) => {
                            log::error!("Failed to install {}: {e:#}", file.display());
                            message_box::show_error(window, cx, this.look, &e, "");
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// `OpenLocation`.
    fn open_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opened = std::fs::create_dir_all(&self.dependency_path)
            .and_then(|_| std::process::Command::new("explorer.exe").arg(&self.dependency_path).spawn().map(|_| ()));
        if let Err(e) = opened {
            message_box::show_error(window, cx, self.look, &e.into(), "");
        }
    }

    fn render_grid(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let headers = [
            look.get("packages.col.id"),
            look.get("packages.col.developer"),
            look.get("packages.col.version"),
            look.get("packages.col.installed"),
            look.get("packages.col.action"),
        ];
        let uninstall_label = look.get("packages.uninstall");
        let action_width = (text_width(window, uninstall_label, FONT_SIZE, look.family) + 2.0 * BUTTON_PADDING_X).ceil();
        let rows: Vec<Vec<String>> = self
            .packages
            .iter()
            .map(|package| vec![package.id.clone(), String::new(), String::new(), self.installed_display(package), String::new()])
            .collect();
        let mut widths = data_grid::auto_widths(window, &look, &headers, &rows);
        widths[4] = widths[4].max(action_width + BUTTON_SPACING);

        let hover = data_grid::hover_background(&look);
        let mut body = div().id("packages").flex_1().min_h_0().overflow_y_scroll().flex().flex_col();
        for (index, (package, texts)) in self.packages.iter().zip(rows).enumerate() {
            let mut row = div().id(("package", index)).flex_none().h(px(ROW_HEIGHT)).flex().hover(move |style| style.bg(hover));
            for (column, text) in texts.into_iter().enumerate().take(4) {
                row = row.child(data_grid::cell(text, widths[column], ROW_HEIGHT, &look));
            }
            let id = package.id.clone();
            let on_uninstall: ClickHandler = Box::new(cx.listener(move |this, _, window, cx| this.confirm_uninstall(id.clone(), window, cx)));
            row = row.child(
                div()
                    .flex_none()
                    .w(px(widths[4]))
                    .h_full()
                    .flex()
                    .items_center()
                    .child(button(format!("uninstall-{index}"), uninstall_label, true, &look, on_uninstall)),
            );
            body = body.child(row);
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_1()
            .border_color(data_grid::border_color(&look))
            .child(div().flex_none().bg(look.theme.palette.background_pointer_over).child(data_grid::header_row(&headers, &widths, &look)))
            .child(data_grid::header_separator(&look))
            .child(body)
    }
}

impl Render for PackageManagerDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let install: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.install_from_file(window, cx)));
        let location: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.open_location(window, cx)));
        let refresh: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.refresh();
            cx.notify();
        }));
        let footer = div()
            .flex_none()
            .mt(px(FOOTER_TOP))
            .flex()
            .justify_between()
            .child(div().mt(px(STATUS_TOP)).child(row_label(self.status.clone(), FONT_SIZE, theme.foreground, CONTROL_HEIGHT - STATUS_TOP)))
            .child(
                div()
                    .flex()
                    .py(px(BUTTON_MARGIN_Y))
                    .gap(px(FOOTER_SPACING))
                    .child(button("install-file", look.get("packages.installfromfile"), true, &look, install))
                    .child(button("open-location", look.get("packages.openinstalllocation"), true, &look, location))
                    .child(button("refresh", look.get("packages.refresh"), true, &look, refresh)),
            );
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, _| {
                if event.keystroke.key == "escape" {
                    super::close(window);
                }
            }))
            .size_full()
            .p(px(MARGIN))
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .child(self.render_grid(window, cx))
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn write_oudep(path: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn a_package_file_is_extracted_into_a_folder_named_by_its_id() {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("demo.oudep");
        write_oudep(&archive, &[("oudep.yaml", "id: demo\nversion: '1.2'\nentrypoints:\n- loader: JsPhonemizer\n  path: main.js\n"), ("main.js", "x")]);
        let dependencies = temp.path().join("Dependencies");

        let id = install_from_file(&archive, &dependencies).unwrap();

        assert_eq!(id, "demo");
        assert!(dependencies.join("demo").join("main.js").is_file());
        assert_eq!(installed_packages(&dependencies), vec![InstalledPackage { id: "demo".into(), version: "1.2".into() }]);
    }

    #[test]
    fn a_package_without_entry_points_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("bad.oudep");
        write_oudep(&archive, &[("oudep.yaml", "id: bad\n")]);

        let result = install_from_file(&archive, &temp.path().join("Dependencies"));

        assert!(result.is_err());
        assert!(!temp.path().join("Dependencies").join("bad").exists());
    }

    #[test]
    fn uninstalling_removes_the_package_folder() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("demo")).unwrap();

        uninstall("demo", temp.path()).unwrap();

        assert!(!temp.path().join("demo").exists());
    }

    #[test]
    fn parent_folders_are_not_valid_entry_paths() {
        assert!(!is_valid_relative_path("../x.js"));
        assert!(!is_valid_relative_path("C:/x.js"));
        assert!(is_valid_relative_path("lib/x.js"));
    }
}

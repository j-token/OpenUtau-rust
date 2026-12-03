//! `FilePicker.SaveFile`: a save dialog with a title and a file type. GPUI's own prompt takes
//! neither.

use std::future::Future;
use std::path::{Path, PathBuf};

use gpui::Window;
use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle};

pub struct FileType {
    pub name: &'static str,
    pub extensions: &'static [&'static str],
}

pub const PROJECT_FILES: FileType =
    FileType { name: "Project Files", extensions: &["ustx", "vsqx", "ust", "mid", "midi", "ufdata", "musicxml", "svp"] };
pub const USTX: FileType = FileType { name: "USTX", extensions: &["ustx"] };
pub const VSQX: FileType = FileType { name: "VSQX", extensions: &["vsqx"] };
pub const UST: FileType = FileType { name: "UST", extensions: &["ust"] };
pub const MIDI: FileType = FileType { name: "MIDI", extensions: &["mid", "midi"] };
pub const UFDATA: FileType = FileType { name: "UFDATA", extensions: &["ufdata"] };
pub const MUSICXML: FileType = FileType { name: "MUSICXML", extensions: &["musicxml"] };
pub const SVP: FileType = FileType { name: "SVP", extensions: &["svp"] };
pub const AUDIO_FILES: FileType = FileType { name: "Audio Files", extensions: &["wav", "mp3", "ogg", "opus", "flac", "m4a"] };
pub const DS: FileType = FileType { name: "DS", extensions: &["ds"] };
pub const WAV: FileType = FileType { name: "WAV", extensions: &["wav"] };
pub const ARCHIVE_FILES: FileType = FileType { name: "Archive File", extensions: &["zip", "rar", "uar", "vogeon", "oudep"] };
pub const EXE: FileType = FileType { name: "EXE", extensions: &["exe"] };
pub const EXPRESSION_GRAPH: FileType = FileType { name: "Expression Graph", extensions: &["ougraph"] };
/// Avalonia's `FilePickerFileTypes.ImageAll`.
pub const IMAGE_ALL: FileType = FileType { name: "All Images", extensions: &["png", "jpg", "jpeg", "gif", "bmp", "webp"] };

/// `FilePicker.OpenFile`: one existing file of `file_type`.
pub fn open_file(
    window: &Window,
    title: &str,
    directory: Option<&Path>,
    file_type: &FileType,
) -> impl Future<Output = Option<PathBuf>> + 'static {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(title).add_filter(file_type.name, file_type.extensions);
    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        dialog = dialog.set_parent(&Parent(handle));
    }
    if let Some(directory) = directory.filter(|d| d.is_dir()) {
        dialog = dialog.set_directory(directory);
    }
    async move { dialog.pick_file().await.map(|file| file.path().to_path_buf()) }
}

/// `FilePicker.OpenFiles`: several existing files, filtered by any one of `file_types`.
pub fn open_files(
    window: &Window,
    title: &str,
    directory: Option<&Path>,
    file_types: &[&FileType],
) -> impl Future<Output = Vec<PathBuf>> + 'static {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
    for file_type in file_types {
        dialog = dialog.add_filter(file_type.name, file_type.extensions);
    }
    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        dialog = dialog.set_parent(&Parent(handle));
    }
    if let Some(directory) = directory.filter(|d| d.is_dir()) {
        dialog = dialog.set_directory(directory);
    }
    async move { dialog.pick_files().await.unwrap_or_default().into_iter().map(|file| file.path().to_path_buf()).collect() }
}

/// Starts in `directory` when it exists, as `TryGetFolderFromPathAsync` falls back to the
/// platform default otherwise.
pub fn save_file(
    window: &Window,
    title: &str,
    directory: Option<&Path>,
    file_name: Option<&str>,
    file_type: &FileType,
) -> impl Future<Output = Option<PathBuf>> + 'static {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(title).add_filter(file_type.name, file_type.extensions);
    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        dialog = dialog.set_parent(&Parent(handle));
    }
    if let Some(directory) = directory.filter(|d| d.is_dir()) {
        dialog = dialog.set_directory(directory);
    }
    if let Some(file_name) = file_name {
        dialog = dialog.set_file_name(file_name);
    }
    async move { dialog.save_file().await.map(|file| file.path().to_path_buf()) }
}

/// The owner window of the dialog. GPUI 0.2.2 panics in `display_handle` on Windows, which
/// `set_parent` asks for, so only the window handle is taken from it.
struct Parent<'a>(WindowHandle<'a>);

impl HasWindowHandle for Parent<'_> {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        Ok(self.0)
    }
}

impl HasDisplayHandle for Parent<'_> {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

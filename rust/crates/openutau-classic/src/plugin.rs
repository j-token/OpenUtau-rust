//! Legacy UTAU plugins: plugin.txt discovery, running the executable on a temporary UST,
//! and turning the edited UST back into note replacements.
//!
//! The UST reading and writing lives in `openutau-formats` (which depends on this crate),
//! so it is reached through the [`PluginUstCodec`] seam.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use once_cell::sync::Lazy;
use openutau_core::ustx::{NoteId, PartId, UNote, UProject, UVoicePart};
use openutau_core::util::preferences;
use regex::Regex;

use crate::text;

/// What `PluginRunner` needs from a plugin; tests substitute stubs.
pub trait PluginRun {
    /// Encoding of the temporary UST, e.g. "shift_jis".
    fn encoding(&self) -> &str;
    fn run(&self, temp_file: &Path) -> Result<()>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    pub name: String,
    pub executable: PathBuf,
    pub all_notes: bool,
    pub use_shell: bool,
    pub encoding: String,
    pub shortcut: String,
}

impl Default for Plugin {
    fn default() -> Self {
        Plugin {
            name: String::new(),
            executable: PathBuf::new(),
            all_notes: false,
            use_shell: false,
            encoding: "shift_jis".into(),
            shortcut: String::new(),
        }
    }
}

impl std::fmt::Display for Plugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

impl PluginRun for Plugin {
    fn encoding(&self) -> &str {
        &self.encoding
    }

    /// Runs the executable with the UST path and waits for it. Outside Windows, .exe/.bat plugins
    /// run through wine when a wine path is set. `use_shell` has no separate launch path here:
    /// console plugins get their own console either way.
    fn run(&self, temp_file: &Path) -> Result<()> {
        if !self.executable.is_file() {
            bail!("Executable {} not found.", self.executable.display());
        }
        let wine_path = preferences::get().wine_path.clone();
        let ext = text::extension(&self.executable.to_string_lossy()).to_lowercase();
        let use_wine = !cfg!(windows) && !wine_path.is_empty() && (ext == ".exe" || ext == ".bat");
        let mut command = if use_wine {
            let mut c = Command::new(&wine_path);
            c.arg(&self.executable).env("LANG", "ja_JP.utf8");
            c
        } else {
            Command::new(&self.executable)
        };
        command.arg(temp_file).current_dir(text::dir_of(&self.executable));
        command.status().with_context(|| format!("Failed to start {}", self.executable.display()))?;
        Ok(())
    }
}

/// Finds every plugin.txt under `base_path`. Unreadable plugins are logged and skipped
/// (the C# lets the exception escape).
pub fn load_all(base_path: &Path) -> Vec<Plugin> {
    let _ = std::fs::create_dir_all(base_path);
    let mut files = Vec::new();
    find_plugin_txts(base_path, &mut files);
    files
        .iter()
        .filter_map(|file| match parse_plugin_txt(file, encoding_rs::SHIFT_JIS) {
            Ok(plugin) => Some(plugin),
            Err(e) => {
                log::error!("{e:#}");
                None
            }
        })
        .collect()
}

fn find_plugin_txts(dir: &Path, out: &mut Vec<PathBuf>) {
    out.extend(text::list_files(dir, |name| text::file_name_eq(name, "plugin.txt")));
    for sub in text::list_dirs(dir) {
        find_plugin_txts(&sub, out);
    }
}

pub fn parse_plugin_txt(file_path: &Path, encoding: &'static encoding_rs::Encoding) -> Result<Plugin> {
    static SHORTCUT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(.+)\(&([A-Za-z0-9])\)").unwrap());
    let content = text::read_text(file_path, encoding)?;
    let mut plugin = Plugin::default();
    for raw in text::lines(&content) {
        let line = raw.trim();
        let mut parts: Vec<&str> = line.split('=').collect();
        if parts.len() != 2 {
            parts = line.split(':').collect();
        }
        if parts.len() != 2 {
            continue;
        }
        let key = parts[0].to_lowercase();
        let value = parts[1];
        if key == "name" {
            match SHORTCUT.captures(value) {
                Some(caps) => {
                    plugin.shortcut = caps[2].to_string();
                    plugin.name = format!("{} ({})", &caps[1], plugin.shortcut);
                }
                None => plugin.name = value.to_string(),
            }
        } else if key == "execute" {
            let execute = value.strip_prefix(".\\").unwrap_or(value);
            plugin.executable = text::dir_of(file_path).join(execute);
        } else if key == "notes" && value == "all" {
            plugin.all_notes = true;
        } else if key == "shell" && value == "use" {
            plugin.use_shell = true;
        } else if key == "encoding" {
            plugin.encoding = value.to_string();
        }
    }
    if plugin.name.trim().is_empty() || plugin.executable.as_os_str().is_empty() {
        bail!("Failed to load {} using encoding {}", file_path.display(), encoding.name());
    }
    log::info!("Loaded plugin {} {}", plugin.name, plugin.executable.display());
    Ok(plugin)
}

/// The plugin side of the UST format (C# `Ust.WritePlugin` / `Ust.ParsePlugin`), implemented by `openutau-formats`.
pub trait PluginUstCodec {
    /// The notes written to the file, handed back to `parse_plugin`.
    type Sequence;

    fn write_plugin(&self, project: &UProject, part: &UVoicePart, first: NoteId, last: NoteId, file: &Path, encoding: &str) -> Result<Self::Sequence>;

    /// Returns the notes to remove and the notes to add.
    fn parse_plugin(
        &self,
        project: &UProject,
        part: &UVoicePart,
        first: NoteId,
        last: NoteId,
        sequence: Self::Sequence,
        file: &Path,
        encoding: &str,
    ) -> Result<(Vec<UNote>, Vec<UNote>)>;
}

pub struct ReplaceNoteEvent {
    pub part: PartId,
    pub to_remove: Vec<UNote>,
    pub to_add: Vec<UNote>,
}

pub struct PluginErrorEvent {
    pub message: String,
    pub error: anyhow::Error,
}

/// Runs a plugin on the notes from `first` to `last`. The caller applies `on_replace_note`
/// as one undo group ("command.batch.plugin") and shows `on_error`.
pub struct PluginRunner<'a, C: PluginUstCodec> {
    cache_path: PathBuf,
    codec: C,
    on_replace_note: Box<dyn Fn(ReplaceNoteEvent) + 'a>,
    on_error: Box<dyn Fn(PluginErrorEvent) + 'a>,
}

impl<'a, C: PluginUstCodec> PluginRunner<'a, C> {
    pub fn new(cache_path: impl Into<PathBuf>, codec: C, on_replace_note: impl Fn(ReplaceNoteEvent) + 'a, on_error: impl Fn(PluginErrorEvent) + 'a) -> Self {
        PluginRunner { cache_path: cache_path.into(), codec, on_replace_note: Box::new(on_replace_note), on_error: Box::new(on_error) }
    }

    pub fn execute(&self, project: &UProject, part: &UVoicePart, first: Option<NoteId>, last: Option<NoteId>, plugin: &dyn PluginRun) {
        let (Some(first), Some(last)) = (first, last) else {
            return;
        };
        match self.try_execute(project, part, first, last, plugin) {
            Ok(Some(event)) => (self.on_replace_note)(event),
            Ok(None) => {}
            Err(error) => (self.on_error)(PluginErrorEvent { message: "Failed to execute plugin".into(), error }),
        }
    }

    fn try_execute(&self, project: &UProject, part: &UVoicePart, first: NoteId, last: NoteId, plugin: &dyn PluginRun) -> Result<Option<ReplaceNoteEvent>> {
        let temp_file = self.cache_path.join("temp.tmp");
        let encoding = plugin.encoding().to_string();
        let sequence = self.codec.write_plugin(project, part, first, last, &temp_file, &encoding)?;
        // Comparing contents stands in for the C# MD5 comparison.
        let before = std::fs::read(&temp_file)?;
        plugin.run(&temp_file)?;
        let after = std::fs::read(&temp_file)?;
        if before == after {
            log::info!("Legacy plugin temp file has not changed.");
            return Ok(None);
        }
        log::info!("Legacy plugin temp file has changed.");
        let (to_remove, to_add) = self.codec.parse_plugin(project, part, first, last, sequence, &temp_file, &encoding)?;
        Ok(Some(ReplaceNoteEvent { part: part.id, to_remove, to_add }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct TextCodec;

    impl PluginUstCodec for TextCodec {
        type Sequence = usize;

        fn write_plugin(&self, _: &UProject, _: &UVoicePart, _: NoteId, _: NoteId, file: &Path, _: &str) -> Result<usize> {
            std::fs::write(file, "[#0000]\nLyric=a\n")?;
            Ok(1)
        }

        fn parse_plugin(&self, _: &UProject, _: &UVoicePart, _: NoteId, _: NoteId, sequence: usize, file: &Path, _: &str) -> Result<(Vec<UNote>, Vec<UNote>)> {
            let content = std::fs::read_to_string(file)?;
            if content.is_empty() {
                bail!("empty plugin output");
            }
            Ok((vec![UNote::default(); sequence], vec![UNote::default(); 2]))
        }
    }

    struct StubPlugin(&'static str);

    impl PluginRun for StubPlugin {
        fn encoding(&self) -> &str {
            "shift_jis"
        }
        fn run(&self, temp_file: &Path) -> Result<()> {
            if self.0 != "unchanged" {
                std::fs::write(temp_file, self.0)?;
            }
            Ok(())
        }
    }

    fn run(plugin: StubPlugin) -> (Option<usize>, Option<String>) {
        let dir = tempfile::tempdir().unwrap();
        let replaced = RefCell::new(None);
        let error = RefCell::new(None);
        PluginRunner::new(
            dir.path(),
            TextCodec,
            |e: ReplaceNoteEvent| *replaced.borrow_mut() = Some(e.to_add.len()),
            |e: PluginErrorEvent| *error.borrow_mut() = Some(e.message),
        )
        .execute(&UProject::default(), &UVoicePart::default(), Some(1), Some(2), &plugin);
        (replaced.into_inner(), error.into_inner())
    }

    #[test]
    fn unchanged_file_replaces_nothing() {
        assert_eq!(run(StubPlugin("unchanged")), (None, None));
    }

    #[test]
    fn changed_file_replaces_notes() {
        assert_eq!(run(StubPlugin("[#0000]\nLyric=b\n")), (Some(2), None));
    }

    #[test]
    fn unparsable_output_reports_an_error() {
        assert_eq!(run(StubPlugin("")), (None, Some("Failed to execute plugin".to_string())));
    }

    #[test]
    fn plugin_txt_reads_shortcut_and_relative_executable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plugin.txt");
        std::fs::write(&file, encoding_rs::SHIFT_JIS.encode("name=歌詞変換(&L)\r\nexecute=.\\run.exe\r\nnotes=all\r\n").0).unwrap();

        let plugin = parse_plugin_txt(&file, encoding_rs::SHIFT_JIS).unwrap();

        assert_eq!(plugin.name, "歌詞変換 (L)");
        assert_eq!(plugin.shortcut, "L");
        assert_eq!(plugin.executable, dir.path().join("run.exe"));
        assert!(plugin.all_notes);
        assert_eq!(plugin.encoding, "shift_jis");
    }
}

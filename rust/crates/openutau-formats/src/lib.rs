//! Import and export of UST, VSQx, MIDI, MusicXML, SVP and ufdata.
//!
//! Importers return projects in the state the C# importers leave them after `AfterLoad` and
//! `ValidateFull`, except that phonemizers have not run: callers resolve singers and phonemizers
//! and validate again, as they do after loading a `.ustx`.

pub mod commonnote;
pub mod formats;
pub mod midi;
pub mod musicxml;
pub mod svp;
pub mod ufdata;
pub mod ust;
mod ust_note;
pub mod vsqx;

use std::path::{Component, Path, PathBuf};

use openutau_core::ustx::{NoHooks, SingerRef, UPart, UProject, ValidateOptions};

/// Services of the running application that importers need.
pub trait ImportEnv {
    /// `SingerManager.GetSinger`: an installed singer by id or location.
    fn find_singer(&self, _id: &str) -> Option<SingerRef> {
        None
    }

    /// Opens a wave file to measure it, as `UWavePart.Load` does: `(duration_ms, channels)`.
    /// `Ok(None)` means the file can be read but is not measured here; an error marks the part missing.
    fn probe_wave(&self, path: &str) -> anyhow::Result<Option<(f64, i32)>> {
        if Path::new(path).is_file() {
            Ok(None)
        } else {
            anyhow::bail!("File not found: {path}")
        }
    }

    /// The C# importer shows these in an error notification.
    fn report_undefined_flags(&self, flags: &[String]) {
        log::warn!("Unable to import undefined flags within the project: {}", flags.join(", "));
    }
}

pub struct DefaultImportEnv;

impl ImportEnv for DefaultImportEnv {}

/// `UProject.AfterLoad` for the parts of the model this crate owns: expression tables and voice parts.
/// Like the original it measures parts with the time axis as last built, not the imported tempos.
pub fn after_load(project: &mut UProject) {
    for track in &mut project.tracks {
        track.rebuild_exp_table(&project.expressions);
    }
    let time_axis = project.time_axis.clone();
    for part in project.parts.iter_mut() {
        let track_no = part.track_no();
        let (UPart::Voice(voice), Some(track)) = (part, project.tracks.get(track_no)) else {
            continue;
        };
        voice.after_load(&track.exp_table, &time_axis);
    }
}

/// `UProject.ValidateFull` without phonemization, which the caller requests with real hooks.
pub fn validate(project: &mut UProject) {
    let options = ValidateOptions { skip_phonemizer: true, ..Default::default() };
    project.validate(&options, &mut NoHooks);
}

/// `Path.GetFullPath`: absolute and lexically normalized, whether or not the file exists.
pub(crate) fn full_path(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

#[cfg(test)]
pub(crate) fn test_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../OpenUtau.Test").join(relative)
}

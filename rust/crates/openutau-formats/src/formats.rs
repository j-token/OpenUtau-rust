//! `Format/Formats.cs`: project format detection, dispatch and track import.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use openutau_core::format::ustx;
use openutau_core::ustx::{UPart, UProject};

use openutau_classic::text::{decode, lines};

use crate::ImportEnv;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectFormat {
    Unknown,
    Vsq3,
    Vsq4,
    Ust,
    Ustx,
    Midi,
    Ufdata,
    Musicxml,
    Svp,
}

const UST_MATCH: &str = "[#SETTING]";
const USTX_MATCH_JSON: &str = "\"ustxVersion\":";
const USTX_MATCH_YAML: &str = "ustx_version:";
const MIDI_MATCH: &str = "MThd";
const UFDATA_MATCH: &str = "\"formatVersion\":";
const MUSICXML_MATCH: &str = "score-partwise";
const SVP_VERSION: &str = "\"version\":";
const SVP_DATA: &str = "\"database\":";
const SVP2_MATCH: &str = "\"mouthOpening\":";

/// The first ten lines read as UTF-8, joined by `\n`, as both detection and dispatch look at.
fn head(file: &Path) -> Result<String> {
    let bytes = std::fs::read(file).with_context(|| format!("Failed to open {}", file.display()))?;
    let text = decode(&bytes, encoding_rs::UTF_8);
    Ok(lines(&text).into_iter().take(10).collect::<Vec<_>>().join("\n"))
}

pub fn detect_format_of_head(contents: &str) -> ProjectFormat {
    if contents.contains(UST_MATCH) {
        ProjectFormat::Ust
    } else if contents.contains(USTX_MATCH_JSON) || contents.contains(USTX_MATCH_YAML) {
        ProjectFormat::Ustx
    } else if contents.contains(crate::vsqx::VSQ3_NAMESPACE) {
        ProjectFormat::Vsq3
    } else if contents.contains(crate::vsqx::VSQ4_NAMESPACE) {
        ProjectFormat::Vsq4
    } else if contents.contains(MIDI_MATCH) {
        ProjectFormat::Midi
    } else if contents.contains(UFDATA_MATCH) {
        ProjectFormat::Ufdata
    } else if contents.contains(MUSICXML_MATCH) {
        ProjectFormat::Musicxml
    } else if contents.contains(SVP2_MATCH) || contents.contains(SVP_VERSION) || contents.contains(SVP_DATA) {
        ProjectFormat::Svp
    } else {
        ProjectFormat::Unknown
    }
}

pub fn detect_project_format(file: &Path) -> Result<ProjectFormat> {
    Ok(detect_format_of_head(&head(file)?))
}

/// `Formats.ReadProject`: loads files into a new project; several files are only allowed for UST.
pub fn read_project(files: &[PathBuf], env: &dyn ImportEnv) -> Result<Option<UProject>> {
    let Some(first) = files.first() else {
        return Ok(None);
    };
    let contents = head(first)?;
    let project = match detect_format_of_head(&contents) {
        ProjectFormat::Ustx => ustx::load(first)?,
        ProjectFormat::Vsq3 | ProjectFormat::Vsq4 => crate::vsqx::load(first)?,
        ProjectFormat::Ust => crate::ust::load(files, env)?,
        ProjectFormat::Midi => crate::midi::load_project(first)?,
        ProjectFormat::Ufdata => crate::ufdata::load(first)?,
        ProjectFormat::Musicxml => crate::musicxml::load_project(first)?,
        ProjectFormat::Svp => crate::svp::load(first, contents.contains(SVP2_MATCH), env)?,
        ProjectFormat::Unknown => bail!("Unknown file format"),
    };
    Ok(Some(project))
}

/// `Formats.ReadProjects`: each file loaded on its own, for importing tracks.
pub fn read_projects(files: &[PathBuf], env: &dyn ImportEnv) -> Result<Vec<UProject>> {
    let mut projects = Vec::new();
    for file in files {
        if let Some(project) = read_project(std::slice::from_ref(file), env)? {
            projects.push(project);
        }
    }
    Ok(projects)
}

/// `Formats.RecoveryProject` before the load notification: points an autosave or backup at the
/// original file when it exists, otherwise leaves the project unsaved and without a path.
pub fn read_recovery_project(files: &[PathBuf], env: &dyn ImportEnv) -> Result<Option<UProject>> {
    let Some(mut project) = read_project(files, env)? else {
        return Ok(None);
    };
    let original = project.file_path.replace("-autosave.ustx", ".ustx").replace("-backup.ustx", ".ustx");
    if Path::new(&original).exists() {
        project.file_path = original;
    } else {
        project.file_path = String::new();
        project.saved = false;
    }
    Ok(Some(project))
}

/// `Formats.ImportTracks` before the load notification: appends the tracks and parts of the loaded
/// projects and optionally takes the tempo and time signatures of the first one.
pub fn import_tracks(project: &mut UProject, loaded_projects: Vec<UProject>, import_tempo: bool) {
    if loaded_projects.is_empty() {
        return;
    }
    let initial_tracks = project.tracks.len();
    let initial_parts = project.parts.len();
    let mut tempo_source = None;
    for loaded in loaded_projects {
        let track_count = project.tracks.len();
        for (abbr, descriptor) in &loaded.expressions {
            if !project.expressions.contains_key(abbr) {
                project.expressions.insert(abbr.clone(), descriptor.clone());
            }
        }
        for mut track in loaded.tracks {
            track.track_no = project.tracks.len();
            project.tracks.push(track);
        }
        for mut part in loaded.parts {
            part.set_track_no(part.track_no() + track_count);
            project.parts.push(part);
        }
        if tempo_source.is_none() {
            tempo_source = Some((loaded.time_signatures, loaded.tempos));
        }
    }
    if import_tempo {
        if let Some((time_signatures, tempos)) = tempo_source {
            project.time_signatures = time_signatures;
            project.tempos = tempos;
        }
    }
    for track in &mut project.tracks[initial_tracks..] {
        track.rebuild_exp_table(&project.expressions);
    }
    let time_axis = project.time_axis.clone();
    for part in &mut project.parts[initial_parts..] {
        let track_no = part.track_no();
        if let (UPart::Voice(voice), Some(track)) = (part, project.tracks.get(track_no)) {
            voice.after_load(&track.exp_table, &time_axis);
        }
    }
    crate::validate(project);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads_are_recognized_by_marker() {
        assert_eq!(detect_format_of_head("[#SETTING]\nTempo=120"), ProjectFormat::Ust);
        assert_eq!(detect_format_of_head("name: a\nustx_version: 0.6"), ProjectFormat::Ustx);
        assert_eq!(detect_format_of_head("MThd\0\0"), ProjectFormat::Midi);
        assert_eq!(detect_format_of_head("<score-partwise version=\"4.0\">"), ProjectFormat::Musicxml);
        assert_eq!(detect_format_of_head("{\"version\": 153"), ProjectFormat::Svp);
        assert_eq!(detect_format_of_head("{\"formatVersion\": 1"), ProjectFormat::Ufdata);
        assert_eq!(detect_format_of_head("hello"), ProjectFormat::Unknown);
    }

    #[test]
    fn test_files_are_detected() {
        let format = |f: &str| detect_project_format(&crate::test_file(f)).unwrap();

        assert_eq!(format("Files/Svp/instrumental.svp"), ProjectFormat::Svp);
        assert_eq!(format("Files/MusicXML/61a-Lyrics.musicxml"), ProjectFormat::Musicxml);
        assert_eq!(format("Usts/_dummy.ust"), ProjectFormat::Ust);
    }

    #[test]
    fn imported_tracks_are_appended_after_existing_ones() {
        let mut project = ustx::create();
        let mut loaded = ustx::create();
        loaded.parts.push(UPart::Voice(openutau_core::ustx::UVoicePart { track_no: 0, ..Default::default() }));
        loaded.tempos = vec![openutau_core::ustx::UTempo::new(0, 90.0)];

        import_tracks(&mut project, vec![loaded], true);

        assert_eq!(project.tracks.len(), 2);
        assert_eq!(project.parts[0].track_no(), 1);
        assert_eq!(project.tempos[0].bpm, 90.0);
    }
}

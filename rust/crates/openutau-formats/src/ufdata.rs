//! `Format/Ufdata.cs`: UtaFormatix data files.

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use openutau_core::format::ustx::add_default_expressions;
use openutau_core::ustx::{UPart, UProject, UTempo, UTimeSignature, UTrack, UVoicePart};
use serde::Deserialize;

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct UfNote {
    key: i32,
    tick_on: i32,
    tick_off: i32,
    lyric: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct UfTempo {
    tick_position: i32,
    bpm: f64,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct UfTimeSignature {
    measure_position: i32,
    numerator: i32,
    denominator: i32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UfTrack {
    name: Option<String>,
    notes: Option<Vec<UfNote>>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct UfProject {
    tracks: Option<Vec<UfTrack>>,
    time_signatures: Option<Vec<UfTimeSignature>>,
    tempos: Option<Vec<UfTempo>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UfFile {
    project: UfProject,
}

fn parse_part(track: &UfTrack, notes: &[UfNote], project: &UProject) -> UVoicePart {
    let mut part = UVoicePart { name: track.name.clone().unwrap_or_default(), position: 0, ..Default::default() };
    for uf_note in notes {
        let mut note = project.create_note_at(uf_note.key, uf_note.tick_on, uf_note.tick_off - uf_note.tick_on);
        note.lyric = uf_note.lyric.clone().unwrap_or_default();
        if note.lyric == "-" {
            note.lyric = "+~".into();
        }
        part.insert_note(note);
    }
    part.duration = notes.last().map(|n| n.tick_off).unwrap_or(0);
    part
}

pub fn load(file: &Path) -> Result<UProject> {
    let text = std::fs::read_to_string(file).with_context(|| format!("Failed to open {}", file.display()))?;
    load_from_str(&text, &file.to_string_lossy())
}

pub fn load_from_str(json: &str, file_path: &str) -> Result<UProject> {
    let mut project = UProject::default();
    add_default_expressions(&mut project);
    project.file_path = file_path.to_string();
    let uf_project = serde_json::from_str::<UfFile>(json.strip_prefix('\u{feff}').unwrap_or(json))?.project;

    let tempos = uf_project.tempos.ok_or_else(|| anyhow!("Missing tempos"))?;
    project.tempos = tempos.iter().map(|t| UTempo::new(t.tick_position, t.bpm)).collect();
    let signatures = uf_project.time_signatures.ok_or_else(|| anyhow!("Missing time signatures"))?;
    project.time_signatures = signatures.iter().map(|t| UTimeSignature::new(t.measure_position, t.numerator, t.denominator)).collect();
    let tracks = uf_project.tracks.ok_or_else(|| anyhow!("Missing tracks"))?;
    for uf_track in &tracks {
        let notes = uf_track.notes.as_deref().ok_or_else(|| anyhow!("Missing notes"))?;
        if notes.is_empty() {
            continue;
        }
        let mut part = parse_part(uf_track, notes, &project);
        let mut track = UTrack::new_for(&project.tracks);
        track.track_no = project.tracks.len();
        part.track_no = track.track_no;
        track.rebuild_exp_table(&project.expressions);
        part.after_load(&track.exp_table, &project.time_axis);
        project.tracks.push(track);
        project.parts.push(UPart::Voice(part));
    }
    crate::validate(&mut project);
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_with_notes_become_parts() {
        let json = r#"{"formatVersion":1,"project":{"name":"p","measurePrefix":0,
          "timeSignatures":[{"measurePosition":0,"numerator":4,"denominator":4}],
          "tempos":[{"tickPosition":0,"bpm":130.0}],
          "tracks":[{"name":"empty","notes":[]},{"name":"Lead","notes":[
            {"key":60,"tickOn":0,"tickOff":480,"lyric":"ra"},{"key":62,"tickOn":480,"tickOff":960,"lyric":"-"}]}]}}"#;

        let project = load_from_str(json, "a.ufdata").unwrap();

        assert_eq!(project.tempos, vec![UTempo::new(0, 130.0)]);
        assert_eq!(project.tracks.len(), 2);
        let part = project.parts[0].as_voice().unwrap();
        assert_eq!((part.name.as_str(), part.track_no), ("Lead", 1));
        let lyrics: Vec<&str> = part.notes.iter().map(|n| n.lyric.as_str()).collect();
        assert_eq!(lyrics, vec!["ra", "+~"]);
    }
}

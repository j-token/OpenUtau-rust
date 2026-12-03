//! `Format/Commonnote.cs`: the commonnote clipboard format (https://github.com/ExpressiveLabs/commonnote).
//! Clipboard access stays with the application.

use anyhow::Result;
use openutau_core::ustx::{UNote, UProject};
use openutau_core::util::note_presets;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct CommonnoteNote {
    start: i64,
    length: i64,
    label: Option<String>,
    pitch: i32,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct CommonnoteHeader {
    resolution: i64,
    origin: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct CommonnoteData {
    identifier: Option<String>,
    header: CommonnoteHeader,
    notes: Option<Vec<CommonnoteNote>>,
}

pub fn dumps(notes: &[UNote], project: &UProject) -> String {
    let data = CommonnoteData {
        identifier: Some("commonnote".into()),
        header: CommonnoteHeader { resolution: project.resolution() as i64, origin: Some("openutau".into()) },
        notes: Some(
            notes
                .iter()
                .map(|n| CommonnoteNote { start: n.position as i64, length: n.duration as i64, label: Some(n.lyric.clone()), pitch: n.tone })
                .collect(),
        ),
    };
    serde_json::to_string(&data).unwrap_or_default()
}

/// `None` when the text is not commonnote data.
pub fn loads(text: &str, project: &UProject) -> Result<Option<Vec<UNote>>> {
    let data: CommonnoteData = serde_json::from_str(text)?;
    if data.identifier.as_deref() != Some("commonnote") {
        log::error!("Clipboard is missing commonnote header");
        return Ok(None);
    }
    let project_resolution = project.resolution() as i64;
    let resolution = if data.header.resolution > 0 { data.header.resolution } else { project_resolution };
    let default_lyric = note_presets::current().default_lyric.clone();
    let notes = data
        .notes
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            let position = c.start * project_resolution / resolution;
            let duration = (c.start + c.length) * project_resolution / resolution - position;
            let mut note = project.create_note_at(c.pitch, position as i32, duration as i32);
            note.lyric = c.label.filter(|l| !l.is_empty()).unwrap_or_else(|| default_lyric.clone());
            note
        })
        .collect();
    Ok(Some(notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_round_trip_and_rescale() {
        let project = UProject::default();
        let notes = vec![UNote { lyric: "ka".into(), ..project.create_note_at(62, 240, 480) }];

        let text = dumps(&notes, &project);
        let loaded = loads(&text.replace("\"resolution\":480", "\"resolution\":960"), &project).unwrap().unwrap();

        assert_eq!(
            text,
            r#"{"identifier":"commonnote","header":{"resolution":480,"origin":"openutau"},"notes":[{"start":240,"length":480,"label":"ka","pitch":62}]}"#
        );
        assert_eq!((loaded[0].position, loaded[0].duration, loaded[0].tone, loaded[0].lyric.as_str()), (120, 240, 62, "ka"));
    }

    #[test]
    fn other_json_is_not_commonnote() {
        assert!(loads(r#"{"notes":[]}"#, &UProject::default()).unwrap().is_none());
    }
}

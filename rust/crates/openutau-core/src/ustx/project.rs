use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use super::{abbr, PartId, PitchPoint, UExpressionDescriptor, UNote, UPart, UTrack};
use crate::util::{note_presets, TimeAxis};

pub const RESOLUTION: i32 = 480;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UTempo {
    pub position: i32,
    pub bpm: f64,
}

impl UTempo {
    pub fn new(position: i32, bpm: f64) -> Self {
        UTempo { position, bpm }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UTimeSignature {
    pub bar_position: i32,
    pub beat_per_bar: i32,
    pub beat_unit: i32,
}

impl UTimeSignature {
    pub fn new(bar_position: i32, beat_per_bar: i32, beat_unit: i32) -> Self {
        UTimeSignature { bar_position, beat_per_bar, beat_unit }
    }
}

pub fn default_exp_selectors() -> Vec<String> {
    [abbr::DYN, abbr::PITD, abbr::CLR, abbr::ENG, abbr::VEL, abbr::VOL, abbr::ATK, abbr::DEC, abbr::GEN, abbr::BRE]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct ValidateOptions {
    pub skip_timing: bool,
    /// Only validate this part (and skip tracks) when set.
    pub part: Option<PartId>,
    pub skip_phonemizer: bool,
    pub skip_phoneme: bool,
}

/// Receives the work `Validate` hands to background services.
pub trait ValidateHooks {
    /// Called for each voice part needing phonemization, after notes are validated.
    fn request_phonemize(&mut self, project: &UProject, part_index: usize) -> Option<i64>;
}

static RENDER_SETTINGS_VALIDATOR: std::sync::OnceLock<fn(&mut UTrack)> = std::sync::OnceLock::new();

/// `URenderSettings.Validate` needs the renderer registry, which lives above this crate; the
/// application registers it once. Until then track validation leaves the settings alone.
pub fn set_render_settings_validator(validator: fn(&mut UTrack)) {
    let _ = RENDER_SETTINGS_VALIDATOR.set(validator);
}

pub fn validate_render_settings(track: &mut UTrack) {
    if let Some(validate) = RENDER_SETTINGS_VALIDATOR.get() {
        validate(track);
    }
    track.render_settings_validated = true;
}

pub struct NoHooks;

impl ValidateHooks for NoHooks {
    fn request_phonemize(&mut self, _project: &UProject, _part_index: usize) -> Option<i64> {
        None
    }
}

#[derive(Clone, Debug)]
pub struct UProject {
    pub name: String,
    pub comment: String,
    pub output_dir: String,
    pub cache_dir: String,
    pub ustx_version: String,
    pub expressions: IndexMap<String, UExpressionDescriptor>,
    pub exp_selectors: Vec<String>,
    pub exp_primary: i32,
    pub exp_secondary: i32,
    /// Expression graph library, kept verbatim until the graph module interprets it.
    pub expression_graphs: Option<serde_yaml::Value>,
    pub default_expression_graphs: Option<IndexMap<String, String>>,
    /// Music key, 0 = C ... 11 = B.
    pub key: i32,
    pub time_signatures: Vec<UTimeSignature>,
    pub tempos: Vec<UTempo>,
    pub tracks: Vec<UTrack>,
    pub parts: Vec<UPart>,

    pub file_path: String,
    pub saved: bool,
    pub time_axis: TimeAxis,
}

impl Default for UProject {
    fn default() -> Self {
        let mut project = UProject {
            name: "New Project".into(),
            comment: String::new(),
            output_dir: "Vocal".into(),
            cache_dir: "UCache".into(),
            ustx_version: String::new(),
            expressions: IndexMap::new(),
            exp_selectors: default_exp_selectors(),
            exp_primary: 0,
            exp_secondary: 1,
            expression_graphs: None,
            default_expression_graphs: None,
            key: 0,
            time_signatures: vec![UTimeSignature::new(0, 4, 4)],
            tempos: vec![UTempo::new(0, 120.0)],
            tracks: vec![UTrack::named("Track1")],
            parts: Vec::new(),
            file_path: String::new(),
            saved: false,
            time_axis: TimeAxis::default(),
        };
        project.build_time_axis();
        project
    }
}

impl UProject {
    pub fn resolution(&self) -> i32 {
        RESOLUTION
    }

    pub fn solo_track_exist(&self) -> bool {
        self.tracks.iter().any(|t| t.solo)
    }

    pub fn end_tick(&self) -> i32 {
        self.parts.iter().map(|p| p.end()).max().unwrap_or(0)
    }

    pub fn build_time_axis(&mut self) {
        let mut axis = TimeAxis::default();
        axis.build_segments(RESOLUTION, &self.time_signatures, &self.tempos);
        self.time_axis = axis;
    }

    pub fn register_expression(&mut self, descriptor: UExpressionDescriptor) {
        if !self.expressions.contains_key(&descriptor.abbr) {
            self.expressions.insert(descriptor.abbr.clone(), descriptor);
        }
    }

    /// Converts note expressions from `old_abbr` to `new_abbr` and drops the old descriptor.
    pub fn merge_expression(&mut self, old_abbr: &str, new_abbr: &str) {
        for part in self.parts.iter_mut().filter_map(UPart::as_voice_mut) {
            for note in &mut part.notes {
                let has_new_at = |index: Option<i32>, exps: &[super::UExpression]| {
                    exps.iter().any(|e| e.abbr == new_abbr && e.index == index)
                };
                let snapshot = note.phoneme_expressions.clone();
                note.phoneme_expressions.retain(|e| !(e.abbr == old_abbr && has_new_at(e.index, &snapshot)));
                for exp in note.phoneme_expressions.iter_mut().filter(|e| e.abbr == old_abbr) {
                    exp.abbr = new_abbr.to_string();
                }
            }
        }
        self.expressions.shift_remove(old_abbr);
    }

    pub fn create_note(&self) -> UNote {
        let presets = note_presets::current();
        let mut note = UNote::default();
        let start = presets.default_portamento.portamento_start as f32;
        let length = presets.default_portamento.portamento_length as f32;
        let shape = presets.default_pitch_shape();
        note.pitch.add_point(PitchPoint::new(start, 0.0, shape));
        note.pitch.add_point(PitchPoint::new(start + length, 0.0, shape));
        note
    }

    pub fn create_note_at(&self, tone: i32, position: i32, duration: i32) -> UNote {
        let mut note = self.create_note();
        note.tone = tone;
        note.position = position;
        note.duration = duration;
        note
    }

    pub fn part_index(&self, id: PartId) -> Option<usize> {
        self.parts.iter().position(|p| p.id() == id)
    }

    pub fn part(&self, id: PartId) -> Option<&UPart> {
        self.parts.iter().find(|p| p.id() == id)
    }

    pub fn part_mut(&mut self, id: PartId) -> Option<&mut UPart> {
        self.parts.iter_mut().find(|p| p.id() == id)
    }

    pub fn clone_as_template(&self) -> UProject {
        let mut project = UProject {
            ustx_version: self.ustx_version.clone(),
            expressions: IndexMap::new(),
            expression_graphs: self.expression_graphs.clone(),
            default_expression_graphs: self.default_expression_graphs.clone(),
            ..UProject::default()
        };
        for (k, v) in &self.expressions {
            project.expressions.insert(k.clone(), v.clone());
        }
        project
    }

    fn renumber_tracks(&mut self) {
        for (i, track) in self.tracks.iter_mut().enumerate() {
            track.track_no = i;
        }
    }

    /// Re-derives everything computed from the document, as `UProject.Validate` does.
    pub fn validate(&mut self, options: &ValidateOptions, hooks: &mut dyn ValidateHooks) {
        if !options.skip_timing {
            self.time_signatures.sort_by_key(|t| t.bar_position);
            self.tempos.sort_by_key(|t| t.position);
            self.build_time_axis();
        }
        self.renumber_tracks();
        if options.part.is_none() {
            for track in &mut self.tracks {
                if let Some(singer) = track.singer_ref.as_ref().filter(|s| s.found()) {
                    singer.ensure_loaded();
                }
                validate_render_settings(track);
                track.update_voice_colors(&self.expressions);
                track.rebuild_exp_table(&self.expressions);
            }
        }
        for part_index in 0..self.parts.len() {
            if options.part.is_some_and(|id| id != self.parts[part_index].id()) {
                continue;
            }
            let track_no = self.parts[part_index].track_no();
            if track_no >= self.tracks.len() {
                continue;
            }
            match &mut self.parts[part_index] {
                UPart::Wave(wave) => wave.update_duration(&self.time_axis),
                UPart::Voice(voice) => {
                    voice.validate_notes(&self.time_axis, &self.tracks[track_no]);
                    if !options.skip_phonemizer {
                        if let Some(timestamp) = hooks.request_phonemize(self, part_index) {
                            if let UPart::Voice(voice) = &mut self.parts[part_index] {
                                voice.notes_timestamp = timestamp;
                            }
                        }
                    }
                    if !options.skip_phoneme {
                        if let UPart::Voice(voice) = &mut self.parts[part_index] {
                            voice.validate_phonemes(&self.time_axis, &self.tracks[track_no]);
                        }
                    }
                }
            }
        }
    }

    pub fn validate_full(&mut self, hooks: &mut dyn ValidateHooks) {
        self.validate(&ValidateOptions::default(), hooks);
    }

    pub fn before_save(&mut self) {
        for track in &mut self.tracks {
            track.before_save();
        }
        for part in self.parts.iter_mut().filter_map(UPart::as_voice_mut) {
            part.before_save();
        }
    }
}

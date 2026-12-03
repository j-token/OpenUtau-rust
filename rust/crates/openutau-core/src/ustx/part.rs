use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{abbr, ExpressionTable, UCurve, UExpression, UExpressionType, UMaskedCurve, UNote, UPhoneme, UTrack};
use crate::util::TimeAxis;

/// Stable identity of a part, surviving clone / cut-paste / reload within a session.
pub type PartId = u64;

pub fn next_part_id() -> PartId {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn new_part_name() -> String {
    "New Part".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UVoicePart {
    pub duration: i32,
    pub name: String,
    pub comment: String,
    pub track_no: usize,
    pub position: i32,
    pub notes: Vec<UNote>,
    pub curves: Vec<UCurve>,
    pub masked_curves: Vec<UMaskedCurve>,

    #[serde(skip)]
    pub id: PartId,
    #[serde(skip)]
    pub phonemes: Vec<UPhoneme>,
    #[serde(skip)]
    pub phonemes_revision: u64,
    #[serde(skip)]
    pub notes_timestamp: i64,
    #[serde(skip)]
    pub phonemes_timestamp: i64,
}

impl Default for UVoicePart {
    fn default() -> Self {
        UVoicePart {
            name: new_part_name(),
            comment: String::new(),
            track_no: 0,
            position: 0,
            duration: 0,
            notes: Vec::new(),
            curves: Vec::new(),
            masked_curves: Vec::new(),
            id: next_part_id(),
            phonemes: Vec::new(),
            phonemes_revision: 0,
            notes_timestamp: 0,
            phonemes_timestamp: 0,
        }
    }
}

/// A phoneme as returned by a phonemizer, positioned in project ticks.
#[derive(Clone, Debug, Default)]
pub struct PhonemizerPhoneme {
    pub index: Option<i32>,
    pub phoneme: String,
    pub position: i32,
    pub error: Option<String>,
    pub expressions: Vec<(String, f32)>,
}

#[derive(Clone, Debug, Default)]
pub struct PhonemizerResponse {
    pub part_id: PartId,
    pub timestamp: i64,
    pub note_indexes: Vec<usize>,
    pub phonemes: Vec<Vec<PhonemizerPhoneme>>,
}

impl UVoicePart {
    pub fn end(&self) -> i32 {
        self.position + self.duration
    }

    pub fn display_name(&self) -> &str {
        &self.name
    }

    pub fn phonemes_up_to_date(&self) -> bool {
        self.notes_timestamp == self.phonemes_timestamp
    }

    pub fn sort_notes(&mut self) {
        self.notes.sort_by_key(|n| n.sort_key());
    }

    /// Inserts keeping the list sorted, like adding to the original `SortedSet`.
    pub fn insert_note(&mut self, note: UNote) -> usize {
        let key = note.sort_key();
        let idx = self.notes.partition_point(|n| n.sort_key() < key);
        self.notes.insert(idx, note);
        idx
    }

    pub fn note_index(&self, id: super::NoteId) -> Option<usize> {
        self.notes.iter().position(|n| n.id == id)
    }

    pub fn remove_note(&mut self, id: super::NoteId) -> Option<UNote> {
        let idx = self.note_index(id)?;
        Some(self.notes.remove(idx))
    }

    pub fn min_dur_tick(&self, time_axis: &TimeAxis) -> i32 {
        let end_ticks = self.position + self.notes.last().map(|n| n.end()).unwrap_or(1);
        let (bar, beat, _) = time_axis.tick_pos_to_bar_beat(end_ticks);
        time_axis.bar_beat_to_tick_pos(bar, beat + 1) - self.position
    }

    pub fn min_dur_tick_for_note_edit(&self, time_axis: &TimeAxis, note_end: i32) -> i32 {
        let (bar, _, _) = time_axis.tick_pos_to_bar_beat(self.position + note_end - 1);
        time_axis.bar_beat_to_tick_pos(bar + 2, 0) - self.position
    }

    pub fn max_posi_tick(&self, time_axis: &TimeAxis) -> i32 {
        let max_start_tick = self.position + self.notes.first().map(|n| n.position).unwrap_or(self.duration);
        let (bar, beat, _) = time_axis.tick_pos_to_bar_beat(max_start_tick);
        time_axis.bar_beat_to_tick_pos(bar, beat - 1)
    }

    /// Limits a curve line to the part's ticks; `None` when it lies wholly outside.
    pub fn clip_to_part(&self, x0: i32, y0: f64, x1: i32, y1: f64) -> Option<(i32, f64, i32, f64)> {
        let (start, end) = (0, self.duration);
        if x0.max(x1) < start || x0.min(x1) > end {
            return None;
        }
        let at = |x: i32| if x0 == x1 { y0 } else { y0 + (y1 - y0) * (x - x0) as f64 / (x1 - x0) as f64 };
        let clip = |x: i32, y: f64| {
            if x < start {
                (start, at(start))
            } else if x > end {
                (end, at(end))
            } else {
                (x, y)
            }
        };
        let (nx0, ny0) = clip(x0, y0);
        let (nx1, ny1) = clip(x1, y1);
        Some((nx0, ny0, nx1, ny1))
    }

    pub fn contains_tick(&self, x: i32) -> bool {
        0 <= x && x <= self.duration
    }

    pub fn curve(&self, abbr: &str) -> Option<&UCurve> {
        self.curves.iter().find(|c| c.abbr == abbr)
    }

    pub fn curve_mut(&mut self, abbr: &str) -> Option<&mut UCurve> {
        self.curves.iter_mut().find(|c| c.abbr == abbr)
    }

    pub fn masked_curve(&self, abbr: &str) -> Option<&UMaskedCurve> {
        self.masked_curves.iter().find(|c| c.abbr == abbr)
    }

    pub fn before_save(&mut self) {
        for note in &mut self.notes {
            note.phoneme_expressions.sort_by(|a, b| a.index.cmp(&b.index).then_with(|| a.abbr.cmp(&b.abbr)));
        }
    }

    pub fn after_load(&mut self, table: &ExpressionTable, time_axis: &TimeAxis) {
        self.sort_notes();
        for note in &mut self.notes {
            note.phoneme_expressions.retain(|e| table.get(&e.abbr).is_some());
        }
        self.duration = self.duration.max(self.min_dur_tick(time_axis));
        for curve in self.curves.iter().filter(|c| table.get(&c.abbr).is_none()) {
            log::warn!("Removed curve \"{}\" with unknown expression from part \"{}\".", curve.abbr, self.name);
        }
        self.curves.retain(|c| table.get(&c.abbr).is_some());
    }

    /// A copy keeping the part's identity, as `UPart.Clone()` does.
    pub fn clone_part(&self) -> UVoicePart {
        UVoicePart {
            notes: self.notes.iter().map(UNote::duplicate).collect(),
            phonemes: Vec::new(),
            notes_timestamp: 0,
            phonemes_timestamp: 0,
            ..self.clone()
        }
    }

    /// Links notes, resolves extender notes ("+" lyrics) and validates note timing and errors.
    pub fn validate_notes(&mut self, time_axis: &TimeAxis, track: &UTrack) {
        let count = self.notes.len();
        for i in 0..count {
            self.notes[i].prev = i.checked_sub(1);
            self.notes[i].next = if i + 1 < count { Some(i + 1) } else { None };
        }
        for i in 0..count {
            self.notes[i].extended_duration = self.notes[i].duration;
            let extends = match self.notes[i].prev {
                Some(p) if self.notes[p].end() == self.notes[i].position && self.notes[i].lyric.starts_with('+') => {
                    Some(self.notes[p].extends.unwrap_or(p))
                }
                _ => None,
            };
            self.notes[i].extends = extends;
            if let Some(lead) = extends {
                self.notes[lead].extended_duration = self.notes[i].end() - self.notes[lead].position;
            }
        }
        let singer_ok = track.singer_loaded();
        for i in 0..count {
            let prev = self.notes[i].prev.map(|p| (self.notes[p].end(), self.notes[p].adjusted_tone()));
            let part_position = self.position;
            let note = &mut self.notes[i];
            note.duration = note.duration.max(10);
            note.position_ms = time_axis.tick_pos_to_ms_pos((part_position + note.position) as f64);
            note.end_ms = time_axis.tick_pos_to_ms_pos((part_position + note.end()) as f64);
            if let Some((prev_end, _)) = prev {
                if prev_end > note.position {
                    note.error = true;
                    note.overlap_error = true;
                    continue;
                }
            }
            note.error = !singer_ok;
            note.overlap_error = false;
            if note.pitch.snap_first && !note.pitch.data.is_empty() {
                note.pitch.data[0].y = match prev {
                    Some((prev_end, prev_tone)) if prev_end == note.position => (prev_tone - note.adjusted_tone()) * 10.0,
                    _ => 0.0,
                };
            }
        }
    }

    /// Applies a phonemizer response if it matches the latest request.
    pub fn apply_phonemizer_response(&mut self, response: PhonemizerResponse, table: &ExpressionTable) -> Result<(), String> {
        if response.timestamp != self.notes_timestamp {
            return Ok(());
        }
        self.phonemes.clear();
        for note in &mut self.notes {
            note.phonemizer_expressions.clear();
        }
        let mut duplicate_error = None;
        let mut seen: HashSet<(usize, i32)> = HashSet::new();
        for (group, &note_index) in response.phonemes.iter().zip(&response.note_indexes) {
            let mut indexes = Vec::new();
            for (j, p) in group.iter().enumerate() {
                let index = p.index.unwrap_or(j as i32);
                if !seen.insert((note_index, index)) {
                    duplicate_error = Some("Duplicate phoneme index.".to_string());
                    continue;
                }
                self.phonemes.push(UPhoneme {
                    raw_position: p.position - self.position,
                    raw_phoneme: p.phoneme.clone(),
                    index,
                    parent: (note_index < self.notes.len()).then_some(note_index),
                    error_message: p.error.clone(),
                    ..Default::default()
                });
                indexes.push(index);
                let Some(note) = self.notes.get_mut(note_index) else {
                    continue;
                };
                for (exp_abbr, value) in &p.expressions {
                    if let Some(d) = table.get(exp_abbr) {
                        if d.kind != UExpressionType::Curve && d.min <= *value && *value <= d.max {
                            note.phonemizer_expressions.push(UExpression::new(d, Some(index), *value));
                        }
                    }
                }
            }
            indexes.sort_unstable();
            if let Some(note) = self.notes.get_mut(note_index) {
                note.phoneme_indexes = indexes;
            }
        }
        self.phonemes_timestamp = response.timestamp;
        self.phonemes_revision += 1;
        duplicate_error.map_or(Ok(()), Err)
    }

    /// Applies user overrides and resolves oto timing and envelopes for every phoneme.
    pub fn validate_phonemes(&mut self, time_axis: &TimeAxis, track: &UTrack) {
        let count = self.phonemes.len();
        for i in 0..count {
            self.phonemes[i].prev = i.checked_sub(1);
            self.phonemes[i].next = if i + 1 < count { Some(i + 1) } else { None };
        }
        for note in &mut self.notes {
            note.phoneme_overrides.retain(|o| !o.is_empty());
        }
        for phoneme in &mut self.phonemes {
            phoneme.position = phoneme.raw_position;
            phoneme.phoneme = phoneme.raw_phoneme.clone();
            phoneme.preutter_delta = None;
            phoneme.overlap_delta = None;
            phoneme.attack_time_delta = None;
            phoneme.release_time_delta = None;
            let Some(note) = phoneme.parent.and_then(|p| self.notes.get(p)) else {
                continue;
            };
            if let Some(o) = note.phoneme_overrides.iter().find(|o| o.index == phoneme.index) {
                phoneme.position += o.offset.unwrap_or(0);
                if let Some(p) = o.phoneme.as_ref().filter(|p| !p.trim().is_empty()) {
                    phoneme.phoneme = p.clone();
                }
                phoneme.preutter_delta = o.preutter_delta.map(f64::from);
                phoneme.overlap_delta = o.overlap_delta.map(f64::from);
                phoneme.attack_time_delta = o.attack_time_delta.map(f64::from);
                phoneme.release_time_delta = o.release_time_delta.map(f64::from);
            }
        }
        if let Some(pair) = self.phonemes.windows(2).find(|w| w[0].raw_position > w[1].raw_position) {
            log::warn!(
                "Out-of-order phonemes in part {}: {} at {} comes after {} at {}.",
                self.name,
                pair[0].raw_phoneme,
                pair[0].raw_position,
                pair[1].raw_phoneme,
                pair[1].raw_position
            );
        }
        for i in (0..count.saturating_sub(1)).rev() {
            let limit = self.phonemes[i + 1].position - 10;
            self.phonemes[i].position = self.phonemes[i].position.min(limit);
        }
        for i in 0..count {
            if self.phonemes[i].parent.is_some_and(|p| p < self.notes.len()) {
                self.validate_phoneme(i, time_axis, track);
            }
        }
    }

    fn leading_note(&self, phoneme: &UPhoneme) -> &UNote {
        let parent = phoneme.parent.expect("validated phonemes have a parent");
        &self.notes[self.notes[parent].extends.unwrap_or(parent)]
    }

    fn validate_phoneme(&mut self, i: usize, time_axis: &TimeAxis, track: &UTrack) {
        let parent = self.phonemes[i].parent.unwrap();
        self.phonemes[i].error = self.notes[parent].error;
        self.validate_phoneme_duration(i, time_axis);
        if self.phonemes[i].error_message.is_some() {
            self.phonemes[i].error = true;
        }
        self.validate_phoneme_oto(i, track);
        self.validate_phoneme_overlap(i, &track.exp_table);
        self.validate_phoneme_envelope(i, &track.exp_table);
    }

    fn validate_phoneme_duration(&mut self, i: usize, time_axis: &TimeAxis) {
        if self.phonemes[i].error {
            return;
        }
        let parent = self.phonemes[i].parent.unwrap();
        let lead = self.notes[parent].extends.unwrap_or(parent);
        let position = self.phonemes[i].position;
        let mut duration = self.notes[lead].extended_end() - position;
        if let Some(next) = self.phonemes[i].next {
            let next_phoneme = &self.phonemes[next];
            let parent_note = &self.notes[parent];
            let next_is_following_note = next_phoneme.parent.is_some()
                && next_phoneme.parent == parent_note.next
                && next_phoneme.parent.is_some_and(|np| parent_note.end() == self.notes[np].position);
            if next_is_following_note {
                duration = i32::MAX;
            }
            duration = duration.min(next_phoneme.position - position);
        }
        let part_position = self.position;
        let phoneme = &mut self.phonemes[i];
        phoneme.duration = duration;
        phoneme.position_ms = time_axis.tick_pos_to_ms_pos((part_position + position) as f64);
        phoneme.end_ms = time_axis.tick_pos_to_ms_pos(part_position as f64 + position as f64 + duration as f64);
        phoneme.error = duration <= 0;
        if phoneme.error {
            if phoneme.error_message.is_none() {
                phoneme.error_message = Some("Phoneme duration is not positive.".into());
                phoneme.duration_error = true;
            }
        } else if phoneme.duration_error {
            phoneme.duration_error = false;
            phoneme.error_message = None;
        }
    }

    fn validate_phoneme_oto(&mut self, i: usize, track: &UTrack) {
        let phoneme = &mut self.phonemes[i];
        phoneme.phoneme_mapped.clear();
        if phoneme.error {
            return;
        }
        let Some(singer) = track.singer_ref.as_ref().filter(|s| s.found() && s.loaded()) else {
            phoneme.error = true;
            phoneme.error_message.get_or_insert_with(|| "Singer is not loaded.".into());
            return;
        };
        match singer.try_get_oto(&phoneme.phoneme) {
            Some(oto) => {
                phoneme.phoneme_mapped = oto.alias.clone();
                phoneme.oto = Some(oto);
                phoneme.error = false;
            }
            None => {
                phoneme.oto = None;
                phoneme.error = true;
                let message = format!("Oto not found for \"{}\".", phoneme.phoneme);
                phoneme.error_message.get_or_insert(message);
            }
        }
    }

    fn validate_phoneme_overlap(&mut self, i: usize, table: &Arc<ExpressionTable>) {
        if self.phonemes[i].error {
            return;
        }
        let vel = self.phonemes[i].get_expression(table, self.leading_note(&self.phonemes[i]), abbr::VEL).0;
        let consonant_stretch = 2f64.powf(1.0 - vel as f64 / 100.0);
        let prev_index = self.phonemes[i].prev;
        let prev_state = prev_index.map(|p| {
            let prev = &self.phonemes[p];
            (prev.end_ms, prev.duration_ms(), prev.preutter)
        });

        let phoneme = &mut self.phonemes[i];
        let oto = phoneme.oto.clone().expect("oto resolved before overlap");
        phoneme.auto_overlap = oto.overlap * consonant_stretch;
        phoneme.auto_preutter = oto.preutter * consonant_stretch;
        phoneme.max_oto_preutter = phoneme.auto_preutter;
        phoneme.max_file_preutter = (oto.preutter + oto.offset.max(0.0)) * consonant_stretch;
        phoneme.adjacent = false;
        phoneme.tail_intrude = 0.0;
        phoneme.tail_overlap = 0.0;

        if let Some((prev_end_ms, prev_dur, prev_preutter)) = prev_state {
            let gap_ms = phoneme.position_ms - prev_end_ms;
            let mut max_preutter = phoneme.auto_preutter;
            if gap_ms <= 0.0 {
                phoneme.adjacent = true;
                if phoneme.auto_overlap > 0.0 && phoneme.auto_preutter - phoneme.auto_overlap > prev_dur * 0.5 {
                    max_preutter = prev_dur * 0.5 / (phoneme.auto_preutter - phoneme.auto_overlap) * phoneme.auto_preutter;
                }
                max_preutter = max_preutter.min(prev_dur);
                if prev_preutter < 5.0 {
                    max_preutter = max_preutter.min(prev_dur + prev_preutter - 5.0);
                }
            } else if gap_ms < phoneme.auto_preutter {
                max_preutter = gap_ms;
            }
            if phoneme.auto_preutter > max_preutter {
                let ratio = if phoneme.auto_preutter > 0.0 { max_preutter / phoneme.auto_preutter } else { 0.0 };
                phoneme.auto_preutter = max_preutter;
                phoneme.auto_overlap *= ratio;
            }
            if phoneme.auto_overlap < 0.0 {
                phoneme.auto_overlap = phoneme.auto_overlap.max((35.0 - prev_dur + phoneme.auto_preutter).min(0.0));
            }
        }
        phoneme.preutter = (phoneme.auto_preutter + phoneme.preutter_delta.unwrap_or(0.0)).max(0.0);
        phoneme.overlap = phoneme.auto_overlap + phoneme.overlap_delta.unwrap_or(0.0);

        if let (Some(p), Some((_, prev_dur, _))) = (prev_index, prev_state) {
            if prev_dur - phoneme.preutter < 5.0 {
                let min_overlap = 5.0 - (prev_dur - phoneme.preutter);
                phoneme.overlap = phoneme.overlap.max(min_overlap);
            }
            let adjacent = phoneme.adjacent;
            let (preutter, overlap) = (phoneme.preutter, phoneme.overlap);
            phoneme.overlapped = adjacent && overlap > 0.0;
            let prev = &mut self.phonemes[p];
            prev.tail_intrude = if adjacent { preutter.max(preutter - overlap) } else { 0.0 };
            prev.tail_overlap = if adjacent { overlap.max(0.0) } else { 0.0 };
            if prev.parent.is_some_and(|pp| pp < self.notes.len()) {
                self.validate_phoneme_envelope(p, table);
            }
        }
    }

    fn validate_phoneme_envelope(&mut self, i: usize, table: &Arc<ExpressionTable>) {
        if self.phonemes[i].error {
            return;
        }
        let note = self.leading_note(&self.phonemes[i]);
        let phoneme = &self.phonemes[i];
        let vol = phoneme.get_expression(table, note, abbr::VOL).0;
        let atk = phoneme.get_expression(table, note, abbr::ATK).0;
        let dec = phoneme.get_expression(table, note, abbr::DEC).0;
        let fade_out = phoneme.fade_out(phoneme.next.map(|n| &self.phonemes[n]));
        let fade_in = phoneme.fade_in();

        let x0 = -phoneme.preutter as f32;
        let x1 = (x0 as f64 + 5.0).max(x0 as f64 + fade_in + phoneme.attack_time_delta.unwrap_or(0.0)) as f32;
        let x2 = x1.max(0.0);
        let x4 = (phoneme.duration_ms() - phoneme.tail_intrude + phoneme.tail_overlap) as f32;
        let x3 = (x2 as f64).max(x4 as f64 - fade_out - phoneme.release_time_delta.unwrap_or(0.0)) as f32;
        let data = [(x0, 0.0), (x1, atk * vol / 100.0), (x2, vol), (x3, vol * (1.0 - dec / 100.0)), (x4, 0.0)];
        self.phonemes[i].envelope.data = data;
    }

    /// Per-phoneme values of an expression on a note: `(value, explicitly set)`.
    pub fn note_expression(&self, table: &ExpressionTable, note: &UNote, abbr: &str) -> Vec<(f32, bool)> {
        let default = table.get(abbr).map(|d| d.custom_default_value()).unwrap_or(0.0);
        let Some(&last) = note.phoneme_indexes.last() else {
            return Vec::new();
        };
        (0..=last)
            .map(|i| {
                if let Some(e) = note.phoneme_expressions.iter().find(|e| e.abbr == abbr && e.index == Some(i)) {
                    (e.value, true)
                } else if let Some(e) = note.phonemizer_expressions.iter().find(|e| e.abbr == abbr && e.index == Some(i)) {
                    (e.value, false)
                } else {
                    (default, false)
                }
            })
            .collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UWavePart {
    pub name: String,
    pub comment: String,
    pub track_no: usize,
    pub position: i32,
    pub relative_path: Option<String>,
    pub file_duration_ms: f64,
    pub skip: i32,
    pub trim: i32,
    pub fadein: i32,
    pub fadeout: i32,

    #[serde(skip)]
    pub id: PartId,
    #[serde(skip)]
    pub file_path: String,
    #[serde(skip)]
    pub missing: bool,
    #[serde(skip)]
    pub duration: i32,
    #[serde(skip)]
    pub channels: i32,
    #[serde(skip)]
    pub sample_rate: i32,
    /// Interleaved stereo samples at 44.1kHz, loaded in the background.
    #[serde(skip)]
    pub samples: Option<Arc<Vec<f32>>>,
    #[serde(skip)]
    pub peaks: Option<Arc<crate::format::wave_peaks::WavePeaks>>,
}

impl Default for UWavePart {
    fn default() -> Self {
        UWavePart {
            name: new_part_name(),
            comment: String::new(),
            track_no: 0,
            position: 0,
            relative_path: None,
            file_duration_ms: 0.0,
            skip: 0,
            trim: 0,
            fadein: 0,
            fadeout: 0,
            id: next_part_id(),
            file_path: String::new(),
            missing: false,
            duration: 0,
            channels: 0,
            sample_rate: 0,
            samples: None,
            peaks: None,
        }
    }
}

impl UWavePart {
    pub fn set_file_path(&mut self, path: &str) {
        self.file_path = path.to_string();
        self.name = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
    }

    pub fn end(&self) -> i32 {
        self.position + self.duration
    }

    pub fn display_name(&self) -> String {
        if self.missing {
            format!("[Missing] {}", self.name)
        } else {
            self.name.clone()
        }
    }

    pub fn skip_ms(&self, time_axis: &TimeAxis) -> f64 {
        time_axis.ms_between_tick_pos((self.position - self.skip) as f64, self.position as f64)
    }

    pub fn trim_ms(&self, time_axis: &TimeAxis) -> f64 {
        time_axis.ms_between_tick_pos(self.end() as f64, (self.end() + self.trim) as f64)
    }

    pub fn min_dur_tick(&self, resolution: i32) -> i32 {
        resolution
    }

    pub fn max_posi_tick(&self, resolution: i32) -> i32 {
        self.end() - resolution
    }

    pub fn update_duration(&mut self, time_axis: &TimeAxis) {
        let file_start_ms = time_axis.tick_pos_to_ms_pos((self.position - self.skip) as f64);
        let file_end = time_axis.ms_pos_to_tick_pos(file_start_ms + self.file_duration_ms);
        self.duration = file_end - self.trim - self.position;
    }

    pub fn clone_part(&self) -> UWavePart {
        self.clone()
    }

    /// Placement and trimmed pcm with fades applied to a copy:
    /// `(offset_ms, estimated_length_ms, channels, pcm)`.
    pub fn trimmed_samples(&self, time_axis: &TimeAxis) -> (f64, f64, i32, Vec<f32>) {
        let offset_ms = time_axis.tick_pos_to_ms_pos(self.position as f64);
        let estimated_length_ms = time_axis.tick_pos_to_ms_pos(self.end() as f64) - offset_ms;
        let channels = self.channels.max(1);
        let Some(samples) = &self.samples else {
            return (offset_ms, estimated_length_ms, channels, Vec::new());
        };
        let rate = self.sample_rate as f64;
        let skip_count = (self.skip_ms(time_axis) * rate / 1000.0) as i64 * channels as i64;
        let trim_count = (self.trim_ms(time_axis) * rate / 1000.0) as i64 * channels as i64;
        let remaining = samples.len() as i64 - skip_count - trim_count;
        if remaining <= 0 || skip_count < 0 {
            return (offset_ms, estimated_length_ms, channels, Vec::new());
        }
        let (skip_count, remaining) = (skip_count as usize, remaining as usize);
        let mut trimmed = samples[skip_count..skip_count + remaining].to_vec();
        let ch = channels as usize;

        let fadein_frames =
            (time_axis.ms_between_tick_pos(self.position as f64, (self.position + self.fadein) as f64) * rate / 1000.0) as usize;
        for i in 0..fadein_frames {
            if i * ch >= remaining {
                break;
            }
            let gain = i as f32 / fadein_frames as f32;
            for j in 0..ch {
                if let Some(s) = trimmed.get_mut(i * ch + j) {
                    *s *= gain;
                }
            }
        }
        let fadeout_frames =
            (time_axis.ms_between_tick_pos((self.end() - self.fadeout) as f64, self.end() as f64) * rate / 1000.0) as usize;
        for i in 0..fadeout_frames {
            if i * ch >= remaining {
                break;
            }
            let gain = i as f32 / fadeout_frames as f32;
            for j in 0..ch {
                let offset = i * ch + (ch - 1 - j);
                if let Some(target) = (remaining - 1).checked_sub(offset) {
                    trimmed[target] *= gain;
                }
            }
        }
        (offset_ms, estimated_length_ms, channels, trimmed)
    }
}

#[derive(Clone, Debug)]
pub enum UPart {
    Voice(UVoicePart),
    Wave(UWavePart),
}

impl UPart {
    pub fn id(&self) -> PartId {
        match self {
            UPart::Voice(p) => p.id,
            UPart::Wave(p) => p.id,
        }
    }
    pub fn name(&self) -> &str {
        match self {
            UPart::Voice(p) => &p.name,
            UPart::Wave(p) => &p.name,
        }
    }
    pub fn set_name(&mut self, name: String) {
        match self {
            UPart::Voice(p) => p.name = name,
            UPart::Wave(p) => p.name = name,
        }
    }
    pub fn comment(&self) -> &str {
        match self {
            UPart::Voice(p) => &p.comment,
            UPart::Wave(p) => &p.comment,
        }
    }
    pub fn set_comment(&mut self, comment: String) {
        match self {
            UPart::Voice(p) => p.comment = comment,
            UPart::Wave(p) => p.comment = comment,
        }
    }
    pub fn display_name(&self) -> String {
        match self {
            UPart::Voice(p) => p.name.clone(),
            UPart::Wave(p) => p.display_name(),
        }
    }
    pub fn track_no(&self) -> usize {
        match self {
            UPart::Voice(p) => p.track_no,
            UPart::Wave(p) => p.track_no,
        }
    }
    pub fn set_track_no(&mut self, track_no: usize) {
        match self {
            UPart::Voice(p) => p.track_no = track_no,
            UPart::Wave(p) => p.track_no = track_no,
        }
    }
    pub fn position(&self) -> i32 {
        match self {
            UPart::Voice(p) => p.position,
            UPart::Wave(p) => p.position,
        }
    }
    pub fn set_position(&mut self, position: i32) {
        match self {
            UPart::Voice(p) => p.position = position,
            UPart::Wave(p) => p.position = position,
        }
    }
    pub fn duration(&self) -> i32 {
        match self {
            UPart::Voice(p) => p.duration,
            UPart::Wave(p) => p.duration,
        }
    }
    /// Wave part durations follow their file and ignore this, as in the original.
    pub fn set_duration(&mut self, duration: i32) {
        if let UPart::Voice(p) = self {
            p.duration = duration;
        }
    }
    pub fn end(&self) -> i32 {
        self.position() + self.duration()
    }
    pub fn min_dur_tick(&self, time_axis: &TimeAxis, resolution: i32) -> i32 {
        match self {
            UPart::Voice(p) => p.min_dur_tick(time_axis),
            UPart::Wave(p) => p.min_dur_tick(resolution),
        }
    }
    pub fn max_posi_tick(&self, time_axis: &TimeAxis, resolution: i32) -> i32 {
        match self {
            UPart::Voice(p) => p.max_posi_tick(time_axis),
            UPart::Wave(p) => p.max_posi_tick(resolution),
        }
    }
    pub fn as_voice(&self) -> Option<&UVoicePart> {
        match self {
            UPart::Voice(p) => Some(p),
            UPart::Wave(_) => None,
        }
    }
    pub fn as_voice_mut(&mut self) -> Option<&mut UVoicePart> {
        match self {
            UPart::Voice(p) => Some(p),
            UPart::Wave(_) => None,
        }
    }
    pub fn as_wave(&self) -> Option<&UWavePart> {
        match self {
            UPart::Wave(p) => Some(p),
            UPart::Voice(_) => None,
        }
    }
    pub fn as_wave_mut(&mut self) -> Option<&mut UWavePart> {
        match self {
            UPart::Wave(p) => Some(p),
            UPart::Voice(_) => None,
        }
    }
    pub fn clone_part(&self) -> UPart {
        match self {
            UPart::Voice(p) => UPart::Voice(p.clone_part()),
            UPart::Wave(p) => UPart::Wave(p.clone_part()),
        }
    }
}

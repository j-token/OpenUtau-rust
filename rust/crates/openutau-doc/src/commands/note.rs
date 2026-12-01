use openutau_core::ustx::{NoteId, PartId, UNote, UProject, UVibrato, ValidateOptions};

use super::{note_mut, note_ref, part_options, voice_part, voice_part_mut};
use crate::command::UCommand;

/// The part duration a note edit grows the part to, or 0 when the part is long enough.
fn grown_part_duration(project: &UProject, part_id: PartId, note_end: Option<i32>) -> (i32, i32) {
    let Some(part) = voice_part(project, part_id) else {
        return (0, 0);
    };
    let new_duration = note_end
        .map(|end| part.min_dur_tick_for_note_edit(&project.time_axis, end))
        .filter(|&min| part.duration < min)
        .unwrap_or(0);
    (part.duration, new_duration)
}

pub struct AddNoteCommand {
    pub part_id: PartId,
    pub note_ids: Vec<NoteId>,
    /// The notes while they are not in the part.
    detached: Vec<UNote>,
    old_part_duration: i32,
    new_part_duration: i32,
}

impl AddNoteCommand {
    pub fn new(project: &UProject, part_id: PartId, notes: Vec<UNote>) -> Self {
        let last_end = notes.last().map(UNote::end);
        let (old_part_duration, new_part_duration) = grown_part_duration(project, part_id, last_end);
        AddNoteCommand {
            part_id,
            note_ids: notes.iter().map(|n| n.id).collect(),
            detached: notes,
            old_part_duration,
            new_part_duration,
        }
    }
}

impl UCommand for AddNoteCommand {
    fn execute(&mut self, project: &mut UProject) {
        let Some(part) = voice_part_mut(project, self.part_id) else {
            return;
        };
        for note in self.detached.drain(..) {
            part.insert_note(note);
        }
        if self.new_part_duration > 0 {
            part.duration = self.new_part_duration;
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        let Some(part) = voice_part_mut(project, self.part_id) else {
            return;
        };
        self.detached = self.note_ids.iter().filter_map(|&id| part.remove_note(id)).collect();
        part.duration = self.old_part_duration;
    }
    fn validate_options(&self) -> ValidateOptions {
        part_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Add note".into()
    }
}

pub struct RemoveNoteCommand {
    pub part_id: PartId,
    pub note_ids: Vec<NoteId>,
    detached: Vec<UNote>,
}

impl RemoveNoteCommand {
    pub fn new(part_id: PartId, note_ids: Vec<NoteId>) -> Self {
        RemoveNoteCommand { part_id, note_ids, detached: Vec::new() }
    }
}

impl UCommand for RemoveNoteCommand {
    fn execute(&mut self, project: &mut UProject) {
        let Some(part) = voice_part_mut(project, self.part_id) else {
            return;
        };
        self.detached = self.note_ids.iter().filter_map(|&id| part.remove_note(id)).collect();
    }
    fn unexecute(&mut self, project: &mut UProject) {
        let Some(part) = voice_part_mut(project, self.part_id) else {
            return;
        };
        for note in self.detached.drain(..) {
            part.insert_note(note);
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        part_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Remove note".into()
    }
}

pub struct MoveNoteCommand {
    pub part_id: PartId,
    pub note_ids: Vec<NoteId>,
    pub delta_pos: i32,
    pub delta_note_num: i32,
    old_part_duration: i32,
    new_part_duration: i32,
}

impl MoveNoteCommand {
    pub fn new(project: &UProject, part_id: PartId, note_ids: Vec<NoteId>, delta_pos: i32, delta_note_num: i32) -> Self {
        let last_end = note_ids.last().and_then(|&id| note_ref(project, part_id, id)).map(|n| n.end() + delta_pos);
        let (old_part_duration, new_part_duration) = grown_part_duration(project, part_id, last_end);
        MoveNoteCommand { part_id, note_ids, delta_pos, delta_note_num, old_part_duration, new_part_duration }
    }

    fn shift(&self, project: &mut UProject, sign: i32) -> Option<()> {
        let part = voice_part_mut(project, self.part_id)?;
        for &id in &self.note_ids {
            if let Some(mut note) = part.remove_note(id) {
                note.position += sign * self.delta_pos;
                note.tone += sign * self.delta_note_num;
                part.insert_note(note);
            }
        }
        Some(())
    }
}

impl UCommand for MoveNoteCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.shift(project, 1);
        if let Some(part) = voice_part_mut(project, self.part_id).filter(|_| self.new_part_duration > 0) {
            part.duration = self.new_part_duration;
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.shift(project, -1);
        if let Some(part) = voice_part_mut(project, self.part_id) {
            part.duration = self.old_part_duration;
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        part_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        format!("Move {} notes", self.note_ids.len())
    }
}

pub struct ResizeNoteCommand {
    pub part_id: PartId,
    pub note_ids: Vec<NoteId>,
    pub delta_dur: i32,
    old_part_duration: i32,
    new_part_duration: i32,
}

impl ResizeNoteCommand {
    pub fn new(project: &UProject, part_id: PartId, note_ids: Vec<NoteId>, delta_dur: i32) -> Self {
        let last_end = note_ids.last().and_then(|&id| note_ref(project, part_id, id)).map(|n| n.end() + delta_dur);
        let (old_part_duration, new_part_duration) = grown_part_duration(project, part_id, last_end);
        ResizeNoteCommand { part_id, note_ids, delta_dur, old_part_duration, new_part_duration }
    }

    fn resize(&self, project: &mut UProject, delta: i32) -> Option<()> {
        let part = voice_part_mut(project, self.part_id)?;
        for note in part.notes.iter_mut().filter(|n| self.note_ids.contains(&n.id)) {
            note.duration += delta;
        }
        Some(())
    }
}

impl UCommand for ResizeNoteCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.resize(project, self.delta_dur);
        if let Some(part) = voice_part_mut(project, self.part_id).filter(|_| self.new_part_duration > 0) {
            part.duration = self.new_part_duration;
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.resize(project, -self.delta_dur);
        if let Some(part) = voice_part_mut(project, self.part_id) {
            part.duration = self.old_part_duration;
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        part_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        format!("Change {} notes duration", self.note_ids.len())
    }
}

pub struct ChangeNoteLyricCommand {
    pub part_id: PartId,
    pub note_ids: Vec<NoteId>,
    pub new_lyrics: Vec<String>,
    old_lyrics: Vec<String>,
}

impl ChangeNoteLyricCommand {
    /// Panics when the counts differ, like the original's `ArgumentException`.
    pub fn new(project: &UProject, part_id: PartId, note_ids: Vec<NoteId>, new_lyrics: Vec<String>) -> Self {
        assert_eq!(
            note_ids.len(),
            new_lyrics.len(),
            "notes count {} and lyrics count {} does not match.",
            note_ids.len(),
            new_lyrics.len()
        );
        let old_lyrics = note_ids
            .iter()
            .map(|&id| note_ref(project, part_id, id).map(|n| n.lyric.clone()).unwrap_or_default())
            .collect();
        ChangeNoteLyricCommand { part_id, note_ids, new_lyrics, old_lyrics }
    }

    pub fn single(project: &UProject, part_id: PartId, note_id: NoteId, lyric: impl Into<String>) -> Self {
        Self::new(project, part_id, vec![note_id], vec![lyric.into()])
    }

    fn apply(project: &mut UProject, part_id: PartId, note_ids: &[NoteId], lyrics: &[String]) {
        for (&id, lyric) in note_ids.iter().zip(lyrics) {
            if let Some(note) = note_mut(project, part_id, id) {
                note.lyric = lyric.clone();
            }
        }
    }
}

impl UCommand for ChangeNoteLyricCommand {
    fn execute(&mut self, project: &mut UProject) {
        Self::apply(project, self.part_id, &self.note_ids, &self.new_lyrics);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        Self::apply(project, self.part_id, &self.note_ids, &self.old_lyrics);
    }
    fn validate_options(&self) -> ValidateOptions {
        part_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Change notes lyric".into()
    }
}

pub struct ChangeNoteTuningCommand {
    pub part_id: PartId,
    pub note_ids: Vec<NoteId>,
    pub new_tuning: Vec<i32>,
    old_tuning: Vec<i32>,
}

impl ChangeNoteTuningCommand {
    /// Panics when the counts differ, like the original's `ArgumentException`.
    pub fn new(project: &UProject, part_id: PartId, note_ids: Vec<NoteId>, new_tuning: Vec<i32>) -> Self {
        assert_eq!(
            note_ids.len(),
            new_tuning.len(),
            "notes count {} and Tunings count {} does not match.",
            note_ids.len(),
            new_tuning.len()
        );
        let old_tuning = note_ids.iter().map(|&id| note_ref(project, part_id, id).map_or(0, |n| n.tuning)).collect();
        ChangeNoteTuningCommand { part_id, note_ids, new_tuning, old_tuning }
    }

    fn apply(project: &mut UProject, part_id: PartId, note_ids: &[NoteId], tuning: &[i32]) {
        for (&id, &value) in note_ids.iter().zip(tuning) {
            if let Some(note) = note_mut(project, part_id, id) {
                note.tuning = value;
            }
        }
    }
}

impl UCommand for ChangeNoteTuningCommand {
    fn execute(&mut self, project: &mut UProject) {
        Self::apply(project, self.part_id, &self.note_ids, &self.new_tuning);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        Self::apply(project, self.part_id, &self.note_ids, &self.old_tuning);
    }
    fn validate_options(&self) -> ValidateOptions {
        part_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Change notes Tuning".into()
    }
}

fn vibrato_options(part_id: PartId) -> ValidateOptions {
    ValidateOptions { skip_phonemizer: true, skip_phoneme: true, ..part_options(part_id) }
}

pub struct SetVibratoCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    new_vibrato: UVibrato,
    old_vibrato: UVibrato,
}

impl SetVibratoCommand {
    pub fn new(project: &UProject, part_id: PartId, note_id: NoteId, vibrato: UVibrato) -> Self {
        let old_vibrato = note_ref(project, part_id, note_id).map(|n| n.vibrato).unwrap_or(vibrato);
        SetVibratoCommand { part_id, note_id, new_vibrato: vibrato, old_vibrato }
    }
}

impl UCommand for SetVibratoCommand {
    fn execute(&mut self, project: &mut UProject) {
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            note.vibrato = self.new_vibrato;
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            note.vibrato = self.old_vibrato;
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        vibrato_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Change vibrato".into()
    }
}

/// The vibrato parameter a `VibratoFieldCommand` changes; one per `Vibrato*Command` of the original.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VibratoField {
    Length,
    FadeIn,
    FadeOut,
    Depth,
    Period,
    Shift,
    Drift,
    VolumeLink,
}

impl VibratoField {
    fn get(self, vibrato: &UVibrato) -> f32 {
        match self {
            VibratoField::Length => vibrato.length(),
            VibratoField::FadeIn => vibrato.fade_in(),
            VibratoField::FadeOut => vibrato.fade_out(),
            VibratoField::Depth => vibrato.depth(),
            VibratoField::Period => vibrato.period(),
            VibratoField::Shift => vibrato.shift(),
            VibratoField::Drift => vibrato.drift(),
            VibratoField::VolumeLink => vibrato.vol_link(),
        }
    }

    fn set(self, vibrato: &mut UVibrato, value: f32) {
        match self {
            VibratoField::Length => vibrato.set_length(value),
            VibratoField::FadeIn => vibrato.set_in(value),
            VibratoField::FadeOut => vibrato.set_out(value),
            VibratoField::Depth => vibrato.set_depth(value),
            VibratoField::Period => vibrato.set_period(value),
            VibratoField::Shift => vibrato.set_shift(value),
            VibratoField::Drift => vibrato.set_drift(value),
            VibratoField::VolumeLink => vibrato.set_vol_link(value),
        }
    }

    fn description(self) -> &'static str {
        match self {
            VibratoField::Length => "Change vibrato length",
            VibratoField::FadeIn => "Change vibrato fade in",
            VibratoField::FadeOut => "Change vibrato fade out",
            VibratoField::Depth => "Change vibrato depth",
            VibratoField::Period => "Change vibrato period",
            VibratoField::Shift => "Change vibrato shift",
            VibratoField::Drift => "Change vibrato drift",
            VibratoField::VolumeLink => "Change vibrato volume link",
        }
    }
}

pub struct VibratoFieldCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    pub field: VibratoField,
    new_value: f32,
    old_value: f32,
}

impl VibratoFieldCommand {
    pub fn new(project: &UProject, part_id: PartId, note_id: NoteId, field: VibratoField, value: f32) -> Self {
        let old_value = note_ref(project, part_id, note_id).map_or(value, |n| field.get(&n.vibrato));
        VibratoFieldCommand { part_id, note_id, field, new_value: value, old_value }
    }

    fn apply(&self, project: &mut UProject, value: f32) {
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            self.field.set(&mut note.vibrato, value);
        }
    }
}

impl UCommand for VibratoFieldCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, self.new_value);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, self.old_value);
    }
    fn validate_options(&self) -> ValidateOptions {
        vibrato_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        self.field.description().into()
    }
}

fn phoneme_timing_options(part_id: PartId) -> ValidateOptions {
    ValidateOptions { skip_phonemizer: true, ..part_options(part_id) }
}

fn non_zero<T: PartialEq + Default>(value: T) -> Option<T> {
    (value != T::default()).then_some(value)
}

pub struct PhonemeOffsetCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    pub index: i32,
    old_offset: i32,
    new_offset: i32,
}

impl PhonemeOffsetCommand {
    pub fn new(project: &UProject, part_id: PartId, note_id: NoteId, index: i32, offset: i32) -> Self {
        let old_offset = note_ref(project, part_id, note_id)
            .and_then(|n| n.phoneme_overrides.iter().find(|o| o.index == index))
            .and_then(|o| o.offset)
            .unwrap_or(0);
        PhonemeOffsetCommand { part_id, note_id, index, old_offset, new_offset: offset }
    }

    fn apply(&self, project: &mut UProject, offset: i32) {
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            note.phoneme_override_mut(self.index).offset = non_zero(offset);
        }
    }
}

impl UCommand for PhonemeOffsetCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, self.new_offset);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, self.old_offset);
    }
    fn validate_options(&self) -> ValidateOptions {
        phoneme_timing_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Set phoneme offset".into()
    }
}

/// The phoneme timing delta a `PhonemeDeltaCommand` changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhonemeDelta {
    Preutter,
    Overlap,
    AttackTime,
    ReleaseTime,
}

impl PhonemeDelta {
    fn slot(self, o: &mut openutau_core::ustx::UPhonemeOverride) -> &mut Option<f32> {
        match self {
            PhonemeDelta::Preutter => &mut o.preutter_delta,
            PhonemeDelta::Overlap => &mut o.overlap_delta,
            PhonemeDelta::AttackTime => &mut o.attack_time_delta,
            PhonemeDelta::ReleaseTime => &mut o.release_time_delta,
        }
    }
}

/// `PhonemePreutterCommand`, `PhonemeOverlapCommand`, `PhonemeAttackTimeCommand` and
/// `PhonemeReleaseTimeCommand`: the delta is clamped against the phoneme's current timing.
pub struct PhonemeDeltaCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    pub index: i32,
    pub kind: PhonemeDelta,
    old_delta: f32,
    new_delta: f32,
}

impl PhonemeDeltaCommand {
    /// `phoneme_pos` is the phoneme's position in the part's phoneme list.
    pub fn new(
        project: &UProject,
        part_id: PartId,
        note_id: NoteId,
        phoneme_pos: usize,
        kind: PhonemeDelta,
        delta: f32,
    ) -> Self {
        let part = voice_part(project, part_id);
        let phoneme = part.and_then(|p| p.phonemes.get(phoneme_pos));
        let index = phoneme.map_or(0, |p| p.index);
        let old_delta = note_ref(project, part_id, note_id)
            .and_then(|n| n.phoneme_overrides.iter().find(|o| o.index == index))
            .and_then(|o| {
                let mut o = o.clone();
                *kind.slot(&mut o)
            })
            .unwrap_or(0.0);
        let new_delta = match (part, phoneme) {
            (Some(part), Some(phoneme)) => {
                let prev = phoneme.prev.map(|i| &part.phonemes[i]);
                let next = phoneme.next.map(|i| &part.phonemes[i]);
                let (min, max) = Self::bounds(kind, phoneme, prev, next);
                (delta as f64).min(max).max(min) as f32
            }
            _ => delta,
        };
        PhonemeDeltaCommand { part_id, note_id, index, kind, old_delta, new_delta }
    }

    fn bounds(
        kind: PhonemeDelta,
        phoneme: &openutau_core::ustx::UPhoneme,
        prev: Option<&openutau_core::ustx::UPhoneme>,
        next: Option<&openutau_core::ustx::UPhoneme>,
    ) -> (f64, f64) {
        match kind {
            PhonemeDelta::Preutter => {
                let mut max = phoneme.max_file_preutter - phoneme.auto_preutter;
                if let Some(prev) = prev {
                    max = if !phoneme.adjacent {
                        max.min(phoneme.position_ms - prev.end_ms - phoneme.auto_preutter)
                    } else if prev.preutter < 5.0 {
                        max.min(prev.duration_ms() + prev.preutter - 5.0 - phoneme.auto_preutter)
                    } else {
                        max.min(prev.duration_ms() - phoneme.auto_preutter)
                    };
                }
                (-phoneme.auto_preutter, max.max(0.0))
            }
            PhonemeDelta::Overlap => {
                let overlap = phoneme.preutter - phoneme.auto_overlap;
                let max = phoneme.envelope.data[3].0 as f64 + overlap;
                let min = prev.map_or(0.0, |prev| -prev.duration_ms() + 5.0 + overlap);
                (min, max)
            }
            PhonemeDelta::AttackTime => {
                let fade_in = phoneme.fade_in();
                let max = phoneme.auto_preutter - fade_in + phoneme.envelope.data[3].0 as f64;
                (-fade_in + 5.0, max)
            }
            PhonemeDelta::ReleaseTime => {
                let fade_out = phoneme.fade_out(next);
                let p3x = phoneme.envelope.data[4].0 as f64 - fade_out;
                let max = p3x - phoneme.envelope.data[2].0 as f64;
                (-fade_out + 5.0, max)
            }
        }
    }

    fn apply(&self, project: &mut UProject, delta: f32) {
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            *self.kind.slot(note.phoneme_override_mut(self.index)) = non_zero(delta);
        }
    }
}

impl UCommand for PhonemeDeltaCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, self.new_delta);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, self.old_delta);
    }
    fn validate_options(&self) -> ValidateOptions {
        phoneme_timing_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        match self.kind {
            PhonemeDelta::Preutter => "Set phoneme preutter",
            PhonemeDelta::Overlap => "Set phoneme overlap",
            PhonemeDelta::AttackTime => "Set phoneme attack time",
            PhonemeDelta::ReleaseTime => "Set phoneme release time",
        }
        .into()
    }
}

type TimingOverride = (i32, Option<i32>, Option<f32>, Option<f32>, Option<f32>, Option<f32>);

pub struct ClearPhonemeTimingCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    old_values: Vec<TimingOverride>,
}

impl ClearPhonemeTimingCommand {
    pub fn new(project: &UProject, part_id: PartId, note_id: NoteId) -> Self {
        let old_values = note_ref(project, part_id, note_id)
            .map(|n| {
                n.phoneme_overrides
                    .iter()
                    .map(|o| (o.index, o.offset, o.preutter_delta, o.overlap_delta, o.attack_time_delta, o.release_time_delta))
                    .collect()
            })
            .unwrap_or_default();
        ClearPhonemeTimingCommand { part_id, note_id, old_values }
    }
}

impl UCommand for ClearPhonemeTimingCommand {
    fn execute(&mut self, project: &mut UProject) {
        let Some(note) = note_mut(project, self.part_id, self.note_id) else {
            return;
        };
        for o in &mut note.phoneme_overrides {
            o.offset = None;
            o.preutter_delta = None;
            o.overlap_delta = None;
            o.attack_time_delta = None;
            o.release_time_delta = None;
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        let Some(note) = note_mut(project, self.part_id, self.note_id) else {
            return;
        };
        for &(index, offset, preutter, overlap, attack, release) in &self.old_values {
            let o = note.phoneme_override_mut(index);
            o.offset = offset;
            o.preutter_delta = preutter;
            o.overlap_delta = overlap;
            o.attack_time_delta = attack;
            o.release_time_delta = release;
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        phoneme_timing_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Clear phoneme timing".into()
    }
}

pub struct ChangePhonemeAliasCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    pub index: i32,
    old_alias: Option<String>,
    new_alias: Option<String>,
}

impl ChangePhonemeAliasCommand {
    pub fn new(project: &UProject, part_id: PartId, note_id: NoteId, index: i32, alias: Option<String>) -> Self {
        let old_alias = note_ref(project, part_id, note_id)
            .and_then(|n| n.phoneme_overrides.iter().find(|o| o.index == index))
            .and_then(|o| o.phoneme.clone());
        ChangePhonemeAliasCommand { part_id, note_id, index, old_alias, new_alias: alias }
    }

    fn apply(&self, project: &mut UProject, alias: &Option<String>) {
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            note.phoneme_override_mut(self.index).phoneme = alias.clone().filter(|a| !a.trim().is_empty());
        }
    }
}

impl UCommand for ChangePhonemeAliasCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, &self.new_alias.clone());
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, &self.old_alias.clone());
    }
    fn validate_options(&self) -> ValidateOptions {
        part_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Change phoneme alias".into()
    }
}

/// From `UNote.cs`: sets the phonemizer (by factory name) used for one note.
pub struct ChangeNotePhonemizerCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    pub new_override: Option<String>,
    pub old_override: Option<String>,
}

impl ChangeNotePhonemizerCommand {
    pub fn new(project: &UProject, part_id: PartId, note_id: NoteId, new_override: Option<String>) -> Self {
        let old_override = note_ref(project, part_id, note_id).and_then(|n| n.phonemizer_override.clone());
        ChangeNotePhonemizerCommand { part_id, note_id, new_override, old_override }
    }
}

impl UCommand for ChangeNotePhonemizerCommand {
    fn execute(&mut self, project: &mut UProject) {
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            note.phonemizer_override = self.new_override.clone();
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            note.phonemizer_override = self.old_override.clone();
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        part_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Change note phonemizer".into()
    }
}

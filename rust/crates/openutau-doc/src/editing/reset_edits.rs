use std::collections::HashMap;

use openutau_core::ustx::{abbr, NoteId, PartId, UVibrato, UVoicePart};
use openutau_core::util::note_presets;

use super::{note_of, part_of, target_notes, BatchEdit};
use crate::commands::{
    part_exp_table, ChangePhonemeAliasCommand, ClearCurveCommand, ClearPhonemeTimingCommand, PasteCurveCommand,
    ResetExpressionsCommand, SetPitchPointsCommand, SetVibratoCommand, VibratoField, VibratoFieldCommand,
};
use crate::DocManager;

const BATCH_RESET: &str = "command.batch.reset";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickRange {
    pub start: i32,
    pub end: i32,
}

/// Merges overlapping ranges.
pub fn simplify_time_selection(mut ranges: Vec<TickRange>) -> Vec<TickRange> {
    let mut result = Vec::new();
    if ranges.is_empty() {
        return result;
    }
    ranges.sort_by_key(|r| r.start);
    let mut current = ranges[0];
    for next in &ranges[1..] {
        if next.start <= current.end {
            current.end = current.end.max(next.end);
        } else {
            result.push(current);
            current = *next;
        }
    }
    result.push(current);
    result
}

/// Tick ranges of the selected notes relative to the part, reaching back to the first phoneme
/// of a note that follows a gap. A note without a previous note is taken as not following a gap
/// (the original throws there).
pub fn selected_tick_ranges(part: &UVoicePart, selected_notes: &[NoteId]) -> Vec<TickRange> {
    let mut first_phoneme: HashMap<usize, i32> = HashMap::new();
    for phoneme in &part.phonemes {
        if let Some(parent) = phoneme.parent {
            first_phoneme.entry(parent).or_insert(phoneme.position);
        }
    }
    let ranges = selected_notes
        .iter()
        .filter_map(|&id| part.notes.iter().position(|n| n.id == id))
        .map(|i| {
            let note = &part.notes[i];
            let follows_gap = note.prev.is_some_and(|p| part.notes[p].end() < note.position);
            let start = match first_phoneme.get(&i) {
                Some(&phoneme_pos) if follows_gap => note.position.min(phoneme_pos),
                _ => note.position,
            };
            TickRange { start: start - 1, end: note.end() + 1 }
        })
        .collect();
    simplify_time_selection(ranges)
}

fn has_timing_override(doc: &DocManager, part_id: PartId, note_id: NoteId) -> bool {
    note_of(doc, part_id, note_id).is_some_and(|n| {
        n.phoneme_overrides.iter().any(|o| o.offset.is_some() || o.preutter_delta.is_some() || o.overlap_delta.is_some())
    })
}

fn has_expressions(doc: &DocManager, part_id: PartId, note_id: NoteId) -> bool {
    note_of(doc, part_id, note_id).is_some_and(|n| !n.phoneme_expressions.is_empty())
}

fn has_vibrato(doc: &DocManager, part_id: PartId, note_id: NoteId) -> bool {
    note_of(doc, part_id, note_id).is_some_and(|n| n.vibrato.length() > 0.0)
}

fn clear_vibrato(doc: &mut DocManager, part_id: PartId, note_id: NoteId) {
    let command = VibratoFieldCommand::new(doc.project(), part_id, note_id, VibratoField::Length, 0.0);
    doc.execute(Box::new(command));
}

fn reset_aliases(doc: &mut DocManager, part_id: PartId, note_id: NoteId) {
    let indexes: Vec<i32> = note_of(doc, part_id, note_id)
        .map(|n| n.phoneme_overrides.iter().filter(|o| o.phoneme.is_some()).map(|o| o.index).collect())
        .unwrap_or_default();
    for index in indexes {
        let command = ChangePhonemeAliasCommand::new(doc.project(), part_id, note_id, index, None);
        doc.execute(Box::new(command));
    }
}

/// Clears all curves when every note is selected, otherwise resets them over the selected notes.
/// The partial reset writes the PITD curve for every curve when `pitd_only`, as `ResetAllExpressions` does.
fn reset_curves(doc: &mut DocManager, part_id: PartId, notes: &[NoteId], pitd_only: bool) {
    let Some(part) = part_of(doc, part_id) else {
        return;
    };
    let curve_abbrs: Vec<String> = part.curves.iter().map(|c| c.abbr.clone()).collect();
    let all_selected = notes.len() == part.notes.len();
    let ranges = selected_tick_ranges(part, notes);
    let table = part_exp_table(doc.project(), part_id);
    for curve_abbr in curve_abbrs {
        if all_selected {
            let command = ClearCurveCommand::new(doc.project(), part_id, &curve_abbr);
            doc.execute(Box::new(command));
            continue;
        }
        let default_value = table.as_ref().and_then(|t| t.get(&curve_abbr)).map_or(0, |d| d.default_value as i32);
        let target = if pitd_only { abbr::PITD } else { curve_abbr.as_str() };
        for range in &ranges {
            let command = PasteCurveCommand::line(
                doc.project(),
                part_id,
                target,
                (range.start, default_value),
                (range.end, default_value),
            );
            doc.execute(Box::new(command));
        }
    }
}

pub struct ResetPitchBends;

impl BatchEdit for ResetPitchBends {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.reset.pitchbends"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        doc.start_undo_group(Some(BATCH_RESET), true);
        for id in notes {
            let command = SetPitchPointsCommand::reset(doc.project(), part_id, id);
            doc.execute(Box::new(command));
        }
        doc.end_undo_group();
    }
}

pub struct ResetAllExpressions;

impl BatchEdit for ResetAllExpressions {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.reset.exps"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        doc.start_undo_group(Some(BATCH_RESET), true);
        for &id in &notes {
            if has_expressions(doc, part_id, id) {
                doc.execute(Box::new(ResetExpressionsCommand::new(part_id, id)));
            }
        }
        reset_curves(doc, part_id, &notes, true);
        doc.end_undo_group();
    }
}

pub struct ClearVibratos;

impl BatchEdit for ClearVibratos {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.clear.vibratos"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        doc.start_undo_group(Some(BATCH_RESET), true);
        for id in notes {
            if has_vibrato(doc, part_id, id) {
                clear_vibrato(doc, part_id, id);
            }
        }
        doc.end_undo_group();
    }
}

pub struct ResetVibratos;

impl BatchEdit for ResetVibratos {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.reset.vibratos"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        let presets = note_presets::current();
        let vibrato = UVibrato::default();
        doc.start_undo_group(Some(BATCH_RESET), true);
        for id in notes {
            let command = SetVibratoCommand::new(doc.project(), part_id, id, vibrato);
            doc.execute(Box::new(command));
            let duration = note_of(doc, part_id, id).map_or(0, |n| n.duration);
            let length = if presets.auto_vibrato_toggle && duration >= presets.auto_vibrato_note_duration {
                presets.default_vibrato.vibrato_length
            } else {
                0.0
            };
            let command = VibratoFieldCommand::new(doc.project(), part_id, id, VibratoField::Length, length);
            doc.execute(Box::new(command));
        }
        doc.end_undo_group();
    }
}

pub struct ClearTimings;

impl BatchEdit for ClearTimings {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.reset.phonemetimings"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        doc.start_undo_group(Some(BATCH_RESET), true);
        for id in notes {
            if has_timing_override(doc, part_id, id) {
                let command = ClearPhonemeTimingCommand::new(doc.project(), part_id, id);
                doc.execute(Box::new(command));
            }
        }
        doc.end_undo_group();
    }
}

pub struct ResetAliases;

impl BatchEdit for ResetAliases {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.reset.aliases"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        doc.start_undo_group(Some(BATCH_RESET), true);
        for id in notes {
            reset_aliases(doc, part_id, id);
        }
        doc.end_undo_group();
    }
}

pub struct ResetAll;

impl BatchEdit for ResetAll {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.reset.all"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        doc.start_undo_group(Some(BATCH_RESET), true);
        for &id in &notes {
            let command = SetPitchPointsCommand::reset(doc.project(), part_id, id);
            doc.execute(Box::new(command));
            if has_expressions(doc, part_id, id) {
                doc.execute(Box::new(ResetExpressionsCommand::new(part_id, id)));
            }
            if has_vibrato(doc, part_id, id) {
                clear_vibrato(doc, part_id, id);
            }
            if has_timing_override(doc, part_id, id) {
                let command = ClearPhonemeTimingCommand::new(doc.project(), part_id, id);
                doc.execute(Box::new(command));
            }
            reset_aliases(doc, part_id, id);
        }
        reset_curves(doc, part_id, &notes, false);
        doc.end_undo_group();
    }
}

use std::collections::HashMap;

use openutau_core::ustx::{NoteId, PartId, UNote};
use openutau_core::util::music_math;

use super::{note_of, part_of, target_notes, BatchEdit, Random};
use crate::commands::{
    part_exp_table, set_note_expression, AddNoteCommand, ChangeNoteLyricCommand, ChangeNoteTuningCommand, MoveNoteCommand,
    PhonemeDelta, PhonemeDeltaCommand, PhonemeOffsetCommand, RemoveNoteCommand, ResizeNoteCommand,
};
use crate::DocManager;

const BATCH_NOTE: &str = "command.batch.note";

/// The previous note of each note as last validated; edits read the live notes through these ids,
/// as the original reads the fields of its (not yet relinked) `Prev` objects.
fn prev_ids(doc: &DocManager, part_id: PartId) -> HashMap<NoteId, NoteId> {
    let Some(part) = part_of(doc, part_id) else {
        return HashMap::new();
    };
    part.notes.iter().filter_map(|n| Some((n.id, part.notes.get(n.prev?)?.id))).collect()
}

fn next_position(doc: &DocManager, part_id: PartId, note: &UNote) -> Option<i32> {
    let part = part_of(doc, part_id)?;
    Some(part.notes.get(note.next?)?.position)
}

fn add_notes(doc: &mut DocManager, part_id: PartId, notes: Vec<UNote>, lyric: &str) {
    doc.start_undo_group(Some(BATCH_NOTE), true);
    for mut note in notes {
        note.lyric = lyric.to_string();
        let command = AddNoteCommand::new(doc.project(), part_id, vec![note]);
        doc.execute(Box::new(command));
    }
    doc.end_undo_group();
}

/// A note copying `source`'s expressions of the phonemes `keep` selects, one per expression in index order.
fn note_with_expressions(
    doc: &DocManager,
    part_id: PartId,
    source: &UNote,
    tone: i32,
    position: i32,
    duration: i32,
    keep: impl Fn(Option<i32>) -> bool,
) -> UNote {
    let mut note = doc.project().create_note_at(tone, position, duration);
    if let Some(table) = part_exp_table(doc.project(), part_id) {
        let mut expressions: Vec<_> = source.phoneme_expressions.iter().filter(|e| keep(e.index)).collect();
        expressions.sort_by_key(|e| e.index);
        for exp in expressions {
            set_note_expression(&mut note, &table, &exp.abbr, &[Some(exp.value)]);
        }
    }
    note
}

pub struct AddTailNote {
    pub lyric: String,
    pub name: String,
}

impl AddTailNote {
    pub fn new(lyric: &str, name: &str) -> Self {
        AddTailNote { lyric: lyric.into(), name: name.into() }
    }
}

impl BatchEdit for AddTailNote {
    fn name(&self) -> &str {
        &self.name
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let mut to_add = Vec::new();
        for id in target_notes(doc, part_id, selected_notes) {
            let Some(note) = note_of(doc, part_id, id) else {
                continue;
            };
            let has_room = next_position(doc, part_id, note).is_none_or(|next| next > note.end() + 120);
            if note.lyric != self.lyric && has_room {
                to_add.push(note_with_expressions(doc, part_id, note, note.tone, note.end(), 120, |_| true));
            }
        }
        if !to_add.is_empty() {
            add_notes(doc, part_id, to_add, &self.lyric);
        }
    }
}

pub struct RemoveTailNote {
    pub lyric: String,
    pub name: String,
}

impl RemoveTailNote {
    pub fn new(lyric: &str, name: &str) -> Self {
        RemoveTailNote { lyric: lyric.into(), name: name.into() }
    }
}

impl BatchEdit for RemoveTailNote {
    fn name(&self) -> &str {
        &self.name
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let to_remove: Vec<NoteId> = target_notes(doc, part_id, selected_notes)
            .into_iter()
            .filter(|&id| {
                note_of(doc, part_id, id).is_some_and(|note| {
                    note.lyric == self.lyric && next_position(doc, part_id, note).is_none_or(|next| next > note.end())
                })
            })
            .collect();
        if to_remove.is_empty() {
            return;
        }
        doc.start_undo_group(Some(BATCH_NOTE), true);
        for id in to_remove {
            doc.execute(Box::new(RemoveNoteCommand::new(part_id, vec![id])));
        }
        doc.end_undo_group();
    }
}

pub struct AddBreathNote {
    pub lyric: String,
}

impl AddBreathNote {
    pub fn new(lyric: &str) -> Self {
        AddBreathNote { lyric: lyric.into() }
    }
}

impl BatchEdit for AddBreathNote {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.addbreath"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let prevs = prev_ids(doc, part_id);
        let mut to_add = Vec::new();
        for id in target_notes(doc, part_id, selected_notes) {
            let Some(note) = note_of(doc, part_id, id) else {
                continue;
            };
            if note.lyric == self.lyric {
                continue;
            }
            let duration = match prevs.get(&id).and_then(|&p| note_of(doc, part_id, p)) {
                None => 480,
                Some(prev) if prev.lyric == self.lyric || note.position - 120 <= prev.end() => continue,
                Some(prev) if prev.end() < note.position - 960 => 480,
                Some(prev) => note.position - prev.end(),
            };
            let position = note.position - duration;
            to_add.push(note_with_expressions(doc, part_id, note, note.tone, position, duration, |i| i == Some(0)));
        }
        if !to_add.is_empty() {
            add_notes(doc, part_id, to_add, &self.lyric);
        }
    }
}

pub struct Transpose {
    pub delta_note_num: i32,
    pub name: String,
}

impl Transpose {
    pub fn new(delta_note_num: i32, name: &str) -> Self {
        Transpose { delta_note_num, name: name.into() }
    }
}

impl BatchEdit for Transpose {
    fn name(&self) -> &str {
        &self.name
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        doc.start_undo_group(Some(BATCH_NOTE), true);
        for id in notes {
            let command = MoveNoteCommand::new(doc.project(), part_id, vec![id], 0, self.delta_note_num);
            doc.execute(Box::new(command));
        }
        doc.end_undo_group();
    }
}

pub struct QuantizeNotes {
    pub quantize: i32,
}

impl QuantizeNotes {
    pub fn new(quantize: i32) -> Self {
        QuantizeNotes { quantize }
    }

    fn snap(&self, tick: i32) -> i32 {
        (tick as f64 / self.quantize as f64).round_ties_even() as i32 * self.quantize
    }
}

impl BatchEdit for QuantizeNotes {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.quantize"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        doc.start_undo_group(Some(BATCH_NOTE), true);
        for id in notes {
            let Some(note) = note_of(doc, part_id, id) else {
                continue;
            };
            let (pos, end, duration) = (note.position, note.end(), note.duration);
            let (new_pos, new_end) = (self.snap(pos), self.snap(end));
            if new_pos != pos {
                let command = MoveNoteCommand::new(doc.project(), part_id, vec![id], new_pos - pos, 0);
                doc.execute(Box::new(command));
            }
            if new_pos != pos || new_end != end {
                let command = ResizeNoteCommand::new(doc.project(), part_id, vec![id], new_end - new_pos - duration);
                doc.execute(Box::new(command));
            }
        }
        doc.end_undo_group();
    }
}

pub struct AutoLegato;

impl BatchEdit for AutoLegato {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.autolegato"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let mut notes: Vec<(NoteId, i32)> = target_notes(doc, part_id, selected_notes)
            .into_iter()
            .filter_map(|id| note_of(doc, part_id, id).map(|n| (id, n.position)))
            .collect();
        notes.sort_by_key(|&(_, position)| position);
        doc.start_undo_group(Some(BATCH_NOTE), true);
        for pair in notes.windows(2) {
            let Some(note) = note_of(doc, part_id, pair[0].0) else {
                continue;
            };
            let next_position = note_of(doc, part_id, pair[1].0).map_or(pair[1].1, |n| n.position);
            let delta = next_position - note.position - note.duration;
            let command = ResizeNoteCommand::new(doc.project(), part_id, vec![pair[0].0], delta);
            doc.execute(Box::new(command));
        }
        doc.end_undo_group();
    }
}

/// Fixes overlapping notes: of notes starting together only the highest is kept,
/// and a note overlapped by the next one ends where the next starts.
pub struct FixOverlap;

impl BatchEdit for FixOverlap {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.fixoverlap"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        let Some((&first, rest)) = notes.split_first() else {
            return;
        };
        doc.start_undo_group(Some(BATCH_NOTE), false);
        let mut current = first;
        for &id in rest {
            let (Some(note), Some(cur)) = (note_of(doc, part_id, id), note_of(doc, part_id, current)) else {
                continue;
            };
            let (position, tone, cur_position, cur_tone, cur_end) = (note.position, note.tone, cur.position, cur.tone, cur.end());
            if position == cur_position {
                if tone > cur_tone {
                    doc.execute(Box::new(RemoveNoteCommand::new(part_id, vec![current])));
                    current = id;
                } else {
                    doc.execute(Box::new(RemoveNoteCommand::new(part_id, vec![id])));
                }
            } else if position < cur_end {
                let command = ResizeNoteCommand::new(doc.project(), part_id, vec![current], position - cur_end);
                doc.execute(Box::new(command));
                current = id;
            } else {
                current = id;
            }
        }
        doc.end_undo_group();
    }
}

/// Converts the selected notes' Chinese characters to pinyin with `romanize`
/// (`BaseChinesePhonemizer.Romanize`, which lives in the phonemizers crate).
pub struct HanziToPinyin {
    pub romanize: Box<dyn Fn(&[String]) -> Vec<String>>,
}

impl BatchEdit for HanziToPinyin {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.hanzitopinyin"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let lyrics: Vec<String> = selected_notes
            .iter()
            .map(|&id| note_of(doc, part_id, id).map(|n| n.lyric.clone()).unwrap_or_default())
            .collect();
        let pinyin = (self.romanize)(&lyrics);
        doc.start_undo_group(Some("command.batch.lyric"), true);
        for (&id, lyric) in selected_notes.iter().zip(pinyin) {
            let command = ChangeNoteLyricCommand::single(doc.project(), part_id, id, lyric);
            doc.execute(Box::new(command));
        }
        doc.end_undo_group();
    }
}

pub struct LengthenCrossfade {
    pub ratio: f64,
}

impl LengthenCrossfade {
    pub fn new(ratio: f64) -> Self {
        LengthenCrossfade { ratio }
    }
}

impl BatchEdit for LengthenCrossfade {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.lengthencrossfade"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        if notes.is_empty() {
            return;
        }
        doc.start_undo_group(Some(BATCH_NOTE), true);
        for note_id in notes {
            let phoneme_count = part_of(doc, part_id).map_or(0, |p| p.phonemes.len());
            for pos in 0..phoneme_count {
                let Some(part) = part_of(doc, part_id) else {
                    break;
                };
                let phoneme = &part.phonemes[pos];
                let is_child = phoneme.parent.and_then(|i| part.notes.get(i)).is_some_and(|n| n.id == note_id);
                let Some(prev) = phoneme.prev.map(|i| &part.phonemes[i]) else {
                    continue;
                };
                if !is_child || phoneme.position_ms != prev.end_ms {
                    continue;
                }
                let max = phoneme.max_oto_preutter.min(prev.duration_ms() - 5.0);
                let (auto_preutter, auto_overlap) = (phoneme.auto_preutter, phoneme.auto_overlap);
                let preutter = PhonemeDeltaCommand::new(
                    doc.project(),
                    part_id,
                    note_id,
                    pos,
                    PhonemeDelta::Preutter,
                    (max - auto_preutter) as f32,
                );
                doc.execute(Box::new(preutter));
                let overlap = max * self.ratio;
                if auto_overlap > 0.0 && overlap > auto_overlap {
                    let command = PhonemeDeltaCommand::new(
                        doc.project(),
                        part_id,
                        note_id,
                        pos,
                        PhonemeDelta::Overlap,
                        (overlap - auto_overlap) as f32,
                    );
                    doc.execute(Box::new(command));
                }
            }
        }
        doc.end_undo_group();
    }
}

pub struct RandomizeTiming;

impl BatchEdit for RandomizeTiming {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.randomizetiming"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        const MAX_TICK: i32 = 20;
        let notes = target_notes(doc, part_id, selected_notes);
        if notes.is_empty() {
            return;
        }
        let prevs = prev_ids(doc, part_id);
        let mut random = Random::new();
        doc.start_undo_group(Some(BATCH_NOTE), true);
        for id in notes {
            let Some(note) = note_of(doc, part_id, id) else {
                continue;
            };
            let prev = prevs.get(&id).and_then(|&p| note_of(doc, part_id, p).map(|n| (p, n.end(), n.duration)));
            let adjacent_prev = prev.filter(|&(_, end, _)| end == note.position);
            let delta = if random.next_range(0, 2) == 0 {
                let max = MAX_TICK.min((note.duration as f32 / 4.0).round_ties_even() as i32);
                random.next_range(max / 4, max + 1)
            } else {
                let max = adjacent_prev.map_or(MAX_TICK, |(_, _, duration)| {
                    MAX_TICK.min((duration as f32 / 4.0).round_ties_even() as i32)
                });
                -random.next_range(max / 4, max + 1)
            };
            if let Some((prev_id, _, _)) = adjacent_prev {
                let command = ResizeNoteCommand::new(doc.project(), part_id, vec![prev_id], delta);
                doc.execute(Box::new(command));
            }
            let command = MoveNoteCommand::new(doc.project(), part_id, vec![id], delta, 0);
            doc.execute(Box::new(command));
            let command = ResizeNoteCommand::new(doc.project(), part_id, vec![id], -delta);
            doc.execute(Box::new(command));
        }
        doc.end_undo_group();
    }
}

pub struct RandomizePhonemeOffset;

impl BatchEdit for RandomizePhonemeOffset {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.randomizeoffset"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        const MAX_TICK: i32 = 20;
        let notes = target_notes(doc, part_id, selected_notes);
        if notes.is_empty() {
            return;
        }
        let mut random = Random::new();
        doc.start_undo_group(Some(BATCH_NOTE), true);
        for note_id in notes {
            let phoneme_count = part_of(doc, part_id).map_or(0, |p| p.phonemes.len());
            for i in 0..phoneme_count {
                let Some(part) = part_of(doc, part_id) else {
                    break;
                };
                let phoneme = &part.phonemes[i];
                if !phoneme.parent.and_then(|p| part.notes.get(p)).is_some_and(|n| n.id == note_id) {
                    continue;
                }
                let time_axis = &doc.project().time_axis;
                let quarter_ms = |position: i32, duration: i32| {
                    let tempo = time_axis.get_bpm_at_tick(position);
                    MAX_TICK.min((music_math::tempo_tick_to_ms(tempo, duration) / 4.0).round_ties_even() as i32)
                };
                let offset = if random.next_range(0, 2) == 0 {
                    let max = quarter_ms(phoneme.position, phoneme.duration);
                    random.next_range(max / 4, max + 1)
                } else {
                    let prev_adjacent = phoneme.prev.map(|p| &part.phonemes[p]).is_some_and(|p| p.end() == phoneme.position);
                    let max = if prev_adjacent {
                        let prev = &part.phonemes[i - 1];
                        quarter_ms(prev.position, prev.duration)
                    } else {
                        MAX_TICK
                    };
                    -random.next_range(max / 4, max + 1)
                };
                let index = phoneme.index;
                let command = PhonemeOffsetCommand::new(doc.project(), part_id, note_id, index, offset);
                doc.execute(Box::new(command));
            }
        }
        doc.end_undo_group();
    }
}

pub struct RandomizeTuning {
    pub max: i32,
}

impl RandomizeTuning {
    pub fn new(max: i32) -> Self {
        RandomizeTuning { max }
    }
}

impl BatchEdit for RandomizeTuning {
    fn name(&self) -> &str {
        "pianoroll.menu.notes.randomizetuning"
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]) {
        let notes = target_notes(doc, part_id, selected_notes);
        if notes.is_empty() {
            return;
        }
        let mut random = Random::new();
        doc.start_undo_group(Some(BATCH_NOTE), true);
        for id in notes {
            let tuning = if random.next_range(0, 2) == 0 {
                random.next_range(self.max / 4, self.max + 1)
            } else {
                -random.next_range(self.max / 4, self.max + 1)
            };
            let command = ChangeNoteTuningCommand::new(doc.project(), part_id, vec![id], vec![tuning]);
            doc.execute(Box::new(command));
        }
        doc.end_undo_group();
    }
}

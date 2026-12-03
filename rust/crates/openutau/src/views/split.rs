//! `NoteSplitEditState`: the knife adds a note at the click, then moves the cut between the
//! two halves with the pointer and hands the vibrato over so it plays on as before. Each
//! command reads the notes as the previous one left them, so the edit runs against a live
//! document.

use openutau_core::ustx::{NoteId, PartId, UNote, UProject, UPart};
use openutau_core::util::note_presets::NotePresets;
use openutau_doc::commands::{
    AddNoteCommand, ChangeNoteLyricCommand, MoveNoteCommand, ResizeNoteCommand, SetNoteExpressionCommand, VibratoField,
    VibratoFieldCommand,
};
use openutau_doc::UCommand;

use crate::views::main_window::MainWindow;
use crate::views::note_edit;
use crate::views::piano_roll::NotesViewModel;

/// A note can't end closer than this to where the split note ended.
const END_GAP: i32 = 10;
const MIN_NOTE_TICKS: i32 = 15;

pub trait LiveDocument {
    fn project(&self) -> &UProject;
    fn execute(&mut self, command: Box<dyn UCommand>);
}

impl LiveDocument for MainWindow {
    fn project(&self) -> &UProject {
        self.doc().project()
    }
    fn execute(&mut self, command: Box<dyn UCommand>) {
        MainWindow::execute(self, command);
    }
}

pub struct SplitState {
    pub note_id: NoteId,
    pub new_note_id: Option<NoteId>,
    old_duration: i32,
    old_vibrato_length: f32,
    old_fade_in: f32,
    old_fade_out: f32,
    old_shift: f32,
}

impl SplitState {
    pub fn new(note: &UNote) -> Self {
        SplitState {
            note_id: note.id,
            new_note_id: None,
            old_duration: note.duration,
            old_vibrato_length: note.vibrato.length(),
            old_fade_in: note.vibrato.fade_in(),
            old_fade_out: note.vibrato.fade_out(),
            old_shift: note.vibrato.shift(),
        }
    }

    fn old_vibrato_ticks(&self) -> f32 {
        self.old_vibrato_length * self.old_duration as f32 / 100.0
    }
}

fn note(doc: &impl LiveDocument, part_id: PartId, id: NoteId) -> Option<UNote> {
    let part = doc.project().parts.iter().find(|p| p.id() == part_id).and_then(UPart::as_voice)?;
    part.notes.iter().find(|n| n.id == id).cloned()
}

/// `BeginSplit`: adds the second half at the click, with the note's phoneme expressions and
/// the split lyric, unless the note is too short to split.
pub fn begin_split(
    doc: &mut impl LiveDocument,
    vm: &NotesViewModel,
    part_id: PartId,
    state: &mut SplitState,
    presets: &NotePresets,
    (x, y): (f64, f64),
) {
    let Some(old) = note(doc, part_id, state.note_id) else {
        return;
    };
    let resolution = doc.project().resolution();
    let unit = note_edit::snap_unit(vm, resolution);
    if old.duration <= unit {
        return;
    }
    let min_ticks = if vm.is_snap_on { unit } else { MIN_NOTE_TICKS };
    let max_left_ticks = if vm.is_snap_on && unit > 0 { (old.duration - 1) / unit * unit } else { old.duration - MIN_NOTE_TICKS };
    if max_left_ticks < min_ticks {
        return;
    }
    let Some((tone, position, duration)) = note_edit::new_note_at(vm, resolution, x, y) else {
        return;
    };
    let new_note = doc.project().create_note_at(tone, position, duration);
    let new_id = new_note.id;
    let add = AddNoteCommand::new(doc.project(), part_id, vec![new_note]);
    doc.execute(Box::new(add));
    state.new_note_id = Some(new_id);
    let mut expressions = old.phoneme_expressions.clone();
    expressions.sort_by_key(|e| e.index);
    for exp in expressions {
        let command = SetNoteExpressionCommand::new(doc.project(), part_id, new_id, &exp.abbr, vec![Some(exp.value)]);
        doc.execute(Box::new(command));
    }
    let lyric = ChangeNoteLyricCommand::single(doc.project(), part_id, new_id, presets.splitted_lyric.clone());
    doc.execute(Box::new(lyric));
}

/// `UpdateSplit`: moves the cut to the pointer's tick, or its nearest snap line.
pub fn update_split(doc: &mut impl LiveDocument, vm: &NotesViewModel, part_id: PartId, state: &SplitState, x: f64) {
    let Some(new_id) = state.new_note_id else {
        return;
    };
    let (Some(first), Some(_)) = (note(doc, part_id, state.note_id), note(doc, part_id, new_id)) else {
        return;
    };
    let unit = note_edit::snap_unit(vm, doc.project().resolution());
    let tick = note_edit::point_to_tick(vm, x);
    let mut delta_duration = if vm.is_snap_on {
        ((tick as f64 / unit as f64).round() as i32) * unit - first.end()
    } else {
        tick - first.end()
    };
    let min_ticks = if vm.is_snap_on { unit } else { MIN_NOTE_TICKS };
    let mut max_shrink = first.duration - min_ticks;
    if vm.is_snap_on && unit > 0 {
        max_shrink = max_shrink.div_euclid(unit) * unit;
    }
    let max_ticks = if vm.is_snap_on && unit > 0 { (state.old_duration - 1) / unit * unit } else { state.old_duration - MIN_NOTE_TICKS };
    let max_grow = max_ticks - first.duration;
    // The shrink limit is rounded to the grid, so the bounds can cross; the longest first
    // half is then the only cut left.
    if max_grow < -max_shrink {
        max_shrink = -max_grow;
    }
    delta_duration = delta_duration.clamp(-max_shrink, max_grow);
    if delta_duration == 0 {
        return;
    }

    if first.duration + delta_duration < state.old_duration {
        execute_resize(doc, part_id, new_id, -delta_duration);
        execute_resize(doc, part_id, state.note_id, delta_duration);
        if let Some(first) = note(doc, part_id, state.note_id).filter(|n| n.duration > state.old_duration - END_GAP) {
            execute_resize(doc, part_id, state.note_id, state.old_duration - first.duration - END_GAP);
        }
        if let (Some(first), Some(second)) = (note(doc, part_id, state.note_id), note(doc, part_id, new_id)) {
            if first.duration + second.duration > state.old_duration {
                execute_resize(doc, part_id, new_id, -(first.duration + second.duration - state.old_duration));
            }
        }
        if let (Some(first), Some(second)) = (note(doc, part_id, state.note_id), note(doc, part_id, new_id)) {
            let command = MoveNoteCommand::new(doc.project(), part_id, vec![new_id], first.end() - second.position, 0);
            doc.execute(Box::new(command));
        }
    }

    if state.old_vibrato_length > 0.0 {
        hand_over_vibrato(doc, part_id, state, new_id);
    }
}

fn execute_resize(doc: &mut impl LiveDocument, part_id: PartId, id: NoteId, delta: i32) {
    let command = ResizeNoteCommand::new(doc.project(), part_id, vec![id], delta);
    doc.execute(Box::new(command));
}

fn set_vibrato(doc: &mut impl LiveDocument, part_id: PartId, id: NoteId, field: VibratoField, value: f32) {
    let command = VibratoFieldCommand::new(doc.project(), part_id, id, field, value);
    doc.execute(Box::new(command));
}

/// The second half takes the vibrato's depth and period. When the vibrato started in the
/// first half it now spans the cut: the first half keeps its fade in, the second its fade
/// out, and the second half's shift keeps the phase going.
fn hand_over_vibrato(doc: &mut impl LiveDocument, part_id: PartId, state: &SplitState, new_id: NoteId) {
    let (Some(first), Some(second)) = (note(doc, part_id, state.note_id), note(doc, part_id, new_id)) else {
        return;
    };
    set_vibrato(doc, part_id, new_id, VibratoField::Depth, first.vibrato.depth());
    set_vibrato(doc, part_id, new_id, VibratoField::Period, first.vibrato.period());
    let old_ticks = state.old_vibrato_ticks();
    let second_ticks = second.duration as f32;
    if old_ticks > second_ticks {
        let first_ticks = old_ticks - second_ticks;
        set_vibrato(doc, part_id, new_id, VibratoField::Length, 100.0);
        set_vibrato(doc, part_id, state.note_id, VibratoField::Length, first_ticks * 100.0 / first.duration as f32);
        let fade_in_ticks = state.old_fade_in * old_ticks / 100.0;
        let fade_out_ticks = state.old_fade_out * old_ticks / 100.0;
        set_vibrato(doc, part_id, state.note_id, VibratoField::FadeIn, fade_in_ticks * 100.0 / first_ticks);
        set_vibrato(doc, part_id, state.note_id, VibratoField::FadeOut, 0.0);
        set_vibrato(doc, part_id, new_id, VibratoField::FadeIn, 0.0);
        set_vibrato(doc, part_id, new_id, VibratoField::FadeOut, fade_out_ticks * 100.0 / second_ticks);
        let period = first.vibrato.period();
        let first_ms = doc.project().time_axis.ms_between_tick_pos(second.position as f64, second.position as f64 + first_ticks as f64);
        let mut shift = (100.0 * (first_ms % period as f64 / period as f64)) as f32 + state.old_shift;
        if shift > 100.0 {
            shift -= 100.0;
        }
        set_vibrato(doc, part_id, new_id, VibratoField::Shift, shift);
    } else {
        set_vibrato(doc, part_id, state.note_id, VibratoField::Length, 0.0);
        set_vibrato(doc, part_id, new_id, VibratoField::Length, old_ticks * 100.0 / second_ticks);
        set_vibrato(doc, part_id, new_id, VibratoField::FadeIn, state.old_fade_in);
        set_vibrato(doc, part_id, new_id, VibratoField::FadeOut, state.old_fade_out);
        set_vibrato(doc, part_id, new_id, VibratoField::Shift, state.old_shift);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::piano_roll::constants as pc;
    use openutau_core::ustx::UVoicePart;

    struct TestDocument(UProject);

    impl LiveDocument for TestDocument {
        fn project(&self) -> &UProject {
            &self.0
        }
        fn execute(&mut self, mut command: Box<dyn UCommand>) {
            command.execute(&mut self.0);
        }
    }

    /// 1 px a tick, 10 px rows with tone 59 on the row at y 0..10, snapping to 120 ticks; a
    /// 480 tick note at tick 0.
    fn setup() -> (NotesViewModel, TestDocument, PartId, NoteId) {
        let mut vm = NotesViewModel::new(0, 0);
        vm.tick_width = 1.0;
        vm.track_height = 10.0;
        vm.track_offset = (pc::MAX_TONE - 1 - 59) as f64;
        vm.snap_div = 16;
        let mut project = UProject::default();
        let note = project.create_note_at(59, 0, 480);
        let note_id = note.id;
        let mut part = UVoicePart { duration: 3840, ..Default::default() };
        part.insert_note(note);
        let part_id = part.id;
        project.parts.push(UPart::Voice(part));
        vm.part_id = part_id;
        (vm, TestDocument(project), part_id, note_id)
    }

    fn spans(doc: &TestDocument, part_id: PartId) -> Vec<(i32, i32, String)> {
        let part = doc.0.parts.iter().find(|p| p.id() == part_id).and_then(UPart::as_voice).unwrap();
        part.notes.iter().map(|n| (n.position, n.duration, n.lyric.clone())).collect()
    }

    #[test]
    fn cutting_at_a_snap_line_splits_the_note_there_with_the_split_lyric() {
        let (vm, mut doc, part_id, note_id) = setup();
        let mut state = SplitState::new(&note(&doc, part_id, note_id).unwrap());

        begin_split(&mut doc, &vm, part_id, &mut state, &NotePresets::default(), (250.0, 5.0));
        update_split(&mut doc, &vm, part_id, &state, 250.0);

        let lyric = note(&doc, part_id, note_id).unwrap().lyric;
        assert_eq!(spans(&doc, part_id), vec![(0, 240, lyric), (240, 240, "+".to_string())]);
    }

    #[test]
    fn a_note_one_snap_unit_long_is_not_split() {
        let (mut vm, mut doc, part_id, note_id) = setup();
        vm.snap_div = 4;
        let mut state = SplitState::new(&note(&doc, part_id, note_id).unwrap());

        begin_split(&mut doc, &vm, part_id, &mut state, &NotePresets::default(), (250.0, 5.0));

        assert_eq!(state.new_note_id, None);
    }
}

//! The note edit states of NoteEditStates.cs that change notes: drawing a note with the pen,
//! moving, resizing and erasing notes, and the selection box of the cursor tool. Each state
//! turns a pointer position into the note edits to execute, in the order they run, inside
//! the undo group it opened.

use openutau_core::ustx::{NoteId, UNote, UVoicePart};
use openutau_core::util::note_presets::NotePresets;

use crate::views::piano_roll::{constants as pc, NotesViewModel};

/// `ViewConstants.ResizeMargin`.
const RESIZE_MARGIN: f64 = 8.0;
/// `NoteMoveEditState` ignores the first few pixels of a drag.
const MOVE_THRESHOLD: f64 = 4.0;
/// The shortest note without snapping.
const MIN_NOTE_TICKS: i32 = 15;

#[derive(Clone, Debug, PartialEq)]
pub enum NoteEdit {
    Move { note_ids: Vec<NoteId>, delta_tick: i32, delta_tone: i32 },
    Resize { note_ids: Vec<NoteId>, delta_duration: i32 },
    VibratoLength { note_id: NoteId, length: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteHit {
    pub note_id: NoteId,
    pub resize: Option<ResizeFrom>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeFrom {
    Start,
    End,
}

/// `PointToTick`, relative to the open part.
pub fn point_to_tick(vm: &NotesViewModel, x: f64) -> i32 {
    (x / vm.tick_width + vm.tick_offset) as i32
}

pub fn point_to_tone(vm: &NotesViewModel, y: f64) -> i32 {
    pc::MAX_TONE - 1 - (y / vm.track_height + vm.track_offset) as i32
}

pub fn point_to_tone_double(vm: &NotesViewModel, y: f64) -> f64 {
    (pc::MAX_TONE - 1) as f64 - (y / vm.track_height + vm.track_offset) + 0.5
}

pub fn snap_unit(vm: &NotesViewModel, resolution: i32) -> i32 {
    resolution * 4 / vm.snap_div.max(1)
}

fn floor_to(tick: i32, unit: i32) -> i32 {
    tick.div_euclid(unit) * unit
}

/// `HitTestNote`: the note under the point, and whether the point is on one of its ends.
pub fn hit_note(vm: &NotesViewModel, part: &UVoicePart, x: f64, y: f64) -> Option<NoteHit> {
    let tick = point_to_tick(vm, x);
    let tone = point_to_tone_double(vm, y);
    let note = part.notes.iter().filter(|note| note.position <= tick && tick <= note.end()).find(|note| {
        let adjusted = note.adjusted_tone() as f64;
        (adjusted - 0.5..=adjusted + 0.5).contains(&tone)
    })?;
    let x1 = vm.tick_tone_to_point(note.position as f64, 0.0).0;
    let x2 = vm.tick_tone_to_point(note.end() as f64, 0.0).0;
    let at_start = x >= x1 && x < x1 + RESIZE_MARGIN;
    let at_end = x <= x2 && x > x2 - RESIZE_MARGIN;
    let resize = match (at_start, at_end) {
        (_, true) => Some(ResizeFrom::End),
        (true, false) => Some(ResizeFrom::Start),
        (false, false) => None,
    };
    Some(NoteHit { note_id: note.id, resize })
}

fn find(part: &UVoicePart, id: NoteId) -> Option<&UNote> {
    part.notes.iter().find(|note| note.id == id)
}

/// `MaybeAddNote`: the note a pen click at the point adds, if the point is inside the part.
pub fn new_note_at(vm: &NotesViewModel, resolution: i32, x: f64, y: f64) -> Option<(i32, i32, i32)> {
    let tone = point_to_tone(vm, y);
    if !(0..pc::MAX_TONE).contains(&tone) {
        return None;
    }
    let tick = point_to_tick(vm, x);
    if tick < 0 {
        return None;
    }
    let unit = snap_unit(vm, resolution);
    let duration = if vm.is_snap_on { unit } else { MIN_NOTE_TICKS };
    Some((tone, floor_to(tick, unit), duration))
}

/// The note a new note starts inside, which `NoteDrawEditState` cuts at the new note.
pub fn note_cut_by(part: &UVoicePart, new_note: NoteId) -> Option<NoteEdit> {
    let note = find(part, new_note)?;
    let prev = part.notes.iter().find(|n| n.position < note.position && note.position < n.end())?;
    Some(NoteEdit::Resize { note_ids: vec![prev.id], delta_duration: note.position - prev.end() })
}

/// The most the selection, or the note alone, can shrink by.
fn max_shrink(part: &UVoicePart, note: &UNote, selection: &[NoteId], unit: i32, is_snap_on: bool) -> i32 {
    let min_ticks = if is_snap_on { unit } else { MIN_NOTE_TICKS };
    let selected = selection.iter().filter_map(|&id| find(part, id)).map(|n| n.duration - min_ticks).min();
    let max = selected.unwrap_or(note.duration - min_ticks);
    if is_snap_on && unit > 0 {
        floor_to(max, unit)
    } else {
        max
    }
}

/// `NoteDrawEditState.Update`: the drawn note follows the pointer's tone and ends at the
/// snap line after it. Each resize turns the auto vibrato on or off for the new length.
pub fn draw_update(
    vm: &NotesViewModel,
    part: &UVoicePart,
    resolution: i32,
    presets: &NotePresets,
    note_id: NoteId,
    x: f64,
    y: f64,
) -> Vec<NoteEdit> {
    let Some(note) = find(part, note_id) else {
        return vec![];
    };
    let unit = snap_unit(vm, resolution);
    let delta_tone = point_to_tone(vm, y) - note.tone;
    let mut new_end = point_to_tick(vm, x);
    if vm.is_snap_on {
        new_end = floor_to(new_end, unit) + unit;
    }
    let mut delta_duration = new_end - note.end();
    if delta_duration < 0 {
        delta_duration = delta_duration.max(-max_shrink(part, note, &[], unit, vm.is_snap_on));
    }
    let mut edits = vec![];
    if delta_tone != 0 {
        edits.push(NoteEdit::Move { note_ids: vec![note_id], delta_tick: 0, delta_tone });
    }
    if delta_duration != 0 {
        edits.push(NoteEdit::Resize { note_ids: vec![note_id], delta_duration });
        let auto_vibrato = presets.auto_vibrato_toggle && note.duration + delta_duration >= presets.auto_vibrato_note_duration;
        let length = if auto_vibrato { presets.default_vibrato.vibrato_length } else { 0.0 };
        edits.push(NoteEdit::VibratoLength { note_id, length });
    }
    edits
}

pub struct MoveState {
    pub note_id: NoteId,
    pub start: (f64, f64),
    /// From the note's start to the pointer, in pixels.
    pub x_offset: f64,
    /// Alt+drag copies the selection on the first move and moves the copies.
    pub duplicate_pending: bool,
}

/// `SelectNotesUntil`: Shift+click extends the selection over every note from its first or
/// last note to the clicked one.
pub fn select_notes_until(part: &UVoicePart, selection: &[NoteId], note_id: NoteId) -> Vec<NoteId> {
    let selected_indices: Vec<usize> = (0..part.notes.len()).filter(|&i| selection.contains(&part.notes[i].id)).collect();
    let (Some(&first), Some(&last)) = (selected_indices.first(), selected_indices.last()) else {
        return vec![note_id];
    };
    let Some(index) = part.notes.iter().position(|n| n.id == note_id) else {
        return selection.to_vec();
    };
    let mut result = selection.to_vec();
    for note in &part.notes[first.min(index)..=last.max(index)] {
        if !result.contains(&note.id) {
            result.push(note.id);
        }
    }
    result
}

/// `NoteMoveEditState.Update`: the selection follows the grabbed note, inside the part and
/// the tone range.
pub fn move_update(vm: &NotesViewModel, part: &UVoicePart, resolution: i32, state: &MoveState, selection: &[NoteId], x: f64, y: f64) -> Vec<NoteEdit> {
    if (x - state.start.0).abs() + (y - state.start.1).abs() < MOVE_THRESHOLD {
        return vec![];
    }
    let Some(note) = find(part, state.note_id) else {
        return vec![];
    };
    let notes: Vec<&UNote> = selection.iter().filter_map(|&id| find(part, id)).collect();
    let notes = if notes.is_empty() { vec![note] } else { notes };
    let min_tone = notes.iter().map(|n| n.tone).min().unwrap_or(note.tone);
    let max_tone = notes.iter().map(|n| n.tone).max().unwrap_or(note.tone);
    let delta_tone = (point_to_tone(vm, y) - note.tone).clamp(-min_tone, pc::MAX_TONE - 1 - max_tone);

    let mut new_position = point_to_tick(vm, x - state.x_offset);
    if vm.is_snap_on {
        new_position = floor_to(new_position, snap_unit(vm, resolution));
    }
    let min_position = notes.iter().map(|n| n.position).min().unwrap_or(note.position);
    let max_end = notes.iter().map(|n| n.end()).max().unwrap_or(note.end());
    let delta_tick = (new_position - note.position).clamp(-min_position, part.duration - max_end);
    if delta_tone == 0 && delta_tick == 0 {
        return vec![];
    }
    vec![NoteEdit::Move { note_ids: notes.iter().map(|n| n.id).collect(), delta_tick, delta_tone }]
}

pub struct ResizeState {
    pub note_id: NoteId,
    pub from: ResizeFrom,
    /// The note before the start or after the end, with its duration when the drag began.
    pub neighbor: Option<(NoteId, i32)>,
}

impl ResizeState {
    pub fn new(part: &UVoicePart, note_id: NoteId, from: ResizeFrom) -> Self {
        let index = part.notes.iter().position(|n| n.id == note_id);
        let neighbor = index.and_then(|i| match from {
            ResizeFrom::Start => i.checked_sub(1).and_then(|i| part.notes.get(i)),
            ResizeFrom::End => part.notes.get(i + 1),
        });
        ResizeState { note_id, from, neighbor: neighbor.map(|n| (n.id, n.duration)) }
    }
}

/// `NoteResizeEditState.Update`: the note, or the selection, ends (or starts) at the snap
/// line at the pointer. A lone note pushes a touching neighbour along when it grows, gives
/// back what it took when it shrinks, and with Alt drags the neighbour's edge either way.
pub fn resize_update(
    vm: &NotesViewModel,
    part: &UVoicePart,
    resolution: i32,
    state: &ResizeState,
    selection: &[NoteId],
    alt: bool,
    x: f64,
) -> Vec<NoteEdit> {
    let (note_id, from) = (state.note_id, state.from);
    let Some(note) = find(part, note_id) else {
        return vec![];
    };
    let unit = snap_unit(vm, resolution);
    let mut new_tick = point_to_tick(vm, x);
    if vm.is_snap_on {
        new_tick = floor_to(new_tick, unit) + if from == ResizeFrom::End { unit } else { 0 };
    }
    let mut delta_duration = match from {
        ResizeFrom::Start => note.position - new_tick,
        ResizeFrom::End => new_tick - note.end(),
    };
    let min_ticks = if vm.is_snap_on { unit } else { MIN_NOTE_TICKS };
    if delta_duration < 0 {
        delta_duration = delta_duration.max(-max_shrink(part, note, selection, unit, vm.is_snap_on));
    }

    let neighbor = state.neighbor.and_then(|(id, length)| find(part, id).map(|n| (n, length)));
    let touches = |n: &UNote| match from {
        ResizeFrom::End => n.position == note.end() || (delta_duration > 0 && n.position < note.end() + delta_duration),
        ResizeFrom::Start => n.end() == note.position || (delta_duration > 0 && note.position - delta_duration < n.end()),
    };
    let neighbor = neighbor.filter(|&(n, length)| {
        selection.len() <= 1 && (alt || delta_duration > 0 || n.duration < length) && touches(n)
    });
    if let Some((n, _)) = neighbor {
        delta_duration = delta_duration.min((n.duration - min_ticks).max(0));
    }
    if from == ResizeFrom::Start {
        delta_duration = delta_duration.min(note.position);
    }
    if delta_duration == 0 {
        return vec![];
    }
    let mut edits = vec![];
    if let Some((n, length)) = neighbor {
        let cut = if from == ResizeFrom::End && n.position != note.end() {
            note.end() + delta_duration - n.position
        } else if from == ResizeFrom::Start && n.end() != note.position {
            n.end() - (note.position - delta_duration)
        } else if !alt && delta_duration < 0 {
            delta_duration.max(n.duration - length)
        } else {
            delta_duration
        };
        if from == ResizeFrom::End {
            edits.push(NoteEdit::Move { note_ids: vec![n.id], delta_tick: cut, delta_tone: 0 });
        }
        edits.push(NoteEdit::Resize { note_ids: vec![n.id], delta_duration: -cut });
    }
    let note_ids = if selection.len() > 1 { selection.to_vec() } else { vec![note_id] };
    if from == ResizeFrom::Start {
        edits.push(NoteEdit::Move { note_ids: note_ids.clone(), delta_tick: -delta_duration, delta_tone: 0 });
    }
    edits.push(NoteEdit::Resize { note_ids, delta_duration });
    edits
}

/// `NoteSelectionEditState.Update` with `TempSelectNotes`: the notes the box from the start
/// point to the pointer covers. The box spans whole snap cells and tone rows.
pub fn notes_in_box(vm: &NotesViewModel, part: &UVoicePart, resolution: i32, start: (f64, f64), x: f64, y: f64) -> Vec<NoteId> {
    let (tick0, tick1) = box_ticks(vm, resolution, start, x);
    let (tone0, tone1) = box_tones(vm, start, y);
    part.notes
        .iter()
        .filter(|n| n.end() > tick0 && n.position < tick1 && n.tone > tone0 && n.tone <= tone1)
        .map(|n| n.id)
        .collect()
}

/// The selection box in pixels relative to the notes canvas: left, top, width, height.
pub fn selection_box(vm: &NotesViewModel, resolution: i32, start: (f64, f64), x: f64, y: f64) -> (f64, f64, f64, f64) {
    let (tick0, tick1) = box_ticks(vm, resolution, start, x);
    let (tone0, tone1) = box_tones(vm, start, y);
    let (left, top) = vm.tick_tone_to_point(tick0 as f64, tone1 as f64);
    ((left), top, (tick1 - tick0) as f64 * vm.tick_width + 1.0, (tone1 - tone0) as f64 * vm.track_height)
}

fn box_ticks(vm: &NotesViewModel, resolution: i32, start: (f64, f64), x: f64) -> (i32, i32) {
    let (a, b) = (point_to_tick(vm, start.0), point_to_tick(vm, x));
    let unit = snap_unit(vm, resolution);
    (floor_to(a.min(b), unit), floor_to(a.max(b), unit) + unit)
}

fn box_tones(vm: &NotesViewModel, start: (f64, f64), y: f64) -> (i32, i32) {
    let (a, b) = (point_to_tone(vm, start.1), point_to_tone(vm, y));
    (a.min(b) - 1, a.max(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::UProject;

    /// A view with 1 px per tick and 10 px rows, with tone 59 on the row at y 0..10.
    fn view() -> NotesViewModel {
        let mut vm = NotesViewModel::new(0, 0);
        vm.tick_width = 1.0;
        vm.track_height = 10.0;
        vm.tick_offset = 0.0;
        vm.track_offset = (pc::MAX_TONE - 1 - 59) as f64;
        vm.snap_div = 16;
        vm
    }

    fn part_with(notes: &[(i32, i32, i32)]) -> UVoicePart {
        let project = UProject::default();
        let mut part = UVoicePart { duration: 3840, ..Default::default() };
        for &(tone, position, duration) in notes {
            part.insert_note(project.create_note_at(tone, position, duration));
        }
        part
    }

    #[test]
    fn a_pen_click_adds_a_snap_unit_long_note_at_the_snap_line_before_it() {
        let vm = view();

        let note = new_note_at(&vm, 480, 250.0, 15.0);

        assert_eq!(note, Some((58, 240, 120)));
    }

    #[test]
    fn a_pen_click_before_the_part_adds_nothing() {
        let mut vm = view();
        vm.tick_offset = -100.0;

        assert_eq!(new_note_at(&vm, 480, 50.0, 5.0), None);
    }

    #[test]
    fn the_last_eight_pixels_of_a_note_resize_it() {
        let vm = view();
        let part = part_with(&[(59, 0, 480)]);
        let id = part.notes[0].id;

        let body = hit_note(&vm, &part, 200.0, 5.0);
        let end = hit_note(&vm, &part, 475.0, 5.0);
        let start = hit_note(&vm, &part, 3.0, 5.0);

        assert_eq!(body, Some(NoteHit { note_id: id, resize: None }));
        assert_eq!(end, Some(NoteHit { note_id: id, resize: Some(ResizeFrom::End) }));
        assert_eq!(start, Some(NoteHit { note_id: id, resize: Some(ResizeFrom::Start) }));
        assert_eq!(hit_note(&vm, &part, 200.0, 15.0), None);
    }

    #[test]
    fn drawing_to_the_right_ends_the_note_at_the_next_snap_line() {
        let vm = view();
        let part = part_with(&[(59, 0, 120)]);
        let id = part.notes[0].id;

        let edits = draw_update(&vm, &part, 480, &NotePresets::default(), id, 300.0, 15.0);

        assert_eq!(
            edits,
            vec![
                NoteEdit::Move { note_ids: vec![id], delta_tick: 0, delta_tone: -1 },
                NoteEdit::Resize { note_ids: vec![id], delta_duration: 240 },
                NoteEdit::VibratoLength { note_id: id, length: 0.0 },
            ]
        );
    }

    #[test]
    fn drawing_a_note_past_the_auto_vibrato_duration_gives_it_the_default_vibrato() {
        let vm = view();
        let part = part_with(&[(59, 0, 120)]);
        let id = part.notes[0].id;
        let presets = NotePresets { auto_vibrato_toggle: true, ..Default::default() };

        let edits = draw_update(&vm, &part, 480, &presets, id, 500.0, 5.0);

        assert_eq!(
            edits,
            vec![
                NoteEdit::Resize { note_ids: vec![id], delta_duration: 480 },
                NoteEdit::VibratoLength { note_id: id, length: 75.0 },
            ]
        );
    }

    #[test]
    fn moving_snaps_the_grabbed_note_and_stays_inside_the_part() {
        let vm = view();
        let part = part_with(&[(59, 0, 480)]);
        let id = part.notes[0].id;
        let state = MoveState { note_id: id, start: (100.0, 5.0), x_offset: 100.0, duplicate_pending: false };

        let right = move_update(&vm, &part, 480, &state, &[], 350.0, 5.0);
        let left = move_update(&vm, &part, 480, &state, &[], 0.0, 5.0);
        let still = move_update(&vm, &part, 480, &state, &[], 102.0, 6.0);

        assert_eq!(right, vec![NoteEdit::Move { note_ids: vec![id], delta_tick: 240, delta_tone: 0 }]);
        assert_eq!(left, vec![]);
        assert_eq!(still, vec![]);
    }

    #[test]
    fn resizing_from_the_start_moves_the_note_and_keeps_its_end() {
        let vm = view();
        let part = part_with(&[(59, 240, 240)]);
        let id = part.notes[0].id;

        let state = ResizeState::new(&part, id, ResizeFrom::Start);

        let edits = resize_update(&vm, &part, 480, &state, &[], false, 130.0);

        assert_eq!(
            edits,
            vec![
                NoteEdit::Move { note_ids: vec![id], delta_tick: -120, delta_tone: 0 },
                NoteEdit::Resize { note_ids: vec![id], delta_duration: 120 },
            ]
        );
    }

    #[test]
    fn resizing_never_makes_a_note_shorter_than_a_snap_unit() {
        let vm = view();
        let part = part_with(&[(59, 0, 480)]);
        let id = part.notes[0].id;

        let state = ResizeState::new(&part, id, ResizeFrom::End);

        let edits = resize_update(&vm, &part, 480, &state, &[], false, 10.0);

        assert_eq!(edits, vec![NoteEdit::Resize { note_ids: vec![id], delta_duration: -360 }]);
    }

    #[test]
    fn growing_into_a_touching_neighbour_pushes_its_start_back() {
        let vm = view();
        let part = part_with(&[(59, 0, 240), (59, 240, 480)]);
        let (id, next) = (part.notes[0].id, part.notes[1].id);
        let state = ResizeState::new(&part, id, ResizeFrom::End);

        let edits = resize_update(&vm, &part, 480, &state, &[], false, 300.0);

        assert_eq!(
            edits,
            vec![
                NoteEdit::Move { note_ids: vec![next], delta_tick: 120, delta_tone: 0 },
                NoteEdit::Resize { note_ids: vec![next], delta_duration: -120 },
                NoteEdit::Resize { note_ids: vec![id], delta_duration: 120 },
            ]
        );
    }

    #[test]
    fn shrinking_leaves_a_neighbour_alone_unless_alt_is_held() {
        let vm = view();
        let part = part_with(&[(59, 0, 240), (59, 240, 480)]);
        let (id, next) = (part.notes[0].id, part.notes[1].id);
        let state = ResizeState::new(&part, id, ResizeFrom::End);

        let plain = resize_update(&vm, &part, 480, &state, &[], false, 50.0);
        let with_alt = resize_update(&vm, &part, 480, &state, &[], true, 50.0);

        assert_eq!(plain, vec![NoteEdit::Resize { note_ids: vec![id], delta_duration: -120 }]);
        assert_eq!(
            with_alt,
            vec![
                NoteEdit::Move { note_ids: vec![next], delta_tick: -120, delta_tone: 0 },
                NoteEdit::Resize { note_ids: vec![next], delta_duration: 120 },
                NoteEdit::Resize { note_ids: vec![id], delta_duration: -120 },
            ]
        );
    }

    #[test]
    fn shift_clicking_after_the_selection_selects_every_note_up_to_the_clicked_one() {
        let part = part_with(&[(59, 0, 120), (59, 120, 120), (59, 240, 120), (59, 360, 120)]);
        let ids: Vec<NoteId> = part.notes.iter().map(|n| n.id).collect();

        let selection = select_notes_until(&part, &[ids[1]], ids[3]);

        assert_eq!(selection, vec![ids[1], ids[2], ids[3]]);
    }

    #[test]
    fn a_new_note_cuts_the_note_it_starts_in() {
        let part = part_with(&[(59, 0, 480), (60, 240, 120)]);
        let (long, new) = (part.notes[0].id, part.notes[1].id);

        assert_eq!(note_cut_by(&part, new), Some(NoteEdit::Resize { note_ids: vec![long], delta_duration: -240 }));
    }

    #[test]
    fn the_selection_box_takes_the_notes_it_touches() {
        let vm = view();
        let part = part_with(&[(59, 0, 120), (58, 480, 120), (57, 960, 120)]);

        let selected = notes_in_box(&vm, &part, 480, (10.0, 5.0), 500.0, 15.0);

        assert_eq!(selected, vec![part.notes[0].id, part.notes[1].id]);
    }
}

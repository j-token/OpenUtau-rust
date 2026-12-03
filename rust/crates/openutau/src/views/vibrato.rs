//! The vibrato of NotesCanvas.cs and NoteEditStates.cs: `RenderVibrato` draws the curve,
//! `RenderVibratoToggle` and `RenderVibratoControl` its toggle and handles, `HitTestVibrato`
//! finds the handle under the pointer and the `VibratoChange*State`s drag it.

use openutau_core::ustx::{NoteId, UNote, UProject, UVoicePart};
use openutau_doc::commands::{VibratoField, VibratoFieldCommand};
use openutau_doc::UCommand;

use crate::views::note_edit;
use crate::views::piano_roll::{constants as pc, NotesViewModel};

const TOGGLE_OFFSET: f64 = 10.0;
const TOGGLE_HIT: f64 = 5.0;
const HANDLE_HIT: f64 = 3.0;
/// The toggle icon path, `M-6.5 1 L-6 1.5 ... Z`, centred on the toggle position.
pub const TOGGLE_ICON: [(f32, f32); 12] = [
    (-6.5, 1.0),
    (-6.0, 1.5),
    (-4.5, 0.0),
    (-2.0, 2.5),
    (0.5, 0.0),
    (3.0, 2.5),
    (6.5, -1.0),
    (6.0, -1.5),
    (4.5, 0.0),
    (2.0, -2.5),
    (-0.5, 0.0),
    (-3.0, -2.5),
];

fn point(vm: &NotesViewModel, (tick, tone): (f32, f32)) -> (f64, f64) {
    vm.tick_tone_to_point(tick as f64, tone as f64)
}

fn period_ticks(project: &UProject, note: &UNote) -> f32 {
    let position_ms = note.position_ms;
    project.time_axis.ticks_between_ms_pos(position_ms, position_ms + note.vibrato.period() as f64) as f32
}

/// `RenderVibrato`: the curve every sixteenth of a period, in canvas coordinates.
pub fn vibrato_curve(vm: &NotesViewModel, project: &UProject, note: &UNote) -> Option<Vec<(f64, f64)>> {
    let vibrato = &note.vibrato;
    if vibrato.length() == 0.0 {
        return None;
    }
    let n_period = period_ticks(project, note) / note.duration as f32;
    let at = |n_pos: f32| {
        let (tick, tone) = vibrato.evaluate(n_pos, n_period, note);
        point(vm, (tick, tone - 0.5))
    };
    let mut n_pos = vibrato.normalized_start();
    let mut points = vec![at(n_pos)];
    while n_pos < 1.0 {
        n_pos = (n_pos + n_period / 16.0).min(1.0);
        points.push(at(n_pos));
    }
    Some(points)
}

/// Where `RenderVibratoToggle` centres the icon.
pub fn toggle_position(vm: &NotesViewModel, note: &UNote) -> (f64, f64) {
    let (x, y) = point(vm, note.vibrato.toggle(note));
    (x - TOGGLE_OFFSET, y)
}

pub struct VibratoControl {
    pub start: (f64, f64),
    pub fade_in: (f64, f64),
    pub fade_out: (f64, f64),
    pub end: (f64, f64),
    pub period_start: (f64, f64),
    pub period_end: (f64, f64),
}

/// The envelope points and the period box of `RenderVibratoControl`, before its offsets.
pub fn vibrato_control(vm: &NotesViewModel, project: &UProject, note: &UNote) -> Option<VibratoControl> {
    let vibrato = &note.vibrato;
    if vibrato.length() == 0.0 {
        return None;
    }
    let (period_start, period_end) = vibrato.period_start_end(&project.time_axis, note);
    Some(VibratoControl {
        start: point(vm, vibrato.envelope_start(note)),
        fade_in: point(vm, vibrato.envelope_fade_in(note)),
        fade_out: point(vm, vibrato.envelope_fade_out(note)),
        end: point(vm, vibrato.envelope_end(note)),
        period_start: point(vm, period_start),
        period_end: point(vm, period_end),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VibratoHandle {
    Toggle,
    Start,
    FadeIn,
    FadeOut,
    Depth,
    Period,
    /// The shift is dragged relative to where the box was grabbed.
    Shift { hit_x: f64, initial_shift: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VibratoHit {
    pub note_id: NoteId,
    pub handle: VibratoHandle,
}

fn within(a: (f64, f64), b: (f64, f64), distance: f64) -> bool {
    (a.0 - b.0).abs() < distance && (a.1 - b.1).abs() < distance
}

/// `HitTestVibrato`.
pub fn hit_vibrato(
    vm: &NotesViewModel,
    project: &UProject,
    part: &UVoicePart,
    selection: &[NoteId],
    lock_unselected: bool,
    pointer: (f64, f64),
) -> Option<VibratoHit> {
    for note in &part.notes {
        if lock_unselected && !selection.is_empty() && !selection.contains(&note.id) {
            continue;
        }
        let hit = |handle| Some(VibratoHit { note_id: note.id, handle });
        if within(toggle_position(vm, note), pointer, TOGGLE_HIT) {
            return hit(VibratoHandle::Toggle);
        }
        let Some(control) = vibrato_control(vm, project, note) else {
            continue;
        };
        let mut handle = if within(control.start, pointer, HANDLE_HIT) {
            Some(VibratoHandle::Start)
        } else if within(control.fade_in, pointer, HANDLE_HIT) {
            Some(VibratoHandle::FadeIn)
        } else if within(control.fade_out, pointer, HANDLE_HIT) {
            Some(VibratoHandle::FadeOut)
        } else if (control.fade_in.1 - pointer.1).abs() < HANDLE_HIT && control.fade_in.0 < pointer.0 && pointer.0 < control.fade_out.0 {
            Some(VibratoHandle::Depth)
        } else {
            None
        };
        // The period box is tested last and wins, as in the original.
        if (pointer.1 - control.period_end.1).abs() < vm.track_height / 6.0 {
            if (pointer.0 - control.period_end.0).abs() < HANDLE_HIT {
                handle = Some(VibratoHandle::Period);
            } else if pointer.0 > control.period_start.0 && pointer.0 < control.period_end.0 {
                handle = Some(VibratoHandle::Shift { hit_x: pointer.0, initial_shift: note.vibrato.shift() });
            }
        }
        if let Some(handle) = handle {
            return hit(handle);
        }
    }
    None
}

/// `NotesViewModel.ToggleVibrato`: the default length on a note without vibrato, else none.
pub fn toggle_command(project: &UProject, part: &UVoicePart, note_id: NoteId, default_length: f32) -> Option<Box<dyn UCommand>> {
    let note = part.notes.iter().find(|n| n.id == note_id)?;
    let length = if note.vibrato.length() == 0.0 { default_length } else { 0.0 };
    Some(Box::new(VibratoFieldCommand::new(project, part.id, note_id, VibratoField::Length, length)))
}

/// The `Update` of the `VibratoChange*State` for the handle: the commands bringing it to the
/// pointer.
pub fn drag_commands(
    vm: &NotesViewModel,
    project: &UProject,
    part: &UVoicePart,
    hit: VibratoHit,
    (x, y): (f64, f64),
) -> Vec<Box<dyn UCommand>> {
    let Some(note) = part.notes.iter().find(|n| n.id == hit.note_id) else {
        return vec![];
    };
    let vibrato = &note.vibrato;
    let command = |field, value: f32| -> Box<dyn UCommand> { Box::new(VibratoFieldCommand::new(project, part.id, note.id, field, value)) };
    let tick = note_edit::point_to_tick(vm, x) as f32;
    let (position, duration) = (note.position as f32, note.duration as f32);
    let vibrato_ticks = vibrato.length() / 100.0 * duration;
    let start_tick = position + duration - vibrato_ticks;
    let mut commands = vec![];
    match hit.handle {
        VibratoHandle::Toggle => {}
        VibratoHandle::Start => {
            let length = 100.0 - 100.0 * (tick - position) / duration;
            if length != vibrato.length() {
                commands.push(command(VibratoField::Length, length));
            }
        }
        VibratoHandle::FadeIn => {
            let fade_in = (tick - start_tick) / vibrato_ticks * 100.0;
            if fade_in != vibrato.fade_in() {
                if fade_in + vibrato.fade_out() > 100.0 {
                    commands.push(command(VibratoField::FadeOut, 100.0 - fade_in));
                }
                commands.push(command(VibratoField::FadeIn, fade_in));
            }
        }
        VibratoHandle::FadeOut => {
            let fade_out = (position + duration - tick) / vibrato_ticks * 100.0;
            if fade_out != vibrato.fade_out() {
                if fade_out + vibrato.fade_in() > 100.0 {
                    commands.push(command(VibratoField::FadeIn, 100.0 - fade_out));
                }
                commands.push(command(VibratoField::FadeOut, fade_out));
            }
        }
        VibratoHandle::Depth => {
            let tone = ((pc::MAX_TONE - 1) as f64 - (y / vm.track_height + vm.track_offset) + 0.5) as f32 - 0.5;
            let depth = vibrato.tone_to_depth(note, tone);
            if depth != vibrato.depth() {
                commands.push(command(VibratoField::Depth, depth));
            }
        }
        VibratoHandle::Period => {
            let start_ms = project.time_axis.tick_pos_to_ms_pos((start_tick + part.position as f32) as f64);
            let pointer_ms = project.time_axis.tick_pos_to_ms_pos((tick as i32 + part.position) as f64);
            let period = ((pointer_ms - start_ms) / (1.0 + vibrato.shift() as f64 / 100.0)) as f32;
            if period != vibrato.period() {
                commands.push(command(VibratoField::Period, period));
            }
        }
        VibratoHandle::Shift { hit_x, initial_shift } => {
            let delta_ticks = (note_edit::point_to_tick(vm, x) - note_edit::point_to_tick(vm, hit_x)) as f32;
            let shift = initial_shift + delta_ticks / period_ticks(project, note) * 100.0;
            if shift != vibrato.shift() {
                commands.push(command(VibratoField::Shift, shift));
            }
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 px a tick and 10 px rows with tone 60 on the row at y 0..10; a 480 tick note at
    /// tick 0 with vibrato over its last half.
    fn setup() -> (NotesViewModel, UProject, UVoicePart) {
        let mut vm = NotesViewModel::new(0, 0);
        vm.bounds = (1000.0, 500.0);
        vm.tick_width = 1.0;
        vm.track_height = 10.0;
        vm.track_offset = (pc::MAX_TONE - 1 - 60) as f64;
        let project = UProject::default();
        let mut note = project.create_note_at(60, 0, 480);
        note.vibrato.set_length(50.0);
        note.vibrato.set_in(10.0);
        note.vibrato.set_out(10.0);
        let mut part = UVoicePart { duration: 3840, ..Default::default() };
        part.insert_note(note);
        (vm, project, part)
    }

    #[test]
    fn the_toggle_sits_ten_pixels_before_the_note_end_a_row_and_a_half_down() {
        let (vm, _, part) = setup();

        assert_eq!(toggle_position(&vm, &part.notes[0]), (470.0, 15.0));
    }

    #[test]
    fn the_start_handle_is_hit_at_the_vibrato_start_three_rows_down() {
        let (vm, project, part) = setup();

        let hit = hit_vibrato(&vm, &project, &part, &[], true, (241.0, 31.0));

        assert_eq!(hit.map(|h| h.handle), Some(VibratoHandle::Start));
    }

    #[test]
    fn dragging_the_start_to_a_quarter_of_the_note_makes_the_vibrato_three_quarters_long() {
        let (vm, project, part) = setup();
        let hit = VibratoHit { note_id: part.notes[0].id, handle: VibratoHandle::Start };

        let commands = drag_commands(&vm, &project, &part, hit, (120.0, 30.0));

        let descriptions: Vec<String> = commands.iter().map(|c| c.description()).collect();
        assert_eq!(descriptions, ["Change vibrato length"]);
    }

    #[test]
    fn a_fade_in_past_the_fade_out_shortens_the_fade_out_first() {
        let (vm, project, part) = setup();
        let hit = VibratoHit { note_id: part.notes[0].id, handle: VibratoHandle::FadeIn };

        let commands = drag_commands(&vm, &project, &part, hit, (468.0, 30.0));

        let descriptions: Vec<String> = commands.iter().map(|c| c.description()).collect();
        assert_eq!(descriptions, ["Change vibrato fade out", "Change vibrato fade in"]);
    }
}

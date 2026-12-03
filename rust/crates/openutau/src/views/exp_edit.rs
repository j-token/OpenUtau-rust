//! `ExpSetValueState` and `ExpResetValueState` of NoteEditStates.cs: drawing the primary
//! expression in the expression canvas. A curve gets a line from the last pointer position
//! to this one; a phoneme expression sets every phoneme the pointer passed over.

use openutau_core::ustx::{NoteId, UExpressionDescriptor, UExpressionType, UProject, UVoicePart};
use openutau_doc::commands::{MaskedCurveCommand, SetCurveCommand, SetPhonemeExpressionCommand};
use openutau_doc::UCommand;

use crate::views::note_edit;
use crate::views::piano_roll::NotesViewModel;

/// `CurveTools`, in the order of the curve tool list.
pub const CURVE_SELECT_TOOL: usize = 0;
pub const CURVE_PEN_TOOL: usize = 1;
pub const CURVE_LINE_TOOL: usize = 2;
pub const CURVE_ERASER_TOOL: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpEdit {
    pub reset: bool,
    first: (f64, f64),
    last: (f64, f64),
    start_value: f64,
    shift_was_held: bool,
}

/// The modifiers `ExpCanvasPointerMoved` hands the state: Shift holds the value, and the line
/// tool draws from where the drag started unless Shift is held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExpModifiers {
    pub shift: bool,
    pub ctrl_shift: bool,
}

impl ExpEdit {
    pub fn new(reset: bool, point: (f64, f64)) -> Self {
        ExpEdit { reset, first: point, last: point, start_value: 0.0, shift_was_held: false }
    }
}

/// The edit a press starts in the canvas, `None` where the original starts none (the select
/// tool, and the transform tools this port does not have yet).
pub fn begin(descriptor: &UExpressionDescriptor, curve_tool: usize, right_button: bool, point: (f64, f64)) -> Option<ExpEdit> {
    let is_curve = descriptor.kind == UExpressionType::Curve;
    if right_button {
        return (!(is_curve && curve_tool == CURVE_SELECT_TOOL)).then(|| ExpEdit::new(true, point));
    }
    if !is_curve {
        return Some(ExpEdit::new(false, point));
    }
    match curve_tool {
        CURVE_PEN_TOOL | CURVE_LINE_TOOL => Some(ExpEdit::new(false, point)),
        CURVE_ERASER_TOOL => Some(ExpEdit::new(true, point)),
        _ => None,
    }
}

/// The modifiers of a pointer move for the tool.
pub fn move_modifiers(curve_tool: usize, shift: bool) -> ExpModifiers {
    ExpModifiers {
        ctrl_shift: !shift && curve_tool == CURVE_LINE_TOOL,
        shift: shift && (curve_tool == CURVE_LINE_TOOL || curve_tool == CURVE_PEN_TOOL),
    }
}

fn view_value(descriptor: &UExpressionDescriptor, height: f64, y: f64) -> f64 {
    let options = descriptor.kind == UExpressionType::Options;
    let view_max = descriptor.max as f64 + if options { 1.0 } else { 0.0 };
    let value = descriptor.min as f64 + (view_max - descriptor.min as f64) * (1.0 - y / height);
    value.clamp(descriptor.min as f64, descriptor.max as f64)
}

/// `NoteEditState.Lerp`: the y of the line through both points at x, held to its ends.
fn lerp(p1: (f64, f64), p2: (f64, f64), x: f64) -> f64 {
    let t = ((x - p1.0) / (p2.0 - p1.0)).clamp(0.0, 1.0);
    p1.1 + t * (p2.1 - p1.1)
}

/// The phonemes from tick1 to tick2 with their leading notes: `HitTestExpRange`.
fn phonemes_in_range(part: &UVoicePart, tick1: i32, tick2: i32) -> impl Iterator<Item = usize> + '_ {
    (0..part.phonemes.len()).filter(move |&i| {
        let phoneme = &part.phonemes[i];
        phoneme.position <= tick2 && tick1 <= phoneme.end()
    })
}

pub struct ExpContext<'a> {
    pub vm: &'a NotesViewModel,
    pub project: &'a UProject,
    pub part: &'a UVoicePart,
    pub descriptor: &'a UExpressionDescriptor,
    pub selection: &'a [NoteId],
    pub lock_unselected: bool,
    pub height: f64,
}

/// One `Update`: the commands for the pointer's move to the point, the state moved along.
pub fn update(ctx: &ExpContext, edit: &mut ExpEdit, modifiers: ExpModifiers, point: (f64, f64)) -> Vec<Box<dyn UCommand>> {
    let commands = match (edit.reset, ctx.descriptor.kind) {
        (true, UExpressionType::Curve) => reset_curve(ctx, edit, point),
        (true, UExpressionType::MaskedCurve) => clear_masked_curve(ctx, edit, point),
        (true, _) => reset_phonemes(ctx, edit, point),
        (false, UExpressionType::Curve) => set_curve(ctx, edit, modifiers, point),
        (false, UExpressionType::MaskedCurve) => set_masked_curve(ctx, edit, modifiers, point),
        (false, _) => set_phonemes(ctx, edit, modifiers, point),
    };
    edit.last = point;
    if !edit.reset {
        edit.shift_was_held = modifiers.shift;
    }
    commands
}

/// `UpdateCurveExp`: the line from the last point to this one, `(last_x, last_y, x, y)`.
/// Masked curves keep fractional values; curves round to integers.
fn curve_line(ctx: &ExpContext, edit: &mut ExpEdit, modifiers: ExpModifiers, point: (f64, f64), masked: bool) -> (i32, f64, i32, f64) {
    let d = ctx.descriptor;
    let value = |p: (f64, f64)| {
        let value = d.min as f64 + (d.max - d.min) as f64 * (1.0 - p.1 / ctx.height);
        if masked {
            value
        } else {
            value.round()
        }
    };
    let tick = |p: (f64, f64)| note_edit::point_to_tick(ctx.vm, p.0);
    if modifiers.shift != edit.shift_was_held {
        edit.first = point;
    }
    if modifiers.ctrl_shift {
        (tick(edit.first), value(edit.last), tick(edit.last), value(edit.last))
    } else if modifiers.shift {
        edit.start_value = value(edit.first);
        (tick(edit.last), value(edit.first), tick(point), value(edit.first))
    } else {
        (tick(edit.last), value(edit.last), tick(point), value(point))
    }
}

fn set_curve(ctx: &ExpContext, edit: &mut ExpEdit, modifiers: ExpModifiers, point: (f64, f64)) -> Vec<Box<dyn UCommand>> {
    let (last_x, last_y, x, y) = curve_line(ctx, edit, modifiers, point, false);
    let command = SetCurveCommand::new(ctx.project, ctx.part.id, &ctx.descriptor.abbr, x, y as i32, last_x, last_y as i32, true);
    vec![Box::new(command)]
}

/// `SetMaskedCurveCommand` along the line, cut to the part.
fn set_masked_curve(ctx: &ExpContext, edit: &mut ExpEdit, modifiers: ExpModifiers, point: (f64, f64)) -> Vec<Box<dyn UCommand>> {
    let (last_x, last_y, x, y) = curve_line(ctx, edit, modifiers, point, true);
    let command = MaskedCurveCommand::set(ctx.project, ctx.part.id, &ctx.descriptor.abbr, last_x, last_y as f32, x, y as f32, true);
    vec![Box::new(command)]
}

/// Erasing a masked curve removes its values: it has no default to reset to.
fn clear_masked_curve(ctx: &ExpContext, edit: &ExpEdit, point: (f64, f64)) -> Vec<Box<dyn UCommand>> {
    let last_x = note_edit::point_to_tick(ctx.vm, edit.last.0);
    let x = note_edit::point_to_tick(ctx.vm, point.0);
    vec![Box::new(MaskedCurveCommand::clear(ctx.project, ctx.part.id, &ctx.descriptor.abbr, last_x, x))]
}

fn locked(ctx: &ExpContext, phoneme: usize) -> bool {
    let parent = ctx.part.phonemes[phoneme].parent.and_then(|i| ctx.part.notes.get(i));
    ctx.lock_unselected && !ctx.selection.is_empty() && !parent.is_some_and(|note| ctx.selection.contains(&note.id))
}

fn set_phonemes(ctx: &ExpContext, edit: &mut ExpEdit, modifiers: ExpModifiers, point: (f64, f64)) -> Vec<Box<dyn UCommand>> {
    let (mut p1, mut p2) = (edit.last, point);
    if p1.0 > p2.0 {
        std::mem::swap(&mut p1, &mut p2);
    }
    if modifiers.shift != edit.shift_was_held {
        edit.start_value = view_value(ctx.descriptor, ctx.height, point.1);
    }
    let (tick1, tick2) = (note_edit::point_to_tick(ctx.vm, p1.0), note_edit::point_to_tick(ctx.vm, p2.0));
    let Some(track) = ctx.project.tracks.get(ctx.part.track_no) else {
        return vec![];
    };
    let mut commands: Vec<Box<dyn UCommand>> = vec![];
    for index in phonemes_in_range(ctx.part, tick1, tick2) {
        if locked(ctx, index) {
            continue;
        }
        let phoneme = &ctx.part.phonemes[index];
        let Some(parent) = phoneme.parent else {
            continue;
        };
        let note = &ctx.part.notes[parent];
        // The original adds the note's start to the phoneme's, which is already in part
        // ticks, so past the first note the line's right end decides the value.
        let x = ctx.vm.tick_tone_to_point((note.position + phoneme.position) as f64, 0.0).0;
        let new_value = view_value(ctx.descriptor, ctx.height, lerp(p1, p2, x));
        let leading = &ctx.part.notes[note.extends.unwrap_or(parent)];
        let (value, _) = phoneme.get_expression(&track.exp_table, leading, &ctx.descriptor.abbr);
        let final_value = if modifiers.shift { edit.start_value } else { new_value };
        if final_value as i32 == value as i32 {
            continue;
        }
        let value = Some(final_value as i32 as f32);
        if let Some(command) = SetPhonemeExpressionCommand::new(ctx.project, ctx.part.id, index, &ctx.descriptor.abbr, value) {
            commands.push(Box::new(command));
        }
    }
    commands
}

fn reset_curve(ctx: &ExpContext, edit: &ExpEdit, point: (f64, f64)) -> Vec<Box<dyn UCommand>> {
    let last_x = note_edit::point_to_tick(ctx.vm, edit.last.0);
    let x = note_edit::point_to_tick(ctx.vm, point.0);
    let default = ctx.descriptor.default_value as i32;
    let command = SetCurveCommand::new(ctx.project, ctx.part.id, &ctx.descriptor.abbr, x, default, last_x, default, true);
    vec![Box::new(command)]
}

fn reset_phonemes(ctx: &ExpContext, edit: &ExpEdit, point: (f64, f64)) -> Vec<Box<dyn UCommand>> {
    let (mut p1, mut p2) = (edit.last, point);
    if p1.0 > p2.0 {
        std::mem::swap(&mut p1, &mut p2);
    }
    let (tick1, tick2) = (note_edit::point_to_tick(ctx.vm, p1.0), note_edit::point_to_tick(ctx.vm, p2.0));
    let Some(track) = ctx.project.tracks.get(ctx.part.track_no) else {
        return vec![];
    };
    let mut commands: Vec<Box<dyn UCommand>> = vec![];
    for index in phonemes_in_range(ctx.part, tick1, tick2) {
        if locked(ctx, index) {
            continue;
        }
        let phoneme = &ctx.part.phonemes[index];
        let Some(parent) = phoneme.parent else {
            continue;
        };
        let leading = &ctx.part.notes[ctx.part.notes[parent].extends.unwrap_or(parent)];
        let (_, overridden) = phoneme.get_expression(&track.exp_table, leading, &ctx.descriptor.abbr);
        if !overridden {
            continue;
        }
        if let Some(command) = SetPhonemeExpressionCommand::new(ctx.project, ctx.part.id, index, &ctx.descriptor.abbr, None) {
            commands.push(Box::new(command));
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(kind: UExpressionType) -> UExpressionDescriptor {
        UExpressionDescriptor { kind, min: 0.0, max: 100.0, default_value: 50.0, abbr: "dyn".into(), ..Default::default() }
    }

    #[test]
    fn the_select_tool_starts_no_curve_edit_but_draws_phoneme_expressions() {
        let curve = descriptor(UExpressionType::Curve);
        let numerical = descriptor(UExpressionType::Numerical);

        assert_eq!(begin(&curve, CURVE_SELECT_TOOL, false, (0.0, 0.0)), None);
        assert_eq!(begin(&numerical, CURVE_SELECT_TOOL, false, (0.0, 0.0)).map(|e| e.reset), Some(false));
    }

    #[test]
    fn the_eraser_and_the_right_button_reset() {
        let curve = descriptor(UExpressionType::Curve);

        assert_eq!(begin(&curve, CURVE_ERASER_TOOL, false, (0.0, 0.0)).map(|e| e.reset), Some(true));
        assert_eq!(begin(&curve, CURVE_PEN_TOOL, true, (0.0, 0.0)).map(|e| e.reset), Some(true));
        assert_eq!(begin(&curve, CURVE_SELECT_TOOL, true, (0.0, 0.0)), None);
    }

    #[test]
    fn the_line_tool_holds_its_start_until_shift_is_pressed() {
        assert_eq!(move_modifiers(CURVE_LINE_TOOL, false), ExpModifiers { shift: false, ctrl_shift: true });
        assert_eq!(move_modifiers(CURVE_LINE_TOOL, true), ExpModifiers { shift: true, ctrl_shift: false });
        assert_eq!(move_modifiers(CURVE_PEN_TOOL, false), ExpModifiers::default());
    }

    fn masked_project() -> (UProject, NotesViewModel, UExpressionDescriptor) {
        let mut project = UProject::default();
        let mut part = UVoicePart::default();
        part.duration = 1920;
        let part_id = part.id;
        project.parts.push(openutau_core::ustx::UPart::Voice(part));
        let mut vm = NotesViewModel::new(part_id, 0);
        vm.tick_width = 1.0;
        vm.tick_offset = 0.0;
        (project, vm, UExpressionDescriptor::masked_curve("tension", "tenc", 0.0, 100.0, 0.0))
    }

    fn drag(project: &mut UProject, vm: &NotesViewModel, descriptor: &UExpressionDescriptor, reset: bool, from: (f64, f64), to: (f64, f64)) {
        let mut edit = ExpEdit::new(reset, from);
        let commands = {
            let project: &UProject = project;
            let part = vm.part(project).unwrap();
            let ctx = ExpContext { vm, project, part, descriptor, selection: &[], lock_unselected: false, height: 100.0 };
            update(&ctx, &mut edit, ExpModifiers::default(), to)
        };
        for mut command in commands {
            command.execute(project);
        }
    }

    #[test]
    fn drawing_a_masked_curve_keeps_fractional_values_along_the_line() {
        let (mut project, vm, descriptor) = masked_project();

        drag(&mut project, &vm, &descriptor, false, (0.0, 50.0), (100.0, 24.5));

        let curve = vm.part(&project).unwrap().masked_curve("tenc").unwrap();
        assert_eq!(curve.try_sample(0.0), Some(50.0));
        assert_eq!(curve.try_sample(100.0), Some(75.5));
        assert_eq!(curve.try_sample(200.0), None);
    }

    #[test]
    fn erasing_a_masked_curve_removes_its_values() {
        let (mut project, vm, descriptor) = masked_project();
        drag(&mut project, &vm, &descriptor, false, (0.0, 50.0), (200.0, 50.0));

        drag(&mut project, &vm, &descriptor, true, (50.0, 0.0), (100.0, 0.0));

        let curve = vm.part(&project).unwrap().masked_curve("tenc").unwrap();
        assert_eq!(curve.try_sample(0.0), Some(50.0));
        assert_eq!(curve.try_sample(75.0), None);
        assert_eq!(curve.try_sample(150.0), Some(50.0));
    }

    #[test]
    fn the_value_runs_from_max_at_the_top_to_min_at_the_bottom() {
        let numerical = descriptor(UExpressionType::Numerical);

        assert_eq!(view_value(&numerical, 150.0, 0.0), 100.0);
        assert_eq!(view_value(&numerical, 150.0, 75.0), 50.0);
        assert_eq!(view_value(&numerical, 150.0, 200.0), 0.0);
    }
}

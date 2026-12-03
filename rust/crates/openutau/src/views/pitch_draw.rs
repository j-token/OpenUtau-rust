//! The pitch tools of NoteEditStates.cs that write the PITD curve: `DrawPitchState` draws
//! the pitch the pointer is at, `SmoothenPitchState` averages it under a brush and
//! `ResetPitchState` clears it. This port has no expression graph, so the pitch override
//! (`PITO`) the original can draw instead never applies, and without rendered phrases the
//! overwrite mode has no pitch to sample, as in the original before a render.

use openutau_core::ustx::{abbr, UProject, UVoicePart};
use openutau_doc::commands::SetCurveCommand;
use openutau_doc::UCommand;

use crate::views::note_edit;
use crate::views::piano_roll::{constants as pc, NotesViewModel};

pub const DRAW_PITCH_TOOL: i32 = 5;
pub const PITCH_LINE_TOOL: i32 = 6;
pub const PITCH_S_CURVE_TOOL: i32 = 7;
pub const PITCH_SINE_WAVE_TOOL: i32 = 8;
pub const PITCH_SMOOTHEN_TOOL: i32 = 9;
const BRUSH_RADIUS: i32 = 10;
const KERNEL_RADIUS: i32 = 3;
const CURVE_STEP: i32 = 5;

/// `SamplePitch`: the pitch in cents the notes and their pitch points give at the tick,
/// joining a note that starts where the sampled one ends.
pub fn sample_pitch(project: &UProject, part: &UVoicePart, tick: i32) -> Option<f64> {
    let note = part.notes.iter().position(|n| n.end() >= tick).or(part.notes.len().checked_sub(1))?;
    let sample = |index: usize| {
        let n = &part.notes[index];
        n.pitch.sample(&project.time_axis, part.position, n.position_ms, tick as f64)
    };
    let current = &part.notes[note];
    let mut pitch = current.adjusted_tone() as f64 * 100.0 + sample(note).unwrap_or(0.0);
    if let Some(next) = part.notes.get(note + 1).filter(|next| next.position == current.end()) {
        if let Some(delta) = sample(note + 1) {
            pitch += delta + (next.adjusted_tone() - current.adjusted_tone()) as f64 * 100.0;
        }
    }
    Some(pitch)
}

fn tone_at(vm: &NotesViewModel, y: f64) -> f64 {
    (pc::MAX_TONE - 1) as f64 - (y / vm.track_height + vm.track_offset) + 0.5
}

fn set_pitd(project: &UProject, part: &UVoicePart, x: i32, y: i32, last_x: i32, last_y: i32) -> Box<dyn UCommand> {
    Box::new(SetCurveCommand::new(project, part.id, abbr::PITD, x, y, last_x, last_y, true))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawPitch {
    last: (f64, f64),
    last_pitch: Option<f64>,
    overwrite: bool,
}

impl DrawPitch {
    pub fn new(point: (f64, f64), overwrite: bool) -> Self {
        DrawPitch { last: point, last_pitch: None, overwrite }
    }
}

/// `DrawPitchState.Update`: the PITD line that puts the pitch where the pointer is, from
/// the last point.
pub fn draw_update(vm: &NotesViewModel, project: &UProject, part: &UVoicePart, state: &mut DrawPitch, point: (f64, f64)) -> Option<Box<dyn UCommand>> {
    let tick = note_edit::point_to_tick(vm, point.0);
    let sample_tick = ((tick as f64 / 5.0).round() as i32) * 5;
    let pitch = if state.overwrite { None } else { sample_pitch(project, part, sample_tick) }?;
    let tone = tone_at(vm, point.1);
    let last_x = note_edit::point_to_tick(vm, if state.last_pitch.is_none() { point.0 } else { state.last.0 });
    let last_y = (tone * 100.0 - state.last_pitch.unwrap_or(pitch)).round() as i32;
    let command = set_pitd(project, part, tick, (tone * 100.0 - pitch).round() as i32, last_x, last_y);
    state.last_pitch = Some(pitch);
    state.last = point;
    Some(command)
}

/// `SmoothenPitchState.Update`: each 5 tick step under the brush becomes the average of the
/// pitch around it.
pub fn smoothen_update(vm: &NotesViewModel, project: &UProject, part: &UVoicePart, overwrite: bool, point: (f64, f64)) -> Vec<Box<dyn UCommand>> {
    let Some(curve) = part.curves.iter().find(|c| c.abbr == abbr::PITD) else {
        return vec![];
    };
    let base_pitch = |tick: i32| if overwrite { None } else { sample_pitch(project, part, tick) };
    let pitch = |tick: i32| base_pitch(tick).unwrap_or(0.0);
    let drawn_pitch = |tick: i32| base_pitch(tick).map_or(0.0, |p| p + curve.sample(tick, 0) as f64);
    let kernel_weight = 1.0 / (2 * KERNEL_RADIUS + 1) as f64;

    let mut tick = (((note_edit::point_to_tick(vm, point.0) as f64 / 5.0).round() as i32) - BRUSH_RADIUS) * 5;
    let mut total: f64 = (-KERNEL_RADIUS..=KERNEL_RADIUS).map(|i| drawn_pitch(tick + i * 5)).sum();
    let mut points = vec![(tick, (total * kernel_weight - pitch(tick)).round() as i32)];
    total -= drawn_pitch(tick - KERNEL_RADIUS * 5);
    for _ in -BRUSH_RADIUS + 1..=BRUSH_RADIUS {
        tick += 5;
        total += drawn_pitch(tick + KERNEL_RADIUS * 5);
        points.push((tick, (total * kernel_weight - pitch(tick)).round() as i32));
        total -= drawn_pitch(tick - KERNEL_RADIUS * 5);
    }
    points.into_iter().map(|(tick, value)| set_pitd(project, part, tick, value, tick, value)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveMode {
    Line,
    Sine,
    SCurve,
}

impl CurveMode {
    pub fn of_tool(tool: i32) -> Option<CurveMode> {
        match tool {
            PITCH_LINE_TOOL => Some(CurveMode::Line),
            PITCH_S_CURVE_TOOL => Some(CurveMode::SCurve),
            PITCH_SINE_WAVE_TOOL => Some(CurveMode::Sine),
            _ => None,
        }
    }
}

/// `PitchCurveState`: a line, S-curve or sine drawn from the press to the release. The
/// S-curve and the sine then wait in an adjusting phase, where moving the pointer shapes
/// them, until the next press applies or cancels them.
#[derive(Clone, Debug, PartialEq)]
pub struct PitchCurve {
    pub mode: CurveMode,
    overwrite: bool,
    adjusting: bool,
    first: (f64, f64),
    end: (f64, f64),
    prev: (f64, f64),
    spacing_ticks: f64,
    amplitude_cents: f64,
    scurve_strength: f64,
}

impl PitchCurve {
    pub fn new(mode: CurveMode, point: (f64, f64), overwrite: bool) -> Self {
        PitchCurve {
            mode,
            overwrite,
            adjusting: false,
            first: point,
            end: point,
            prev: point,
            spacing_ticks: 120.0,
            amplitude_cents: 100.0,
            scurve_strength: 2.0,
        }
    }

    pub fn is_adjusting(&self) -> bool {
        self.adjusting
    }

    /// `UpdateDrawingParams` and `UpdateAdjustingParams`: the shape's parameters.
    pub fn value_tip(&self) -> String {
        match self.mode {
            CurveMode::Sine => format!("\u{03BB}:{:.0} ticks, amp:{:.2}tone", self.spacing_ticks, self.amplitude_cents / 100.0),
            CurveMode::SCurve => format!("S:{:.2}", self.scurve_strength),
            CurveMode::Line => "line".to_string(),
        }
    }

    pub fn update(&mut self, vm: &NotesViewModel, point: (f64, f64)) {
        if !self.adjusting {
            if self.mode == CurveMode::Line {
                self.end = point;
            }
        } else {
            let (dx, dy) = (point.0 - self.prev.0, point.1 - self.prev.1);
            match self.mode {
                CurveMode::Sine => {
                    let (a, b) = (note_edit::point_to_tick(vm, self.first.0), note_edit::point_to_tick(vm, self.end.0));
                    let max_spacing = CURVE_STEP.max((b - a).abs()) as f64;
                    self.spacing_ticks = (self.spacing_ticks + dx).clamp(CURVE_STEP as f64, max_spacing);
                    self.amplitude_cents = (self.amplitude_cents - dy * 2.0).clamp(0.0, 1200.0);
                }
                CurveMode::SCurve => self.scurve_strength = (self.scurve_strength - dy * 0.05).clamp(1.0, 8.0),
                CurveMode::Line => {}
            }
        }
        self.prev = point;
    }

    /// `TransitionToAdjusting`: false for a click without a drag, which cancels the edit.
    pub fn transition_to_adjusting(&mut self, point: (f64, f64)) -> bool {
        if !is_significant_drag(self.first, point) {
            return false;
        }
        self.end = point;
        self.adjusting = true;
        true
    }

    /// The dashed `PitchPreviewLine`, in notes canvas points.
    pub fn preview(&self, vm: &NotesViewModel) -> Vec<(f64, f64)> {
        let end = if self.adjusting { self.end } else { self.prev };
        self.samples(vm, self.first, end, 1).into_iter().map(|(tick, tone)| vm.tick_tone_to_point(tick as f64, tone - 0.5)).collect()
    }

    /// `ApplyCurve`.
    pub fn apply(&mut self, vm: &NotesViewModel, project: &UProject, part: &UVoicePart) -> Vec<Box<dyn UCommand>> {
        let mut start_tick = note_edit::point_to_tick(vm, self.first.0);
        let mut end_tick = note_edit::point_to_tick(vm, self.end.0);
        if start_tick == end_tick {
            return self.apply_single_point(vm, project, part).into_iter().collect();
        }
        if start_tick > end_tick {
            std::mem::swap(&mut start_tick, &mut end_tick);
            std::mem::swap(&mut self.first, &mut self.end);
        }
        if self.mode == CurveMode::Sine {
            self.spacing_ticks = self.spacing_ticks.max(CURVE_STEP as f64).min(CURVE_STEP.max(end_tick - start_tick) as f64);
        }
        if self.overwrite {
            return vec![];
        }
        let samples: Vec<(i32, i32)> = self
            .samples(vm, self.first, self.end, CURVE_STEP)
            .into_iter()
            .filter_map(|(tick, tone)| {
                let base = sample_pitch(project, part, round_trip_tick(vm, tick, tone))?;
                Some((tick, (tone * 100.0 - base).round() as i32))
            })
            .collect();
        if samples.is_empty() {
            return vec![];
        }
        let (start_anchor, end_anchor) = boundary_anchors(part, &samples);
        start_anchor
            .into_iter()
            .chain(samples)
            .chain(end_anchor)
            .map(|(x, y)| set_pitd(project, part, x, y, x, y))
            .collect()
    }

    /// `ApplySinglePoint`.
    fn apply_single_point(&self, vm: &NotesViewModel, project: &UProject, part: &UVoicePart) -> Option<Box<dyn UCommand>> {
        if self.overwrite {
            return None;
        }
        let tick = note_edit::point_to_tick(vm, self.end.0);
        let tone = note_edit::point_to_tone_double(vm, self.end.1);
        let snapped = ((tick as f64 / CURVE_STEP as f64).round() as i32) * CURVE_STEP;
        let pitch = sample_pitch(project, part, round_trip_tick(vm, snapped, tone))?;
        let y = (tone * 100.0 - pitch).round() as i32;
        Some(set_pitd(project, part, tick, y, tick, y))
    }

    /// `ComputeSamples`: (tick, tone) along the curve, on the 5 tick grid inside the drag.
    fn samples(&self, vm: &NotesViewModel, start: (f64, f64), end: (f64, f64), sample_step: i32) -> Vec<(i32, f64)> {
        let mut start_tick = note_edit::point_to_tick(vm, start.0);
        let mut end_tick = note_edit::point_to_tick(vm, end.0);
        let mut start_tone = note_edit::point_to_tone_double(vm, start.1);
        let mut end_tone = note_edit::point_to_tone_double(vm, end.1);
        if start_tick == end_tick {
            return vec![(start_tick, end_tone)];
        }
        if start_tick > end_tick {
            std::mem::swap(&mut start_tick, &mut end_tick);
            std::mem::swap(&mut start_tone, &mut end_tone);
        }
        let step = CURVE_STEP as f64;
        let mut first_sample = ((start_tick as f64 / step).round() as i32) * CURVE_STEP;
        let mut last_sample = ((end_tick as f64 / step).round() as i32) * CURVE_STEP;
        if first_sample < start_tick {
            first_sample += CURVE_STEP;
        }
        if last_sample > end_tick {
            last_sample -= CURVE_STEP;
        }
        let total = end_tick - start_tick;
        let spacing = match self.mode {
            CurveMode::Sine => (self.spacing_ticks as i32).max(CURVE_STEP).min(CURVE_STEP.max(total)),
            _ => 0,
        };
        (first_sample..=last_sample)
            .step_by(sample_step as usize)
            .map(|tick| {
                let t = (tick - start_tick) as f64 / total as f64;
                (tick, self.tone_at(start_tone, end_tone, t, tick, total, start_tick, spacing))
            })
            .collect()
    }

    /// `ComputeTone`.
    fn tone_at(&self, start_tone: f64, end_tone: f64, t: f64, tick: i32, total_ticks: i32, sine_start_tick: i32, spacing: i32) -> f64 {
        match self.mode {
            CurveMode::Sine => {
                let center = start_tone + (end_tone - start_tone) * t;
                let spacing = spacing as f64;
                let fade_ticks = (CURVE_STEP as f64).max((total_ticks as f64 * 0.1).min(spacing));
                let fade_in = ((tick - sine_start_tick) as f64 / fade_ticks).clamp(0.0, 1.0);
                let fade_out = ((sine_start_tick + total_ticks - tick) as f64 / fade_ticks).clamp(0.0, 1.0);
                let phase = 2.0 * std::f64::consts::PI * (tick - sine_start_tick) as f64 / spacing;
                center + phase.sin() * self.amplitude_cents / 100.0 * fade_in.min(fade_out)
            }
            CurveMode::SCurve => {
                let a = t.powf(self.scurve_strength);
                let b = (1.0 - t).powf(self.scurve_strength);
                start_tone + (end_tone - start_tone) * (a / (a + b))
            }
            CurveMode::Line => start_tone + (end_tone - start_tone) * t,
        }
    }
}

fn is_significant_drag(a: (f64, f64), b: (f64, f64)) -> bool {
    let (dx, dy) = (a.0 - b.0, a.1 - b.1);
    dx * dx + dy * dy > 25.0
}

/// The tick `SamplePitch` gets back from `TickToneToPoint`, truncated as the original does.
fn round_trip_tick(vm: &NotesViewModel, tick: i32, tone: f64) -> i32 {
    note_edit::point_to_tick(vm, vm.tick_tone_to_point(tick as f64, tone).0)
}

/// `ComputeBoundaryAnchors`: a point one step outside each end of the samples, so the curve
/// does not slope in from a far existing point. It holds the nearest existing value past it,
/// or zero without one, and is left out when an existing point already sits in that step.
fn boundary_anchors(part: &UVoicePart, samples: &[(i32, i32)]) -> (Option<(i32, i32)>, Option<(i32, i32)>) {
    let (xs, ys): (&[i32], &[i32]) = match part.curves.iter().find(|c| c.abbr == abbr::PITD) {
        Some(curve) => (&curve.xs, &curve.ys),
        None => (&[], &[]),
    };
    let first_sample = samples[0].0;
    let last_sample = samples[samples.len() - 1].0;
    let before = xs.iter().take_while(|&&x| x < first_sample).count().checked_sub(1);
    let after = xs.len() - xs.iter().rev().take_while(|&&x| x > last_sample).count();

    let anchor_start = first_sample - CURVE_STEP;
    let start = match before {
        Some(i) if xs[i] <= anchor_start => Some((anchor_start, ys[i])),
        Some(_) => None,
        None => Some((anchor_start, 0)),
    };
    let anchor_end = last_sample + CURVE_STEP;
    let end = match xs.get(after) {
        Some(&x) if x >= anchor_end => Some((anchor_end, ys[after])),
        Some(_) => None,
        None => Some((anchor_end, 0)),
    };
    (start, end)
}

/// Splits a polyline into the dashes of a `StrokeDashArray`, `on` and `off` long.
pub fn dashes(points: &[(f64, f64)], on: f64, off: f64) -> Vec<Vec<(f64, f64)>> {
    let mut result = Vec::new();
    let mut current: Vec<(f64, f64)> = Vec::new();
    let (mut drawing, mut left) = (true, on);
    for pair in points.windows(2) {
        let (mut a, b) = (pair[0], pair[1]);
        let mut length = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        while length > 0.0 {
            if drawing && current.is_empty() {
                current.push(a);
            }
            let advance = left.min(length);
            let t = advance / length;
            a = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            length -= advance;
            left -= advance;
            if drawing {
                current.push(a);
            }
            if left <= 0.0 {
                if drawing {
                    result.push(std::mem::take(&mut current));
                }
                drawing = !drawing;
                left = if drawing { on } else { off };
            }
        }
    }
    if current.len() > 1 {
        result.push(current);
    }
    result
}

/// `ResetPitchState.Update`: PITD back to zero from the last point to this one.
pub fn reset_update(vm: &NotesViewModel, project: &UProject, part: &UVoicePart, last: (f64, f64), point: (f64, f64)) -> Box<dyn UCommand> {
    let (x, last_x) = (note_edit::point_to_tick(vm, point.0), note_edit::point_to_tick(vm, last.0));
    set_pitd(project, part, x, 0, last_x, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::{PitchPoint, PitchPointShape};

    fn part_with_flat_notes(notes: &[(i32, i32, i32)]) -> (UProject, UVoicePart) {
        let mut project = openutau_core::format::ustx::create();
        project.tracks.push(openutau_core::ustx::UTrack::named("Track1"));
        let mut part = UVoicePart { duration: 3840, ..Default::default() };
        for &(tone, position, duration) in notes {
            let mut note = project.create_note_at(tone, position, duration);
            note.position_ms = project.time_axis.tick_pos_to_ms_pos(position as f64);
            note.pitch.data = vec![PitchPoint::new(0.0, 0.0, PitchPointShape::L), PitchPoint::new(10.0, 0.0, PitchPointShape::L)];
            part.insert_note(note);
        }
        (project, part)
    }

    #[test]
    fn the_sampled_pitch_is_the_note_tone_in_cents() {
        let (project, part) = part_with_flat_notes(&[(60, 0, 480), (62, 960, 480)]);

        assert_eq!(sample_pitch(&project, &part, 240), Some(6000.0));
        assert_eq!(sample_pitch(&project, &part, 1200), Some(6200.0));
        assert_eq!(sample_pitch(&project, &part, 3000), Some(6200.0));
    }

    #[test]
    fn drawing_a_semitone_above_a_note_sets_pitd_to_a_hundred_cents() {
        let (mut project, part) = part_with_flat_notes(&[(60, 0, 480)]);
        let part_id = part.id;
        project.parts.push(openutau_core::ustx::UPart::Voice(part));
        let mut vm = NotesViewModel::new(part_id, 0);
        vm.tick_width = 1.0;
        vm.track_height = 10.0;
        vm.track_offset = (pc::MAX_TONE - 1 - 61) as f64;
        let mut state = DrawPitch::new((100.0, 5.0), false);
        let part = vm.part(&project).unwrap();

        let mut command = draw_update(&vm, &project, part, &mut state, (100.0, 5.0)).unwrap();
        command.execute(&mut project);

        let part = vm.part(&project).unwrap();
        let pitd = part.curves.iter().find(|c| c.abbr == abbr::PITD).unwrap();
        assert_eq!(pitd.sample(100, 0), 100);
    }

    fn project_with_part_on_tone_60() -> (UProject, NotesViewModel) {
        let (mut project, part) = part_with_flat_notes(&[(60, 0, 480)]);
        let part_id = part.id;
        project.parts.push(openutau_core::ustx::UPart::Voice(part));
        let mut vm = NotesViewModel::new(part_id, 0);
        vm.tick_width = 1.0;
        vm.track_height = 10.0;
        vm.track_offset = (pc::MAX_TONE - 1 - 61) as f64;
        (project, vm)
    }

    #[test]
    fn a_line_a_semitone_up_sets_pitd_inside_the_drag_with_zero_anchors_outside() {
        let (mut project, vm) = project_with_part_on_tone_60();
        let mut curve = PitchCurve::new(CurveMode::Line, (100.0, 5.0), false);
        curve.update(&vm, (200.0, 5.0));

        let commands = curve.apply(&vm, &project, vm.part(&project).unwrap());
        for mut command in commands {
            command.execute(&mut project);
        }

        let pitd = vm.part(&project).unwrap().curves.iter().find(|c| c.abbr == abbr::PITD).unwrap();
        assert_eq!(pitd.sample(150, 0), 100);
        assert_eq!(pitd.sample(95, 0), 0);
        assert_eq!(pitd.sample(205, 0), 0);
    }

    #[test]
    fn an_s_curve_eases_in_from_the_start_tone() {
        let curve = PitchCurve::new(CurveMode::SCurve, (0.0, 0.0), false);

        assert!((curve.tone_at(60.0, 62.0, 0.25, 0, 100, 0, 0) - 60.2).abs() < 1e-9);
        assert!((curve.tone_at(60.0, 62.0, 0.5, 0, 100, 0, 0) - 61.0).abs() < 1e-9);
    }

    #[test]
    fn releasing_an_s_curve_without_a_drag_does_not_start_adjusting() {
        let mut curve = PitchCurve::new(CurveMode::SCurve, (100.0, 5.0), false);

        assert!(!curve.transition_to_adjusting((103.0, 5.0)));
        assert!(curve.transition_to_adjusting((110.0, 5.0)));
        assert!(curve.is_adjusting());
    }

    #[test]
    fn a_straight_line_splits_into_dashes_and_gaps() {
        let dashes = dashes(&[(0.0, 0.0), (24.0, 0.0)], 8.0, 4.0);

        assert_eq!(dashes, vec![vec![(0.0, 0.0), (8.0, 0.0)], vec![(12.0, 0.0), (20.0, 0.0)]]);
    }
}

//! The pitch points of NotesCanvas.cs and NoteEditStates.cs: `RenderPitchBend` draws each
//! note's pitch curve with its points, `HitTestPitchPoint` finds a point or a curve under the
//! pointer, and `PitchPointEditState` moves the point, adding one first when the curve was hit,
//! and deletes it when it is dropped onto a neighbour.

use openutau_core::ustx::{NoteId, PitchPoint, PitchPointShape, UNote, UProject, UVoicePart};
use openutau_core::util::music_math;
use openutau_doc::commands::PitchPointCommand;
use openutau_doc::UCommand;

use crate::views::note_edit;
use crate::views::piano_roll::{constants as pc, NotesViewModel};

/// `PianoRollTickWidthShowDetails`: pitch curves hide below half of it.
const TICK_WIDTH_SHOW_DETAILS: f64 = 64.0 / 480.0;
pub const POINT_RADIUS: f32 = 2.5;
const POINT_HIT: f64 = 4.0;
const CURVE_HIT: f64 = 3.0;
const CURVE_STEP: f64 = 4.0;
/// A dropped point closer than this to a neighbour, in pixels, is deleted.
const MERGE_DISTANCE: f64 = 8.0;

pub fn pitch_hidden(vm: &NotesViewModel) -> bool {
    vm.tick_width <= TICK_WIDTH_SHOW_DETAILS * 0.5
}

/// `CubicSplineSegment` (Util/SplineInterpolate.cs): a Catmull-Rom segment for `sp` points.
struct CubicSplineSegment {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    a: f64,
    b: f64,
    c: f64,
    d: f64,
}

impl CubicSplineSegment {
    #[allow(clippy::too_many_arguments)]
    fn new(x_1: f64, y_1: f64, x0: f64, y0: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        let m0 = (y1 - y_1) * (x1 - x0) / (x1 - x_1);
        let m1 = (y2 - y0) * (x1 - x0) / (x2 - x0);
        CubicSplineSegment { x0, y0, x1, y1, a: 2.0 * y0 - 2.0 * y1 + m0 + m1, b: -3.0 * y0 + 3.0 * y1 - 2.0 * m0 - m1, c: m0, d: y0 }
    }

    fn y_at(&self, x: f64) -> f64 {
        if x <= self.x0 {
            return self.y0;
        }
        if x >= self.x1 {
            return self.y1;
        }
        let t = (x - self.x0) / (self.x1 - self.x0);
        ((self.a * t + self.b) * t + self.c) * t + self.d
    }

    /// Newton's method from the linear guess, as the original does.
    fn x_at(&self, y: f64) -> f64 {
        if y <= self.y0.min(self.y1) {
            return if y == self.y0 { self.x0 } else { self.x1 };
        }
        if y >= self.y0.max(self.y1) {
            return if y == self.y1 { self.x1 } else { self.x0 };
        }
        let mut t = (y - self.y0) / (self.y1 - self.y0);
        for _ in 0..5 {
            let ft = ((self.a * t + self.b) * t + self.c) * t + (self.d - y);
            let dft = (3.0 * self.a * t + 2.0 * self.b) * t + self.c;
            if dft.abs() < 1e-6 {
                break;
            }
            t = (t - ft / dft).clamp(0.0, 1.0);
        }
        self.x0 + t * (self.x1 - self.x0)
    }
}

/// The canvas position of a pitch point; `centred` moves it to the middle of the tone row.
fn point_position(vm: &NotesViewModel, project: &UProject, part: &UVoicePart, note: &UNote, point: &PitchPoint) -> (f64, f64) {
    let tick = project.time_axis.ms_pos_to_tick_pos(note.position_ms + point.x as f64) - part.position;
    let tone = note.adjusted_tone() as f64 + point.y as f64 / 10.0;
    let (x, y) = vm.tick_tone_to_point(tick as f64, tone);
    (x, y + vm.track_height / 2.0)
}

pub struct PitchBend {
    pub line: Vec<(f64, f64)>,
    pub points: Vec<(f64, f64)>,
    /// `snapFirst` fills the first point.
    pub first_filled: bool,
}

/// `RenderPitchBend`: the polyline through the points, following each segment's shape every
/// 4 pixels, in canvas coordinates.
pub fn pitch_bend(vm: &NotesViewModel, project: &UProject, part: &UVoicePart, note: &UNote) -> Option<PitchBend> {
    let pts = &note.pitch.data;
    if pts.len() < 2 {
        return None;
    }
    let position = |p: &PitchPoint| point_position(vm, project, part, note, p);
    let mut p0 = position(&pts[0]);
    let mut p_1 = p0;
    let mut line = vec![p0];
    let mut points = vec![p0];
    for i in 1..pts.len() {
        let p1 = position(&pts[i]);
        let mut curve = None;
        if pts.len() > 2 && pts[i - 1].shape == PitchPointShape::Sp {
            let mut p2 = p1;
            if i == 1 && pts[0].x > 0.0 {
                p_1 = (vm.tick_tone_to_point(note.position as f64, 0.0).0, p0.1);
            }
            if i < pts.len() - 1 {
                p2 = position(&pts[i + 1]);
            } else if (pts[i].x as f64) < note.duration_ms() {
                let (x, y) = vm.tick_tone_to_point(note.end() as f64, note.adjusted_tone() as f64);
                p2 = (x, y + vm.track_height / 2.0);
            }
            curve = Some(CubicSplineSegment::new(p_1.0, p_1.1, p0.0, p0.1, p1.0, p1.1, p2.0, p2.1));
        }
        if p1.0 - p0.0 < 5.0 {
            line.push(p1);
        } else {
            line.push(p0);
            let mut x = p0.0;
            while x < p1.0 {
                x = (x + CURVE_STEP).min(p1.0);
                let y = match &curve {
                    Some(curve) => curve.y_at(x),
                    None => music_math::interpolate_shape(p0.0, p1.0, p0.1, p1.1, x, pts[i - 1].shape),
                };
                line.push((x, y));
            }
        }
        p_1 = p0;
        p0 = p1;
        points.push(p1);
    }
    Some(PitchBend { line, points, first_filled: note.pitch.snap_first })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PitchPointHit {
    pub note_id: NoteId,
    pub index: usize,
    pub on_point: bool,
    /// The new point's position, in ms from the note start and 0.1 semitones, when the curve
    /// was hit.
    pub x: f32,
    pub y: f32,
}

/// `HitTestPitchPoint`.
pub fn hit_pitch_point(
    vm: &NotesViewModel,
    project: &UProject,
    part: &UVoicePart,
    selection: &[NoteId],
    lock_unselected: bool,
    pitch_point_tool: bool,
    (px, py): (f64, f64),
) -> Option<PitchPointHit> {
    let left_tick = vm.tick_offset - 480.0;
    let right_tick = left_tick + vm.viewport_ticks() + 480.0;
    for note in &part.notes {
        if note.left_bound() as f64 >= right_tick || note.right_bound() as f64 <= left_tick || note.error {
            continue;
        }
        if lock_unselected && !selection.is_empty() && !selection.contains(&note.id) {
            continue;
        }
        let curve_hit = |index: usize| {
            let tick = note_edit::point_to_tick(vm, px) + part.position;
            let ms = project.time_axis.tick_pos_to_ms_pos(tick as f64) - note.position_ms;
            let tone = (pc::MAX_TONE - 1) as f64 - (py / vm.track_height + vm.track_offset) + 0.5;
            let dec_cent = (tone - note.adjusted_tone() as f64) * 10.0;
            PitchPointHit { note_id: note.id, index, on_point: false, x: ms as f32, y: dec_cent as f32 }
        };
        let pts = &note.pitch.data;
        let (mut last_x, mut last_y, mut x_1, mut y_1) = (0.0, 0.0, 0.0, 0.0);
        let mut last_shape = PitchPointShape::L;
        for (i, pit) in pts.iter().enumerate() {
            let (x, y) = point_position(vm, project, part, note, pit);
            if (px - x).abs() < POINT_HIT && (py - y).abs() < POINT_HIT {
                return Some(PitchPointHit { note_id: note.id, index: i, on_point: true, x: 0.0, y: 0.0 });
            }
            if px < x && i > 0 && px > last_x {
                if pitch_point_tool {
                    return Some(curve_hit(i - 1));
                }
                let mut curve = None;
                let cast_y = if pts.len() > 2 && pts[i - 1].shape == PitchPointShape::Sp {
                    let (mut x2, mut y2) = (x, y);
                    if i == 1 {
                        if pts[0].x > 0.0 {
                            x2 = vm.tick_tone_to_point(note.position as f64, 0.0).0;
                        } else {
                            x_1 = last_x;
                        }
                        y_1 = last_y;
                    }
                    if i < pts.len() - 1 {
                        (x2, y2) = point_position(vm, project, part, note, &pts[i + 1]);
                    } else if (pts[i].x as f64) < note.duration_ms() {
                        let (ex, ey) = vm.tick_tone_to_point(note.end() as f64, note.adjusted_tone() as f64);
                        (x2, y2) = (ex, ey + vm.track_height / 2.0);
                    }
                    let segment = CubicSplineSegment::new(x_1, y_1, last_x, last_y, x, y, x2, y2);
                    let cast = segment.y_at(px) - py;
                    curve = Some(segment);
                    cast
                } else {
                    let outside = if y >= last_y { py - y > CURVE_HIT || last_y - py > CURVE_HIT } else { y - py > CURVE_HIT || py - last_y > CURVE_HIT };
                    if outside {
                        break;
                    }
                    music_math::interpolate_shape(last_x, x, last_y, y, px, last_shape) - py
                };
                let cast_x = match &curve {
                    Some(curve) => curve.x_at(py),
                    None => music_math::interpolate_shape_x(last_x, x, last_y, y, py, last_shape),
                } - px;
                let distance = if cast_x.is_nan() { cast_y.abs() } else { cast_y.abs().atan2(cast_x.abs()).cos() * cast_y.abs() };
                if distance < CURVE_HIT {
                    return Some(curve_hit(i - 1));
                }
                break;
            }
            x_1 = last_x;
            y_1 = last_y;
            last_x = x;
            last_y = y;
            last_shape = pit.shape;
        }
    }
    None
}

pub struct PitchPointEdit {
    pub note_id: NoteId,
    pub index: usize,
}

/// `PitchPointEditState.Begin`: the point to drag, and the command adding it when the curve
/// was hit.
pub fn begin_pitch_edit(part: &UVoicePart, hit: PitchPointHit, shape: PitchPointShape) -> (PitchPointEdit, Option<Box<dyn UCommand>>) {
    if hit.on_point {
        return (PitchPointEdit { note_id: hit.note_id, index: hit.index }, None);
    }
    let index = hit.index + 1;
    let command = PitchPointCommand::add(part.id, hit.note_id, PitchPoint::new(hit.x, hit.y, shape), index);
    (PitchPointEdit { note_id: hit.note_id, index }, Some(Box::new(command)))
}

/// `PitchPointEditState.Update`: the move of the point to the pointer, between its
/// neighbours; the last point stays on the note's tone and a snapped first point on the
/// previous note's. Ctrl snaps to semitones.
pub fn pitch_edit_update(
    vm: &NotesViewModel,
    project: &UProject,
    part: &UVoicePart,
    edit: &PitchPointEdit,
    ctrl: bool,
    (px, py): (f64, f64),
) -> Option<Box<dyn UCommand>> {
    let index_in_part = part.notes.iter().position(|n| n.id == edit.note_id)?;
    let note = &part.notes[index_in_part];
    let data = &note.pitch.data;
    let point = data.get(edit.index)?;
    let tick = note_edit::point_to_tick(vm, px) + part.position;
    let ms = project.time_axis.tick_pos_to_ms_pos(tick as f64);
    let mut delta_x = ms - (note.position_ms + point.x as f64);
    let is_first = edit.index == 0;
    let is_last = edit.index == data.len() - 1;
    if !is_first {
        delta_x = delta_x.max((data[edit.index - 1].x - point.x) as f64);
    }
    if !is_last {
        delta_x = delta_x.min((data[edit.index + 1].x - point.x) as f64);
    }
    let tone_at_pointer = (pc::MAX_TONE - 1) as f64 - (py / vm.track_height + vm.track_offset) + 0.5;
    let delta_y = if is_last {
        -point.y as f64
    } else if is_first && note.pitch.snap_first {
        let prev = index_in_part.checked_sub(1).map(|i| &part.notes[i]).filter(|prev| prev.end() == note.position);
        let snap_to = prev.unwrap_or(note);
        (snap_to.adjusted_tone() - note.adjusted_tone()) as f64 * 10.0 - point.y as f64
    } else if ctrl {
        let semitone = (tone_at_pointer - note.adjusted_tone() as f64).round();
        semitone * 10.0 - point.y as f64
    } else {
        (tone_at_pointer - note.adjusted_tone() as f64) * 10.0 - point.y as f64
    };
    if delta_x == 0.0 && delta_y == 0.0 {
        return None;
    }
    Some(Box::new(PitchPointCommand::move_point(part.id, note.id, edit.index, delta_x as f32, delta_y as f32)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At 120 BPM a 480 tick beat lasts 500 ms, so the note starts at 500 ms and its points
    /// 50 ms either side sit on ticks 432 and 528. 1 px a tick and 10 px rows with tone 59 on
    /// the row at y 0..10.
    fn setup() -> (NotesViewModel, UProject, UVoicePart) {
        let mut vm = NotesViewModel::new(0, 0);
        vm.bounds = (1000.0, 500.0);
        vm.tick_width = 1.0;
        vm.track_height = 10.0;
        vm.tick_offset = 0.0;
        vm.track_offset = (pc::MAX_TONE - 1 - 59) as f64;
        let project = UProject::default();
        let mut note = project.create_note_at(59, 480, 480);
        note.position_ms = 500.0;
        note.pitch.data = vec![
            PitchPoint::new(-50.0, 0.0, PitchPointShape::L),
            PitchPoint::new(50.0, 0.0, PitchPointShape::L),
        ];
        let mut part = UVoicePart { duration: 3840, ..Default::default() };
        part.insert_note(note);
        (vm, project, part)
    }

    #[test]
    fn a_point_is_hit_within_four_pixels_of_its_centre() {
        let (vm, project, part) = setup();

        let hit = hit_pitch_point(&vm, &project, &part, &[], true, false, (531.0, 7.0));

        assert_eq!(hit.map(|h| (h.index, h.on_point)), Some((1, true)));
    }

    #[test]
    fn the_curve_between_points_is_hit_with_the_new_point_position() {
        let (vm, project, part) = setup();

        let hit = hit_pitch_point(&vm, &project, &part, &[], true, false, (480.0, 5.0)).unwrap();

        assert_eq!((hit.index, hit.on_point, hit.x.round(), hit.y.round()), (0, false, 0.0, 0.0));
    }

    #[test]
    fn the_last_point_moves_only_sideways() {
        let (vm, project, part) = setup();
        let edit = PitchPointEdit { note_id: part.notes[0].id, index: 1 };

        let command = pitch_edit_update(&vm, &project, &part, &edit, false, (540.0, -20.0)).unwrap();

        assert_eq!(command.description(), "Move pitch point");
    }

    #[test]
    fn a_middle_point_dropped_on_its_neighbour_is_deleted() {
        let (vm, project, mut part) = setup();
        part.notes[0].pitch.data.insert(1, PitchPoint::new(-46.0, 0.0, PitchPointShape::L));
        let edit = PitchPointEdit { note_id: part.notes[0].id, index: 1 };

        let command = pitch_edit_end(&vm, &project, &part, &edit);

        assert_eq!(command.map(|c| c.description()), Some("Delete pitch point".to_string()));
    }
}

/// `PitchPointEditState.End`: a point dropped within 8 pixels of a neighbour is deleted.
pub fn pitch_edit_end(vm: &NotesViewModel, project: &UProject, part: &UVoicePart, edit: &PitchPointEdit) -> Option<Box<dyn UCommand>> {
    let note = part.notes.iter().find(|n| n.id == edit.note_id)?;
    let data = &note.pitch.data;
    if data.len() <= 2 || edit.index == 0 || edit.index >= data.len() - 1 {
        return None;
    }
    let point = data[edit.index];
    let close = |other: &PitchPoint| {
        let width = (other.x - point.x) as f64 * vm.tick_width;
        let height = (other.y - point.y) as f64 * 0.1 * vm.track_height;
        width * width + height * height < MERGE_DISTANCE * MERGE_DISTANCE
    };
    (close(&data[edit.index - 1]) || close(&data[edit.index + 1]))
        .then(|| Box::new(PitchPointCommand::delete(project, part.id, note.id, edit.index)) as Box<dyn UCommand>)
}

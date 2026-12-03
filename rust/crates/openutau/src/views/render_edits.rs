//! The batch edits of NoteBatchEdits.cs that read the part's `renderPhrases`: `LoadRenderedPitch`,
//! `RefreshRealCurves` and `BakePitch`. The renderer runs off the UI thread; the commands are
//! made from what it returned, on the UI thread, as one undo group.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use openutau_core::ustx::masked_curve::MASKED_CURVE_INTERVAL;
use openutau_core::ustx::{abbr, NoteId, PartId, PitchPoint, PitchPointShape, UCurve, UMaskedCurve, UPart, UProject, UVoicePart};
use openutau_core::util::music_math;
use openutau_diffsinger::retake::get_retake_frame_ranges;
use openutau_doc::commands::{
    MaskedCurveCommand, MergedSetCurveCommand, PasteCurveCommand, PitchPointCommand, SetNoteExpressionCommand, SetPitchPointsCommand,
    VibratoField, VibratoFieldCommand,
};
use openutau_doc::{DocManager, UCommand};
use openutau_render::{CancellationToken, RenderPhrase, RenderPitchResult};

pub const BATCH_NOTE: &str = "command.batch.note";

/// The phrases with a note at one of the notes' positions, or with any note when none is given.
pub fn phrases_of_notes(part: &UVoicePart, selected: &[NoteId], phrases: &[Arc<RenderPhrase>]) -> Vec<Arc<RenderPhrase>> {
    let positions: HashSet<i32> = part
        .notes
        .iter()
        .filter(|note| selected.is_empty() || selected.contains(&note.id))
        .map(|note| note.position + part.position)
        .collect();
    phrases.iter().filter(|phrase| phrase.notes.iter().any(|n| positions.contains(&(phrase.position + n.position)))).cloned().collect()
}

/// Where a phrase lies in its part, as `LoadRenderedPitch` reads it.
pub struct PhraseSpan<'a> {
    pub position: i32,
    pub part_position: i32,
    pub duration: i32,
    pub leading: i32,
    pub pitches_before_deviation: &'a [f32],
}

impl PhraseSpan<'_> {
    fn start(&self) -> i32 {
        self.position - self.part_position
    }
}

impl<'a> PhraseSpan<'a> {
    pub fn of(phrase: &'a RenderPhrase, part_position: i32) -> Self {
        PhraseSpan {
            position: phrase.position,
            part_position,
            duration: phrase.duration,
            leading: phrase.leading,
            pitches_before_deviation: &phrase.pitches_before_deviation,
        }
    }
}

/// What `LoadRenderedPitch` gathers from the phrases before it edits the part.
#[derive(Debug, Default, PartialEq)]
pub struct RenderedPitch {
    /// `(x, y, last_x, last_y)` of each line drawn into PITD.
    pub points: Vec<(i32, i32, i32, i32)>,
    /// The part ticks of the rendered pitch masked curve each phrase retakes.
    pub cleared: Vec<(i32, i32)>,
    /// The model's pitch in cents on the masked curve grid.
    pub rendered: Vec<(i32, f32)>,
}

impl RenderedPitch {
    pub fn is_empty(&self) -> bool {
        self.points.is_empty() && self.cleared.is_empty()
    }

    /// One phrase's result. A track whose graph prefers the pitch override keeps PITD as the
    /// user's own.
    pub fn add_phrase(&mut self, result: &RenderPitchResult, span: &PhraseSpan, min_pitd: f32, prefers_override: bool) {
        let cleared_before = self.cleared.len();
        collect_rendered_pitch(result, span.start(), span.duration, &mut self.cleared, &mut self.rendered);
        // The result's padding overlaps the neighbouring phrases; only the phrase's own span is cleared.
        clamp_ranges(&mut self.cleared, cleared_before, span.start() - span.leading, span.start() + span.duration);
        if prefers_override {
            return;
        }
        let frame_count = result.tones.len();
        for (start, end) in get_retake_frame_ranges(result.retake_mask.as_deref(), frame_count) {
            let mut last: Option<(i32, i32)> = None;
            for i in start..end {
                if result.tones[i] < 0.0 {
                    continue;
                }
                // Padding and gap frames are silence; their pitch would spike at the boundary.
                if result.voiced.as_ref().is_some_and(|voiced| i < voiced.len() && !voiced[i]) {
                    continue;
                }
                let x = span.start() + result.ticks[i] as i32;
                let next_is_positive = i + 1 < result.ticks.len() && result.ticks[i + 1] > 0.0;
                if result.ticks[i] < 0.0 && !next_is_positive {
                    continue;
                }
                // The original compares the part tick with the phrase's absolute end.
                let is_past_end = x >= span.position + span.duration;
                let pitch_count = span.pitches_before_deviation.len() as i32;
                let pitch_index = ((x - (span.start() - span.leading)) / 5).clamp(0, (pitch_count - 1).max(0)) as usize;
                let base_pitch = span.pitches_before_deviation.get(pitch_index).copied().unwrap_or_default();
                let y = (result.tones[i] * 100.0 - base_pitch) as i32;
                let (last_x, last_y) = last.unwrap_or((x, y));
                if y as f32 > min_pitd {
                    self.points.push((x, y, last_x, last_y));
                }
                last = Some((x, y));
                if is_past_end {
                    break;
                }
            }
        }
    }

    /// The PITD curve and the rendered pitch masked curve as they become.
    pub fn commands(&self, project: &UProject, part: &UVoicePart) -> Vec<Box<dyn UCommand>> {
        let mut commands: Vec<Box<dyn UCommand>> = vec![];
        if let Some(pitd) = project.expressions.get(abbr::PITD).filter(|_| !self.points.is_empty()) {
            let curve = part.curve(abbr::PITD);
            let old = curve.map(|curve| (curve.xs.clone(), curve.ys.clone()));
            let mut edited = curve.cloned().unwrap_or_else(|| UCurve::new(abbr::PITD));
            let clamp = |y: i32| (y as f32).clamp(pitd.min, pitd.max) as i32;
            for &(x, y, last_x, last_y) in &self.points {
                edited.set(x, clamp(y), last_x, clamp(last_y), pitd.default_value as i32);
            }
            commands.push(Box::new(MergedSetCurveCommand::new(part.id, abbr::PITD, old, Some((edited.xs, edited.ys)), false)));
        }
        if !self.cleared.is_empty() && project.expressions.contains_key(abbr::RPIT) {
            let mut curve = part.masked_curve(abbr::RPIT).cloned().unwrap_or_else(|| UMaskedCurve::new(abbr::RPIT));
            // Every retaken range first, so neighbouring phrases don't clear each other's values.
            for &(from, to) in &self.cleared {
                curve.clear(from, to);
            }
            curve.set_values(self.rendered.iter().copied());
            commands.push(Box::new(MaskedCurveCommand::replace(project, part.id, abbr::RPIT, &curve)));
        }
        commands
    }
}

/// `ClampRanges`: the ranges from `start_index` on, limited to `min..max`, the empty ones dropped.
pub fn clamp_ranges(ranges: &mut Vec<(i32, i32)>, start_index: usize, min: i32, max: i32) {
    let mut index = ranges.len();
    while index > start_index {
        index -= 1;
        let (from, to) = (ranges[index].0.max(min), ranges[index].1.min(max));
        if from >= to {
            ranges.remove(index);
        } else {
            ranges[index] = (from, to);
        }
    }
}

/// `CollectRenderedPitch`: the part tick ranges a result retakes, and its pitch in cents on the
/// masked curve grid between voiced frames, linear from frame to frame. `offset` is the part
/// tick of the phrase; frames after `limit` ticks into it are padding.
pub fn collect_rendered_pitch(result: &RenderPitchResult, offset: i32, limit: i32, cleared: &mut Vec<(i32, i32)>, values: &mut Vec<(i32, f32)>) {
    let (ticks, tones) = (&result.ticks, &result.tones);
    let is_voiced = |i: usize| {
        tones[i] >= 0.0 && ticks[i] <= limit as f32 && result.voiced.as_ref().is_none_or(|voiced| i >= voiced.len() || voiced[i])
    };
    let interval = MASKED_CURVE_INTERVAL;
    for (start, end) in get_retake_frame_ranges(result.retake_mask.as_deref(), tones.len()) {
        cleared.push((offset + ticks[start].floor() as i32, offset + ticks[end - 1].ceil() as i32));
        let mut i = start;
        while i < end {
            if !is_voiced(i) {
                i += 1;
                continue;
            }
            let mut last = i;
            while last + 1 < end && is_voiced(last + 1) {
                last += 1;
            }
            let mut k = i;
            let first = ((offset as f32 + ticks[i]) as f64 / interval as f64).ceil() as i32 * interval;
            let mut x = first;
            while x as f32 <= offset as f32 + ticks[last] {
                let tick = (x - offset) as f64;
                while k < last && ticks[k + 1] as f64 <= tick {
                    k += 1;
                }
                let y = if k == last || ticks[k + 1] == ticks[k] {
                    tones[k]
                } else {
                    let t = (tick - ticks[k] as f64) / (ticks[k + 1] - ticks[k]) as f64;
                    (tones[k] as f64 + t * (tones[k + 1] - tones[k]) as f64) as f32
                };
                values.push((x, y * 100.0));
                x += interval;
            }
            i = last + 1;
        }
    }
}

/// What an asynchronous edit brings back from the renderer.
pub enum RenderLoaded {
    Pitch(RenderedPitch),
    RealCurves(Vec<(String, Vec<i32>, Vec<i32>)>),
}

impl RenderLoaded {
    pub fn commands(self, project: &UProject, part: &UVoicePart) -> Vec<Box<dyn UCommand>> {
        match self {
            RenderLoaded::Pitch(pitch) if pitch.is_empty() => vec![],
            RenderLoaded::Pitch(pitch) => pitch.commands(project, part),
            RenderLoaded::RealCurves(curves) => real_curve_commands(part, curves),
        }
    }
}

/// What `LoadRenderedPitch` reads of the project before the renderer runs.
#[derive(Clone, Copy)]
pub struct PitchLoad {
    pub part_position: i32,
    pub min_pitd: f32,
    /// The track's graph prefers the pitch override, so PITD stays the user's own.
    pub prefers_override: bool,
}

impl PitchLoad {
    pub fn of(project: &UProject, part: &UVoicePart) -> Self {
        PitchLoad {
            part_position: part.position,
            min_pitd: project.expressions.get(abbr::PITD).map_or(-1200.0, |d| d.min),
            prefers_override: project
                .tracks
                .get(part.track_no)
                .is_some_and(|track| openutau_expression_graph::prefers_pitch_override(project, track)),
        }
    }

    /// `LoadRenderedPitch.RunInternal` up to the edit: asks the renderer for each phrase's
    /// pitch, the last phrase first, so that where phrases come too close the next one's
    /// consonant wins.
    pub fn run(&self, phrases: &[Arc<RenderPhrase>], cancellation: &CancellationToken, progress: &dyn Fn(usize, usize)) -> RenderedPitch {
        let mut rendered = RenderedPitch::default();
        progress(0, phrases.len());
        let mut finished = 0;
        for phrase in phrases.iter().rev() {
            let Some(result) = phrase.renderer.load_rendered_pitch(phrase) else {
                continue;
            };
            if cancellation.is_cancelled() {
                break;
            }
            rendered.add_phrase(&result, &PhraseSpan::of(phrase, self.part_position), self.min_pitd, self.prefers_override);
            finished += 1;
            progress(finished, phrases.len());
        }
        rendered
    }
}

/// `RefreshRealCurves.RunAsync` up to the edit: each curve's rendered points over the phrases,
/// a phrase's points replacing the previous one's from its first tick on, each phrase starting
/// with a -1 that breaks the line.
pub fn load_real_curves(
    part_position: i32,
    phrases: &[Arc<RenderPhrase>],
    cancellation: &CancellationToken,
    progress: &dyn Fn(usize, usize),
) -> Vec<(String, Vec<i32>, Vec<i32>)> {
    let mut curves: Vec<(String, Vec<i32>, Vec<i32>)> = vec![];
    progress(0, phrases.len());
    let mut finished = 0;
    for phrase in phrases {
        let results = phrase.renderer.load_rendered_real_curves(phrase);
        if results.is_empty() {
            continue;
        }
        if cancellation.is_cancelled() {
            break;
        }
        for result in results {
            let index = match curves.iter().position(|(abbr, _, _)| *abbr == result.abbr) {
                Some(index) => index,
                None => {
                    curves.push((result.abbr.clone(), vec![], vec![]));
                    curves.len() - 1
                }
            };
            let ticks: Vec<i32> = result.ticks.iter().map(|&t| phrase.position - part_position + t as i32).collect();
            let values = result.values.iter().map(|&v| (v as f64 * 1000.0) as i32);
            let (_, xs, ys) = &mut curves[index];
            append_real_points(xs, ys, &ticks, values);
        }
        finished += 1;
        progress(finished, phrases.len());
    }
    curves
}

fn append_real_points(xs: &mut Vec<i32>, ys: &mut Vec<i32>, ticks: &[i32], values: impl Iterator<Item = i32>) {
    let Some(&first) = ticks.first() else {
        return;
    };
    while xs.last().is_some_and(|&x| x >= first) {
        xs.pop();
        ys.pop();
    }
    xs.push(first);
    ys.push(-1);
    xs.extend_from_slice(ticks);
    ys.extend(values);
}

/// The commands that set the rendered points of each curve.
pub fn real_curve_commands(part: &UVoicePart, curves: Vec<(String, Vec<i32>, Vec<i32>)>) -> Vec<Box<dyn UCommand>> {
    curves
        .into_iter()
        .map(|(abbr, xs, ys)| {
            let old = part.curve(&abbr).map(|curve| (curve.real_xs.clone(), curve.real_ys.clone())).unwrap_or_default();
            Box::new(MergedSetCurveCommand::new(part.id, &abbr, Some(old), Some((xs, ys)), true)) as Box<dyn UCommand>
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct BakePoint {
    x: i32,
    y: f64,
    shape: PitchPointShape,
}

fn delta_y(point: BakePoint, start: BakePoint, end: BakePoint, shape: PitchPointShape) -> f64 {
    point.y - music_math::interpolate_shape(start.x as f64, end.x as f64, start.y, end.y, point.x as f64, shape)
}

fn determine_shape(start: BakePoint, middle: BakePoint, end: BakePoint) -> PitchPointShape {
    if start.y == end.y {
        return PitchPointShape::L;
    }
    let k = (middle.y - start.y) / (end.y - start.y);
    if k > 0.67 {
        PitchPointShape::O
    } else if k < 0.33 {
        PitchPointShape::I
    } else {
        PitchPointShape::L
    }
}

/// `simplifyShape`: Ramer–Douglas–Peucker with the distance along y, the units of x and y
/// differing. A simplified stretch leaves out its last point, which the next one starts with.
fn simplify_shape(points: &[BakePoint], epsilon: f64) -> Vec<BakePoint> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let (start, end) = (points[0], points[points.len() - 1]);
    let shape = determine_shape(start, points[points.len() / 2], end);
    let (mut max_distance, mut index) = (0.0, 0);
    for (i, &point) in points.iter().enumerate().take(points.len() - 1).skip(1) {
        let distance = delta_y(point, start, end, shape).abs();
        if distance > max_distance {
            index = i;
            max_distance = distance;
        }
    }
    if max_distance > epsilon {
        let mut results = simplify_shape(&points[..=index], epsilon);
        results.extend(simplify_shape(&points[index..], epsilon));
        results
    } else {
        vec![BakePoint { shape, ..start }]
    }
}

/// `LastIndexOfMin` over `start..end`: the last index where the selector is smallest.
fn last_index_of_min(points: &[BakePoint], selector: impl Fn(&BakePoint) -> f64, start: usize, end: usize) -> usize {
    let mut min_index = end - 1;
    let mut min = selector(&points[min_index]);
    for i in (start..end).rev() {
        let value = selector(&points[i]);
        if value < min {
            min = value;
            min_index = i;
        }
    }
    min_index
}

/// `BakePitch` for one phrase: its pitch as pitch points of each note, by the note's part tick,
/// with the absolute ticks of the stretch they cover.
fn bake_phrase(project: &UProject, part_position: i32, phrase: &RenderPhrase) -> Vec<(i32, (i32, i32, Vec<PitchPoint>))> {
    const PITCH_INTERVAL: i32 = 5;
    let pitch_start = -phrase.leading;
    let all: Vec<BakePoint> = phrase
        .pitches
        .iter()
        .enumerate()
        .map(|(i, &pitch)| BakePoint { x: pitch_start + i as i32 * PITCH_INTERVAL, y: pitch as f64, shape: PitchPointShape::L })
        .collect();
    let Some(&last_point) = all.last() else {
        return vec![];
    };
    let index_of = |tick: i32| ((tick - pitch_start) / PITCH_INTERVAL).clamp(0, all.len() as i32 - 1) as usize;
    let mut must_include = vec![0];
    for note in phrase.notes.iter() {
        must_include.push(index_of(note.position));
        must_include.push(index_of(if note.duration > 160 { note.end - 80 } else { note.position + note.duration / 2 }));
    }
    must_include.push(all.len() - 1);
    let mut points: Vec<BakePoint> =
        must_include.windows(2).flat_map(|pair| simplify_shape(&all[pair[0]..pair[1].max(pair[0])], 10.0)).collect();
    points.push(last_point);

    let notes = &phrase.notes;
    let mut note_boundaries = vec![2usize; notes.len() + 1];
    let mut idx = 0;
    for (i, note) in notes.iter().enumerate() {
        while idx < points.len() && points[idx].x < note.end {
            idx += 1;
        }
        note_boundaries[i + 1] = idx;
    }
    let mut adjusted = vec![2usize; notes.len() + 1];
    for i in 0..notes.len().saturating_sub(1) {
        let note_pitch = (notes[i].tone * 100) as f64;
        let (from, to) = (note_boundaries[i], note_boundaries[i + 1]);
        let crossing = (from..to).rev().filter(|&j| j > 0).find(|&j| (points[j].y - note_pitch) * (points[j - 1].y - note_pitch) <= 0.0);
        adjusted[i + 1] = match crossing {
            Some(j) => j + 1,
            None if to > from => last_index_of_min(&points, |p| (p.y - note_pitch).abs(), from, to) + 2,
            None => adjusted[i] + 2,
        };
    }
    adjusted[notes.len()] = note_boundaries[notes.len()];

    let time_axis = &project.time_axis;
    let mut baked = vec![];
    for (i, note) in notes.iter().enumerate() {
        let first = adjusted[i].saturating_sub(2).min(points.len().saturating_sub(1));
        let end = adjusted[i + 1].clamp(first, points.len());
        if first >= end {
            continue;
        }
        let pitch: Vec<PitchPoint> = points[first..end]
            .iter()
            .map(|p| {
                // As the original: the note's tick in the phrase, and the point's, both from the part.
                let x = time_axis.ms_between_tick_pos((note.position + part_position) as f64, (p.x + part_position) as f64);
                PitchPoint::new(x as f32, ((p.y - (note.tone * 100) as f64) / 10.0) as f32, p.shape)
            })
            .collect();
        let range = (points[first].x + phrase.position, points[end - 1].x + phrase.position);
        baked.push((note.position + phrase.position - part_position, (range.0, range.1, pitch)));
    }
    baked
}

/// `BakePitch.Run`: the rendered pitch of the notes' phrases becomes their pitch points; the
/// PITD they came from, their vibratos and MOD+ are cleared.
pub fn bake_pitch(doc: &mut DocManager, part_id: PartId, selected: &[NoteId], phrases: &[Arc<RenderPhrase>]) {
    let Some(part) = doc.project().part(part_id).and_then(UPart::as_voice) else {
        return;
    };
    let notes: Vec<NoteId> = if selected.is_empty() { part.notes.iter().map(|n| n.id).collect() } else { selected.to_vec() };
    let mut per_note: HashMap<i32, (i32, i32, Vec<PitchPoint>)> = HashMap::new();
    for phrase in phrases_of_notes(part, selected, phrases) {
        per_note.extend(bake_phrase(doc.project(), part.position, &phrase));
    }
    let part_position = part.position;
    let note_at = |doc: &DocManager, id: NoteId| {
        doc.project().part(part_id).and_then(UPart::as_voice).and_then(|p| p.notes.iter().find(|n| n.id == id)).cloned()
    };

    doc.start_undo_group(Some(BATCH_NOTE), true);
    for &id in &notes {
        let Some((_, _, pitch)) = note_at(doc, id).and_then(|note| per_note.get(&note.position)) else {
            continue;
        };
        let reset = SetPitchPointsCommand::reset(doc.project(), part_id, id);
        doc.execute(Box::new(reset));
        for (index, point) in pitch.iter().enumerate() {
            doc.execute(Box::new(PitchPointCommand::add(part_id, id, *point, index)));
        }
        for _ in 0..2 {
            let delete = PitchPointCommand::delete(doc.project(), part_id, id, pitch.len());
            doc.execute(Box::new(delete));
        }
        if let Some(last) = note_at(doc, id).and_then(|note| note.pitch.data.last().copied()) {
            let index = note_at(doc, id).map_or(0, |note| note.pitch.data.len() - 1);
            doc.execute(Box::new(PitchPointCommand::move_point(part_id, id, index, 0.0, -last.y)));
        }
    }
    for &id in &notes {
        let Some((start, end, _)) = note_at(doc, id).and_then(|note| per_note.get(&note.position)) else {
            continue;
        };
        let erase = PasteCurveCommand::line(doc.project(), part_id, abbr::PITD, (start - part_position, 0), (end - part_position, 0));
        doc.execute(Box::new(erase));
    }
    for &id in &notes {
        if note_at(doc, id).is_some_and(|note| note.vibrato.length() > 0.0) {
            let clear = VibratoFieldCommand::new(doc.project(), part_id, id, VibratoField::Length, 0.0);
            doc.execute(Box::new(clear));
        }
    }
    let clear_mod_plus = SetNoteExpressionCommand::same(doc.project(), part_id, notes, abbr::MODP, None);
    doc.execute(Box::new(clear_mod_plus));
    doc.end_undo_group();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(ticks: &[f32], tones: &[f32]) -> RenderPitchResult {
        RenderPitchResult { ticks: ticks.to_vec(), tones: tones.to_vec(), retake_mask: None, voiced: None }
    }

    #[test]
    fn clamping_drops_the_ranges_left_empty_and_keeps_those_before_the_start() {
        let mut ranges = vec![(-50, 10), (0, 100), (150, 300), (500, 600)];

        clamp_ranges(&mut ranges, 1, 20, 400);

        assert_eq!(ranges, vec![(-50, 10), (20, 100), (150, 300)]);
    }

    #[test]
    fn rendered_pitch_is_resampled_on_the_masked_grid_in_cents() {
        let mut cleared = vec![];
        let mut values = vec![];

        collect_rendered_pitch(&result(&[0.0, 10.0, 20.0], &[60.0, 61.0, 62.0]), 100, 1000, &mut cleared, &mut values);

        assert_eq!(cleared, vec![(100, 120)]);
        assert_eq!(values, vec![(100, 6000.0), (105, 6050.0), (110, 6100.0), (115, 6150.0), (120, 6200.0)]);
    }

    #[test]
    fn unvoiced_frames_leave_a_gap_in_the_rendered_pitch() {
        let mut cleared = vec![];
        let mut values = vec![];
        let mut pitch = result(&[0.0, 20.0, 40.0], &[60.0, -1.0, 62.0]);
        pitch.voiced = Some(vec![true, true, true]);

        collect_rendered_pitch(&pitch, 0, 1000, &mut cleared, &mut values);

        assert_eq!(values, vec![(0, 6000.0), (40, 6200.0)]);
    }

    #[test]
    fn each_voiced_frame_draws_pitd_from_the_last_one_relative_to_the_base_pitch() {
        let pitches = vec![6000.0; 100];
        let span = PhraseSpan { position: 480, part_position: 0, duration: 480, leading: 0, pitches_before_deviation: &pitches };
        let mut rendered = RenderedPitch::default();

        rendered.add_phrase(&result(&[0.0, 5.0, 10.0], &[60.0, 60.5, -1.0]), &span, -1200.0, false);

        assert_eq!(rendered.points, vec![(480, 0, 480, 0), (485, 50, 480, 0)]);
    }

    #[test]
    fn a_track_preferring_the_pitch_override_keeps_its_pitd() {
        let pitches = vec![6000.0; 100];
        let span = PhraseSpan { position: 0, part_position: 0, duration: 480, leading: 0, pitches_before_deviation: &pitches };
        let mut rendered = RenderedPitch::default();

        rendered.add_phrase(&result(&[0.0, 5.0], &[60.0, 61.0]), &span, -1200.0, true);

        assert!(rendered.points.is_empty());
        assert_eq!(rendered.cleared, vec![(0, 5)]);
    }

    #[test]
    fn a_later_phrase_replaces_the_real_points_from_its_first_tick() {
        let (mut xs, mut ys) = (vec![], vec![]);

        append_real_points(&mut xs, &mut ys, &[0, 5, 10], [100, 200, 300].into_iter());
        append_real_points(&mut xs, &mut ys, &[5, 10], [400, 500].into_iter());

        assert_eq!(xs, vec![0, 0, 5, 5, 10]);
        assert_eq!(ys, vec![-1, 100, -1, 400, 500]);
    }

    #[test]
    fn a_straight_line_simplifies_to_its_first_point_as_linear() {
        let points: Vec<BakePoint> = (0..5).map(|i| BakePoint { x: i * 5, y: i as f64 * 10.0, shape: PitchPointShape::Io }).collect();

        let simplified = simplify_shape(&points, 10.0);

        assert_eq!(simplified, vec![BakePoint { x: 0, y: 0.0, shape: PitchPointShape::L }]);
    }

    #[test]
    fn a_peak_beyond_epsilon_is_kept() {
        let ys = [0.0, 0.0, 100.0, 0.0, 0.0];
        let points: Vec<BakePoint> = ys.iter().enumerate().map(|(i, &y)| BakePoint { x: i as i32 * 5, y, shape: PitchPointShape::L }).collect();

        let simplified = simplify_shape(&points, 10.0);

        assert!(simplified.iter().any(|p| p.x == 10 && p.y == 100.0));
    }
}

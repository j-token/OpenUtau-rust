use std::sync::Arc;

use openutau_core::ustx::{
    abbr, ExpressionTable, NoteId, PartId, PitchPoint, PitchPointShape, UCurve, UExpression, UNote, UPhoneme, UPitch,
    UProject, ValidateOptions, CURVE_INTERVAL,
};
use openutau_core::util::note_presets;

use super::{note_mut, note_ref, part_options, voice_part, voice_part_mut};
use crate::command::UCommand;

const NEEDS_PHONEMIZER: [&str; 4] = [abbr::ALT, abbr::CLR, abbr::SHFT, abbr::VEL];

fn exp_options(part_id: PartId) -> ValidateOptions {
    ValidateOptions { skip_phonemizer: true, ..part_options(part_id) }
}

fn exp_options_for(part_id: PartId, key: &str) -> ValidateOptions {
    ValidateOptions { skip_phonemizer: !NEEDS_PHONEMIZER.contains(&key), ..part_options(part_id) }
}

fn curve_options(part_id: PartId) -> ValidateOptions {
    ValidateOptions { skip_phoneme: true, ..exp_options(part_id) }
}

/// The expression table of the track the part is on.
pub(crate) fn part_exp_table(project: &UProject, part_id: PartId) -> Option<Arc<ExpressionTable>> {
    let part = project.part(part_id)?;
    project.tracks.get(part.track_no()).map(|t| t.exp_table.clone())
}

/// `UNote.GetExpressionNoteHas`: per phoneme index, the value the note sets, or `None`.
/// Indexes missing from the phonemizer output repeat the previous value, as the original does.
pub fn expression_note_has(note: &UNote, abbr: &str) -> Vec<Option<f32>> {
    let Some(&last) = note.phoneme_indexes.last() else {
        return Vec::new();
    };
    let mut current: Option<&UExpression> = None;
    (0..=last)
        .map(|i| {
            if note.phoneme_indexes.contains(&i) {
                current = note.phoneme_expressions.iter().find(|e| e.abbr == abbr && e.index == Some(i));
            }
            current.map(|e| e.value)
        })
        .collect()
}

/// `UNote.SetExpression`: replaces the note's values of `abbr`, one per phoneme index;
/// the last value repeats for the remaining indexes and `None` leaves an index unset.
pub fn set_note_expression(note: &mut UNote, table: &ExpressionTable, abbr: &str, values: &[Option<f32>]) {
    let Some(descriptor) = table.get(abbr) else {
        return;
    };
    let Some(&last_value) = values.last() else {
        return;
    };
    note.phoneme_expressions.retain(|e| e.abbr != abbr);
    let count = note.phoneme_indexes.last().copied().unwrap_or(0) + 1;
    for i in 0..count {
        if i != 0 && !note.phoneme_indexes.contains(&i) {
            continue;
        }
        let value = values.get(i as usize).copied().unwrap_or(last_value);
        if let Some(value) = value {
            note.phoneme_expressions.push(UExpression::new(descriptor, Some(i), value));
        }
    }
}

pub struct SetNoteExpressionCommand {
    pub part_id: PartId,
    pub note_ids: Vec<NoteId>,
    pub key: String,
    new_values: Vec<Vec<Option<f32>>>,
    old_values: Vec<Vec<Option<f32>>>,
}

impl SetNoteExpressionCommand {
    /// One note, one value per phoneme index.
    pub fn new(project: &UProject, part_id: PartId, note_id: NoteId, abbr: &str, values: Vec<Option<f32>>) -> Self {
        let old = note_ref(project, part_id, note_id).map(|n| expression_note_has(n, abbr)).unwrap_or_default();
        SetNoteExpressionCommand {
            part_id,
            note_ids: vec![note_id],
            key: abbr.to_string(),
            new_values: vec![values],
            old_values: vec![old],
        }
    }

    /// `SetNotesSameExpressionCommand`: the same value for every phoneme of every note.
    pub fn same(project: &UProject, part_id: PartId, note_ids: Vec<NoteId>, abbr: &str, value: Option<f32>) -> Self {
        let old_values = note_ids
            .iter()
            .map(|&id| note_ref(project, part_id, id).map(|n| expression_note_has(n, abbr)).unwrap_or_default())
            .collect();
        SetNoteExpressionCommand {
            part_id,
            new_values: vec![vec![value]; note_ids.len()],
            note_ids,
            key: abbr.to_string(),
            old_values,
        }
    }

    fn apply(&self, project: &mut UProject, values: &[Vec<Option<f32>>]) {
        let Some(table) = part_exp_table(project, self.part_id) else {
            return;
        };
        for (&id, values) in self.note_ids.iter().zip(values) {
            if let Some(note) = note_mut(project, self.part_id, id) {
                set_note_expression(note, &table, &self.key, values);
            }
        }
    }
}

impl UCommand for SetNoteExpressionCommand {
    fn execute(&mut self, project: &mut UProject) {
        let values = std::mem::take(&mut self.new_values);
        self.apply(project, &values);
        self.new_values = values;
    }
    fn unexecute(&mut self, project: &mut UProject) {
        let values = std::mem::take(&mut self.old_values);
        self.apply(project, &values);
        self.old_values = values;
    }
    fn validate_options(&self) -> ValidateOptions {
        exp_options_for(self.part_id, &self.key)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        format!("Set note expression {}", self.key)
    }
}

/// Sets an expression of one phoneme on its leading note.
pub struct SetPhonemeExpressionCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    pub phoneme_index: i32,
    pub key: String,
    new_value: Option<f32>,
    old_value: Option<f32>,
}

impl SetPhonemeExpressionCommand {
    /// `phoneme_pos` is the phoneme's position in the part's phoneme list.
    pub fn new(project: &UProject, part_id: PartId, phoneme_pos: usize, abbr: &str, value: Option<f32>) -> Option<Self> {
        let part = voice_part(project, part_id)?;
        let phoneme = part.phonemes.get(phoneme_pos)?;
        let parent = phoneme.parent?;
        let leading = &part.notes[part.notes.get(parent)?.extends.unwrap_or(parent)];
        let table = part_exp_table(project, part_id)?;
        let (old, explicit) = phoneme.get_expression(&table, leading, abbr);
        Some(SetPhonemeExpressionCommand {
            part_id,
            note_id: leading.id,
            phoneme_index: phoneme.index,
            key: abbr.to_string(),
            new_value: value,
            old_value: explicit.then_some(old),
        })
    }

    fn apply(&self, project: &mut UProject, value: Option<f32>) {
        let Some(table) = part_exp_table(project, self.part_id) else {
            return;
        };
        let mut phoneme = UPhoneme::default();
        phoneme.index = self.phoneme_index;
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            phoneme.set_expression(&table, note, &self.key, value);
        }
    }
}

impl UCommand for SetPhonemeExpressionCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, self.new_value);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, self.old_value);
    }
    fn validate_options(&self) -> ValidateOptions {
        exp_options_for(self.part_id, &self.key)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        format!("Set phoneme expression {}", self.key)
    }
}

pub struct ResetExpressionsCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    stash: Vec<UExpression>,
}

impl ResetExpressionsCommand {
    pub fn new(part_id: PartId, note_id: NoteId) -> Self {
        ResetExpressionsCommand { part_id, note_id, stash: Vec::new() }
    }

    fn swap(&mut self, project: &mut UProject) {
        if let Some(note) = note_mut(project, self.part_id, self.note_id) {
            std::mem::swap(&mut note.phoneme_expressions, &mut self.stash);
        }
    }
}

impl UCommand for ResetExpressionsCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.swap(project);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.swap(project);
    }
    fn validate_options(&self) -> ValidateOptions {
        exp_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Reset expressions.".into()
    }
}

fn pitch_options(part_id: PartId) -> ValidateOptions {
    ValidateOptions { skip_phoneme: true, ..exp_options(part_id) }
}

/// The pitch point edits of the original, addressed by note and point index.
#[derive(Clone, Debug)]
pub enum PitchEdit {
    Delete { index: usize, point: PitchPoint },
    Add { index: usize, point: PitchPoint },
    ChangeShape { index: usize, new_shape: PitchPointShape, old_shape: PitchPointShape },
    Move { index: usize, delta_x: f32, delta_y: f32 },
    /// `SnapPitchPointCommand`: toggles snapping of the first point to the previous note.
    ToggleSnap { x: f32, y: f32 },
}

pub struct PitchPointCommand {
    pub part_id: PartId,
    pub note_id: NoteId,
    pub edit: PitchEdit,
}

impl PitchPointCommand {
    pub fn delete(project: &UProject, part_id: PartId, note_id: NoteId, index: usize) -> Self {
        let point = note_ref(project, part_id, note_id).and_then(|n| n.pitch.data.get(index).copied()).unwrap_or_default();
        PitchPointCommand { part_id, note_id, edit: PitchEdit::Delete { index, point } }
    }

    pub fn add(part_id: PartId, note_id: NoteId, point: PitchPoint, index: usize) -> Self {
        PitchPointCommand { part_id, note_id, edit: PitchEdit::Add { index, point } }
    }

    pub fn change_shape(project: &UProject, part_id: PartId, note_id: NoteId, index: usize, shape: PitchPointShape) -> Self {
        let old_shape = note_ref(project, part_id, note_id)
            .and_then(|n| n.pitch.data.get(index))
            .map_or(shape, |p| p.shape);
        PitchPointCommand { part_id, note_id, edit: PitchEdit::ChangeShape { index, new_shape: shape, old_shape } }
    }

    pub fn move_point(part_id: PartId, note_id: NoteId, index: usize, delta_x: f32, delta_y: f32) -> Self {
        PitchPointCommand { part_id, note_id, edit: PitchEdit::Move { index, delta_x, delta_y } }
    }

    pub fn toggle_snap(project: &UProject, part_id: PartId, note_id: NoteId) -> Self {
        let first = note_ref(project, part_id, note_id).and_then(|n| n.pitch.data.first().copied()).unwrap_or_default();
        PitchPointCommand { part_id, note_id, edit: PitchEdit::ToggleSnap { x: first.x, y: first.y } }
    }

    fn toggle(pitch: &mut UPitch, x: f32, y: f32) {
        pitch.snap_first = !pitch.snap_first;
        if !pitch.snap_first {
            if let Some(first) = pitch.data.first_mut() {
                first.x = x;
                first.y = y;
            }
        }
    }
}

impl UCommand for PitchPointCommand {
    fn execute(&mut self, project: &mut UProject) {
        let Some(note) = note_mut(project, self.part_id, self.note_id) else {
            return;
        };
        let data = &mut note.pitch.data;
        match self.edit {
            PitchEdit::Delete { index, .. } if index < data.len() => {
                data.remove(index);
            }
            PitchEdit::Add { index, point } => data.insert(index.min(data.len()), point),
            PitchEdit::ChangeShape { index, new_shape, .. } => {
                if let Some(p) = data.get_mut(index) {
                    p.shape = new_shape;
                }
            }
            PitchEdit::Move { index, delta_x, delta_y } => {
                if let Some(p) = data.get_mut(index) {
                    p.x += delta_x;
                    p.y += delta_y;
                }
            }
            PitchEdit::ToggleSnap { x, y } => Self::toggle(&mut note.pitch, x, y),
            PitchEdit::Delete { .. } => {}
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        let Some(note) = note_mut(project, self.part_id, self.note_id) else {
            return;
        };
        let data = &mut note.pitch.data;
        match self.edit {
            PitchEdit::Delete { index, point } => data.insert(index.min(data.len()), point),
            PitchEdit::Add { index, .. } if index < data.len() => {
                data.remove(index);
            }
            PitchEdit::ChangeShape { index, old_shape, .. } => {
                if let Some(p) = data.get_mut(index) {
                    p.shape = old_shape;
                }
            }
            PitchEdit::Move { index, delta_x, delta_y } => {
                if let Some(p) = data.get_mut(index) {
                    p.x -= delta_x;
                    p.y -= delta_y;
                }
            }
            PitchEdit::ToggleSnap { x, y } => Self::toggle(&mut note.pitch, x, y),
            PitchEdit::Add { .. } => {}
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        pitch_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        match self.edit {
            PitchEdit::Delete { .. } => "Delete pitch point",
            PitchEdit::Add { .. } => "Add pitch point",
            PitchEdit::ChangeShape { .. } => "Change pitch point shape",
            PitchEdit::Move { .. } => "Move pitch point",
            PitchEdit::ToggleSnap { .. } => "Toggle pitch snap",
        }
        .into()
    }
}

pub struct SetPitchPointShapeCommand {
    pub part_id: PartId,
    pub note_ids: Vec<NoteId>,
    pub new_shape: PitchPointShape,
    old_shapes: Vec<Vec<PitchPointShape>>,
}

impl SetPitchPointShapeCommand {
    pub fn new(project: &UProject, part_id: PartId, note_ids: Vec<NoteId>, shape: PitchPointShape) -> Self {
        let old_shapes = note_ids
            .iter()
            .map(|&id| {
                note_ref(project, part_id, id).map(|n| n.pitch.data.iter().map(|p| p.shape).collect()).unwrap_or_default()
            })
            .collect();
        SetPitchPointShapeCommand { part_id, note_ids, new_shape: shape, old_shapes }
    }
}

impl UCommand for SetPitchPointShapeCommand {
    fn execute(&mut self, project: &mut UProject) {
        for &id in &self.note_ids {
            if let Some(note) = note_mut(project, self.part_id, id) {
                for point in &mut note.pitch.data {
                    point.shape = self.new_shape;
                }
            }
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        for (&id, shapes) in self.note_ids.iter().zip(&self.old_shapes) {
            if let Some(note) = note_mut(project, self.part_id, id) {
                for (point, &shape) in note.pitch.data.iter_mut().zip(shapes) {
                    point.shape = shape;
                }
            }
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        pitch_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Change pitch point shape".into()
    }
}

/// The pitch of a new note under the current note presets.
pub fn default_pitch() -> UPitch {
    let presets = note_presets::current();
    let start = presets.default_portamento.portamento_start as f32;
    let length = presets.default_portamento.portamento_length as f32;
    let shape = presets.default_pitch_shape();
    let mut pitch = UPitch::default();
    pitch.add_point(PitchPoint::new(start, 0.0, shape));
    pitch.add_point(PitchPoint::new(start + length, 0.0, shape));
    pitch
}

/// `SetPitchPointsCommand`, and `ResetPitchPointsCommand` through `reset`.
pub struct SetPitchPointsCommand {
    pub part_id: PartId,
    pub note_ids: Vec<NoteId>,
    pub reset: bool,
    new_pitch: UPitch,
    old_pitch: Vec<UPitch>,
}

impl SetPitchPointsCommand {
    pub fn new(project: &UProject, part_id: PartId, note_ids: Vec<NoteId>, pitch: UPitch) -> Self {
        let old_pitch =
            note_ids.iter().map(|&id| note_ref(project, part_id, id).map(|n| n.pitch.clone()).unwrap_or_default()).collect();
        SetPitchPointsCommand { part_id, note_ids, reset: false, new_pitch: pitch, old_pitch }
    }

    pub fn reset(project: &UProject, part_id: PartId, note_id: NoteId) -> Self {
        SetPitchPointsCommand { reset: true, ..Self::new(project, part_id, vec![note_id], default_pitch()) }
    }
}

impl UCommand for SetPitchPointsCommand {
    fn execute(&mut self, project: &mut UProject) {
        for &id in &self.note_ids {
            if let Some(note) = note_mut(project, self.part_id, id) {
                note.pitch = self.new_pitch.clone();
            }
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        for (&id, pitch) in self.note_ids.iter().zip(&self.old_pitch) {
            if let Some(note) = note_mut(project, self.part_id, id) {
                note.pitch = pitch.clone();
            }
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        pitch_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        if self.reset { "Reset pitch points" } else { "Set pitch points" }.into()
    }
}

fn curve_points(project: &UProject, part_id: PartId, abbr: &str) -> Option<(Vec<i32>, Vec<i32>)> {
    let curve = voice_part(project, part_id)?.curve(abbr)?;
    Some((curve.xs.clone(), curve.ys.clone()))
}

fn restore_curve(project: &mut UProject, part_id: PartId, abbr: &str, old: &Option<(Vec<i32>, Vec<i32>)>) {
    let Some(curve) = voice_part_mut(project, part_id).and_then(|p| p.curve_mut(abbr)) else {
        return;
    };
    match old {
        Some((xs, ys)) => {
            curve.xs = xs.clone();
            curve.ys = ys.clone();
        }
        None => {
            curve.xs.clear();
            curve.ys.clear();
        }
    }
}

/// The part's curve of `abbr`, added when missing.
fn curve_or_insert<'a>(project: &'a mut UProject, part_id: PartId, abbr: &str) -> Option<&'a mut UCurve> {
    let part = voice_part_mut(project, part_id)?;
    if part.curve(abbr).is_none() {
        part.curves.push(UCurve::new(abbr));
    }
    part.curve_mut(abbr)
}

pub struct SetCurveCommand {
    pub part_id: PartId,
    pub abbr: String,
    x: i32,
    y: i32,
    last_x: i32,
    last_y: i32,
    old: Option<(Vec<i32>, Vec<i32>)>,
    /// The line lies outside the part, where values would have no effect.
    outside: bool,
}

impl SetCurveCommand {
    /// With `within_part`, the line is cut to the part's ticks, as for drawing in the piano roll,
    /// which shows the track around the part.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        project: &UProject,
        part_id: PartId,
        abbr: &str,
        x: i32,
        y: i32,
        last_x: i32,
        last_y: i32,
        within_part: bool,
    ) -> Self {
        let clipped = match voice_part(project, part_id) {
            Some(part) if within_part => part.clip_to_part(x, y as f64, last_x, last_y as f64),
            _ => Some((x, y as f64, last_x, last_y as f64)),
        };
        let outside = clipped.is_none();
        let (x, y0, last_x, y1) = clipped.unwrap_or((x, y as f64, last_x, last_y as f64));
        SetCurveCommand {
            part_id,
            abbr: abbr.to_string(),
            x,
            y: y0.round_ties_even() as i32,
            last_x,
            last_y: y1.round_ties_even() as i32,
            old: curve_points(project, part_id, abbr),
            outside,
        }
    }
}

impl UCommand for SetCurveCommand {
    fn execute(&mut self, project: &mut UProject) {
        if self.outside {
            return;
        }
        let Some(descriptor) = project.expressions.get(&self.abbr).cloned() else {
            return;
        };
        let Some(curve) = curve_or_insert(project, self.part_id, &self.abbr) else {
            return;
        };
        let y = (self.y as f32).clamp(descriptor.min, descriptor.max) as i32;
        let last_y = (self.last_y as f32).clamp(descriptor.min, descriptor.max) as i32;
        curve.set(self.x, y, self.last_x, last_y, descriptor.default_value as i32);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        restore_curve(project, self.part_id, &self.abbr, &self.old);
    }
    fn validate_options(&self) -> ValidateOptions {
        curve_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn merge(&self, commands: &[Box<dyn UCommand>], project: &mut UProject) -> Option<Box<dyn UCommand>> {
        if !commands.iter().all(|c| c.is::<SetCurveCommand>()) {
            return None;
        }
        let first = commands.first()?.downcast_ref::<SetCurveCommand>()?;
        let descriptor = part_exp_table(project, self.part_id)
            .and_then(|t| t.get(&self.abbr).cloned())
            .or_else(|| project.expressions.get(&self.abbr).cloned());
        let curve = voice_part_mut(project, self.part_id).and_then(|p| p.curve_mut(&self.abbr));
        let new_points = curve.map(|curve| {
            if let Some(descriptor) = &descriptor {
                curve.simplify(descriptor);
            }
            (curve.xs.clone(), curve.ys.clone())
        });
        Some(Box::new(MergedSetCurveCommand::new(self.part_id, &self.abbr, first.old.clone(), new_points, false)))
    }
    fn description(&self) -> String {
        "Edit Curve".into()
    }
}

/// Sets all points of a curve at once; with `set_real`, the rendered ("real") points instead.
pub struct MergedSetCurveCommand {
    pub part_id: PartId,
    pub abbr: String,
    pub set_real: bool,
    old: Option<(Vec<i32>, Vec<i32>)>,
    new: Option<(Vec<i32>, Vec<i32>)>,
}

impl MergedSetCurveCommand {
    pub fn new(
        part_id: PartId,
        abbr: &str,
        old: Option<(Vec<i32>, Vec<i32>)>,
        new: Option<(Vec<i32>, Vec<i32>)>,
        set_real: bool,
    ) -> Self {
        MergedSetCurveCommand { part_id, abbr: abbr.to_string(), set_real, old, new }
    }

    fn apply(&self, project: &mut UProject, points: &Option<(Vec<i32>, Vec<i32>)>) {
        let curve = if project.expressions.contains_key(&self.abbr) {
            curve_or_insert(project, self.part_id, &self.abbr)
        } else {
            voice_part_mut(project, self.part_id).and_then(|p| p.curve_mut(&self.abbr))
        };
        let Some(curve) = curve else {
            return;
        };
        let (xs, ys) = if self.set_real { (&mut curve.real_xs, &mut curve.real_ys) } else { (&mut curve.xs, &mut curve.ys) };
        xs.clear();
        ys.clear();
        if let Some((new_xs, new_ys)) = points {
            xs.extend_from_slice(new_xs);
            ys.extend_from_slice(new_ys);
        }
    }
}

impl UCommand for MergedSetCurveCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, &self.new.clone());
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, &self.old.clone());
    }
    fn validate_options(&self) -> ValidateOptions {
        curve_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Edit Curve".into()
    }
}

pub struct PasteCurveCommand {
    pub part_id: PartId,
    pub abbr: String,
    xs: Vec<i32>,
    ys: Vec<i32>,
    old: Option<(Vec<i32>, Vec<i32>)>,
}

impl PasteCurveCommand {
    pub fn new(project: &UProject, part_id: PartId, abbr: &str, xs: Vec<i32>, ys: Vec<i32>) -> Self {
        PasteCurveCommand { part_id, abbr: abbr.to_string(), xs, ys, old: curve_points(project, part_id, abbr) }
    }

    pub fn line(project: &UProject, part_id: PartId, abbr: &str, start: (i32, i32), end: (i32, i32)) -> Self {
        Self::new(project, part_id, abbr, vec![start.0, end.0], vec![start.1, end.1])
    }
}

impl UCommand for PasteCurveCommand {
    fn execute(&mut self, project: &mut UProject) {
        let Some(descriptor) = part_exp_table(project, self.part_id).and_then(|t| t.get(&self.abbr).cloned()) else {
            return;
        };
        if self.xs.is_empty() {
            return;
        }
        let Some(curve) = curve_or_insert(project, self.part_id, &self.abbr) else {
            return;
        };
        let default_value = descriptor.default_value as i32;
        let mut xs = self.xs.clone();
        let mut ys = self.ys.clone();
        xs.insert(0, xs[0] - CURVE_INTERVAL);
        ys.insert(0, curve.sample(xs[0], default_value));
        let last_x = xs[xs.len() - 1] + CURVE_INTERVAL;
        xs.push(last_x);
        ys.push(curve.sample(last_x, default_value));
        for y in &mut ys {
            *y = (*y as f32).clamp(descriptor.min, descriptor.max) as i32;
        }
        let (first_x, first_y) = (xs[0], ys[0]);
        let (end_x, end_y) = (xs[xs.len() - 1], ys[ys.len() - 1]);
        curve.set(first_x, first_y, first_x, first_y, default_value);
        curve.set(end_x, end_y, end_x, end_y, default_value);
        for i in 0..xs.len() - 1 {
            curve.set(xs[i + 1], ys[i + 1], xs[i], ys[i], default_value);
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        restore_curve(project, self.part_id, &self.abbr, &self.old);
    }
    fn validate_options(&self) -> ValidateOptions {
        exp_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Edit Curve".into()
    }
}

pub struct ClearCurveCommand {
    pub part_id: PartId,
    pub abbr: String,
    old: Option<(Vec<i32>, Vec<i32>)>,
}

impl ClearCurveCommand {
    pub fn new(project: &UProject, part_id: PartId, abbr: &str) -> Self {
        ClearCurveCommand { part_id, abbr: abbr.to_string(), old: curve_points(project, part_id, abbr) }
    }
}

impl UCommand for ClearCurveCommand {
    fn execute(&mut self, project: &mut UProject) {
        if let Some(curve) = voice_part_mut(project, self.part_id).and_then(|p| p.curve_mut(&self.abbr)) {
            curve.xs.clear();
            curve.ys.clear();
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        if self.old.is_some() {
            restore_curve(project, self.part_id, &self.abbr, &self.old);
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        exp_options(self.part_id)
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Clear Curve".into()
    }
}

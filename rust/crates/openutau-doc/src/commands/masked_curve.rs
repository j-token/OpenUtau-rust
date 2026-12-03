use openutau_core::ustx::{PartId, UMaskedCurve, UMaskedRun, UProject, ValidateOptions};

use super::{part_options, voice_part, voice_part_mut};
use crate::command::UCommand;

/// The change a `MaskedCurveCommand` makes to one masked curve of a part.
#[derive(Clone, Debug)]
pub enum MaskedCurveEdit {
    /// Draws a straight line of values. `None` when the line lies outside the part.
    Set(Option<(i32, f32, i32, f32)>),
    /// Sets values at their ticks.
    SetValues(Vec<(i32, f32)>),
    /// Removes the values between two ticks.
    Clear(i32, i32),
    /// Replaces all values.
    Replace(Vec<UMaskedRun>),
}

/// A change to one masked curve of a part, undone by restoring a copy of the curve.
pub struct MaskedCurveCommand {
    pub part_id: PartId,
    pub key: String,
    pub edit: MaskedCurveEdit,
    before: Option<UMaskedCurve>,
}

impl MaskedCurveCommand {
    fn new(project: &UProject, part_id: PartId, abbr: &str, edit: MaskedCurveEdit) -> Self {
        let before = voice_part(project, part_id).and_then(|p| p.masked_curve(abbr)).cloned();
        MaskedCurveCommand { part_id, key: abbr.to_string(), edit, before }
    }

    /// `SetMaskedCurveCommand`. With `within_part`, the line is cut to the part's ticks.
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        project: &UProject,
        part_id: PartId,
        abbr: &str,
        x0: i32,
        y0: f32,
        x1: i32,
        y1: f32,
        within_part: bool,
    ) -> Self {
        let line = match voice_part(project, part_id) {
            Some(part) if within_part => part
                .clip_to_part(x0, y0 as f64, x1, y1 as f64)
                .map(|(x0, y0, x1, y1)| (x0, y0 as f32, x1, y1 as f32)),
            _ => Some((x0, y0, x1, y1)),
        };
        Self::new(project, part_id, abbr, MaskedCurveEdit::Set(line))
    }

    /// `SetMaskedCurveValuesCommand`. With `within_part`, ticks outside the part are left out.
    pub fn set_values(
        project: &UProject,
        part_id: PartId,
        abbr: &str,
        values: impl IntoIterator<Item = (i32, f32)>,
        within_part: bool,
    ) -> Self {
        let part = voice_part(project, part_id);
        let values = values
            .into_iter()
            .filter(|&(x, _)| !within_part || part.is_some_and(|p| p.contains_tick(x)))
            .collect();
        Self::new(project, part_id, abbr, MaskedCurveEdit::SetValues(values))
    }

    /// `ClearMaskedCurveCommand`.
    pub fn clear(project: &UProject, part_id: PartId, abbr: &str, x0: i32, x1: i32) -> Self {
        Self::new(project, part_id, abbr, MaskedCurveEdit::Clear(x0, x1))
    }

    /// `ReplaceMaskedCurveCommand`.
    pub fn replace(project: &UProject, part_id: PartId, abbr: &str, value: &UMaskedCurve) -> Self {
        Self::new(project, part_id, abbr, MaskedCurveEdit::Replace(value.runs.clone()))
    }

    fn change(&self, curve: &mut UMaskedCurve) {
        match &self.edit {
            MaskedCurveEdit::Set(Some((x0, y0, x1, y1))) => curve.set(*x0, *y0, *x1, *y1),
            MaskedCurveEdit::Set(None) => {}
            MaskedCurveEdit::SetValues(values) => curve.set_values(values.iter().copied()),
            MaskedCurveEdit::Clear(x0, x1) => curve.clear(*x0, *x1),
            MaskedCurveEdit::Replace(runs) => curve.runs = runs.clone(),
        }
    }
}

impl UCommand for MaskedCurveCommand {
    fn execute(&mut self, project: &mut UProject) {
        let Some(part) = voice_part_mut(project, self.part_id) else {
            return;
        };
        let index = match part.masked_curves.iter().position(|c| c.abbr == self.key) {
            Some(index) => index,
            None => {
                part.masked_curves.push(UMaskedCurve::new(&self.key));
                part.masked_curves.len() - 1
            }
        };
        self.change(&mut part.masked_curves[index]);
        if part.masked_curves[index].is_empty() {
            part.masked_curves.remove(index);
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        let Some(part) = voice_part_mut(project, self.part_id) else {
            return;
        };
        part.masked_curves.retain(|c| c.abbr != self.key);
        if let Some(before) = &self.before {
            part.masked_curves.push(before.clone());
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        ValidateOptions { skip_phonemizer: true, skip_phoneme: true, ..part_options(self.part_id) }
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        match self.edit {
            MaskedCurveEdit::Set(_) | MaskedCurveEdit::SetValues(_) => "Edit masked curve",
            MaskedCurveEdit::Clear(..) => "Clear masked curve",
            MaskedCurveEdit::Replace(_) => "Replace masked curve",
        }
        .into()
    }
}

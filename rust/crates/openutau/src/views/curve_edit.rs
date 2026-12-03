//! The curve tools of the expression canvas that work on a selected range: the selection of
//! `CurveSelectionState` and `CurveViewModel.Select`, and the shifts and stretches of
//! `CurveTransformState`.

use openutau_core::ustx::{CurveSelection, UCurve, UExpressionDescriptor, UVoicePart};
use openutau_doc::commands::MergedSetCurveCommand;
use openutau_doc::UCommand;

use crate::views::note_edit;
use crate::views::piano_roll::NotesViewModel;

pub const SELECT_TOOL: usize = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformKind {
    VerticalStretch,
    HorizontalStretch,
    VerticalShift,
    HorizontalShift,
}

impl TransformKind {
    pub fn of_tool(tool: usize) -> Option<TransformKind> {
        match tool {
            4 => Some(TransformKind::VerticalStretch),
            5 => Some(TransformKind::HorizontalStretch),
            6 => Some(TransformKind::VerticalShift),
            7 => Some(TransformKind::HorizontalShift),
            _ => None,
        }
    }
}

/// `CurveViewModel.Select`: the range's ends at the curve's values, and the points strictly
/// inside it.
pub fn select(selection: &mut CurveSelection, descriptor: &UExpressionDescriptor, start_tick: i32, end_tick: i32, curve: Option<&UCurve>) {
    selection.clear();
    let value_at = |tick: i32| match curve {
        Some(curve) => curve.sample(tick, descriptor.default_value as i32),
        None => descriptor.custom_default_value() as i32,
    };
    let (min_tick, max_tick) = (start_tick.min(end_tick), start_tick.max(end_tick));
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    if let Some(curve) = curve {
        for (&x, &y) in curve.xs.iter().zip(&curve.ys).take_while(|(&x, _)| x < max_tick) {
            if min_tick < x {
                xs.push(x);
                ys.push(y);
            }
        }
    }
    selection.add(&descriptor.abbr, (start_tick, value_at(start_tick)), (end_tick, value_at(end_tick)), &xs, &ys);
}

fn snapped_tick(vm: &NotesViewModel, resolution: i32, x: f64, snap: bool) -> i32 {
    let tick = note_edit::point_to_tick(vm, x);
    if !snap {
        return tick;
    }
    let snap_unit = note_edit::snap_unit(vm, resolution);
    (tick as f64 / snap_unit as f64).floor() as i32 * snap_unit
}

/// `CurveSelectionState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurveSelect {
    start_tick: i32,
    end_tick: Option<i32>,
}

impl CurveSelect {
    /// The start snaps only with both the snap and the `DefaultSnapCurve` preference on.
    pub fn new(vm: &NotesViewModel, resolution: i32, snap_curve: bool, x: f64) -> Self {
        CurveSelect { start_tick: snapped_tick(vm, resolution, x, vm.is_snap_on && snap_curve), end_tick: None }
    }

    /// Selects from the start to the pointer, within the open part.
    pub fn update(
        &mut self,
        vm: &NotesViewModel,
        resolution: i32,
        part: &UVoicePart,
        descriptor: &UExpressionDescriptor,
        selection: &mut CurveSelection,
        x: f64,
    ) {
        let tick = snapped_tick(vm, resolution, x, vm.is_snap_on);
        if self.end_tick == Some(tick) {
            return;
        }
        self.end_tick = Some(tick);
        let min_tick = tick.min(self.start_tick).max(0);
        let max_tick = tick.max(self.start_tick).min(part.duration);
        if tick == self.start_tick || min_tick >= max_tick {
            selection.clear();
            return;
        }
        let curve = part.curves.iter().find(|c| c.abbr == descriptor.abbr);
        select(selection, descriptor, min_tick, max_tick, curve);
    }
}

/// `CurveTransformState` and its four kinds.
#[derive(Clone, Debug)]
pub struct CurveTransform {
    kind: TransformKind,
    initial: Option<CurveSelection>,
    base_xs: Vec<i32>,
    base_ys: Vec<i32>,
    start_point: (f64, f64),
    center_y: i32,
    pub last_start_tick: i32,
    pub last_end_tick: i32,
    /// What the vertical transforms last wrote into the value tip.
    pub value_tip: Option<String>,
}

impl CurveTransform {
    pub fn new(kind: TransformKind, selection: &CurveSelection, part: &UVoicePart, descriptor: &UExpressionDescriptor, point: (f64, f64)) -> Self {
        let mut transform = CurveTransform {
            kind,
            initial: None,
            base_xs: Vec::new(),
            base_ys: Vec::new(),
            start_point: point,
            center_y: 0,
            last_start_tick: 0,
            last_end_tick: 0,
            value_tip: None,
        };
        transform.center_y = clamp_y(descriptor, descriptor.custom_default_value() as f64);
        if !selection.has_value(Some(&descriptor.abbr)) {
            return transform;
        }
        let curve = part.curves.iter().find(|c| c.abbr == descriptor.abbr);
        transform.base_xs = curve.map(|c| c.xs.clone()).unwrap_or_default();
        transform.base_ys = curve.map(|c| c.ys.clone()).unwrap_or_default();
        transform.last_start_tick = selection.start_point.0;
        transform.last_end_tick = selection.end_point.0;
        let (_, ys) = selection.selected_range(&descriptor.abbr);
        if let (Some(min), Some(max)) = (ys.iter().min(), ys.iter().max()) {
            transform.center_y = (min + max) / 2;
        }
        transform.initial = Some(selection.clone());
        transform
    }

    /// `Update`: the curve with the selection moved or stretched, when it changes.
    pub fn update(
        &mut self,
        vm: &NotesViewModel,
        resolution: i32,
        part: &UVoicePart,
        descriptor: &UExpressionDescriptor,
        height: f64,
        point: (f64, f64),
    ) -> Option<Box<dyn UCommand>> {
        let initial = self.initial.clone().filter(|s| s.has_value(Some(&descriptor.abbr)))?;
        let curve = part.curves.iter().find(|c| c.abbr == descriptor.abbr)?;
        let ctx = Transform { vm, resolution, descriptor, height, start_point: self.start_point, point };
        let (selected_xs, selected_ys) = initial.selected_range(&descriptor.abbr);
        let (start, end) = (initial.start_point, initial.end_point);
        let moved_start = self.transform_x(&ctx, &initial, start.0);
        let moved_end = self.transform_x(&ctx, &initial, end.0);
        let (original_min, original_max) = (start.0.min(end.0), start.0.max(end.0));
        let (moved_min, moved_max) = (moved_start.min(moved_end), moved_start.max(moved_end));
        let points: Vec<(i32, i32)> = selected_xs
            .iter()
            .zip(&selected_ys)
            .map(|(&x, &y)| (self.transform_x(&ctx, &initial, x), self.transform_y(&ctx, y)))
            .collect();
        self.last_start_tick = moved_start;
        self.last_end_tick = moved_end;
        if let Some(tip) = self.value_tip_text(&ctx).filter(|_| !points.is_empty()) {
            self.value_tip = Some(tip);
        }

        let (new_xs, new_ys) = if moved_max < original_min || original_max < moved_min {
            // The selection left its original range: clear that and write the destination,
            // keeping the curve between them.
            let (cleared_xs, cleared_ys) = UCurve::replace_range(&self.base_xs, &self.base_ys, original_min, original_max, [], descriptor);
            UCurve::replace_range(&cleared_xs, &cleared_ys, moved_min, moved_max, points, descriptor)
        } else {
            UCurve::replace_range(&self.base_xs, &self.base_ys, original_min.min(moved_min), original_max.max(moved_max), points, descriptor)
        };
        if new_xs == curve.xs && new_ys == curve.ys {
            return None;
        }
        let old = Some((curve.xs.clone(), curve.ys.clone()));
        Some(Box::new(MergedSetCurveCommand::new(part.id, &descriptor.abbr, old, Some((new_xs, new_ys)), false)))
    }

    fn transform_x(&self, ctx: &Transform, initial: &CurveSelection, x: i32) -> i32 {
        let delta_tick = ctx.tick(ctx.point) - ctx.tick(ctx.start_point);
        match self.kind {
            TransformKind::HorizontalShift => (x + delta_tick).max(0),
            TransformKind::HorizontalStretch => {
                let (a, b) = (initial.start_point.0, initial.end_point.0);
                let (min_tick, max_tick) = (a.min(b), a.max(b));
                let width = max_tick - min_tick;
                if width <= 0 {
                    return x;
                }
                let center = (min_tick + max_tick) as f64 / 2.0;
                let scale = (1.0 + delta_tick as f64 / width as f64).max(0.01);
                ((center + (x as f64 - center) * scale).round() as i32).max(0)
            }
            _ => x,
        }
    }

    /// `UpdateValueTip` of `CurveVerticalShiftState` and `CurveVerticalStretchState`.
    fn value_tip_text(&self, ctx: &Transform) -> Option<String> {
        let delta_y = ctx.value(ctx.point) - ctx.value(ctx.start_point);
        match self.kind {
            TransformKind::VerticalShift => Some(format!("add:{delta_y}")),
            TransformKind::VerticalStretch => {
                let range = (ctx.descriptor.max - ctx.descriptor.min) as f64;
                (range > 0.0).then(|| format!("scale:{:.2}", 1.0 + delta_y as f64 / range))
            }
            _ => None,
        }
    }

    fn transform_y(&self, ctx: &Transform, y: i32) -> i32 {
        let delta_y = ctx.value(ctx.point) - ctx.value(ctx.start_point);
        match self.kind {
            TransformKind::VerticalShift => y + delta_y,
            TransformKind::VerticalStretch => {
                let range = (ctx.descriptor.max - ctx.descriptor.min) as f64;
                if range <= 0.0 {
                    return y;
                }
                let scale = 1.0 + delta_y as f64 / range;
                clamp_y(ctx.descriptor, (self.center_y as f64 + (y - self.center_y) as f64 * scale).round())
            }
            _ => y,
        }
    }
}

struct Transform<'a> {
    vm: &'a NotesViewModel,
    resolution: i32,
    descriptor: &'a UExpressionDescriptor,
    height: f64,
    start_point: (f64, f64),
    point: (f64, f64),
}

impl Transform<'_> {
    fn tick(&self, point: (f64, f64)) -> i32 {
        snapped_tick(self.vm, self.resolution, point.0, self.vm.is_snap_on)
    }

    /// `PointToCurveValue`.
    fn value(&self, point: (f64, f64)) -> i32 {
        let d = self.descriptor;
        if self.height <= 0.0 {
            return clamp_y(d, d.custom_default_value() as f64);
        }
        clamp_y(d, (d.min as f64 + (d.max - d.min) as f64 * (1.0 - point.1 / self.height)).round())
    }
}

fn clamp_y(descriptor: &UExpressionDescriptor, y: f64) -> i32 {
    y.clamp(descriptor.min as f64, descriptor.max as f64).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dyn_descriptor() -> UExpressionDescriptor {
        UExpressionDescriptor::curve("dynamics", "dyn", -240.0, 120.0, 0.0)
    }

    fn view() -> NotesViewModel {
        let mut vm = NotesViewModel::new(0, 0);
        vm.tick_width = 1.0;
        vm.is_snap_on = false;
        vm
    }

    fn part_with_curve(xs: Vec<i32>, ys: Vec<i32>) -> UVoicePart {
        let mut curve = UCurve::new("dyn");
        curve.xs = xs;
        curve.ys = ys;
        UVoicePart { duration: 1920, curves: vec![curve], ..Default::default() }
    }

    #[test]
    fn selecting_keeps_the_points_strictly_inside_with_the_sampled_ends() {
        let descriptor = dyn_descriptor();
        let part = part_with_curve(vec![0, 100, 200, 300], vec![0, 50, 60, 0]);
        let mut selection = CurveSelection::default();

        select(&mut selection, &descriptor, 50, 200, part.curves.first());

        assert_eq!(selection.selected_range("dyn"), (vec![50, 100, 200], vec![25, 50, 60]));
    }

    #[test]
    fn a_drag_selects_within_the_part_and_a_click_clears() {
        let (descriptor, vm) = (dyn_descriptor(), view());
        let part = part_with_curve(vec![], vec![]);
        let mut selection = CurveSelection::default();
        let mut state = CurveSelect::new(&vm, 480, true, 1800.0);

        state.update(&vm, 480, &part, &descriptor, &mut selection, 2500.0);
        assert_eq!((selection.start_point.0, selection.end_point.0), (1800, 1920));

        state.update(&vm, 480, &part, &descriptor, &mut selection, 1800.0);
        assert!(!selection.has_value(None));
    }

    #[test]
    fn shifting_up_by_a_tenth_of_the_height_adds_a_tenth_of_the_range() {
        let (descriptor, vm) = (dyn_descriptor(), view());
        let mut project = openutau_core::format::ustx::create();
        project.parts.push(openutau_core::ustx::UPart::Voice(part_with_curve(vec![0, 100, 200], vec![0, 50, 0])));
        let part = project.parts[0].as_voice().unwrap();
        let mut selection = CurveSelection::default();
        select(&mut selection, &descriptor, 50, 150, part.curves.first());
        let mut transform = CurveTransform::new(TransformKind::VerticalShift, &selection, part, &descriptor, (100.0, 50.0));

        let mut command = transform.update(&vm, 480, part, &descriptor, 100.0, (100.0, 40.0)).unwrap();
        command.execute(&mut project);

        let curve = &project.parts[0].as_voice().unwrap().curves[0];
        assert_eq!(curve.sample(100, 0), 86);
    }
}

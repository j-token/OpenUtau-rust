use serde::{Deserialize, Serialize};

use super::UExpressionDescriptor;
use crate::util::music_math;

pub const CURVE_INTERVAL: i32 = 5;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UCurve {
    pub xs: Vec<i32>,
    pub ys: Vec<i32>,
    pub abbr: String,
    #[serde(skip)]
    pub real_xs: Vec<i32>,
    #[serde(skip)]
    pub real_ys: Vec<i32>,
}

impl UCurve {
    pub fn new(abbr: &str) -> Self {
        UCurve { abbr: abbr.to_string(), ..Default::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.xs.is_empty() || self.ys.iter().all(|&y| y == 0)
    }

    pub fn is_empty_between(&self, x0: i32, x1: i32, default_value: i32) -> bool {
        if self.sample(x0, default_value) != default_value || self.sample(x1, default_value) != default_value {
            return false;
        }
        let start = self.xs.partition_point(|&x| x < x0);
        self.xs[start..]
            .iter()
            .zip(&self.ys[start..])
            .take_while(|(&x, _)| x <= x1)
            .all(|(_, &y)| y == default_value)
    }

    /// Value at `x`; `default_value` applies outside the points (the descriptor's default).
    pub fn sample(&self, x: i32, default_value: i32) -> i32 {
        match self.xs.binary_search(&x) {
            Ok(idx) => self.ys[idx],
            Err(idx) if idx > 0 && idx < self.xs.len() => music_math::linear(
                self.xs[idx - 1] as f64,
                self.xs[idx] as f64,
                self.ys[idx - 1] as f64,
                self.ys[idx] as f64,
                x as f64,
            )
            .round_ties_even() as i32,
            Err(_) => default_value,
        }
    }

    fn insert(&mut self, x: i32, y: i32) {
        match self.xs.binary_search(&x) {
            Ok(idx) => self.ys[idx] = y,
            Err(idx) => {
                self.xs.insert(idx, x);
                self.ys.insert(idx, y);
            }
        }
    }

    fn snap(x: i32) -> i32 {
        ((x as f32 / CURVE_INTERVAL as f32) as f64).round_ties_even() as i32 * CURVE_INTERVAL
    }

    pub fn set(&mut self, x: i32, y: i32, last_x: i32, _last_y: i32, default_value: i32) {
        let x = Self::snap(x);
        let last_x = Self::snap(last_x);
        if x == last_x {
            let left_y = self.sample(x - CURVE_INTERVAL, default_value);
            let right_y = self.sample(x + CURVE_INTERVAL, default_value);
            self.insert(x - CURVE_INTERVAL, left_y);
            self.insert(x, y);
            self.insert(x + CURVE_INTERVAL, right_y);
        } else if x < last_x {
            let left_y = self.sample(x - CURVE_INTERVAL, default_value);
            self.delete_between_exclusive(x, last_x);
            self.insert(x - CURVE_INTERVAL, left_y);
            self.insert(x, y);
        } else {
            let right_y = self.sample(x + CURVE_INTERVAL, default_value);
            self.delete_between_exclusive(last_x, x);
            self.insert(x, y);
            self.insert(x + CURVE_INTERVAL, right_y);
        }
    }

    fn delete_between_exclusive(&mut self, x1: i32, x2: i32) {
        let li = match self.xs.binary_search(&x1) {
            Ok(i) => i + 1,
            Err(i) => i,
        };
        let ri = match self.xs.binary_search(&x2) {
            Ok(i) => i as isize - 1,
            Err(i) => i as isize - 1,
        };
        if ri >= li as isize {
            self.xs.drain(li..=ri as usize);
            self.ys.drain(li..=ri as usize);
        }
    }

    pub fn simplify(&mut self, descriptor: &UExpressionDescriptor) {
        if self.xs.len() < 3 {
            return;
        }
        let first = 0;
        let last = self.xs.len() - 1;
        let mut to_keep = vec![first, last];
        let tolerance = 5f64.min(((descriptor.max - descriptor.min) as f64) * 0.005);
        self.simplify_range(first, last, tolerance, &mut to_keep);
        to_keep.sort_unstable();
        self.xs = to_keep.iter().map(|&i| self.xs[i]).collect();
        self.ys = to_keep.iter().map(|&i| self.ys[i]).collect();
    }

    fn simplify_range(&self, first: usize, last: usize, tolerance: f64, to_keep: &mut Vec<usize>) {
        let mut max_height = 0.0;
        let mut max_height_idx = 0;
        for index in first..last {
            let height = perpendicular_distance(
                self.xs[first], self.ys[first], self.xs[last], self.ys[last], self.xs[index], self.ys[index],
            );
            if height > max_height {
                max_height = height;
                max_height_idx = index;
            }
        }
        if max_height > tolerance && max_height_idx != 0 {
            to_keep.push(max_height_idx);
            self.simplify_range(first, max_height_idx, tolerance, to_keep);
            self.simplify_range(max_height_idx, last, tolerance, to_keep);
        }
    }

    /// A copy of the points with every point in `[clear_min_x, clear_max_x]` removed and `points` inserted.
    /// Anchors are added one interval outside the range so the curve outside keeps its values.
    pub fn replace_range(
        xs: &[i32],
        ys: &[i32],
        clear_min_x: i32,
        clear_max_x: i32,
        points: impl IntoIterator<Item = (i32, i32)>,
        descriptor: &UExpressionDescriptor,
    ) -> (Vec<i32>, Vec<i32>) {
        let base = UCurve { xs: xs.to_vec(), ys: ys.to_vec(), ..Default::default() };
        let default_value = descriptor.default_value as i32;
        let mut new_xs = Vec::with_capacity(xs.len());
        let mut new_ys = Vec::with_capacity(ys.len());
        let mut left_idx: isize = -1;
        let mut right_idx = xs.len();
        for i in 0..xs.len() {
            if clear_min_x <= xs[i] && xs[i] <= clear_max_x {
                continue;
            }
            if xs[i] < clear_min_x {
                left_idx = i as isize;
            } else if right_idx == xs.len() {
                right_idx = i;
            }
            new_xs.push(xs[i]);
            new_ys.push(ys[i]);
        }

        let mut anchors = Vec::new();
        let left_anchor = clear_min_x - CURVE_INTERVAL;
        if left_idx < 0 || xs[left_idx as usize] < left_anchor {
            if left_idx >= 0 && left_idx as usize == xs.len() - 1 {
                anchors.push(xs[left_idx as usize] + 1);
            }
            anchors.push(left_anchor);
        }
        let right_anchor = clear_max_x + CURVE_INTERVAL;
        if right_idx == xs.len() || right_anchor < xs[right_idx] {
            anchors.push(right_anchor);
            if right_idx == 0 && !xs.is_empty() {
                anchors.push(xs[right_idx] - 1);
            }
        }

        for x in anchors {
            insert_sorted(&mut new_xs, &mut new_ys, x, base.sample(x, default_value));
        }
        for (x, y) in points {
            let clamped = (y as f32).clamp(descriptor.min, descriptor.max) as i32;
            insert_sorted(&mut new_xs, &mut new_ys, x, clamped);
        }
        (new_xs, new_ys)
    }

    /// Merges curves of the same expression, keeping points sorted by x.
    pub fn merge_curves<'a>(merging: impl IntoIterator<Item = &'a [UCurve]>) -> Vec<UCurve> {
        let mut merged: Vec<UCurve> = Vec::new();
        for curves in merging {
            for curve in curves {
                match merged.iter_mut().find(|c| c.abbr == curve.abbr) {
                    None => merged.push(curve.clone()),
                    Some(existing) => {
                        let mut zipped: Vec<(i32, i32)> = existing
                            .xs
                            .iter()
                            .copied()
                            .zip(existing.ys.iter().copied())
                            .chain(curve.xs.iter().copied().zip(curve.ys.iter().copied()))
                            .collect();
                        zipped.sort_by_key(|p| p.0);
                        existing.xs = zipped.iter().map(|p| p.0).collect();
                        existing.ys = zipped.iter().map(|p| p.1).collect();
                    }
                }
            }
        }
        merged
    }
}

fn perpendicular_distance(x: i32, y: i32, x1: i32, y1: i32, x2: i32, y2: i32) -> f64 {
    let (x, y, x1, y1, x2, y2) = (x as f64, y as f64, x1 as f64, y1 as f64, x2 as f64, y2 as f64);
    let area = 0.5 * (x1 * (y2 - y) + x2 * (y - y1) + x * (y1 - y2)).abs();
    let bottom = ((x1 - x2).powi(2) + (y1 - y2).powi(2)).sqrt();
    area / bottom * 2.0
}

fn insert_sorted(xs: &mut Vec<i32>, ys: &mut Vec<i32>, x: i32, y: i32) {
    match xs.binary_search(&x) {
        Ok(idx) => ys[idx] = y,
        Err(idx) => {
            xs.insert(idx, x);
            ys.insert(idx, y);
        }
    }
}

/// A selected range of a curve in the expression editor.
#[derive(Clone, Debug, Default)]
pub struct CurveSelection {
    pub abbr: Option<String>,
    pub start_point: (i32, i32),
    pub end_point: (i32, i32),
    xs: Vec<i32>,
    ys: Vec<i32>,
}

impl CurveSelection {
    pub fn has_value(&self, abbr: Option<&str>) -> bool {
        match (&self.abbr, abbr) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(own), Some(other)) => own == other,
        }
    }

    pub fn clear(&mut self) {
        *self = CurveSelection::default();
    }

    pub fn add(&mut self, abbr: &str, start: (i32, i32), end: (i32, i32), xs: &[i32], ys: &[i32]) {
        self.abbr = Some(abbr.to_string());
        self.start_point = start;
        self.end_point = end;
        self.xs.extend_from_slice(xs);
        self.ys.extend_from_slice(ys);
    }

    pub fn whole_curve_and_selection(&self, abbr: &str, curve: Option<&UCurve>) -> (Vec<i32>, Vec<i32>) {
        let mut xs = curve.map(|c| c.xs.clone()).unwrap_or_default();
        let mut ys = curve.map(|c| c.ys.clone()).unwrap_or_default();
        if self.has_value(Some(abbr)) {
            insert_before_greater(&mut xs, &mut ys, self.start_point);
            if self.start_point.0 != self.end_point.0 {
                insert_before_greater(&mut xs, &mut ys, self.end_point);
            }
        }
        (xs, ys)
    }

    pub fn selected_range(&self, abbr: &str) -> (Vec<i32>, Vec<i32>) {
        if !self.has_value(Some(abbr)) {
            return (Vec::new(), Vec::new());
        }
        let mut xs = vec![self.start_point.0];
        let mut ys = vec![self.start_point.1];
        xs.extend_from_slice(&self.xs);
        ys.extend_from_slice(&self.ys);
        xs.push(self.end_point.0);
        ys.push(self.end_point.1);
        (xs, ys)
    }
}

fn insert_before_greater(xs: &mut Vec<i32>, ys: &mut Vec<i32>, point: (i32, i32)) {
    let idx = xs.iter().position(|&x| point.0 < x).unwrap_or(xs.len());
    xs.insert(idx, point.0);
    ys.insert(idx, point.1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_interpolates_between_points_and_defaults_outside() {
        let curve = UCurve { xs: vec![0, 10], ys: vec![0, 100], ..Default::default() };

        assert_eq!(curve.sample(5, 7), 50);
        assert_eq!(curve.sample(-5, 7), 7);
        assert_eq!(curve.sample(20, 7), 7);
    }

    #[test]
    fn set_single_point_adds_neighbours() {
        let mut curve = UCurve::new("dyn");

        curve.set(12, 30, 12, 30, 0);

        assert_eq!(curve.xs, vec![5, 10, 15]);
        assert_eq!(curve.ys, vec![0, 30, 0]);
    }
}

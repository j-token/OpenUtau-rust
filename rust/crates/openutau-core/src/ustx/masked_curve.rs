use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::curve::CURVE_INTERVAL;

pub const MASKED_CURVE_INTERVAL: i32 = CURVE_INTERVAL;

/// Consecutive values of a masked curve, one per grid step from tick `x`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UMaskedRun {
    pub x: i32,
    pub ys: Vec<f32>,
}

impl UMaskedRun {
    pub fn end(&self) -> i32 {
        self.x + (self.ys.len() as i32 - 1) * MASKED_CURVE_INTERVAL
    }
}

/// A curve with no value over some stretches; values are linear within a run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UMaskedCurve {
    pub abbr: String,
    pub runs: Vec<UMaskedRun>,
}

impl UMaskedCurve {
    pub fn new(abbr: &str) -> Self {
        UMaskedCurve { abbr: abbr.to_string(), runs: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.runs.iter().all(|r| r.ys.is_empty())
    }

    pub fn snap(tick: f64) -> i32 {
        (tick / MASKED_CURVE_INTERVAL as f64).round_ties_even() as i32 * MASKED_CURVE_INTERVAL
    }

    pub fn try_sample(&self, tick: f64) -> Option<f32> {
        try_sample_runs(&self.runs, tick)
    }

    pub fn to_steps(&self) -> BTreeMap<i32, f32> {
        let mut steps = BTreeMap::new();
        for run in &self.runs {
            for (i, &y) in run.ys.iter().enumerate() {
                steps.insert(run.x + i as i32 * MASKED_CURVE_INTERVAL, y);
            }
        }
        steps
    }

    pub fn set_steps(&mut self, steps: &BTreeMap<i32, f32>) {
        self.runs.clear();
        let mut current: Option<UMaskedRun> = None;
        for (&x, &y) in steps {
            let continues = current
                .as_ref()
                .is_some_and(|run| x == run.x + run.ys.len() as i32 * MASKED_CURVE_INTERVAL);
            if !continues {
                if let Some(run) = current.take() {
                    self.runs.push(run);
                }
                current = Some(UMaskedRun { x, ys: Vec::new() });
            }
            current.as_mut().unwrap().ys.push(y);
        }
        if let Some(run) = current {
            self.runs.push(run);
        }
    }

    pub fn set(&mut self, x0: i32, y0: f32, x1: i32, y1: f32) {
        let (mut x0, mut y0, mut x1, mut y1) = (Self::snap(x0 as f64), y0, Self::snap(x1 as f64), y1);
        if x1 < x0 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
        }
        let mut steps = self.to_steps();
        let mut x = x0;
        while x <= x1 {
            let y = if x1 == x0 { y1 } else { y0 + (y1 - y0) * (x - x0) as f32 / (x1 - x0) as f32 };
            steps.insert(x, y);
            x += MASKED_CURVE_INTERVAL;
        }
        self.set_steps(&steps);
    }

    pub fn set_values(&mut self, values: impl IntoIterator<Item = (i32, f32)>) {
        let mut steps = self.to_steps();
        for (x, y) in values {
            steps.insert(Self::snap(x as f64), y);
        }
        self.set_steps(&steps);
    }

    pub fn clear(&mut self, x0: i32, x1: i32) {
        let (a, b) = (Self::snap(x0 as f64), Self::snap(x1 as f64));
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        let mut steps = self.to_steps();
        steps.retain(|&x, _| x < lo || x > hi);
        self.set_steps(&steps);
    }
}

pub fn try_sample_runs(runs: &[UMaskedRun], tick: f64) -> Option<f32> {
    let found = runs.partition_point(|r| r.x as f64 <= tick).checked_sub(1)?;
    let run = &runs[found];
    if run.ys.is_empty() || tick > run.end() as f64 {
        return None;
    }
    let position = (tick - run.x as f64) / MASKED_CURVE_INTERVAL as f64;
    let i = (position.floor() as usize).min(run.ys.len() - 1);
    Some(if i == run.ys.len() - 1 {
        run.ys[i]
    } else {
        (run.ys[i] as f64 + (position - i as f64) * (run.ys[i + 1] - run.ys[i]) as f64) as f32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_then_clear_splits_run() {
        let mut curve = UMaskedCurve::new("pito");

        curve.set(0, 0.0, 20, 4.0);
        curve.clear(10, 10);

        assert_eq!(curve.runs.len(), 2);
        assert_eq!(curve.try_sample(2.5), Some(0.5));
        assert_eq!(curve.try_sample(10.0), None);
    }
}

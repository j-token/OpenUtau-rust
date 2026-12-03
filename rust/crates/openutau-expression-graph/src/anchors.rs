use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorInterpolation {
    Step,
    Linear,
    Cubic,
}

/// The anchors of one expression with distinct ticks (the last phoneme wins) and their cubic slopes.
#[derive(Debug)]
struct Series {
    xs: Vec<i32>,
    ys: Vec<f32>,
    slopes: Vec<f64>,
}

/// Per-phoneme expression values anchored at each phoneme's position, and read between phonemes
/// by step, linear or cubic interpolation. Every mode passes exactly through the anchor values.
#[derive(Debug, Default)]
pub struct PhonemeAnchors {
    /// Part-relative phoneme positions, in phoneme order.
    pub ticks: Vec<i32>,
    values: HashMap<String, Vec<f32>>,
    series: HashMap<String, OnceLock<Series>>,
}

impl PhonemeAnchors {
    pub fn new(ticks: Vec<i32>, values: HashMap<String, Vec<f32>>) -> Self {
        let series = values.keys().map(|abbr| (abbr.clone(), OnceLock::new())).collect();
        PhonemeAnchors { ticks, values, series }
    }

    pub fn has(&self, abbr: &str) -> bool {
        self.values.contains_key(abbr)
    }

    /// The value of phoneme `index`, exactly as the snapshot resolved it.
    pub fn at(&self, abbr: Option<&str>, index: usize) -> f32 {
        abbr.and_then(|abbr| self.values.get(abbr)).map_or(0.0, |ys| ys[index])
    }

    /// The value at a part-relative tick, held flat before the first and after the last phoneme.
    pub fn sample(&self, abbr: Option<&str>, tick: i32, mode: AnchorInterpolation) -> f32 {
        let Some(abbr) = abbr.filter(|abbr| self.values.contains_key(*abbr)) else {
            return 0.0;
        };
        if self.ticks.is_empty() {
            return 0.0;
        }
        let Series { xs, ys, slopes } = self.series(abbr);
        let last = xs.len() - 1;
        if tick <= xs[0] {
            return ys[0];
        }
        if tick >= xs[last] {
            return ys[last];
        }
        let k = match xs.binary_search(&tick) {
            Ok(found) => return ys[found],
            Err(insert_at) => insert_at - 1,
        };
        match mode {
            AnchorInterpolation::Linear => {
                (ys[k] as f64 + (tick - xs[k]) as f64 * (ys[k + 1] - ys[k]) as f64 / (xs[k + 1] - xs[k]) as f64) as f32
            }
            AnchorInterpolation::Cubic => {
                let h = (xs[k + 1] - xs[k]) as f64;
                let t = (tick - xs[k]) as f64 / h;
                let t2 = t * t;
                let t3 = t2 * t;
                ((2.0 * t3 - 3.0 * t2 + 1.0) * ys[k] as f64
                    + (t3 - 2.0 * t2 + t) * h * slopes[k]
                    + (-2.0 * t3 + 3.0 * t2) * ys[k + 1] as f64
                    + (t3 - t2) * h * slopes[k + 1]) as f32
            }
            AnchorInterpolation::Step => ys[k],
        }
    }

    fn series(&self, abbr: &str) -> &Series {
        self.series[abbr].get_or_init(|| {
            let all = &self.values[abbr];
            let mut xs: Vec<i32> = Vec::new();
            let mut ys: Vec<f32> = Vec::new();
            for (&tick, &value) in self.ticks.iter().zip(all) {
                if xs.last() == Some(&tick) {
                    *ys.last_mut().unwrap() = value;
                } else {
                    xs.push(tick);
                    ys.push(value);
                }
            }
            let slopes = monotone_slopes(&xs, &ys);
            Series { xs, ys, slopes }
        })
    }
}

/// Fritsch–Carlson slopes: the cubic never overshoots between two anchors.
fn monotone_slopes(xs: &[i32], ys: &[f32]) -> Vec<f64> {
    let n = xs.len();
    let mut m = vec![0.0; n];
    if n < 2 {
        return m;
    }
    let d: Vec<f64> = (0..n - 1).map(|k| (ys[k + 1] - ys[k]) as f64 / (xs[k + 1] - xs[k]) as f64).collect();
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for k in 1..n - 1 {
        m[k] = if d[k - 1] * d[k] <= 0.0 { 0.0 } else { (d[k - 1] + d[k]) / 2.0 };
    }
    for k in 0..n - 1 {
        if d[k] == 0.0 {
            m[k] = 0.0;
            m[k + 1] = 0.0;
            continue;
        }
        let a = m[k] / d[k];
        let b = m[k + 1] / d[k];
        let s = a * a + b * b;
        if s > 9.0 {
            let t = 3.0 / s.sqrt();
            m[k] = t * a * d[k];
            m[k + 1] = t * b * d[k];
        }
    }
    m
}

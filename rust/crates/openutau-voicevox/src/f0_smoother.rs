//! `ThirdParty.F0Smoother`: SimpleEnunu's f0_smoother.py (Copyright (c) 2022 oatsu), as modified
//! for OpenUtau. Only the smoothing VOICEVOX uses is ported.

use std::f64::consts::PI;

const SMOOTHEN_WIDTH: i32 = 6;
const DETECT_THRESHOLD: f64 = 0.6;
const IGNORE_THRESHOLD: f64 = 0.01;

pub struct F0Smoother {
    pub smoothen_width_list: Vec<i32>,
    pub detect_threshold_list: Vec<f64>,
    pub ignore_threshold_list: Vec<f64>,
}

impl F0Smoother {
    pub fn new(f0_list: &[f64]) -> Self {
        Self {
            smoothen_width_list: vec![SMOOTHEN_WIDTH; f0_list.len()],
            detect_threshold_list: vec![DETECT_THRESHOLD; f0_list.len()],
            ignore_threshold_list: vec![IGNORE_THRESHOLD; f0_list.len()],
        }
    }

    /// Eases f0 jumps into their surroundings. Fails where C# throws, when a width list is
    /// shorter than `f0_list`.
    pub fn get_smoothened_f0_list(&self, f0_list: &[f64]) -> anyhow::Result<Vec<f64>> {
        let mut f0 = f0_list.to_vec();
        let rapid_indices = self.rapid_f0_change_indices(&f0)?;
        let widths = self.adjusted_widths(&f0, &rapid_indices)?;
        let targets = target_f0_list(&f0, &rapid_indices, &widths);

        for ((&index, &width), &target) in rapid_indices.iter().zip(&widths).zip(&targets) {
            if width <= 0 {
                continue;
            }
            for i in 0..width {
                let ratio_original = (PI * ((width - i) as f64 / (2.0 * width as f64 + 1.0))).cos();
                let ratio_target = 1.0 - ratio_original;
                let left = index - i;
                let right = index + i + 1;
                if left >= 0 && (left as usize) < f0.len() {
                    f0[left as usize] = ratio_target * target + ratio_original * f0[left as usize];
                }
                if right >= 0 && (right as usize) < f0.len() {
                    f0[right as usize] = ratio_target * target + ratio_original * f0[right as usize];
                }
            }
        }
        Ok(f0)
    }

    fn rapid_f0_change_indices(&self, f0: &[f64]) -> anyhow::Result<Vec<i32>> {
        let mut indices = Vec::new();
        for i in 1..f0.len().saturating_sub(2) {
            if f0[i - 1] == 0.0 || f0[i] == 0.0 || f0[i + 1] == 0.0 || f0[i + 2] == 0.0 {
                continue;
            }
            let delta1 = f0[i + 1] - f0[i];
            let delta3 = f0[i + 2] - f0[i - 1];
            if delta3 == 0.0 {
                continue;
            }
            let ignore = *self.ignore_threshold_list.get(i).ok_or_else(|| out_of_range("GetRapidF0ChangeIndices"))?;
            if delta1.abs() < ignore {
                continue;
            }
            let detect = *self.detect_threshold_list.get(i).ok_or_else(|| out_of_range("GetRapidF0ChangeIndices"))?;
            if delta1 / delta3 > detect {
                indices.push(i as i32);
            }
        }
        Ok(indices)
    }

    fn adjusted_widths(&self, f0: &[f64], rapid_indices: &[i32]) -> anyhow::Result<Vec<i32>> {
        let len = f0.len() as i32;
        let mut widths = Vec::with_capacity(rapid_indices.len());
        for &index in rapid_indices {
            let mut width = *self.smoothen_width_list.get(index as usize).ok_or_else(|| out_of_range("GetAdjustedWidths"))?;
            while index - width < 0 || index + width + 1 > len {
                width -= 1;
            }
            let window_has_zero = |width: i32| {
                let start = (index - width).max(0) as usize;
                f0.iter().skip(start).take((width * 2 + 2).max(0) as usize).any(|&v| v == 0.0)
            };
            while width > 0 && window_has_zero(width) {
                width -= 1;
            }
            widths.push(width);
        }
        Ok(widths)
    }
}

fn out_of_range(method: &str) -> anyhow::Error {
    let error = anyhow::anyhow!("Index was out of range.");
    log::error!("Error in {method}.:{error}");
    error
}

fn target_f0_list(f0: &[f64], rapid_indices: &[i32], widths: &[i32]) -> Vec<f64> {
    rapid_indices
        .iter()
        .zip(widths)
        .map(|(&index, &width)| {
            let left = (index - width).max(0) as usize;
            let right = ((index + width + 1) as usize).min(f0.len() - 1);
            (f0[left] + f0[right]) / 2.0
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_f0_is_unchanged() {
        let f0 = vec![220.0; 20];

        let smoothed = F0Smoother::new(&f0).get_smoothened_f0_list(&f0).unwrap();

        assert_eq!(smoothed, f0);
    }

    #[test]
    fn a_step_is_eased_symmetrically_around_the_jump() {
        let f0: Vec<f64> = (0..20).map(|i| if i < 10 { 200.0 } else { 300.0 }).collect();

        let smoothed = F0Smoother::new(&f0).get_smoothened_f0_list(&f0).unwrap();

        assert!((smoothed[9] - 250.0).abs() < 25.0 && smoothed[9] > 200.0, "{smoothed:?}");
        assert!(smoothed[10] < 300.0);
        assert!((smoothed[9] - 250.0 + smoothed[10] - 250.0).abs() < 1e-9);
        assert_eq!(smoothed[0], 200.0);
        assert_eq!(smoothed[19], 300.0);
    }

    #[test]
    fn widths_shrink_before_unvoiced_frames() {
        let mut f0: Vec<f64> = (0..20).map(|i| if i < 10 { 200.0 } else { 300.0 }).collect();
        f0[6] = 0.0;
        let smoother = F0Smoother::new(&f0);

        let widths = smoother.adjusted_widths(&f0, &[9]).unwrap();

        assert_eq!(widths, vec![2]);
    }

    #[test]
    fn short_width_list_fails_like_an_index_error() {
        let f0: Vec<f64> = (0..20).map(|i| if i < 10 { 200.0 } else { 300.0 }).collect();
        let mut smoother = F0Smoother::new(&f0);
        smoother.smoothen_width_list.truncate(3);

        assert!(smoother.get_smoothened_f0_list(&f0).is_err());
    }
}

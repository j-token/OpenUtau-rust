//! WORLD's FFT plans (fft.cpp) with FFTW conventions: the forward real transform returns bins
//! `0..=n/2`, the backward real transform is unnormalized, and the complex transforms conjugate
//! their input. WORLD computes them with Ooura's split-radix FFT; these run on realfft/rustfft,
//! which agree with it to rounding (see the tests) and are several times faster.

use std::sync::{Arc, Mutex, OnceLock};

use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use rustfft::num_complex::Complex64;
use rustfft::{Fft, FftPlanner};

pub type Complex = [f64; 2];

fn real_planner() -> &'static Mutex<RealFftPlanner<f64>> {
    static PLANNER: OnceLock<Mutex<RealFftPlanner<f64>>> = OnceLock::new();
    PLANNER.get_or_init(|| Mutex::new(RealFftPlanner::new()))
}

fn complex_planner() -> &'static Mutex<FftPlanner<f64>> {
    static PLANNER: OnceLock<Mutex<FftPlanner<f64>>> = OnceLock::new();
    PLANNER.get_or_init(|| Mutex::new(FftPlanner::new()))
}

/// Real transforms of one size: `fft_plan_dft_r2c_1d` and `fft_plan_dft_c2r_1d` share their
/// tables, so one plan does both directions.
pub struct RealFft {
    n: usize,
    forward: Arc<dyn RealToComplex<f64>>,
    inverse: Arc<dyn ComplexToReal<f64>>,
    samples: Vec<f64>,
    bins: Vec<Complex64>,
    scratch: Vec<Complex64>,
}

impl RealFft {
    pub fn new(n: usize) -> Self {
        let (forward, inverse) = {
            let mut planner = real_planner().lock().unwrap();
            (planner.plan_fft_forward(n), planner.plan_fft_inverse(n))
        };
        let scratch_len = forward.get_scratch_len().max(inverse.get_scratch_len());
        Self {
            n,
            forward,
            inverse,
            samples: vec![0.0; n],
            bins: vec![Complex64::default(); n / 2 + 1],
            scratch: vec![Complex64::default(); scratch_len],
        }
    }

    pub fn size(&self) -> usize {
        self.n
    }

    /// Reads `n` samples of `x` and writes bins `0..=n/2` of `spectrum`.
    pub fn forward(&mut self, x: &[f64], spectrum: &mut [Complex]) {
        self.samples.copy_from_slice(&x[..self.n]);
        self.forward
            .process_with_scratch(&mut self.samples, &mut self.bins, &mut self.scratch)
            .expect("buffers sized for the plan");
        for (out, bin) in spectrum.iter_mut().zip(&self.bins) {
            *out = [bin.re, bin.im];
        }
    }

    /// Reads bins `0..=n/2` of `spectrum` and writes `n` samples of `y`, unnormalized. The
    /// imaginary parts of the first and last bin are ignored, as Ooura's packing drops them.
    pub fn backward(&mut self, spectrum: &[Complex], y: &mut [f64]) {
        for (bin, &[re, im]) in self.bins.iter_mut().zip(spectrum) {
            *bin = Complex64::new(re, im);
        }
        let last = self.n / 2;
        self.bins[0].im = 0.0;
        self.bins[last].im = 0.0;
        self.inverse
            .process_with_scratch(&mut self.bins, &mut self.samples, &mut self.scratch)
            .expect("buffers sized for the plan");
        y[..self.n].copy_from_slice(&self.samples);
    }
}

/// `fft_plan_dft_1d`: a complex transform of `n` points in either direction.
pub struct ComplexFft {
    n: usize,
    plan: Arc<dyn Fft<f64>>,
    buffer: Vec<Complex64>,
    scratch: Vec<Complex64>,
}

impl ComplexFft {
    pub fn new(n: usize, forward: bool) -> Self {
        let plan = {
            let mut planner = complex_planner().lock().unwrap();
            if forward {
                planner.plan_fft_forward(n)
            } else {
                planner.plan_fft_inverse(n)
            }
        };
        let scratch = vec![Complex64::default(); plan.get_inplace_scratch_len()];
        Self { n, plan, buffer: vec![Complex64::default(); n], scratch }
    }

    pub fn execute(&mut self, x: &[Complex], y: &mut [Complex]) {
        for (value, &[re, im]) in self.buffer.iter_mut().zip(&x[..self.n]) {
            *value = Complex64::new(re, -im);
        }
        self.plan.process_with_scratch(&mut self.buffer, &mut self.scratch);
        for (out, value) in y.iter_mut().zip(&self.buffer) {
            *out = [value.re, value.im];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fft_ooura;
    use super::*;

    fn signal(n: usize, seed: f64) -> Vec<f64> {
        (0..n).map(|i| ((i as f64 * 0.37 + seed).sin() * 3.0 + (i as f64 * 1.91).cos()) * (1.0 + i as f64 / n as f64)).collect()
    }

    fn max_relative_error(actual: &[f64], expected: &[f64]) -> f64 {
        let scale = expected.iter().fold(0f64, |m, v| m.max(v.abs()));
        actual.iter().zip(expected).map(|(a, e)| (a - e).abs() / scale).fold(0.0, f64::max)
    }

    fn flatten(spectrum: &[Complex]) -> Vec<f64> {
        spectrum.iter().flatten().copied().collect()
    }

    #[test]
    fn real_transforms_match_worlds_ooura_fft() {
        for n in [8, 64, 1024, 2048, 4096] {
            let x = signal(n, 0.5);
            let (mut expected, mut actual) = (vec![[0.0; 2]; n / 2 + 1], vec![[0.0; 2]; n / 2 + 1]);
            fft_ooura::RealFft::new(n).forward(&x, &mut expected);
            RealFft::new(n).forward(&x, &mut actual);
            assert!(max_relative_error(&flatten(&actual), &flatten(&expected)) < 1e-13, "forward {n}");

            let (mut expected_y, mut actual_y) = (vec![0.0; n], vec![0.0; n]);
            fft_ooura::RealFft::new(n).backward(&expected, &mut expected_y);
            RealFft::new(n).backward(&expected, &mut actual_y);
            assert!(max_relative_error(&actual_y, &expected_y) < 1e-13, "backward {n}");
        }
    }

    #[test]
    fn complex_transforms_match_worlds_ooura_fft() {
        for n in [8, 64, 2048] {
            let (re, im) = (signal(n, 0.1), signal(n, 2.3));
            let x: Vec<Complex> = re.iter().zip(&im).map(|(&r, &i)| [r, i]).collect();
            for forward in [true, false] {
                let (mut expected, mut actual) = (vec![[0.0; 2]; n], vec![[0.0; 2]; n]);
                fft_ooura::ComplexFft::new(n, forward).execute(&x, &mut expected);
                ComplexFft::new(n, forward).execute(&x, &mut actual);
                assert!(max_relative_error(&flatten(&actual), &flatten(&expected)) < 1e-13, "n {n} forward {forward}");
            }
        }
    }
}

//! WORLD's FFT wrapper (fft.cpp): FFTW-like plans on top of Ooura's split-radix FFT.
//!
//! The plans keep WORLD's conventions: the forward real transform returns the conjugate of
//! Ooura's output in bins `0..=n/2`, the backward real transform is unnormalized (FFTW
//! semantics), and the complex transforms conjugate their output.

use super::ooura::{cftbsub, cftfsub, rftbsub, rftfsub};

pub type Complex = [f64; 2];

/// Real transforms of one size: `fft_plan_dft_r2c_1d` and `fft_plan_dft_c2r_1d` share their
/// tables, so one plan does both directions.
pub struct RealFft {
    n: usize,
    input: Vec<f64>,
    ip: Vec<i32>,
    w: Vec<f64>,
}

impl RealFft {
    pub fn new(n: usize) -> Self {
        let mut ip = vec![0i32; n.max(2)];
        let mut w = vec![0.0; (n * 5 / 4).max(1)];
        let quarter = n >> 2;
        makewt(quarter as isize, &mut ip, &mut w);
        makect(quarter as isize, &mut ip, &mut w[quarter..]);
        Self {
            n,
            input: vec![0.0; n],
            ip,
            w,
        }
    }

    pub fn size(&self) -> usize {
        self.n
    }

    /// Reads `n` samples of `x` and writes bins `0..=n/2` of `spectrum`.
    pub fn forward(&mut self, x: &[f64], spectrum: &mut [Complex]) {
        let n = self.n;
        self.input.copy_from_slice(&x[..n]);
        rdft(n as isize, 1, &mut self.input, &self.ip, &self.w);
        spectrum[0] = [self.input[0], 0.0];
        for i in 1..n / 2 {
            spectrum[i] = [self.input[i * 2], -self.input[i * 2 + 1]];
        }
        spectrum[n / 2] = [self.input[1], 0.0];
    }

    /// Reads bins `0..=n/2` of `spectrum` and writes `n` samples of `y`, unnormalized.
    pub fn backward(&mut self, spectrum: &[Complex], y: &mut [f64]) {
        let n = self.n;
        self.input[0] = spectrum[0][0];
        self.input[1] = spectrum[n / 2][0];
        for i in 1..n / 2 {
            self.input[i * 2] = spectrum[i][0];
            self.input[i * 2 + 1] = -spectrum[i][1];
        }
        rdft(n as isize, -1, &mut self.input, &self.ip, &self.w);
        for i in 0..n {
            y[i] = self.input[i] * 2.0;
        }
    }
}

/// `fft_plan_dft_1d`: a complex transform of `n` points in either direction.
pub struct ComplexFft {
    n: usize,
    forward: bool,
    input: Vec<f64>,
    ip: Vec<i32>,
    w: Vec<f64>,
}

impl ComplexFft {
    pub fn new(n: usize, forward: bool) -> Self {
        let mut ip = vec![0i32; n.max(2)];
        let mut w = vec![0.0; (n * 5 / 4).max(1)];
        makewt((n >> 1) as isize, &mut ip, &mut w);
        Self {
            n,
            forward,
            input: vec![0.0; n * 2],
            ip,
            w,
        }
    }

    pub fn execute(&mut self, x: &[Complex], y: &mut [Complex]) {
        let n = self.n;
        for i in 0..n {
            self.input[i * 2] = x[i][0];
            self.input[i * 2 + 1] = x[i][1];
        }
        let isgn = if self.forward { 1 } else { -1 };
        cdft((n * 2) as isize, isgn, &mut self.input, &self.ip, &self.w);
        for i in 0..n {
            y[i] = [self.input[i * 2], -self.input[i * 2 + 1]];
        }
    }
}

fn cdft(n: isize, isgn: i32, a: &mut [f64], ip: &[i32], w: &[f64]) {
    let nw = ip[0] as isize;
    if isgn >= 0 {
        cftfsub(n, a, ip, nw, w);
    } else {
        cftbsub(n, a, ip, nw, w);
    }
}

fn rdft(n: isize, isgn: i32, a: &mut [f64], ip: &[i32], w: &[f64]) {
    let nw = ip[0] as isize;
    let nc = ip[1] as isize;
    if isgn >= 0 {
        if n > 4 {
            cftfsub(n, a, ip, nw, w);
            rftfsub(n, a, nc, &w[nw as usize..]);
        } else if n == 4 {
            cftfsub(n, a, ip, nw, w);
        }
        let xi = a[0] - a[1];
        a[0] += a[1];
        a[1] = xi;
    } else {
        a[1] = 0.5 * (a[0] - a[1]);
        a[0] -= a[1];
        if n > 4 {
            rftbsub(n, a, nc, &w[nw as usize..]);
            cftbsub(n, a, ip, nw, w);
        } else if n == 4 {
            cftbsub(n, a, ip, nw, w);
        }
    }
}

fn makewt(nw: isize, ip: &mut [i32], w: &mut [f64]) {
    ip[0] = nw as i32;
    ip[1] = 1;
    if nw <= 2 {
        return;
    }
    let mut nwh = (nw >> 1) as usize;
    let delta = 1.0f64.atan() / nwh as f64;
    let wn4r = (delta * nwh as f64).cos();
    w[0] = 1.0;
    w[1] = wn4r;
    if nwh == 4 {
        w[2] = (delta * 2.0).cos();
        w[3] = (delta * 2.0).sin();
    } else if nwh > 4 {
        makeipt(nw as usize, ip);
        w[2] = 0.5 / (delta * 2.0).cos();
        w[3] = 0.5 / (delta * 6.0).cos();
        for j in (4..nwh).step_by(4) {
            let jf = j as f64;
            w[j] = (delta * jf).cos();
            w[j + 1] = (delta * jf).sin();
            w[j + 2] = (3.0 * delta * jf).cos();
            w[j + 3] = -(3.0 * delta * jf).sin();
        }
    }
    let mut nw0 = 0usize;
    while nwh > 2 {
        let nw1 = nw0 + nwh;
        nwh >>= 1;
        w[nw1] = 1.0;
        w[nw1 + 1] = wn4r;
        if nwh == 4 {
            let wk1r = w[nw0 + 4];
            let wk1i = w[nw0 + 5];
            w[nw1 + 2] = wk1r;
            w[nw1 + 3] = wk1i;
        } else if nwh > 4 {
            let wk1r = w[nw0 + 4];
            let wk3r = w[nw0 + 6];
            w[nw1 + 2] = 0.5 / wk1r;
            w[nw1 + 3] = 0.5 / wk3r;
            for j in (4..nwh).step_by(4) {
                let wk1r = w[nw0 + 2 * j];
                let wk1i = w[nw0 + 2 * j + 1];
                let wk3r = w[nw0 + 2 * j + 2];
                let wk3i = w[nw0 + 2 * j + 3];
                w[nw1 + j] = wk1r;
                w[nw1 + j + 1] = wk1i;
                w[nw1 + j + 2] = wk3r;
                w[nw1 + j + 3] = wk3i;
            }
        }
        nw0 = nw1;
    }
}

fn makeipt(nw: usize, ip: &mut [i32]) {
    ip[2] = 0;
    ip[3] = 16;
    let mut m = 2usize;
    let mut l = nw;
    while l > 32 {
        let m2 = m << 1;
        let q = (m2 << 3) as i32;
        for j in m..m2 {
            let p = ip[j] << 2;
            ip[m + j] = p;
            ip[m2 + j] = p + q;
        }
        m = m2;
        l >>= 2;
    }
}

fn makect(nc: isize, ip: &mut [i32], c: &mut [f64]) {
    ip[1] = nc as i32;
    if nc <= 1 {
        return;
    }
    let nc = nc as usize;
    let nch = nc >> 1;
    let delta = 1.0f64.atan() / nch as f64;
    c[0] = (delta * nch as f64).cos();
    c[nch] = 0.5 * c[0];
    for j in 1..nch {
        c[j] = 0.5 * (delta * j as f64).cos();
        c[nc - j] = 0.5 * (delta * j as f64).sin();
    }
}

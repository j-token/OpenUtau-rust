//! ttk592/spline (5894beaf, with OpenUtau's `spline.patch`), the part worldline uses: a classic
//! C² cubic spline with natural boundaries (`tk::spline(x, y)` with default arguments).

pub struct CubicSpline {
    x: Vec<f64>,
    y: Vec<f64>,
    b: Vec<f64>,
    c: Vec<f64>,
    d: Vec<f64>,
    c0: f64,
}

impl CubicSpline {
    /// `x` must be strictly increasing.
    pub fn new(x: &[f64], y: &[f64]) -> Self {
        let n = x.len();
        let c = solve_tridiagonal(x, y);

        let mut d = vec![0.0; n];
        let mut b = vec![0.0; n];
        for i in 0..n - 1 {
            d[i] = 1.0 / 3.0 * (c[i + 1] - c[i]) / (x[i + 1] - x[i]);
            b[i] = (y[i + 1] - y[i]) / (x[i + 1] - x[i])
                - 1.0 / 3.0 * (2.0 * c[i] + c[i + 1]) * (x[i + 1] - x[i]);
        }
        let h = x[n - 1] - x[n - 2];
        d[n - 1] = 0.0;
        b[n - 1] = 3.0 * d[n - 2] * h * h + 2.0 * c[n - 2] * h + b[n - 2];
        let c0 = c[0];
        Self {
            x: x.to_vec(),
            y: y.to_vec(),
            b,
            c,
            d,
            c0,
        }
    }

    pub fn eval(&self, x: f64) -> f64 {
        let n = self.x.len();
        let upper = self.x.partition_point(|&v| v <= x);
        let idx = upper.saturating_sub(1);
        let h = x - self.x[idx];
        if x < self.x[0] {
            (self.c0 * h + self.b[0]) * h + self.y[0]
        } else if x > self.x[n - 1] {
            (self.c[n - 1] * h + self.b[n - 1]) * h + self.y[n - 1]
        } else {
            ((self.d[idx] * h + self.c[idx]) * h + self.b[idx]) * h + self.y[idx]
        }
    }
}

/// `band_matrix::lu_solve` of the natural spline system, with one upper and one lower band,
/// in the same operation order.
fn solve_tridiagonal(x: &[f64], y: &[f64]) -> Vec<f64> {
    let n = x.len();
    let mut lower = vec![0.0; n];
    let mut diag = vec![0.0; n];
    let mut upper = vec![0.0; n];
    let mut saved_diag = vec![0.0; n];
    let mut rhs = vec![0.0; n];
    for i in 1..n - 1 {
        lower[i] = 1.0 / 3.0 * (x[i] - x[i - 1]);
        diag[i] = 2.0 / 3.0 * (x[i + 1] - x[i - 1]);
        upper[i] = 1.0 / 3.0 * (x[i + 1] - x[i]);
        rhs[i] = (y[i + 1] - y[i]) / (x[i + 1] - x[i]) - (y[i] - y[i - 1]) / (x[i] - x[i - 1]);
    }
    diag[0] = 2.0;
    upper[0] = 0.0;
    rhs[0] = 0.0;
    diag[n - 1] = 2.0;
    lower[n - 1] = 0.0;
    rhs[n - 1] = 0.0;

    for i in 0..n {
        saved_diag[i] = 1.0 / diag[i];
        if i > 0 {
            lower[i] *= saved_diag[i];
        }
        diag[i] *= saved_diag[i];
        if i + 1 < n {
            upper[i] *= saved_diag[i];
        }
        diag[i] = 1.0;
    }
    for k in 0..n {
        if k + 1 < n {
            let i = k + 1;
            let factor = -lower[i] / diag[k];
            lower[i] = -factor;
            diag[i] += factor * upper[k];
        }
    }

    let mut z = vec![0.0; n];
    for i in 0..n {
        let sum = if i > 0 { lower[i] * z[i - 1] } else { 0.0 };
        z[i] = rhs[i] * saved_diag[i] - sum;
    }
    let mut c = vec![0.0; n];
    for i in (0..n).rev() {
        let sum = if i + 1 < n { upper[i] * c[i + 1] } else { 0.0 };
        c[i] = (z[i] - sum) / diag[i];
    }
    c
}

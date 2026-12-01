//! WORLD's matlabfunctions.cpp.

/// MATLAB's `round` as WORLD implements it: half away from zero, truncated to `int`.
pub fn matlab_round(x: f64) -> i32 {
    if x > 0.0 {
        (x + 0.5) as i32
    } else {
        (x - 0.5) as i32
    }
}

pub fn fftshift(x: &[f64], y: &mut [f64]) {
    let half = x.len() / 2;
    for i in 0..half {
        y[i] = x[i + half];
        y[i + half] = x[i];
    }
}

/// `histc` as used by `interp1`: `index[i]` is the 1-based bin of `edges[i]` in `x`.
fn histc(x: &[f64], edges: &[f64], index: &mut [usize]) {
    let x_length = x.len();
    let edges_length = edges.len();
    let mut count = 1usize;
    let mut i = 0usize;
    while i < edges_length {
        index[i] = 1;
        if edges[i] >= x[0] {
            break;
        }
        i += 1;
    }
    // `index[i--] = count++` retries the same edge against the next bin, so `i` can step
    // back to -1 before the loop increment brings it to 0 again.
    let edges_length = edges_length as isize;
    let mut i = i as isize;
    while i < edges_length {
        index[i as usize] = count;
        if edges[i as usize] >= x[count] {
            count += 1;
            i -= 1;
        }
        if count == x_length {
            break;
        }
        i += 1;
    }
    count -= 1;
    i += 1;
    while i < edges_length {
        index[i as usize] = count;
        i += 1;
    }
}

/// Linear interpolation of `(x, y)` at `xi`. `index` is scratch space, resized as needed.
pub fn interp1(x: &[f64], y: &[f64], xi: &[f64], yi: &mut [f64], index: &mut Vec<usize>) {
    index.clear();
    index.resize(xi.len(), 0);
    histc(x, xi, index);
    for i in 0..xi.len() {
        let k = index[i];
        let h = x[k] - x[k - 1];
        let s = (xi[i] - x[k - 1]) / h;
        yi[i] = y[k - 1] + s * (y[k] - y[k - 1]);
    }
}

/// `interp1Q`: interpolation on the uniform grid `x + shift * k` of `y`.
pub fn interp1q(x: f64, shift: f64, y: &[f64], xi: &[f64], yi: &mut [f64]) {
    let x_length = y.len();
    let delta_y = |k: usize| {
        if k + 1 < x_length {
            y[k + 1] - y[k]
        } else {
            0.0
        }
    };
    for i in 0..xi.len() {
        let base = ((xi[i] - x) / shift) as i32;
        let fraction = (xi[i] - x) / shift - base as f64;
        let base = base as usize;
        yi[i] = y[base] + delta_y(base) * fraction;
    }
}

fn filter_for_decimate(x: &[f64], r: i32, y: &mut [f64]) {
    let (a, b): ([f64; 3], [f64; 2]) = match r {
        11 => (
            [2.450743295230728, -2.06794904601978, 0.59574774438332101],
            [0.0026822508007163792, 0.0080467524021491377],
        ),
        12 => (
            [2.4981398605924205, -2.1368928194784025, 0.62187513816221485],
            [0.0021097275904709001, 0.0063291827714127002],
        ),
        10 => (
            [2.3936475118069387, -1.9873904075111861, 0.5658879979027055],
            [0.0034818622251927556, 0.010445586675578267],
        ),
        9 => (
            [2.3236003491759578, -1.8921545617463598, 0.53148928133729068],
            [0.0046331164041389372, 0.013899349212416812],
        ),
        8 => (
            [2.2357462340187593, -1.7780899984041358, 0.49152555365968692],
            [0.0063522763407111993, 0.019056829022133598],
        ),
        7 => (
            [2.1225239019534703, -1.6395144861046302, 0.44469707800587366],
            [0.0090366882681608418, 0.027110064804482525],
        ),
        6 => (
            [1.9715352749512141, -1.4686795689225347, 0.3893908434965701],
            [0.013469181309343825, 0.040407543928031475],
        ),
        5 => (
            [1.7610939654280557, -1.2554914843859768, 0.3237186507788215],
            [0.021334858522387423, 0.06400457556716227],
        ),
        4 => (
            [
                1.4499664446880227,
                -0.98943497080950582,
                0.24578252340690215,
            ],
            [0.036710750339322612, 0.11013225101796784],
        ),
        3 => (
            [
                0.95039378983237421,
                -0.67429146741526791,
                0.15412211621346475,
            ],
            [0.071221945171178636, 0.21366583551353591],
        ),
        2 => (
            [
                0.041156734567757189,
                -0.42599112459189636,
                0.041037215479961225,
            ],
            [0.16797464681802227, 0.50392394045406674],
        ),
        _ => ([0.0; 3], [0.0; 2]),
    };
    let mut w = [0.0f64; 3];
    for i in 0..x.len() {
        let wt = x[i] + a[0] * w[0] + a[1] * w[1] + a[2] * w[2];
        y[i] = b[0] * wt + b[1] * w[0] + b[1] * w[1] + b[0] * w[2];
        w[2] = w[1];
        w[1] = w[0];
        w[0] = wt;
    }
}

pub fn decimate(x: &[f64], r: i32, y: &mut [f64]) {
    const NFACT: usize = 9;
    let x_length = x.len();
    let total = x_length + NFACT * 2;
    let mut tmp1 = vec![0.0; total];
    let mut tmp2 = vec![0.0; total];

    for i in 0..NFACT {
        tmp1[i] = 2.0 * x[0] - x[NFACT - i];
    }
    tmp1[NFACT..NFACT + x_length].copy_from_slice(x);
    for i in NFACT + x_length..total {
        tmp1[i] = 2.0 * x[x_length - 1] - x[x_length - 2 - (i - (NFACT + x_length))];
    }

    filter_for_decimate(&tmp1, r, &mut tmp2);
    for i in 0..total {
        tmp1[i] = tmp2[total - i - 1];
    }
    filter_for_decimate(&tmp1, r, &mut tmp2);
    for i in 0..total {
        tmp1[i] = tmp2[total - i - 1];
    }

    let r = r as usize;
    let nout = (x_length - 1) / r + 1;
    let nbeg = r + x_length - r * nout;
    let mut count = 0;
    let mut i = nbeg;
    while i < x_length + NFACT {
        y[count] = tmp1[i + NFACT - 1];
        count += 1;
        i += r;
    }
}

/// WORLD's `randn`: a sum of 12 xorshift draws, reseeded at the start of every analysis or
/// synthesis call. The C version keeps this state in globals; each call owns one here.
pub struct Randn {
    x: u32,
    y: u32,
    z: u32,
    w: u32,
}

impl Randn {
    pub fn new() -> Self {
        Self {
            x: 123456789,
            y: 362436069,
            z: 521288629,
            w: 88675123,
        }
    }

    fn step(&mut self) -> u32 {
        let t = self.x ^ (self.x << 11);
        self.x = self.y;
        self.y = self.z;
        self.z = self.w;
        self.w = (self.w ^ (self.w >> 19)) ^ (t ^ (t >> 8));
        self.w
    }

    pub fn next(&mut self) -> f64 {
        let mut tmp = self.step() >> 4;
        for _ in 0..11 {
            tmp = tmp.wrapping_add(self.step() >> 4);
        }
        tmp as f64 / 268435456.0 - 6.0
    }
}

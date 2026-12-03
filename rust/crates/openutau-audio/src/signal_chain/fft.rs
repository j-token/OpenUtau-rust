/// Radix-2 complex FFT, a port of NWaves `Fft` (f32 twiddle tables, unnormalised inverse) so
/// spectra match the C# results.
pub struct Fft {
    size: usize,
    cos_tbl: Vec<f32>,
    sin_tbl: Vec<f32>,
}

impl Fft {
    /// `size` must be a power of two.
    pub fn new(size: usize) -> Self {
        assert!(size.is_power_of_two(), "FFT size must be a power of two");
        let mut cos_tbl = Vec::new();
        let mut sin_tbl = Vec::new();
        let mut i = 1;
        while i < size {
            let angle = 2.0 * std::f64::consts::PI * i as f64 / size as f64;
            cos_tbl.push(angle.cos() as f32);
            sin_tbl.push(angle.sin() as f32);
            i *= 2;
        }
        Fft { size, cos_tbl, sin_tbl }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn direct(&self, re: &mut [f32], im: &mut [f32]) {
        self.transform(re, im, -1.0);
    }

    /// Not normalised: the result is `size` times the true inverse.
    pub fn inverse(&self, re: &mut [f32], im: &mut [f32]) {
        self.transform(re, im, 1.0);
    }

    fn transform(&self, re: &mut [f32], im: &mut [f32], sin_sign: f32) {
        let n = self.size;
        let mut big_l = n;
        let mut ti = 0;
        while big_l >= 2 {
            let l = big_l >> 1;
            let mut u1 = 1.0f32;
            let mut u2 = 0.0f32;
            let c = self.cos_tbl[ti];
            let s = sin_sign * self.sin_tbl[ti];
            ti += 1;
            for j in 0..l {
                let mut i = j;
                while i < n {
                    let p = i + l;
                    let t1 = re[i] + re[p];
                    let t2 = im[i] + im[p];
                    let t3 = re[i] - re[p];
                    let t4 = im[i] - im[p];
                    re[p] = t3 * u1 - t4 * u2;
                    im[p] = t4 * u1 + t3 * u2;
                    re[i] = t1;
                    im[i] = t2;
                    i += big_l;
                }
                let u3 = u1 * c - u2 * s;
                u2 = u2 * c + u1 * s;
                u1 = u3;
            }
            big_l >>= 1;
        }

        let m = n >> 1;
        let mut j = 0;
        for i in 0..n - 1 {
            if i > j {
                re.swap(i, j);
                im.swap(i, j);
            }
            let mut k = m;
            while j >= k {
                j -= k;
                k >>= 1;
            }
            j += k;
        }
    }
}

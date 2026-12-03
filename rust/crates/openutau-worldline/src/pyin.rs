//! Sleepwalking/libpyin (b3813539, with OpenUtau's `libpyin.patch`, `FP_TYPE=double`) and the
//! part of Sleepwalking/libgvps (2f1b4106) it calls, `gvps_sparse_sampled_hidden_static`.

const EPS: f64 = 0.0000000001;
const FCONST: f64 = 127.09;
const NQDEFAULT: i32 = 480;

#[derive(Clone, Copy, Debug)]
pub struct PyinConfig {
    pub fmin: f64,
    pub fmax: f64,
    pub nq: i32,
    pub w: usize,
    pub beta_a: f64,
    pub beta_u: f64,
    pub threshold: f64,
    pub bias: f64,
    pub ptrans: f64,
    pub trange: i32,
    pub nf: usize,
    pub nhop: usize,
}

impl PyinConfig {
    pub fn new(nhop: usize) -> Self {
        Self {
            fmin: 50.0,
            fmax: 800.0,
            nq: 480,
            w: 300,
            beta_a: 1.7,
            beta_u: 0.2,
            threshold: 0.02,
            bias: 1.0,
            trange: 12,
            ptrans: 0.003,
            nf: 1024,
            nhop,
        }
    }
}

#[derive(Clone, Copy)]
struct SemitoneWrapper {
    a: f64,
    b: f64,
    nq: i32,
    fconst: f64,
}

impl SemitoneWrapper {
    fn from_frange(fmin: f64, fmax: f64) -> Self {
        let k1 = (fmax / FCONST).log2();
        let k2 = (fmin / FCONST).log2();
        Self {
            a: k1 - k2,
            b: k2 / (k2 - k1),
            nq: NQDEFAULT,
            fconst: FCONST,
        }
    }

    fn semitone_from_freq(&self, freq: f64) -> i32 {
        let nq = self.nq as f64;
        let semitone_fp = (freq / self.fconst).log2() * nq / self.a + self.b * nq;
        semitone_fp.floor() as i32
    }

    fn freq_from_semitone(&self, semitone: i32) -> f64 {
        let nq = self.nq as f64;
        2.0f64.powf((semitone as f64 - self.b * nq) * self.a / nq) * self.fconst
    }
}

fn normalized_betapdf(a: f64, b: f64, from: f64, to: f64, number: usize) -> Vec<f64> {
    let gallop = (to - from) / number as f64;
    let mut ret: Vec<f64> = (0..number)
        .map(|i| {
            let x = from + gallop * i as f64;
            x.powf(a - 1.0) * (1.0 - x).powf(b - 1.0)
        })
        .collect();
    for i in (1..number - 1).rev() {
        if ret[i] < ret[i + 1] {
            ret[i] = ret[i + 1];
        }
    }
    let mut sum = 0.0;
    for v in &ret {
        sum += *v;
    }
    let norm_factor = 1.0 / sum;
    for v in &mut ret {
        *v *= norm_factor;
    }
    ret
}

/// `pyin_yincorr`: the cumulative mean normalized difference of `x`, `x.len() - w` lags.
fn yincorr(x: &[f64], w: usize, d: &mut [f64]) {
    let nd = x.len() - w;
    d[0] = 1.0;
    let mut norm_factor = 0.0;
    for i in 1..nd {
        let mut diff = 0.0;
        for j in 0..w {
            diff += (x[j] - x[i + j]) * (x[j] - x[i + j]);
        }
        norm_factor += diff;
        d[i] = diff * i as f64 / if norm_factor <= EPS { EPS } else { norm_factor };
    }
}

/// `pyin_qinterp`: the parabolic peak position around lag `k`.
fn qinterp_position(x: &[f64], k: usize) -> f64 {
    let a = x[k - 1];
    let b = x[k];
    let c = x[k + 1];
    let a1 = (a + c) / 2.0 - b;
    let a2 = c - b - a1;
    let x1 = -a2 / a1 * 0.5;
    let x1 = if x1.abs() < 1.0 { x1 } else { 0.0 };
    k as f64 + x1
}

fn find_valleys(
    x: &[f64],
    nx: usize,
    mut threshold: f64,
    step: f64,
    begin: i32,
    end: i32,
    valleys: &mut Vec<usize>,
) {
    valleys.clear();
    let stop = (nx as i32 - 1).min(end);
    let mut i = begin;
    while i < stop {
        let iu = i as usize;
        if x[iu - 1] > x[iu] && x[iu + 1] > x[iu] && x[iu] < threshold {
            threshold = x[iu] - step;
            valleys.push(iu);
        }
        i += 1;
    }
}

#[derive(Clone, Copy)]
struct Pair {
    p: f64,
    state: i32,
}

/// `gvps_sparse_sampled_hidden_static` with pyin's transition functions: Viterbi over sparse
/// observed states plus `nstate` hidden (unvoiced) states. Returns the state per frame;
/// hidden states come out as `nstate + k`.
fn viterbi_sparse_sampled_hidden_static(
    param: &PyinConfig,
    nstate: i32,
    obsrv: &[Vec<Pair>],
    nhiddenprune: i32,
) -> Vec<i32> {
    let t_len = obsrv.len();
    let ns = nstate as usize;
    let trange = param.trange as f64;
    let transame: Vec<f64> = (0..ns)
        .map(|d| ((1.0 - param.ptrans) * (1.0 - d as f64 / (trange + 1.0)) * (trange + 1.0)).ln())
        .collect();
    let trandiff: Vec<f64> = (0..ns)
        .map(|d| (param.ptrans * (1.0 - d as f64 / (trange + 1.0)) * (trange + 1.0)).ln())
        .collect();

    let mut a: Vec<Vec<f64>> = obsrv.iter().map(|s| vec![0.0; s.len()]).collect();
    let mut p: Vec<Vec<i32>> = obsrv.iter().map(|s| vec![0; s.len()]).collect();
    let mut a_h = vec![0.0; t_len * ns];
    let mut p_h = vec![0i32; t_len * ns];

    let mut pexposed = 0.0;
    for (i, pair) in obsrv[0].iter().enumerate() {
        a[0][i] = pair.p.ln();
        pexposed += pair.p;
    }
    let hidden_log = |pexposed: f64| {
        (if 1.0 - pexposed < 0.00001 {
            0.00001
        } else {
            1.0 - pexposed
        })
        .ln()
    };
    let mut phidden = hidden_log(pexposed);
    a_h[..ns].fill(phidden);

    let ntrans = param.trange;
    let ntransh = ntrans.min(nhiddenprune);
    for t in 1..t_len {
        pexposed = 0.0;
        let (a_prev, a_cur) = a.split_at_mut(t);
        let a_prev = &a_prev[t - 1];
        let a_cur = &mut a_cur[0];
        let (a_h_done, a_h_rest) = a_h.split_at_mut(t * ns);
        let a_h_prev = &a_h_done[(t - 1) * ns..];
        let a_h_cur = &mut a_h_rest[..ns];

        for n in 0..obsrv[t].len() {
            let mut maxp = -30e10;
            let mut maxj = 0i32;
            let i = obsrv[t][n].state;
            let j_start = (i - ntrans).max(0);
            let j_end = nstate.min(i + ntrans + 1);
            let mut j = j_start;
            while j < j_end {
                let psum = a_h_prev[j as usize] + trandiff[(i - j).unsigned_abs() as usize];
                if psum > maxp {
                    maxp = psum;
                    maxj = -j - 1;
                }
                j += 1;
            }
            for (nprv, pair) in obsrv[t - 1].iter().enumerate() {
                let j = pair.state;
                let distance = (i - j).abs();
                if distance > ntrans {
                    continue;
                }
                let psum = a_prev[nprv] + transame[distance as usize];
                if psum > maxp {
                    maxp = psum;
                    maxj = nprv as i32;
                }
            }
            pexposed += obsrv[t][n].p;
            a_cur[n] = maxp + obsrv[t][n].p.ln();
            p[t][n] = maxj;
        }

        phidden = hidden_log(pexposed);
        for i in 0..nstate {
            let mut maxp = -30e10;
            let mut maxj = 0i32;
            let j_start = (i - ntransh).max(0);
            let j_end = nstate.min(i + ntransh + 1);
            for j in j_start..j_end {
                let psum = a_h_prev[j as usize] + transame[(i - j).unsigned_abs() as usize];
                if psum > maxp {
                    maxp = psum;
                    maxj = -j - 1;
                }
            }
            for (nprv, pair) in obsrv[t - 1].iter().enumerate() {
                let j = pair.state;
                let distance = (i - j).abs();
                if distance > ntrans {
                    continue;
                }
                let psum = a_prev[nprv] + trandiff[distance as usize];
                if psum > maxp {
                    maxp = psum;
                    maxj = nprv as i32;
                }
            }
            a_h_cur[i as usize] = maxp + phidden;
            p_h[t * ns + i as usize] = maxj;
        }
    }

    let mut optim = -30e10;
    let mut maxi = 0i32;
    let last = t_len - 1;
    for i in 0..ns {
        if a_h[last * ns + i] > optim {
            optim = a_h[last * ns + i];
            maxi = -(i as i32) - 1;
        }
    }
    for (i, &v) in a[last].iter().enumerate() {
        if v > optim {
            optim = v;
            maxi = i as i32;
        }
    }

    let mut dst = vec![0i32; t_len];
    dst[last] = maxi;
    for t in (0..last).rev() {
        let next = dst[t + 1];
        dst[t] = if next < 0 {
            p_h[(t + 1) * ns + (-next - 1) as usize]
        } else {
            p[t + 1][next as usize]
        };
    }
    for t in 0..t_len {
        dst[t] = if dst[t] < 0 {
            nstate - dst[t] - 1
        } else {
            obsrv[t][dst[t] as usize].state
        };
    }
    dst
}

/// `pyin_analyze`: f0 per hop of `x` (0 where unvoiced), `x.len() / nhop` frames.
pub fn pyin_analyze(param: &PyinConfig, x: &[f64], fs: f64) -> Vec<f64> {
    let nf = param.nf;
    let yin_w = param.w;
    let nhop = param.nhop;
    let nx = x.len();
    let nfrm = nx / nhop;
    let mut ret = vec![0.0; nfrm];
    if nfrm == 0 {
        return ret;
    }
    let nd = nf - yin_w;

    let mut smtdesc = SemitoneWrapper::from_frange(param.fmin, param.fmax);
    smtdesc.nq = param.nq;

    let betapdf = normalized_betapdf(
        param.beta_a,
        (param.beta_a - param.beta_a * param.beta_u) / param.beta_u,
        0.0,
        1.0,
        100,
    );
    let mut obsrv: Vec<Vec<Pair>> = Vec::with_capacity(nfrm);
    let mut candf: Vec<Vec<f64>> = Vec::with_capacity(nfrm);

    let mut xfrm = vec![0.0; nf];
    let mut d = vec![0.0; nd];
    let mut vi = Vec::new();
    // fs / fmax and fs / fmin are passed to int parameters in C.
    let begin = (fs / param.fmax) as i32;
    let end = (fs / param.fmin) as i32;
    for i in 0..nfrm {
        let center = (i * nhop) as isize;
        for (j, v) in xfrm.iter_mut().enumerate() {
            let isrc = center + j as isize - (nf / 2) as isize;
            *v = if isrc >= 0 && (isrc as usize) < nx {
                x[isrc as usize]
            } else {
                0.0
            };
        }
        let mut sum = 0.0;
        for v in &xfrm {
            sum += *v;
        }
        let xmean = sum / nf as f64;
        for v in &mut xfrm {
            *v -= xmean;
        }

        yincorr(&xfrm, yin_w, &mut d);
        find_valleys(&d, nd, 1.0, 0.01, begin, end, &mut vi);
        let nv = vi.len();

        let mut slice = vec![Pair { p: 0.0, state: 0 }; nv];
        let mut frame_candidates = vec![0.0; nv];
        let mut ptotal = 0.0;
        for j in 0..nv {
            let pinterp = qinterp_position(&d, vi[j]);
            let freq = fs / pinterp;
            frame_candidates[j] = freq;
            let bin = smtdesc.semitone_from_freq(freq);

            let mut p = 0.0;
            let v0 = if j == 0 { 1.0 } else { d[vi[j - 1]] + EPS };
            let v1 = if j == nv - 1 { 0.0 } else { d[vi[j + 1]] + EPS };
            let mut k = (v1 * 100.0).floor() as i32;
            let k_end = (v0 * 100.0).floor() as i32;
            while k < k_end {
                p += betapdf[k as usize]
                    * if d[vi[j]] < k as f64 / 100.0 {
                        1.0
                    } else {
                        0.01
                    };
                k += 1;
            }
            p = if p > 0.99 { 0.99 } else { p };
            p *= param.bias;
            if freq > param.fmax || freq < param.fmin {
                p = EPS;
            }
            slice[j] = Pair { p, state: bin };
            ptotal += p;
        }

        let mut ptotal_new = 0.0;
        let emphasis = 5.0;
        for j in 0..nv {
            if d[vi[j]] < param.threshold {
                slice[j].p *= emphasis;
            }
            ptotal_new += slice[j].p;
        }
        for pair in &mut slice {
            pair.p *= ptotal / ptotal_new;
        }
        obsrv.push(slice);
        candf.push(frame_candidates);
    }

    let pint = viterbi_sparse_sampled_hidden_static(param, smtdesc.nq, &obsrv, 4);

    for i in 0..nfrm {
        if pint[i] >= smtdesc.nq {
            ret[i] = 0.0;
        } else {
            let target = smtdesc.freq_from_semitone(pint[i]);
            ret[i] = pick_nearest_candidate(&candf[i], target);
        }
    }

    // YIN lags at unvoiced -> voiced boundaries, so voicing is extended a few frames back.
    let frame_offset = nf / nhop;
    for i in 1..nfrm {
        if pint[i] < smtdesc.nq && pint[i - 1] >= smtdesc.nq {
            let mut j = 1;
            while j <= frame_offset && i >= j {
                ret[i - j] = ret[i];
                j += 1;
            }
        }
    }
    ret
}

fn pick_nearest_candidate(list: &[f64], x: f64) -> f64 {
    if list.is_empty() {
        return x;
    }
    let mut dist = (list[0] - x).abs();
    let mut idx = 0;
    for (i, &v) in list.iter().enumerate().skip(1) {
        if (v - x).abs() < dist {
            dist = (v - x).abs();
            idx = i;
        }
    }
    list[idx]
}

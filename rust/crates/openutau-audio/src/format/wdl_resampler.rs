use std::f64::consts::PI;

const MAX_FILTERS: usize = 4;
const MAX_CHANNELS: usize = 64;

/// Port of NAudio's `WdlResampler` (Cockos WDL) limited to the linear-interpolation and
/// point-sampling modes; the sinc mode is not used by OpenUtau and is not ported.
pub struct WdlResampler {
    srate_in: f64,
    srate_out: f64,
    fracpos: f64,
    ratio: f64,
    filter_q: f32,
    filter_pos: f32,
    rsinbuf: Vec<f32>,
    iir_filter: IirFilter,
    last_requested: i32,
    samples_in_rsinbuf: i32,
    filter_cnt: i32,
    interp: bool,
    feed_mode: bool,
}

impl Default for WdlResampler {
    fn default() -> Self {
        Self::new()
    }
}

impl WdlResampler {
    pub fn new() -> Self {
        WdlResampler {
            srate_in: 44100.0,
            srate_out: 44100.0,
            fracpos: 0.0,
            ratio: 1.0,
            filter_q: 0.707,
            filter_pos: 0.693,
            rsinbuf: Vec::new(),
            iir_filter: IirFilter::new(),
            last_requested: 0,
            samples_in_rsinbuf: 0,
            filter_cnt: 1,
            interp: true,
            feed_mode: false,
        }
    }

    pub fn set_mode(&mut self, interp: bool, filter_cnt: i32) {
        self.filter_cnt = filter_cnt.clamp(0, MAX_FILTERS as i32);
        self.interp = interp;
    }

    pub fn set_filter_parms(&mut self, filter_pos: f32, filter_q: f32) {
        self.filter_pos = filter_pos;
        self.filter_q = filter_q;
    }

    /// Input-driven when true: `resample_prepare` then takes the input count, not the output.
    pub fn set_feed_mode(&mut self, want_input_driven: bool) {
        self.feed_mode = want_input_driven;
    }

    pub fn reset(&mut self, fracpos: f64) {
        self.last_requested = 0;
        self.fracpos = fracpos;
        self.samples_in_rsinbuf = 0;
        self.iir_filter.reset();
    }

    pub fn set_rates(&mut self, rate_in: f64, rate_out: f64) {
        let rate_in = rate_in.max(1.0);
        let rate_out = rate_out.max(1.0);
        if rate_in != self.srate_in || rate_out != self.srate_out {
            self.srate_in = rate_in;
            self.srate_out = rate_out;
            self.ratio = self.srate_in / self.srate_out;
        }
    }

    /// Returns the number of input frames wanted; write them into [`Self::prepared_input`].
    pub fn resample_prepare(&mut self, out_samples: i32, nch: i32) -> i32 {
        if nch < 1 || nch as usize > MAX_CHANNELS {
            return 0;
        }
        let sreq = if self.feed_mode {
            out_samples
        } else {
            (self.ratio * out_samples as f64) as i32 + 4 - self.samples_in_rsinbuf
        }
        .max(0);
        self.rsinbuf.resize(((self.samples_in_rsinbuf + sreq) * nch) as usize, 0.0);
        self.last_requested = sreq;
        sreq
    }

    pub fn prepared_input(&mut self, nch: i32) -> &mut [f32] {
        let start = (self.samples_in_rsinbuf * nch) as usize;
        &mut self.rsinbuf[start..]
    }

    /// Converts `nsamples_in` prepared frames into at most `nsamples_out` frames of `out`. Fewer
    /// input frames than requested flush the remaining output. Returns the frames produced.
    pub fn resample_out(&mut self, out: &mut [f32], nsamples_in: i32, nsamples_out: i32, nch: i32) -> i32 {
        if nch < 1 || nch as usize > MAX_CHANNELS {
            return 0;
        }
        let nch_us = nch as usize;

        if self.filter_cnt > 0 && self.ratio > 1.0 && nsamples_in > 0 {
            self.iir_filter.set_parms((1.0 / self.ratio) * self.filter_pos as f64, self.filter_q as f64);
            let buf_index = (self.samples_in_rsinbuf * nch) as usize;
            let mut w = 0;
            for x in 0..nch_us {
                for _ in 0..self.filter_cnt {
                    self.iir_filter.apply(&mut self.rsinbuf[buf_index + x..], nsamples_in as usize, nch_us, w);
                    w += 1;
                }
            }
        }

        self.samples_in_rsinbuf += nsamples_in.min(self.last_requested);
        let mut rsinbuf_availtemp = self.samples_in_rsinbuf;

        if nsamples_in < self.last_requested {
            let fsize = (self.last_requested - nsamples_in) * 2;
            let start = (self.samples_in_rsinbuf * nch) as usize;
            let alloc_size = ((self.samples_in_rsinbuf + fsize) * nch) as usize;
            self.rsinbuf.resize(alloc_size, 0.0);
            self.rsinbuf[start..].fill(0.0);
            rsinbuf_availtemp = self.samples_in_rsinbuf + fsize;
        }

        let mut ret = 0i32;
        let mut srcpos = self.fracpos;
        let drspos = self.ratio;
        let mut outptr = 0usize;
        let mut ns = nsamples_out;

        if !self.interp {
            while ns > 0 {
                ns -= 1;
                let ipos = srcpos as i32;
                if ipos >= rsinbuf_availtemp {
                    break;
                }
                let inptr = ipos as usize * nch_us;
                out[outptr..outptr + nch_us].copy_from_slice(&self.rsinbuf[inptr..inptr + nch_us]);
                outptr += nch_us;
                srcpos += drspos;
                ret += 1;
            }
        } else {
            while ns > 0 {
                ns -= 1;
                let ipos = srcpos as i32;
                let fracpos = srcpos - ipos as f64;
                if ipos >= rsinbuf_availtemp - 1 {
                    break;
                }
                let ifracpos = 1.0 - fracpos;
                let inptr = ipos as usize * nch_us;
                for ch in 0..nch_us {
                    let a = self.rsinbuf[inptr + ch] as f64;
                    let b = self.rsinbuf[inptr + ch + nch_us] as f64;
                    out[outptr] = (a * ifracpos + b * fracpos) as f32;
                    outptr += 1;
                }
                srcpos += drspos;
                ret += 1;
            }
        }

        if self.filter_cnt > 0 && self.ratio < 1.0 && ret > 0 {
            self.iir_filter.set_parms(self.ratio * self.filter_pos as f64, self.filter_q as f64);
            let mut w = 0;
            for x in 0..nch_us {
                for _ in 0..self.filter_cnt {
                    self.iir_filter.apply(&mut out[x..], ret as usize, nch_us, w);
                    w += 1;
                }
            }
        }

        if ret > 0 && rsinbuf_availtemp > self.samples_in_rsinbuf {
            // The flush padded the input; drop output that only came from padding.
            let adj = (srcpos - self.samples_in_rsinbuf as f64) / drspos;
            if adj > 0.0 {
                ret = (ret - (adj + 0.5) as i32).max(0);
            }
        }

        let isrcpos = srcpos as i32;
        self.fracpos = srcpos - isrcpos as f64;
        self.samples_in_rsinbuf -= isrcpos;
        if self.samples_in_rsinbuf <= 0 {
            self.samples_in_rsinbuf = 0;
        } else {
            let from = (isrcpos * nch) as usize;
            let len = (self.samples_in_rsinbuf * nch) as usize;
            self.rsinbuf.copy_within(from..from + len, 0);
        }
        ret
    }
}

struct IirFilter {
    fpos: f64,
    a1: f64,
    a2: f64,
    b0: f64,
    b1: f64,
    b2: f64,
    hist: Vec<[f64; 4]>,
}

impl IirFilter {
    fn new() -> Self {
        IirFilter { fpos: -1.0, a1: 0.0, a2: 0.0, b0: 0.0, b1: 0.0, b2: 0.0, hist: vec![[0.0; 4]; MAX_FILTERS * MAX_CHANNELS] }
    }

    fn reset(&mut self) {
        self.hist.fill([0.0; 4]);
    }

    fn set_parms(&mut self, fpos: f64, q: f64) {
        if (fpos - self.fpos).abs() < 0.000001 {
            return;
        }
        self.fpos = fpos;
        let pos = fpos * PI;
        let cpos = pos.cos();
        let spos = pos.sin();
        let alpha = spos / (2.0 * q);
        let sc = 1.0 / (1.0 + alpha);
        self.b1 = (1.0 - cpos) * sc;
        self.b0 = self.b1 * 0.5;
        self.b2 = self.b0;
        self.a1 = -2.0 * cpos * sc;
        self.a2 = (1.0 - alpha) * sc;
    }

    /// Filters `ns` samples in place, every `span`-th element of `buffer`, with history slot `w`.
    fn apply(&mut self, buffer: &mut [f32], ns: usize, span: usize, w: usize) {
        let (b0, b1, b2, a1, a2) = (self.b0, self.b1, self.b2, self.a1, self.a2);
        let hist = &mut self.hist[w];
        for i in 0..ns {
            let inx = buffer[i * span] as f64;
            let outx = inx * b0 + hist[0] * b1 + hist[1] * b2 - hist[2] * a1 - hist[3] * a2;
            hist[1] = hist[0];
            hist[0] = inx;
            hist[3] = hist[2];
            hist[2] = outx;
            buffer[i * span] = hist[2] as f32;
        }
    }
}

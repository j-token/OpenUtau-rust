use super::Effect;

const COMB_TUNING: [i32; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_TUNING: [i32; 4] = [556, 441, 341, 225];
const STEREO_SPREAD: i32 = 23;
const FIXED_GAIN: f32 = 0.015;
const SCALE_DAMP: f32 = 0.4;
const SCALE_ROOM: f32 = 0.28;
const OFFSET_ROOM: f32 = 0.7;
/// The pre-delay line is sized for this so `configure` never reallocates.
const MAX_PRE_DELAY_MS: i32 = 200;

/// Jezar's public-domain Freeverb. The stereo input is summed to mono for the comb/allpass
/// network and spread back out by the L/R tuning offset.
pub struct Freeverb {
    channels: usize,
    sample_rate: i32,
    combs_l: Vec<CombFilter>,
    combs_r: Vec<CombFilter>,
    aps_l: Vec<AllpassFilter>,
    aps_r: Vec<AllpassFilter>,
    /// Delays only the input of the comb network; the dry signal stays on time.
    pre_delay_buf: Vec<f32>,
    pre_delay_idx: usize,
    pre_delay_samples: usize,
    width: f32,
    wet: f32,
    dry: f32,
    bypassed: bool,
}

impl Freeverb {
    pub fn new(sample_rate: i32, channels: usize) -> Self {
        let scale = sample_rate as f64 / 44100.0;
        let scaled = |tuning: i32| (tuning as f64 * scale) as i32;
        let max_delay = (sample_rate * MAX_PRE_DELAY_MS / 1000).max(1) as usize;
        Freeverb {
            channels,
            sample_rate,
            combs_l: COMB_TUNING.iter().map(|&t| CombFilter::new(scaled(t))).collect(),
            combs_r: COMB_TUNING.iter().map(|&t| CombFilter::new(scaled(t + STEREO_SPREAD))).collect(),
            aps_l: ALLPASS_TUNING.iter().map(|&t| AllpassFilter::new(scaled(t))).collect(),
            aps_r: ALLPASS_TUNING.iter().map(|&t| AllpassFilter::new(scaled(t + STEREO_SPREAD))).collect(),
            pre_delay_buf: vec![0.0; max_delay],
            pre_delay_idx: 0,
            pre_delay_samples: 0,
            width: 1.0,
            wet: 0.3,
            dry: 0.7,
            bypassed: true,
        }
    }

    pub fn configure(&mut self, roomsize: f64, damp: f64, width: f64, wet: f64, dry: f64, pre_delay_ms: f64) {
        self.width = width.clamp(0.0, 1.0) as f32;
        self.wet = wet.max(0.0) as f32;
        self.dry = dry.max(0.0) as f32;
        let feedback = (roomsize * SCALE_ROOM as f64 + OFFSET_ROOM as f64) as f32;
        let damp1 = (damp * SCALE_DAMP as f64) as f32;
        for comb in self.combs_l.iter_mut().chain(self.combs_r.iter_mut()) {
            comb.feedback = feedback;
            comb.set_damp(damp1);
        }
        let pd_ms = pre_delay_ms.clamp(0.0, MAX_PRE_DELAY_MS as f64);
        let pre_delay = (pd_ms * self.sample_rate as f64 / 1000.0).round_ties_even() as usize;
        self.pre_delay_samples = pre_delay.min(self.pre_delay_buf.len() - 1);
        // A tiny wet level counts as off: a reverb with any wet signal is never a true bypass.
        let was_bypassed = self.bypassed;
        self.bypassed = self.wet < 1e-4;
        if was_bypassed && !self.bypassed {
            // Do not replay a tail left over from before the bypass.
            self.reset();
        }
    }

    /// Approximate RT60 in seconds of the comb network, `(low, high)` where high includes the
    /// damping filter's loss at Nyquist. For UI curve display.
    pub fn decay_seconds(roomsize: f64, damp: f64) -> (f64, f64) {
        let fb = roomsize * SCALE_ROOM as f64 + OFFSET_ROOM as f64;
        let d = damp * SCALE_DAMP as f64;
        let mut avg_delay = 0.0;
        for t in COMB_TUNING {
            avg_delay += t as f64;
        }
        avg_delay /= COMB_TUNING.len() as f64 * 44100.0;
        let fb_high = fb * (1.0 - d) / (1.0 + d);
        (-3.0 * avg_delay / fb.log10(), -3.0 * avg_delay / fb_high.log10())
    }
}

impl Effect for Freeverb {
    fn process(&mut self, buffer: &mut [f32]) {
        if self.bypassed || self.channels != 2 {
            return;
        }
        let frames = buffer.len() / 2;
        let wet1 = self.wet * (self.width / 2.0 + 0.5);
        let wet2 = self.wet * ((1.0 - self.width) / 2.0);
        let dry = self.dry;
        let pd_len = self.pre_delay_samples;
        let pd_buf_len = self.pre_delay_buf.len();

        for i in 0..frames {
            let idx = i * 2;
            let in_l = buffer[idx];
            let in_r = buffer[idx + 1];
            let mut input = (in_l + in_r) * FIXED_GAIN;

            if pd_len > 0 {
                self.pre_delay_buf[self.pre_delay_idx] = input;
                let read_idx = if self.pre_delay_idx >= pd_len {
                    self.pre_delay_idx - pd_len
                } else {
                    self.pre_delay_idx + pd_buf_len - pd_len
                };
                input = self.pre_delay_buf[read_idx];
                self.pre_delay_idx += 1;
                if self.pre_delay_idx == pd_buf_len {
                    self.pre_delay_idx = 0;
                }
            }

            let mut out_l = 0f32;
            let mut out_r = 0f32;
            for (comb_l, comb_r) in self.combs_l.iter_mut().zip(self.combs_r.iter_mut()) {
                out_l += comb_l.process(input);
                out_r += comb_r.process(input);
            }
            for (ap_l, ap_r) in self.aps_l.iter_mut().zip(self.aps_r.iter_mut()) {
                out_l = ap_l.process(out_l);
                out_r = ap_r.process(out_r);
            }
            buffer[idx] = out_l * wet1 + out_r * wet2 + in_l * dry;
            buffer[idx + 1] = out_r * wet1 + out_l * wet2 + in_r * dry;
        }
    }

    fn reset(&mut self) {
        self.combs_l.iter_mut().chain(self.combs_r.iter_mut()).for_each(CombFilter::reset);
        self.aps_l.iter_mut().chain(self.aps_r.iter_mut()).for_each(AllpassFilter::reset);
        self.pre_delay_buf.fill(0.0);
        self.pre_delay_idx = 0;
    }

    fn is_bypassed(&self) -> bool {
        self.bypassed
    }
}

/// Comb with a one-pole low-pass in the feedback path.
struct CombFilter {
    buf: Vec<f32>,
    idx: usize,
    filt_store: f32,
    damp1: f32,
    damp2: f32,
    feedback: f32,
}

impl CombFilter {
    fn new(size: i32) -> Self {
        CombFilter { buf: vec![0.0; size.max(1) as usize], idx: 0, filt_store: 0.0, damp1: 0.0, damp2: 0.0, feedback: 0.5 }
    }

    fn set_damp(&mut self, d: f32) {
        self.damp1 = d;
        self.damp2 = 1.0 - d;
    }

    fn process(&mut self, x: f32) -> f32 {
        let y = self.buf[self.idx];
        self.filt_store = y * self.damp2 + self.filt_store * self.damp1;
        self.buf[self.idx] = x + self.filt_store * self.feedback;
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        y
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.filt_store = 0.0;
        self.idx = 0;
    }
}

struct AllpassFilter {
    buf: Vec<f32>,
    idx: usize,
    feedback: f32,
}

impl AllpassFilter {
    fn new(size: i32) -> Self {
        AllpassFilter { buf: vec![0.0; size.max(1) as usize], idx: 0, feedback: 0.5 }
    }

    fn process(&mut self, x: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let y = -x + buf_out;
        self.buf[self.idx] = x + buf_out * self.feedback;
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        y
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.idx = 0;
    }
}

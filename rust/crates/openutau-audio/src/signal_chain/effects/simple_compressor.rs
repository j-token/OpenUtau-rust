use super::Effect;

/// Soft-knee feed-forward compressor with a stereo-linked peak detector and a one-pole envelope
/// follower smoothed in the dB domain.
pub struct SimpleCompressor {
    channels: usize,
    sample_rate: i32,
    atk_coef: f64,
    rel_coef: f64,
    threshold_db: f64,
    ratio: f64,
    makeup_linear: f64,
    knee_db: f64,
    /// Current gain reduction in dB, never above 0.
    env_db: f64,
    bypassed: bool,
}

impl SimpleCompressor {
    pub fn new(sample_rate: i32, channels: usize) -> Self {
        SimpleCompressor {
            channels,
            sample_rate,
            atk_coef: 0.9,
            rel_coef: 0.99,
            threshold_db: -18.0,
            ratio: 2.0,
            makeup_linear: 1.0,
            knee_db: 6.0,
            env_db: 0.0,
            bypassed: true,
        }
    }

    pub fn configure(&mut self, threshold_db: f64, ratio: f64, attack_ms: f64, release_ms: f64, makeup_db: f64, knee_db: f64) {
        let was_bypassed = self.bypassed;
        self.bypassed = ratio <= 1.0001 && makeup_db.abs() < 0.01;
        if was_bypassed && !self.bypassed {
            self.reset();
        }
        let sample_rate = self.sample_rate as f64;
        self.threshold_db = threshold_db;
        self.ratio = ratio.max(1.0);
        self.atk_coef = (-1.0 / (attack_ms.max(0.05) * 0.001 * sample_rate)).exp();
        self.rel_coef = (-1.0 / (release_ms.max(0.05) * 0.001 * sample_rate)).exp();
        self.makeup_linear = 10f64.powf(makeup_db / 20.0);
        self.knee_db = knee_db;
    }

    /// Gain in dB (before makeup) the static curve applies to a steady input. For UI curve display.
    pub fn curve_gain_db(input_db: f64, threshold_db: f64, ratio: f64, knee_db: f64) -> f64 {
        static_gain_db(input_db - threshold_db, (1.0 / ratio.max(1.0)) - 1.0, knee_db)
    }
}

/// Piecewise static curve with a quadratic soft knee.
fn static_gain_db(above: f64, slope: f64, knee_db: f64) -> f64 {
    if above <= -knee_db / 2.0 {
        return 0.0;
    }
    if above >= knee_db / 2.0 {
        return slope * above;
    }
    let k = above + knee_db / 2.0;
    slope * (k * k) / (2.0 * knee_db)
}

impl Effect for SimpleCompressor {
    fn process(&mut self, buffer: &mut [f32]) {
        if self.bypassed {
            return;
        }
        let frames = buffer.len() / self.channels;
        let slope = (1.0 / self.ratio) - 1.0;
        let mut env = self.env_db;
        let makeup = self.makeup_linear as f32;

        for frame in buffer[..frames * self.channels].chunks_exact_mut(self.channels) {
            let peak = frame.iter().fold(0f32, |peak, v| if v.abs() > peak { v.abs() } else { peak });
            let det = peak as f64 + 1e-12;
            let det_db = 20.0 * det.log10();
            let gain_db = static_gain_db(det_db - self.threshold_db, slope, self.knee_db);

            // Attack while the gain reduction deepens, release while it recovers.
            let coef = if gain_db < env { self.atk_coef } else { self.rel_coef };
            env = coef * env + (1.0 - coef) * gain_db;

            let lin = 10f64.powf(env / 20.0) as f32 * makeup;
            for v in frame.iter_mut() {
                *v *= lin;
            }
        }
        self.env_db = env;
    }

    fn reset(&mut self) {
        self.env_db = 0.0;
    }

    fn is_bypassed(&self) -> bool {
        self.bypassed
    }
}

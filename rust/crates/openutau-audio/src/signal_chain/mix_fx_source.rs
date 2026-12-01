use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use openutau_core::ustx::UMixFx;
use parking_lot::Mutex;

use super::effects::{fx_presets, BiquadEq, Effect, Freeverb, SimpleCompressor};
use super::{ensure_len, SignalSource, CHANNELS, SAMPLE_RATE, SCRATCH_SAMPLES};

/// Q of the movable EQ mid band. Presets do not override it.
pub const EQ_MID_Q: f64 = 0.707;
/// About 15 ms at 44.1 kHz.
const FADE_FRAMES: i32 = 661;
const FADE_STEP: f32 = 1.0 / FADE_FRAMES as f32;

/// A track's Mix-FX settings shared with a playing [`MixFxSource`] (C# reads `UTrack.MixFx`
/// directly). The document side calls `set` whenever the track's settings change.
pub struct LiveMixFx {
    fx: Mutex<Option<UMixFx>>,
    version: AtomicU64,
}

impl LiveMixFx {
    pub fn new(fx: Option<UMixFx>) -> Arc<Self> {
        Arc::new(LiveMixFx { fx: Mutex::new(fx), version: AtomicU64::new(0) })
    }

    pub fn get(&self) -> Option<UMixFx> {
        self.fx.lock().clone()
    }

    pub fn set(&self, fx: Option<UMixFx>) {
        *self.fx.lock() = fx;
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn update(&self, edit: impl FnOnce(&mut Option<UMixFx>)) {
        edit(&mut self.fx.lock());
        self.version.fetch_add(1, Ordering::Release);
    }
}

/// Applies the post-FX chain (3-band EQ, compressor, reverb) to a source.
///
/// Parameters are pulled at the start of every block, so edits made while playing are heard
/// within one block. Switching the master or a module crossfades over `FADE_FRAMES` instead of
/// cutting. The effects are stateful: build a fresh wrapper per playback session.
pub struct MixFxSource {
    source: Box<dyn SignalSource>,
    live: Arc<LiveMixFx>,
    /// Audio-thread copy of the live settings, refreshed when `live` changes.
    current: Option<UMixFx>,
    seen_version: u64,
    chain: FxChain,
    /// Crossfade positions, 0 = dry, 1 = processed.
    master_gain: f32,
    eq_gain: f32,
    comp_gain: f32,
    reverb_gain: f32,
    /// The inner source mixes additively, so it renders into a private zeroed buffer.
    scratch: Vec<f32>,
    master_dry: Vec<f32>,
    stage_dry: Vec<f32>,
}

struct FxChain {
    eq: BiquadEq,
    comp: SimpleCompressor,
    reverb: Freeverb,
    /// Last parameters pushed into the effects, compared field by field so a change does not
    /// allocate on the audio thread.
    applied: UMixFx,
    configured: bool,
}

impl MixFxSource {
    fn new(source: Box<dyn SignalSource>, live: Arc<LiveMixFx>) -> Self {
        let (current, seen_version) = {
            let fx = live.fx.lock();
            (fx.clone(), live.version.load(Ordering::Acquire))
        };
        let mut wrapper = MixFxSource {
            source,
            live,
            current,
            seen_version,
            chain: FxChain {
                eq: BiquadEq::new(SAMPLE_RATE, CHANNELS as usize),
                comp: SimpleCompressor::new(SAMPLE_RATE, CHANNELS as usize),
                reverb: Freeverb::new(SAMPLE_RATE, CHANNELS as usize),
                applied: UMixFx::default(),
                configured: false,
            },
            master_gain: 0.0,
            eq_gain: 0.0,
            comp_gain: 0.0,
            reverb_gain: 0.0,
            scratch: vec![0.0; SCRATCH_SAMPLES],
            master_dry: vec![0.0; SCRATCH_SAMPLES],
            stage_dry: vec![0.0; SCRATCH_SAMPLES],
        };
        // Start at the current state so playback does not fade in.
        if let Some(fx) = &wrapper.current {
            wrapper.chain.sync(fx);
            wrapper.master_gain = on_off(fx.enabled);
            wrapper.eq_gain = on_off(fx.eq_enabled);
            wrapper.comp_gain = on_off(fx.comp_enabled);
            wrapper.reverb_gain = on_off(fx.reverb_enabled);
        }
        wrapper
    }

    /// Fixed-parameter wrapper for offline export. Returns `inner` unchanged when the track has no
    /// FX, has them disabled, or every module would pass the signal through.
    pub fn wrap_with(inner: Box<dyn SignalSource>, fx: Option<&UMixFx>) -> Box<dyn SignalSource> {
        let Some(fx) = fx.filter(|fx| fx.enabled) else {
            return inner;
        };
        let wrapper = MixFxSource::new(inner, LiveMixFx::new(Some(fx.clone())));
        if wrapper.chain.is_anything_enabled() {
            Box::new(wrapper)
        } else {
            wrapper.source
        }
    }

    /// Live wrapper for playback. Always wraps and follows `live` every block.
    pub fn wrap_live(inner: Box<dyn SignalSource>, live: Arc<LiveMixFx>) -> MixFxSource {
        MixFxSource::new(inner, live)
    }

    /// Copies newer live settings. A busy lock keeps the previous block's settings; the next
    /// block retries.
    fn refresh(&mut self) {
        let version = self.live.version.load(Ordering::Acquire);
        if version == self.seen_version {
            return;
        }
        let Some(fx) = self.live.fx.try_lock() else {
            return;
        };
        match (&mut self.current, &*fx) {
            (Some(current), Some(fx)) => current.clone_from(fx),
            (current, fx) => *current = fx.clone(),
        }
        self.seen_version = version;
    }
}

fn on_off(enabled: bool) -> f32 {
    if enabled {
        1.0
    } else {
        0.0
    }
}

impl SignalSource for MixFxSource {
    fn is_ready(&self, position: i32, count: i32) -> bool {
        self.source.is_ready(position, count)
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        let count = buffer.len();
        ensure_len(&mut self.scratch, count);
        ensure_len(&mut self.master_dry, count);
        ensure_len(&mut self.stage_dry, count);
        let ret = {
            let scratch = &mut self.scratch[..count];
            scratch.fill(0.0);
            self.source.mix(position, scratch)
        };

        self.refresh();
        if let Some(fx) = &self.current {
            self.chain.sync(fx);
        }
        let master_target = on_off(self.current.as_ref().is_some_and(|fx| fx.enabled));
        let scratch = &mut self.scratch[..count];
        if self.chain.configured && (self.master_gain > 0.0 || master_target > 0.0) {
            let master_dry = &mut self.master_dry[..count];
            let stage_dry = &mut self.stage_dry[..count];
            let master_steady = self.master_gain == 1.0 && master_target == 1.0;
            if !master_steady {
                master_dry.copy_from_slice(scratch);
            }
            let chain = &mut self.chain;
            run_stage(&mut chain.eq, &mut self.eq_gain, chain.applied.eq_enabled, scratch, stage_dry);
            run_stage(&mut chain.comp, &mut self.comp_gain, chain.applied.comp_enabled, scratch, stage_dry);
            run_stage(&mut chain.reverb, &mut self.reverb_gain, chain.applied.reverb_enabled, scratch, stage_dry);
            if !master_steady {
                crossfade(master_dry, scratch, &mut self.master_gain, master_target);
                if self.master_gain == 0.0 {
                    chain.eq.reset();
                    chain.comp.reset();
                    chain.reverb.reset();
                }
            }
        }

        for (out, sample) in buffer.iter_mut().zip(scratch.iter()) {
            *out += *sample;
        }
        ret
    }
}

fn run_stage(effect: &mut dyn Effect, gain: &mut f32, enabled: bool, scratch: &mut [f32], stage_dry: &mut [f32]) {
    let target = on_off(enabled);
    if *gain == 0.0 && target == 0.0 {
        return;
    }
    if *gain == 1.0 && target == 1.0 {
        effect.process(scratch);
        return;
    }
    stage_dry.copy_from_slice(scratch);
    effect.process(scratch);
    crossfade(stage_dry, scratch, gain, target);
    if *gain == 0.0 {
        // Drop stale state so switching back on does not replay it.
        effect.reset();
    }
}

/// `wet[i] = dry[i] + (wet[i] - dry[i]) * g`, with g ramping toward `target` once per frame.
fn crossfade(dry: &[f32], wet: &mut [f32], gain: &mut f32, target: f32) {
    let channels = CHANNELS as usize;
    let mut g = *gain;
    let mut i = 0;
    while i + 1 < wet.len() {
        if g < target {
            g = target.min(g + FADE_STEP);
        } else if g > target {
            g = target.max(g - FADE_STEP);
        }
        for c in 0..channels {
            let d = dry[i + c];
            wet[i + c] = d + (wet[i + c] - d) * g;
        }
        i += channels;
    }
    *gain = g;
}

impl FxChain {
    fn sync(&mut self, fx: &UMixFx) {
        if self.configured && same_params(fx, &self.applied) {
            return;
        }
        copy_params(fx, &mut self.applied);
        self.configured = true;
        let applied = &self.applied;

        self.eq.configure(applied.eq_low_db, applied.eq_mid_freq, EQ_MID_Q, applied.eq_mid_db, applied.eq_high_db);

        let c_params = fx_presets::comp(&applied.comp_preset).or_else(|| fx_presets::comp(fx_presets::OFF)).unwrap();
        self.comp.configure(applied.comp_threshold_db, applied.comp_ratio, c_params.attack_ms, c_params.release_ms, applied.comp_makeup_db, 6.0);

        let r_params = fx_presets::reverb(&applied.reverb_preset).or_else(|| fx_presets::reverb(fx_presets::OFF)).unwrap();
        let user_wet = applied.reverb_wet.clamp(0.0, 2.0);
        self.reverb.configure(
            applied.reverb_size,
            applied.reverb_damp,
            r_params.width,
            r_params.wet * user_wet,
            r_params.dry,
            applied.reverb_pre_delay_ms,
        );
    }

    /// True iff at least one enabled effect would change the signal.
    fn is_anything_enabled(&self) -> bool {
        (self.applied.eq_enabled && !self.eq.is_bypassed())
            || (self.applied.comp_enabled && !self.comp.is_bypassed())
            || (self.applied.reverb_enabled && !self.reverb.is_bypassed())
    }
}

/// Everything the DSP depends on except the master `enabled` switch, which the crossfade handles.
fn same_params(a: &UMixFx, b: &UMixFx) -> bool {
    a.eq_enabled == b.eq_enabled
        && a.comp_enabled == b.comp_enabled
        && a.reverb_enabled == b.reverb_enabled
        && a.eq_low_db == b.eq_low_db
        && a.eq_mid_freq == b.eq_mid_freq
        && a.eq_mid_db == b.eq_mid_db
        && a.eq_high_db == b.eq_high_db
        && a.comp_preset == b.comp_preset
        && a.comp_threshold_db == b.comp_threshold_db
        && a.comp_ratio == b.comp_ratio
        && a.comp_makeup_db == b.comp_makeup_db
        && a.reverb_preset == b.reverb_preset
        && a.reverb_size == b.reverb_size
        && a.reverb_damp == b.reverb_damp
        && a.reverb_wet == b.reverb_wet
        && a.reverb_pre_delay_ms == b.reverb_pre_delay_ms
}

fn copy_params(src: &UMixFx, dst: &mut UMixFx) {
    dst.eq_enabled = src.eq_enabled;
    dst.comp_enabled = src.comp_enabled;
    dst.reverb_enabled = src.reverb_enabled;
    dst.eq_low_db = src.eq_low_db;
    dst.eq_mid_freq = src.eq_mid_freq;
    dst.eq_mid_db = src.eq_mid_db;
    dst.eq_high_db = src.eq_high_db;
    dst.comp_preset.clone_from(&src.comp_preset);
    dst.comp_threshold_db = src.comp_threshold_db;
    dst.comp_ratio = src.comp_ratio;
    dst.comp_makeup_db = src.comp_makeup_db;
    dst.reverb_preset.clone_from(&src.reverb_preset);
    dst.reverb_size = src.reverb_size;
    dst.reverb_damp = src.reverb_damp;
    dst.reverb_wet = src.reverb_wet;
    dst.reverb_pre_delay_ms = src.reverb_pre_delay_ms;
}

//! The renderer registry and shared render helpers (C# `Render/Renderers.cs`, and
//! `URenderSettings.Validate`).

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use openutau_core::ustx::{USingerType, UTrack};
use openutau_core::util::preferences;
use parking_lot::{Mutex, ReentrantMutex};

use crate::phrase::{RenderPhrase, PITCH_INTERVAL};
use crate::renderer::{RenderResult, Renderer};
use crate::sine::SineRenderer;

pub const CLASSIC: &str = "CLASSIC";
pub const WORLDLINE_R: &str = "WORLDLINE-R";
pub const WORLDLINE_R2: &str = "WORLDLINE-R2";
pub const WORLDLINE_R11: &str = "WORLDLINE-R1.1";
pub const ENUNU: &str = "ENUNU";
pub const VOGEN: &str = "VOGEN";
pub const DIFFSINGER: &str = "DIFFSINGER";
pub const VOICEVOX: &str = "VOICEVOX";

const CLASSIC_RENDERERS: [&str; 3] = [WORLDLINE_R, WORLDLINE_R11, CLASSIC];

pub fn supported_renderers(singer_type: USingerType) -> &'static [&'static str] {
    match singer_type {
        USingerType::Classic => &CLASSIC_RENDERERS,
        USingerType::Enunu => &[ENUNU],
        USingerType::Vogen => &[VOGEN],
        USingerType::DiffSinger => &[DIFFSINGER],
        USingerType::Voicevox => &[VOICEVOX],
    }
}

pub fn renderer_options() -> Vec<&'static str> {
    CLASSIC_RENDERERS.to_vec()
}

pub fn default_renderer(singer_type: USingerType) -> Option<String> {
    let preferred = preferences::get().default_renderer.clone();
    if singer_type == USingerType::Classic && CLASSIC_RENDERERS.contains(&preferred.as_str()) {
        return Some(preferred);
    }
    supported_renderers(singer_type).first().map(|r| r.to_string())
}

/// Creates the renderers this crate implements. ENUNU, VOGEN, DIFFSINGER and VOICEVOX live in
/// other crates, which the application registers with [`register_renderer`]. Any other
/// WORLDLINE-* id renders as Worldline-R.
fn create_renderer(id: &str) -> Option<Arc<dyn Renderer>> {
    use crate::classic::{ClassicRenderer, WorldlineRenderer, WorldlineVersion};
    let renderer: Arc<dyn Renderer> = match id {
        CLASSIC => Arc::new(ClassicRenderer::new()),
        WORLDLINE_R2 => Arc::new(WorldlineRenderer::new(WorldlineVersion::R2)),
        WORLDLINE_R11 => Arc::new(WorldlineRenderer::new(WorldlineVersion::R11)),
        _ if id.starts_with(&WORLDLINE_R[..9]) => Arc::new(WorldlineRenderer::new(WorldlineVersion::R1)),
        _ => return None,
    };
    Some(renderer)
}

static RENDER_POOL: Lazy<rayon::ThreadPool> = Lazy::new(|| {
    let threads = preferences::get().num_render_threads.max(1) as usize;
    rayon::ThreadPoolBuilder::new().num_threads(threads).thread_name(|i| format!("render-{i}")).build().expect("render thread pool")
});

/// The worker pool for parallel resampling, sized by the render thread preference at first use.
pub(crate) fn render_pool() -> &'static rayon::ThreadPool {
    &RENDER_POOL
}

static RENDERER_CACHE: Lazy<Mutex<HashMap<String, Option<Arc<dyn Renderer>>>>> = Lazy::new(Default::default);

/// One instance per renderer id. Renderers are stateless or serialize themselves, so tracks
/// share them.
pub fn get_or_create(id: &str) -> Option<Arc<dyn Renderer>> {
    RENDERER_CACHE.lock().entry(id.to_string()).or_insert_with(|| create_renderer(id)).clone()
}

/// Registers a renderer implemented outside this crate (Hifisampler, DiffSinger, ...).
pub fn register_renderer(id: &str, renderer: Arc<dyn Renderer>) {
    RENDERER_CACHE.lock().insert(id.to_string(), Some(renderer));
}

/// The renderer a track renders with: the sine fallback when its singer is missing (or none
/// when the fallback is off), else its configured renderer.
pub fn renderer_for(track: &UTrack) -> Option<Arc<dyn Renderer>> {
    if SineRenderer::is_fallback_active(track) {
        return SineRenderer::renderer_for(track);
    }
    get_or_create(track.renderer_settings.renderer.as_deref()?)
}

/// Port of `URenderSettings.Validate`: fills in the default renderer, resampler and wavtool.
pub fn validate_render_settings(track: &mut UTrack) {
    let settings = &mut track.renderer_settings;
    let singer = track.singer_ref.as_ref();
    if singer.map_or(true, |s| !s.found()) {
        settings.renderer = None;
        settings.resampler = None;
        settings.wavtool = None;
    }
    if singer.map_or(true, |s| !s.found() || !s.loaded()) {
        return;
    }
    let singer_type = singer.unwrap().singer_type();
    if settings.renderer.as_deref().map_or(true, str::is_empty) {
        settings.renderer = default_renderer(singer_type);
    }
    if settings.renderer.as_deref() == Some(CLASSIC) {
        let prefs = preferences::get();
        if settings.resampler.as_deref().map_or(true, str::is_empty) {
            settings.resampler =
                Some(prefs.default_resamplers.get(CLASSIC).cloned().unwrap_or_else(|| crate::classic::FALLBACK_RESAMPLER.to_string()));
        }
        if settings.wavtool.as_deref().map_or(true, str::is_empty) {
            settings.wavtool =
                Some(prefs.default_wavtools.get(CLASSIC).cloned().unwrap_or_else(|| crate::classic::FALLBACK_WAVTOOL.to_string()));
        }
    } else {
        settings.wavtool = None;
    }
}

static CACHE_LOCKS: Lazy<Mutex<HashMap<String, Arc<ReentrantMutex<()>>>>> = Lazy::new(Default::default);

/// A per-cache-file lock, so concurrent renders of the same phrase write the file once.
pub fn cache_lock(key: &str) -> Arc<ReentrantMutex<()>> {
    CACHE_LOCKS.lock().entry(key.to_string()).or_default().clone()
}

/// Scales the samples by the phrase's dynamics curve, ramping linearly between its 5-tick points.
pub fn apply_dynamics(phrase: &RenderPhrase, result: &mut RenderResult) {
    let (Some(dynamics), Some(samples)) = (phrase.dynamics.as_ref(), result.samples.as_mut()) else {
        return;
    };
    let mut start_tick = phrase.pitch_start_tick();
    let start_ms = result.position_ms - result.leading_ms;
    let mut start_sample = 0i64;
    for i in 0..dynamics.len() {
        let end_tick = start_tick + PITCH_INTERVAL;
        let end_ms = phrase.time_axis.tick_pos_to_ms_pos(end_tick as f64);
        let end_sample = (((end_ms - start_ms) / 1000.0 * 44100.0) as i64).min(samples.len() as i64);
        let a = dynamics[i];
        let b = dynamics.get(i + 1).copied().unwrap_or(a);
        for j in start_sample.max(0)..end_sample {
            samples[j as usize] *= a + (b - a) * (j - start_sample) as f32 / (end_sample - start_sample) as f32;
        }
        start_tick = end_tick;
        start_sample = end_sample;
    }
}

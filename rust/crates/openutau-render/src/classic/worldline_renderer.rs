use std::path::Path;
use std::sync::Arc;

use once_cell::sync::Lazy;
use openutau_audio::format::{get_mono_samples, open_file, write_mono16_wav};
use openutau_core::ustx::{abbr, UExpressionDescriptor};
use openutau_core::util::music_math;
use openutau_core::util::path_manager::PathManager;
use openutau_worldline::synth::{PhraseCurves, PhraseSynth, Placement, Segment, SAMPLE_RATE};
use parking_lot::RwLock;
use rayon::prelude::*;

use super::worldline_resampler::{flag, note_region, synth_request_failure, LoadedSource};
use super::ResamplerItem;
use crate::phrase::RenderPhrase;
use crate::renderer::{missing_package, CancellationToken, RenderContext, RenderResult, Renderer};
use crate::renderers::{apply_dynamics, cache_lock, render_pool, WORLDLINE_R, WORLDLINE_R11, WORLDLINE_R2};

pub const HNSEP_PACKAGE_ID: &str = "hnsep_240512";
pub const R2_VOCODER_PACKAGE_ID: &str = "pc_nsf_hifigan_44.1k_hop512_128bin_2025.02";
const R2_HOP_SIZE: usize = 512;

/// Harmonic/noise separation for Worldline-R1.1 (C# `Analysis/Hnsep.cs` with
/// `Analysis/HnsepCache.cs`), implemented with ONNX outside this crate.
pub trait HarmonicSeparator: Send + Sync {
    fn sample_rate(&self) -> i32;
    /// The harmonic part of the whole source file `source_file`, whose `samples` are at
    /// [`HarmonicSeparator::sample_rate`], as long as `samples`. Keeping the `_hnsep` cache next
    /// to the source is the implementation's job.
    fn harmonic(&self, source_file: &str, samples: &[f32]) -> anyhow::Result<Vec<f32>>;
}

/// Worldline-R2's neural half (C# `Resources.mel` and the vocoder package), implemented with
/// ONNX outside this crate.
pub trait WorldlineR2Vocoder: Send + Sync {
    /// WORLD features to audio at a hop of 512 samples: `f0` (Hz) holds one value per frame,
    /// `sp_env` and `ap` one row of `sp_size` per frame.
    fn synthesize(&self, f0: &[f32], sp_env: &[f32], ap: &[f32], sp_size: usize) -> anyhow::Result<Vec<f32>>;
}

static HARMONIC_SEPARATOR: Lazy<RwLock<Option<Arc<dyn HarmonicSeparator>>>> = Lazy::new(Default::default);
static R2_VOCODER: Lazy<RwLock<Option<Arc<dyn WorldlineR2Vocoder>>>> = Lazy::new(Default::default);

/// Installs the separator Worldline-R1.1 renders with, once its package is loaded.
pub fn register_harmonic_separator(separator: Arc<dyn HarmonicSeparator>) {
    *HARMONIC_SEPARATOR.write() = Some(separator);
}

/// Installs the vocoder Worldline-R2 renders with, once its package is loaded.
pub fn register_worldline_r2_vocoder(vocoder: Arc<dyn WorldlineR2Vocoder>) {
    *R2_VOCODER.write() = Some(vocoder);
}

const SUPPORTED_EXPRESSIONS: [&str; 16] = [
    abbr::DYN,
    abbr::PITD,
    abbr::CLR,
    abbr::CLRY,
    abbr::XSY,
    abbr::SHFT,
    abbr::VEL,
    abbr::VOL,
    abbr::MOD,
    abbr::MODP,
    abbr::ALT,
    abbr::GENC,
    abbr::BREC,
    abbr::TENC,
    abbr::VOIC,
    abbr::DIR,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldlineVersion {
    /// Worldline-R: WORLD synthesis, 10 ms frames.
    R1,
    /// Worldline-R1.1: hnsep features, WORLD's periodic half and continuous noise, 5 ms frames.
    R11,
    /// Worldline-R2: WORLD features into the vocoder package, at its hop of 512.
    R2,
}

impl WorldlineVersion {
    fn hop_size(self) -> i32 {
        match self {
            Self::R1 => 441,
            Self::R11 => 220,
            Self::R2 => R2_HOP_SIZE as i32,
        }
    }

    /// The C# version number, part of the cache file names.
    fn number(self) -> i32 {
        match self {
            Self::R1 => 10,
            Self::R11 => 11,
            Self::R2 => 20,
        }
    }
}

/// Phrase synthesis of classic voicebanks (C# `Classic/WorldlineRenderer.cs`).
pub struct WorldlineRenderer {
    version: WorldlineVersion,
    frame_ms: f64,
}

impl WorldlineRenderer {
    pub fn new(version: WorldlineVersion) -> Self {
        Self { version, frame_ms: version.hop_size() as f64 * 1000.0 / SAMPLE_RATE as f64 }
    }

    /// `None` when cancelled.
    fn synthesize(&self, phrase: &RenderPhrase, items: &[ResamplerItem], estimated_length_ms: f64, cancellation: &CancellationToken) -> anyhow::Result<Option<Vec<f32>>> {
        let separator = match self.version {
            WorldlineVersion::R11 => Some(HARMONIC_SEPARATOR.read().clone().ok_or_else(|| missing_package(&[HNSEP_PACKAGE_ID]))?),
            _ => None,
        };
        let mut synth = PhraseSynth::new(SAMPLE_RATE, self.version.hop_size(), 2048);
        let Some(segments) = analyze_segments(&synth, items, separator.as_deref(), cancellation)? else {
            return Ok(None);
        };
        for (item, segment) in items.iter().zip(segments) {
            synth.add_segment(segment, &placement(phrase, item)?);
        }

        let frames = (estimated_length_ms / self.frame_ms).ceil() as usize;
        let around_half = |x: f64| 0.5 + 0.005 * x;
        synth.set_curves(PhraseCurves {
            f0: self.sample_curve(phrase, Some(&*phrase.pitches), 0.0, frames, |x| music_math::tone_to_freq(x * 0.01)),
            gender: self.sample_curve(phrase, phrase.gender.as_deref(), 0.5, frames, around_half),
            tension: self.sample_curve(phrase, phrase.tension.as_deref(), 0.5, frames, around_half),
            breathiness: self.sample_curve(phrase, phrase.breathiness.as_deref(), 0.5, frames, around_half),
            voicing: self.sample_curve(phrase, phrase.voicing.as_deref(), 1.0, frames, |x| 0.01 * x),
        });
        let samples = match self.version {
            WorldlineVersion::R1 => synth.synth(),
            WorldlineVersion::R11 => synth.synth_continuous_noise(phrase.hash),
            WorldlineVersion::R2 => synthesize_r2(&synth)?,
        };
        Ok(Some(samples))
    }

    /// Curve values on the synthesis frames. Frames past the curve stay 0, as in C#.
    fn sample_curve(&self, phrase: &RenderPhrase, curve: Option<&Vec<f32>>, default_value: f64, length: usize, convert: impl Fn(f64) -> f64) -> Vec<f64> {
        let Some(curve) = curve else {
            return vec![default_value; length];
        };
        let start_ms = phrase.position_ms - phrase.leading_ms;
        let start_tick = phrase.position - phrase.leading;
        (0..length)
            .map(|i| {
                let ticks = phrase.time_axis.ms_pos_to_tick_pos(start_ms + i as f64 * self.frame_ms) - start_tick;
                let index = ((ticks as f64 / 5.0) as i64).max(0) as usize;
                curve.get(index).map_or(0.0, |&v| convert(v as f64))
            })
            .collect()
    }
}

/// Analyzes the requests in parallel on the render pool; the earliest failing request's error
/// wins. `None` when cancelled.
fn analyze_segments(
    synth: &PhraseSynth,
    items: &[ResamplerItem],
    separator: Option<&dyn HarmonicSeparator>,
    cancellation: &CancellationToken,
) -> anyhow::Result<Option<Vec<Segment>>> {
    let results: Vec<anyhow::Result<Option<Segment>>> = render_pool().install(|| {
        items
            .par_iter()
            .map(|item| if cancellation.is_cancelled() { Ok(None) } else { analyze_segment(synth, item, separator).map(Some) })
            .collect()
    });
    if cancellation.is_cancelled() {
        return Ok(None);
    }
    results.into_iter().collect()
}

fn analyze_segment(synth: &PhraseSynth, item: &ResamplerItem, separator: Option<&dyn HarmonicSeparator>) -> anyhow::Result<Segment> {
    let source = LoadedSource::load(&item.input_file)?;
    let harmonic = match separator {
        Some(separator) if !source.samples.is_empty() => {
            anyhow::ensure!(
                separator.sample_rate() == SAMPLE_RATE,
                "hnsep model sample rate {} Hz, expected {SAMPLE_RATE} Hz.",
                separator.sample_rate()
            );
            let harmonic = separator.harmonic(&item.input_file, &source.samples)?;
            anyhow::ensure!(harmonic.len() == source.samples.len(), "harmonic and samples differ in length");
            Some(harmonic)
        }
        _ => None,
    };
    synth
        .analyze(&source.audio(harmonic.as_deref()), &note_region(item), item.volume, flag(item, "P", 86))
        .map_err(|e| synth_request_failure(e, &item.input_file, &item.phone.phoneme))
}

fn phrase_start_ms(phrase: &RenderPhrase) -> f64 {
    phrase.position_ms - phrase.leading_ms
}

fn item_start_ms(phrase: &RenderPhrase, item: &ResamplerItem) -> f64 {
    item.phone.position_ms - item.phone.leading_ms - phrase_start_ms(phrase)
}

fn placement(phrase: &RenderPhrase, item: &ResamplerItem) -> anyhow::Result<Placement> {
    let envelope = &item.phone.envelope;
    anyhow::ensure!(envelope.len() >= 5, "Phone \"{}\" has no envelope.", item.phone.phoneme);
    Ok(Placement {
        pos_ms: item_start_ms(phrase, item),
        skip_ms: item.skip_over,
        length_ms: (envelope[4].0 - envelope[0].0) as f64,
        fade_in_ms: (envelope[1].0 - envelope[0].0) as f64,
        fade_out_ms: (envelope[4].0 - envelope[3].0) as f64,
    })
}

/// The phrase features padded for the mel model (4 frames before, a multiple of 16 in all) and
/// vocoded; the padding is cut and the ends eased over one hop.
fn synthesize_r2(synth: &PhraseSynth) -> anyhow::Result<Vec<f32>> {
    let vocoder = R2_VOCODER.read().clone().ok_or_else(|| missing_package(&[R2_VOCODER_PACKAGE_ID]))?;
    let features = synth.synth_features();
    let frames = features.frames;
    let sp_size = synth.config().fft_size as usize / 2 + 1;
    let padded_length = (((frames + 8 + 4) as f32 / 16.0).ceil() as usize) * 16;
    let left_padding = 4;

    let pad = |values: &[f64], row: usize, fill: f32| -> Vec<f32> {
        let mut padded = vec![fill; left_padding * row];
        padded.extend(values.iter().map(|&v| v as f32));
        padded.resize(padded_length * row, fill);
        padded
    };
    let f0 = pad(&features.f0, 1, 0.0);
    let sp_env = pad(&features.sp_env, sp_size, 0.0);
    let ap = pad(&features.ap, sp_size, 1.0);

    let audio = vocoder.synthesize(&f0, &sp_env, &ap, sp_size)?;
    let mut samples: Vec<f32> = audio.into_iter().skip(left_padding * R2_HOP_SIZE).take(frames * R2_HOP_SIZE).collect();
    let ease_samples = samples.len().min(R2_HOP_SIZE);
    for i in 0..ease_samples {
        samples[i] = (samples[i] as f64 * (i as f64 / ease_samples as f64)) as f32;
    }
    let tail = samples.len() - ease_samples;
    for i in 0..ease_samples {
        let gain = (ease_samples - i) as f64 / ease_samples as f64;
        samples[tail + i] = (samples[tail + i] as f64 * gain) as f32;
    }
    Ok(samples)
}

/// Direct phones play their source as is, over the synthesis.
fn add_directs(phrase: &RenderPhrase, items: &[ResamplerItem], phrase_samples: &mut [f32]) -> anyhow::Result<()> {
    for item in items.iter().filter(|item| item.phone.direct) {
        let Some(oto) = &item.phone.oto else {
            continue;
        };
        let start_index = (item_start_ms(phrase, item) / 1000.0 * 44100.0) as i64;
        let samples = get_mono_samples(&open_file(Path::new(&oto.file))?)?;
        let offset = (item.offset / 1000.0 * 44100.0) as i64;
        let cutoff = (item.cutoff / 1000.0 * 44100.0) as i64;
        let length = if cutoff >= 0 { samples.len() as i64 - offset - cutoff } else { -cutoff };
        let mut samples: Vec<f32> = samples.into_iter().skip(offset.max(0) as usize).take(length.max(0) as usize).collect();
        item.apply_envelope(&mut samples);
        let count = (samples.len() as i64).min(phrase_samples.len() as i64 - start_index);
        for i in 0..count.max(0) {
            if let Some(target) = usize::try_from(start_index + i).ok().and_then(|t| phrase_samples.get_mut(t)) {
                *target = samples[i as usize];
            }
        }
    }
    Ok(())
}

impl Renderer for WorldlineRenderer {
    fn name(&self) -> &str {
        match self.version {
            WorldlineVersion::R1 => WORLDLINE_R,
            WorldlineVersion::R11 => WORLDLINE_R11,
            WorldlineVersion::R2 => WORLDLINE_R2,
        }
    }

    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool {
        SUPPORTED_EXPRESSIONS.contains(&descriptor.abbr.as_str())
    }

    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult> {
        Ok(RenderResult {
            samples: None,
            leading_ms: phrase.leading_ms,
            position_ms: phrase.position_ms,
            estimated_length_ms: phrase.duration_ms + phrase.leading_ms,
        })
    }

    fn renders_concurrently(&self, _phrase: &RenderPhrase) -> bool {
        self.version != WorldlineVersion::R2
    }

    fn render(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult> {
        let shared = Arc::new(phrase.clone());
        let items = phrase.phones.iter().map(|phone| ResamplerItem::new(&shared, phone)).collect::<anyhow::Result<Vec<_>>>()?;
        let mut result = self.layout(phrase)?;
        let wav_path = PathManager::inst().cache_path.join(format!("wdl-v{}-{:016x}.wav", self.version.number(), phrase.hash));
        phrase.add_cache_file(&wav_path);
        let phonemes: Vec<&str> = phrase.phones.iter().map(|p| p.phoneme.as_str()).collect();
        let progress_info = format!("Track {}: {} {}", context.track_no + 1, self.name(), phonemes.join(" "));
        context.progress.complete(0, &progress_info);

        let lock = cache_lock(&wav_path.to_string_lossy());
        {
            let _guard = lock.lock();
            if wav_path.is_file() {
                result.samples = Some(get_mono_samples(&open_file(&wav_path)?)?);
            }
        }
        if result.samples.is_none() {
            let Some(mut samples) = self.synthesize(phrase, &items, result.estimated_length_ms, context.cancellation)? else {
                return Ok(result);
            };
            add_directs(phrase, &items, &mut samples)?;
            // Written before returning: a detached write would race a cold re-render's read.
            {
                let _guard = lock.lock();
                if let Err(e) = write_mono16_wav(&wav_path, &samples) {
                    log::error!("Failed to write cache file: {}: {e:#}", wav_path.display());
                }
            }
            result.samples = Some(samples);
        }
        context.progress.complete(phrase.phones.len() as i32, &progress_info);
        if result.samples.is_some() {
            apply_dynamics(phrase, &mut result);
        }
        Ok(result)
    }
}

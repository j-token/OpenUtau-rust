// Ported from hifisampler's backend/resampler.py (https://github.com/openhachimi/hifisampler),
// licensed under the Apache License 2.0; see LICENSE in OpenUtau.Core/Classic/Hifisampler.
// Modified for OpenUtau: translated to Rust, reading OpenUtau's resampler arguments.

//! hifisampler (openhachimi/hifisampler backend/resampler.py) for one note (C#
//! `Classic/Hifisampler/*` and `Classic/HifisamplerResampler.cs`): the source's log mel is
//! stretched to the requested length and voiced by pc-nsf-hifigan at the note's pitch. Kept in
//! the Python's order so the two can be read side by side.

pub mod config;
pub mod dsp;
pub mod features;
pub mod growl;
pub mod mel;
pub mod post_process;
pub mod rd_tension;
pub mod timing;

use std::path::{Path, PathBuf};

use anyhow::bail;
use rand::Rng;

use openutau_audio::format::{get_mono_samples, open_file, write_mono16_wav};
use openutau_classic::frq::Frq;
use openutau_classic::resampler_manifest::ResamplerManifest;
use openutau_core::util::path_manager::PathManager;
use openutau_render::classic::{Resampler, ResamplerItem, HIFISAMPLER_RESAMPLER};
use openutau_render::renderer::MessageCustomizableError;
use openutau_render::renderers::cache_lock;
use openutau_worldline::synth::{self, FrqContour, SynthRequestError, RESAMPLER_VOICED_F0};
use openutau_worldline::AnalysisConfig;

use crate::analysis::{hnsep::Hnsep, hnsep_cache};
use crate::pc_nsf_hifigan::PcNsfHifigan;

use config::HifiSamplerConfig;
use features::Features;
use mel::MelSpectrogram;
use post_process::NoteOutput;
use timing::{ConsonantExceedsCutoff, Flags, NoteTiming};

/// One note through hifisampler. `item.modulation` is unused, as in hifisampler.
pub fn resample(item: &ResamplerItem, config: &HifiSamplerConfig) -> anyhow::Result<Vec<f32>> {
    let vocoder = PcNsfHifigan::instance()?;
    config.validate(&vocoder.config)?;

    // Read at 44.1 kHz, as WorldlineResampler reads its input.
    let wave = get_mono_samples(&open_file(Path::new(&item.input_file))?)?;
    if wave.is_empty() {
        bail!("Empty samples in {}.", item.input_file);
    }

    let flags = Flags::new(&item.flags);
    let mel_frames = MelSpectrogram::frame_count(wave.len(), config.origin_hop_size);
    let timing =
        NoteTiming::new(config, mel_frames, item.velocity, item.offset, item.consonant, item.cutoff, item.dur_required, flags.has("e"))?;
    let curves = timing.source_curves(
        item.tension.as_deref(),
        item.breathiness.as_deref(),
        item.voicing.as_deref(),
        item.gender.as_deref(),
        item.tone,
        &item.pitches,
        item.tempo,
        config.origin_hop_size,
    );
    let features = Features::generate(
        &wave,
        &curves,
        config,
        |x| {
            let hnsep = Hnsep::instance()?;
            hnsep_cache::harmonic(&item.input_file, x, |s| hnsep.harmonic(s))
        },
        || Ok(source_f0(&item.input_file, &wave, rd_tension::HOP as i32)),
    )?;
    let mut mel_render = timing.render_mel(&features.mel);
    let times = timing.source_times();
    let mut rng = NormalNoise::default();
    for j in 0..times.len().saturating_sub(1) {
        if times[j + 1] - times[j] <= 0.5 * timing.thop {
            for v in &mut mel_render[j] {
                *v += rng.next() * 0.1;
            }
        }
    }

    let t: Vec<f64> = (0..mel_render.len()).map(|i| i as f64 * timing.thop).collect();
    let pitch_render = timing::render_pitch(&item.pitches, item.tone, item.tempo, timing.new_start, &t);
    let f0: Vec<f32> = pitch_render.iter().map(|p| (440.0 * 2f64.powf((p - 69.0) / 12.0)) as f32).collect();

    let bins = mel_render.first().map_or(config.n_mels, Vec::len);
    let wav_con = vocoder.synthesize(mel_render.concat(), bins, f0)?;
    let cut_start = wav_con.len().min((timing.new_start * config.sample_rate as f64).max(0.0) as usize);
    let cut_end = ((timing.new_end * config.sample_rate as f64).max(0.0) as usize).clamp(cut_start, wav_con.len());
    let render = wav_con[cut_start..cut_end].to_vec();

    // Worldline's auto gain: the whole source's peak, and the voiced ratio of the kept frames from
    // the source f0 (its .frq when there is one), on Worldline's resampler frames.
    let wav_max = dsp::max_abs_f32(&wave);
    let voiced_ratio = || {
        let analysis = AnalysisConfig::new(config.sample_rate, 441, 2048);
        let f0_source = source_f0(&item.input_file, &wave, 441);
        timing.voiced_ratio(&f0_source, analysis.frame_ms / 1000.0, RESAMPLER_VOICED_F0)
    };
    let note = NoteOutput {
        flags: &flags,
        pitch_render: &pitch_render,
        t: &t,
        new_start: timing.new_start,
        new_end: timing.new_end,
        length_req: timing.length_req,
        volume: item.volume,
        growl: item.growl.as_deref(),
        tempo: item.tempo,
        wav_max,
    };
    Ok(post_process::apply(render, features.scale, config, &note, voiced_ratio))
}

/// Worldline's source f0 at 44.1 kHz, from the source's .frq when there is one.
fn source_f0(input_file: &str, wave: &[f32], hop_size: i32) -> Vec<f64> {
    let frq = Frq::load(input_file).unwrap_or_else(|e| {
        log::error!("Failed to load frq file of {input_file}: {e:#}");
        None
    });
    let contour = frq.as_ref().map(|frq| FrqContour { f0: &frq.f0, hop_size: frq.hop_size });
    synth::source_f0(wave, &AnalysisConfig::new(synth::SAMPLE_RATE, hop_size, 2048), contour)
}

/// Normal noise by the Marsaglia polar method, as the C#.
#[derive(Default)]
struct NormalNoise {
    spare: Option<f64>,
}

impl NormalNoise {
    fn next(&mut self) -> f32 {
        if let Some(spare) = self.spare.take() {
            return spare as f32;
        }
        let mut rng = rand::thread_rng();
        loop {
            let u: f64 = rng.gen::<f64>() * 2.0 - 1.0;
            let v: f64 = rng.gen::<f64>() * 2.0 - 1.0;
            let s = u * u + v * v;
            if s < 1.0 && s != 0.0 {
                let factor = (-2.0 * s.ln() / s).sqrt();
                self.spare = Some(v * factor);
                return (u * factor) as f32;
            }
        }
    }
}

/// The built-in port of hifisampler (C# `HifisamplerResampler`).
pub struct HifisamplerResampler {
    file_path: PathBuf,
    manifest: ResamplerManifest,
}

impl HifisamplerResampler {
    pub fn new() -> Self {
        // Nothing is executed from here: no_wrapper_script makes the wavtools call do_resampler.
        Self { file_path: PathManager::inst().root_path.join(HIFISAMPLER_RESAMPLER), manifest: ResamplerManifest::default() }
    }
}

impl Default for HifisamplerResampler {
    fn default() -> Self {
        Self::new()
    }
}

/// Oto errors as the message the UI translates, naming the phoneme.
fn oto_failure(error: anyhow::Error, phoneme: &str) -> anyhow::Error {
    let (description, key) = if let Some(e) = error.downcast_ref::<SynthRequestError>() {
        match e {
            SynthRequestError::CutOffExceedDuration => ("cutoff exceeds audio duration", "cutoffexceedduration"),
            SynthRequestError::CutOffBeforeOffset => ("cutoff before offset", "cutoffbeforeoffset"),
            _ => return error,
        }
    } else if error.is::<ConsonantExceedsCutoff>() {
        ("consonant exceeds cutoff", "consonantexceedscutoff")
    } else {
        return error;
    };
    MessageCustomizableError::new(
        format!("Failed to render\n Oto error: {description} \n{phoneme}"),
        format!("<translate:errors.failed.synth.{key}>\n{phoneme}"),
        Some(error.to_string()),
    )
    .into()
}

impl Resampler for HifisamplerResampler {
    /// Part of the resampler item hash, so it must not change.
    fn name(&self) -> &str {
        HIFISAMPLER_RESAMPLER
    }

    fn file_path(&self) -> Option<&Path> {
        Some(&self.file_path)
    }

    fn is_built_in(&self) -> bool {
        true
    }

    fn uses_curves(&self) -> bool {
        true
    }

    fn uses_growl(&self) -> bool {
        true
    }

    fn supports_flag(&self, _abbr: &str) -> bool {
        true
    }

    fn no_wrapper_script(&self) -> bool {
        true
    }

    fn manifest(&self) -> Option<&ResamplerManifest> {
        Some(&self.manifest)
    }

    fn do_resampler(&self, item: &ResamplerItem) -> anyhow::Result<Vec<f32>> {
        resample(item, &HifiSamplerConfig::default()).map_err(|e| oto_failure(e, &item.phone.phoneme))
    }

    fn do_resampler_returns_file(&self, item: &ResamplerItem) -> anyhow::Result<PathBuf> {
        let samples = self.do_resampler(item)?;
        let lock = cache_lock(&item.output_file.to_string_lossy());
        let _guard = lock.lock();
        write_mono16_wav(&item.output_file, &samples)?;
        Ok(item.output_file.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resampler_reads_curves_and_growl_and_takes_every_flag() {
        let resampler = HifisamplerResampler::new();

        assert_eq!(resampler.name(), "hifisampler");
        assert!(resampler.is_built_in() && resampler.uses_curves() && resampler.uses_growl() && resampler.no_wrapper_script());
        assert!(resampler.supports_flag("anything"));
        assert!(resampler.file_path().unwrap().ends_with("hifisampler"));
    }

    #[test]
    fn oto_errors_become_translatable_messages_naming_the_phoneme() {
        let consonant = oto_failure(ConsonantExceedsCutoff.into(), "ka");
        let other = oto_failure(anyhow::anyhow!("disk"), "ka");

        let custom = consonant.downcast_ref::<MessageCustomizableError>().unwrap();
        assert_eq!(custom.message, "Failed to render\n Oto error: consonant exceeds cutoff \nka");
        assert_eq!(custom.translatable_message, "<translate:errors.failed.synth.consonantexceedscutoff>\nka");
        assert_eq!(other.to_string(), "disk");
    }

    #[test]
    fn normal_noise_has_unit_variance() {
        let mut noise = NormalNoise::default();

        let samples: Vec<f64> = (0..20000).map(|_| noise.next() as f64).collect();

        let mean = samples.iter().sum::<f64>() / samples.len() as f64;
        let variance = samples.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / samples.len() as f64;
        assert!(mean.abs() < 0.05);
        assert!((variance - 1.0).abs() < 0.05);
    }
}

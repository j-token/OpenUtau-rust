use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use openutau_audio::format::{get_mono_samples, open_file, write_mono16_wav};
use openutau_classic::frq::Frq;
use openutau_classic::resampler_manifest::ResamplerManifest;
use openutau_core::ustx::UExpressionDescriptor;
use openutau_worldline::synth::{self, FrqContour, NoteRegion, ResampleRequest, ResamplerFlags, SourceAudio, SynthRequestError};

use super::{ResamplerItem, Resampler, WORLDLINE_RESAMPLER};
use crate::renderer::MessageCustomizableError;
use crate::renderers::cache_lock;

/// The built-in resampler (C# `Classic/WorldlineResampler.cs` and `Worldline.Resample`).
pub struct WorldlineResampler {
    manifest: ResamplerManifest,
}

impl WorldlineResampler {
    pub fn new() -> Self {
        let expressions = IndexMap::from([
            ("ten".to_string(), UExpressionDescriptor::numerical_with_flag("tension", "ten", -100.0, 100.0, 0.0, "Mt")),
            ("brea".to_string(), UExpressionDescriptor::numerical_with_flag("breathiness", "brea", -100.0, 100.0, 0.0, "Mb")),
            ("voi".to_string(), UExpressionDescriptor::numerical_with_flag("voicing", "voi", 0.0, 100.0, 100.0, "Mv")),
        ]);
        Self { manifest: ResamplerManifest { expressions, expression_filter: false, files: Vec::new() } }
    }
}

impl Default for WorldlineResampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Resampler for WorldlineResampler {
    fn name(&self) -> &str {
        WORLDLINE_RESAMPLER
    }

    fn is_built_in(&self) -> bool {
        true
    }

    fn uses_curves(&self) -> bool {
        true
    }

    fn supports_flag(&self, _abbr: &str) -> bool {
        true
    }

    fn manifest(&self) -> Option<&ResamplerManifest> {
        Some(&self.manifest)
    }

    fn do_resampler(&self, item: &ResamplerItem) -> anyhow::Result<Vec<f32>> {
        let source = LoadedSource::load(&item.input_file)?;
        let request = ResampleRequest {
            region: note_region(item),
            tone: item.tone,
            tempo: item.tempo,
            pitches: &item.pitches,
            gender: item.gender.as_deref(),
            tension: item.tension.as_deref(),
            breathiness: item.breathiness.as_deref(),
            voicing: item.voicing.as_deref(),
            flags: ResamplerFlags {
                gender: flag(item, "g", 0),
                tension: flag(item, "Mt", 0),
                breathiness: flag(item, "Mb", 0),
                voicing: flag(item, "Mv", 100),
                peak_comp: flag(item, "P", 86),
            },
            volume: item.volume,
            direct: item.phone.direct,
        };
        synth::resample(&source.audio(None), &request).map_err(|e| synth_request_failure(e, &item.input_file, &item.phone.phoneme))
    }

    fn do_resampler_returns_file(&self, item: &ResamplerItem) -> anyhow::Result<PathBuf> {
        let samples = self.do_resampler(item)?;
        let lock = cache_lock(&item.output_file.to_string_lossy());
        let _guard = lock.lock();
        write_mono16_wav(&item.output_file, &samples)?;
        Ok(item.output_file.clone())
    }
}

/// A source file at 44.1 kHz with its .frq contour, as `SynthSegment` reads it.
pub(crate) struct LoadedSource {
    pub samples: Vec<f32>,
    frq: Option<Frq>,
}

impl LoadedSource {
    pub fn load(input_file: &str) -> anyhow::Result<Self> {
        let samples = get_mono_samples(&open_file(Path::new(input_file))?)?;
        let frq = match Frq::load(input_file) {
            Ok(frq) => frq,
            Err(e) => {
                log::error!("Failed to load frq file of {input_file}: {e:#}");
                None
            }
        };
        Ok(Self { samples, frq })
    }

    pub fn audio<'a>(&'a self, harmonic: Option<&'a [f32]>) -> SourceAudio<'a> {
        SourceAudio {
            samples: &self.samples,
            frq: self.frq.as_ref().map(|frq| FrqContour { f0: &frq.f0, hop_size: frq.hop_size }),
            harmonic,
        }
    }
}

pub(crate) fn note_region(item: &ResamplerItem) -> NoteRegion {
    NoteRegion {
        offset: item.offset,
        cutoff: item.cutoff,
        consonant: item.consonant,
        velocity: item.velocity,
        dur_required: item.dur_required,
    }
}

/// The value of the first flag named `name`, as C# `GetFlag`.
pub(crate) fn flag(item: &ResamplerItem, name: &str, default_value: i32) -> i32 {
    item.flags.iter().find(|f| f.0 == name).and_then(|f| f.1).unwrap_or(default_value)
}

/// Oto errors as the messages the UI translates.
pub(crate) fn synth_request_failure(error: SynthRequestError, input_file: &str, phoneme: &str) -> anyhow::Error {
    let (description, key) = match error {
        SynthRequestError::EmptySamples => return anyhow::anyhow!("Empty samples in {input_file}."),
        SynthRequestError::CutOffExceedDuration => ("cutoff exceeds audio duration", "cutoffexceedduration"),
        SynthRequestError::CutOffBeforeOffset => ("cutoff before offset", "cutoffbeforeoffset"),
    };
    MessageCustomizableError::new(
        format!("Failed to render\n Oto error: {description} \n{phoneme}"),
        format!("<translate:errors.failed.synth.{key}>\n{phoneme}"),
        Some(error.to_string()),
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_offers_tension_breathiness_and_voicing_as_flags() {
        let resampler = WorldlineResampler::new();

        let manifest = resampler.manifest().unwrap();

        let flags: Vec<_> = manifest.expressions.values().map(|d| (d.abbr.as_str(), d.flag(), d.default_value)).collect();
        assert_eq!(flags, vec![("ten", "Mt", 0.0), ("brea", "Mb", 0.0), ("voi", "Mv", 100.0)]);
        assert!(!manifest.expression_filter);
    }

    #[test]
    fn cutoff_errors_carry_the_translatable_oto_message() {
        let error = synth_request_failure(SynthRequestError::CutOffBeforeOffset, "a.wav", "ka");

        let custom = error.downcast_ref::<MessageCustomizableError>().unwrap();
        assert_eq!(custom.message, "Failed to render\n Oto error: cutoff before offset \nka");
        assert_eq!(custom.translatable_message, "<translate:errors.failed.synth.cutoffbeforeoffset>\nka");
    }
}

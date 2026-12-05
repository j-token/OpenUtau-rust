use std::path::Path;
use std::sync::Arc;

use openutau_audio::format::{get_mono_samples, open_file, write_wav16};
use openutau_core::ustx::{abbr, SingerRef, UExpressionDescriptor, URenderSettings};
use openutau_core::util::path_manager::PathManager;
use rayon::prelude::*;

use super::sharp_wavtool::{SharpWavtool, NAME_CONVERGENCE, NAME_SIMPLE};
use super::tools::{voicebank_files, ToolsManager};
use super::{ResamplerItem, Wavtool};
use crate::phrase::RenderPhrase;
use crate::renderer::{RenderContext, RenderResult, Renderer};
use crate::renderers::{apply_dynamics, cache_lock, render_pool, CLASSIC};

const SUPPORTED_EXPRESSIONS: [&str; 20] = [
    abbr::DYN,
    abbr::PITD,
    abbr::CLR,
    abbr::CLRY,
    abbr::XSY,
    abbr::ENG,
    abbr::VEL,
    abbr::VOL,
    abbr::ATK,
    abbr::DEC,
    abbr::MOD,
    abbr::MODP,
    abbr::ALT,
    abbr::DIR,
    abbr::SHFT,
    abbr::GENC,
    abbr::TENC,
    abbr::BREC,
    abbr::VOIC,
    abbr::GRWC,
];

/// Resampler + wavtool rendering (C# `Classic/ClassicRenderer.cs`).
#[derive(Default)]
pub struct ClassicRenderer;

impl ClassicRenderer {
    pub fn new() -> Self {
        Self
    }

    fn resampler_items(phrase: &RenderPhrase) -> anyhow::Result<Vec<ResamplerItem>> {
        let phrase = Arc::new(phrase.clone());
        phrase.phones.iter().map(|phone| ResamplerItem::new(&phrase, phone)).collect()
    }

    fn render_internal(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult> {
        let items = Self::resampler_items(phrase)?;
        render_pool().install(|| {
            items.par_iter().try_for_each(|item| -> anyhow::Result<()> {
                if !context.cancellation.is_cancelled() && !item.output_file.is_file() {
                    resample(item)?;
                }
                context.progress.complete(1, &format!("Track {}: {} \"{}\"", context.track_no + 1, item.resampler.name(), item.phone.phoneme));
                Ok(())
            })
        })?;
        let mut result = self.layout(phrase)?;
        result.samples = SharpWavtool::new(true).concatenate(&items, Path::new(""), context.cancellation)?;
        if result.samples.is_some() {
            apply_dynamics(phrase, &mut result);
        }
        Ok(result)
    }

    fn render_external(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult> {
        let items = Self::resampler_items(phrase)?;
        let phonemes: Vec<&str> = phrase.phones.iter().map(|p| p.phoneme.as_str()).collect();
        let progress_info =
            format!("Track {} : {} \"{}\"", context.track_no + 1, phrase.wavtool.as_deref().unwrap_or(""), phonemes.join(" "));
        context.progress.complete(0, &progress_info);
        let wav_path = PathManager::inst().cache_path.join(format!("cat-{:016x}.wav", phrase.hash));
        phrase.add_cache_file(&wav_path);
        let mut result = self.layout(phrase)?;
        if wav_path.is_file() {
            match open_file(&wav_path).and_then(|f| get_mono_samples(&f)) {
                Ok(samples) => result.samples = Some(samples),
                Err(e) => log::error!("Failed to render: failed to open {}: {e}", wav_path.display()),
            }
        }
        if result.samples.is_none() {
            for item in &items {
                copy_source_temp(item)?;
            }
            let wavtool = ToolsManager::inst().get_wavtool(phrase.wavtool.as_deref());
            result.samples = wavtool.concatenate(&items, &wav_path, context.cancellation)?;
            for item in &items {
                copy_back_meta_files(item)?;
            }
        }
        context.progress.complete(phrase.phones.len() as i32, &progress_info);
        if result.samples.is_some() {
            apply_dynamics(phrase, &mut result);
        }
        Ok(result)
    }
}

fn uses_internal_wavtool(phrase: &RenderPhrase) -> bool {
    matches!(phrase.wavtool.as_deref(), Some(NAME_CONVERGENCE | NAME_SIMPLE))
}

fn resample(item: &ResamplerItem) -> anyhow::Result<()> {
    let copies_source = !item.resampler.is_built_in();
    if copies_source {
        copy_source_temp(item)?;
    }
    if !item.phone.direct {
        {
            let lock = cache_lock(&item.output_file.to_string_lossy());
            let _guard = lock.lock();
            item.resampler.do_resampler_returns_file(item)?;
        }
        if !item.output_file.is_file() {
            let (bar, beat, tick) = item.phrase.time_axis.tick_pos_to_bar_beat(item.phrase.position + item.phone.position);
            anyhow::bail!("{} failed to resample \"{}\" at {bar}:{beat}.{tick:03}", item.resampler.name(), item.phone.phoneme);
        }
    }
    if copies_source {
        copy_back_meta_files(item)?;
    }
    Ok(())
}

fn manifest_files(item: &ResamplerItem) -> Vec<String> {
    item.resampler.manifest().map(|m| m.files.clone()).unwrap_or_default()
}

/// Sources in other formats are decoded to 16-bit wav.
fn decode_to_wav(source: &Path, temp: &Path) -> anyhow::Result<()> {
    let file = open_file(source)?;
    write_wav16(temp, &file.read_samples()?, file.sample_rate(), file.channels() as u16)
}

fn copy_source_temp(item: &ResamplerItem) -> anyhow::Result<()> {
    voicebank_files().copy_source_temp(&item.input_file, &item.input_temp.to_string_lossy(), &manifest_files(item), &decode_to_wav)
}

fn copy_back_meta_files(item: &ResamplerItem) -> anyhow::Result<()> {
    voicebank_files().copy_back_meta_files(&item.input_file, &item.input_temp.to_string_lossy(), &manifest_files(item))
}

impl Renderer for ClassicRenderer {
    fn name(&self) -> &str {
        CLASSIC
    }

    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool {
        descriptor.is_flag || !descriptor.flag().is_empty() || SUPPORTED_EXPRESSIONS.contains(&descriptor.abbr.as_str())
    }

    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult> {
        Ok(RenderResult {
            samples: None,
            leading_ms: phrase.leading_ms,
            position_ms: phrase.position_ms,
            estimated_length_ms: phrase.duration_ms + phrase.leading_ms,
        })
    }

    fn render(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult> {
        if uses_internal_wavtool(phrase) {
            self.render_internal(phrase, context)
        } else {
            self.render_external(phrase, context)
        }
    }

    fn renders_concurrently(&self, phrase: &RenderPhrase) -> bool {
        uses_internal_wavtool(phrase)
    }

    fn suggested_expressions(&self, _singer: Option<&SingerRef>, settings: &URenderSettings) -> Vec<UExpressionDescriptor> {
        let resampler = ToolsManager::inst().get_resampler(settings.resampler.as_deref());
        resampler.manifest().map(|m| m.expressions.values().cloned().collect()).unwrap_or_default()
    }
}

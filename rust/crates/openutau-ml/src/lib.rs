//! Neural singers and analysis models: the shared ONNX infrastructure, `Analysis/`, Hifisampler
//! and the Worldline-R1.1 / R2 models. DiffSinger, Vogen, ENUNU and VOICEVOX build on [`onnx`].

pub mod analysis;
pub mod hifisampler;
pub mod onnx;
pub mod package;
pub mod pc_nsf_hifigan;
pub mod torch_file;
pub mod vocoder_config;
pub mod worldline_r2;

/// Installs this crate's engines into the renderers: hifisampler after worldline in the
/// resampler list, hnsep for Worldline-R1.1 and the vocoder for Worldline-R2. Models load on
/// first use, so a missing package fails only the renders that need it.
pub fn register_all() {
    use std::sync::Arc;

    use openutau_render::classic::{register_harmonic_separator, register_worldline_r2_vocoder, ToolsManager};

    ToolsManager::inst().register_resampler(Arc::new(hifisampler::HifisamplerResampler::new()));
    register_harmonic_separator(Arc::new(analysis::hnsep::LazyHnsep));
    register_worldline_r2_vocoder(Arc::new(worldline_r2::WorldlineR2::new()));
}

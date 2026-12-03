//! DiffSinger voicebanks: the singer, the renderer and the DiffSinger phonemizers
//! (`OpenUtau.Core/DiffSinger`).

pub mod cache;
pub mod config;
mod linguistic;
pub mod phonemizer;
pub mod pitch;
pub mod renderer;
pub mod retake;
pub mod script;
pub mod singer;
pub mod speaker;
pub mod tensor;
pub mod utils;
pub mod variance;
pub mod variance_patch;
pub mod vocoder;

#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod pitch_timeline_tests;

use std::sync::Arc;

use openutau_classic::SingerManager;
use openutau_core::api::register_factories;
use openutau_core::ustx::USingerType;
use openutau_render::renderers::{self, DIFFSINGER};

pub use renderer::DiffSingerRenderer;
pub use singer::DiffSingerSinger;

/// Registers the DiffSinger singer type, the renderer and the phonemizers.
pub fn register_all() {
    SingerManager::inst().register_voicebank_factory(USingerType::DiffSinger, Arc::new(DiffSingerSinger::create));
    renderers::register_renderer(DIFFSINGER, Arc::new(DiffSingerRenderer::new()));
    register_factories(phonemizer::factories());
}

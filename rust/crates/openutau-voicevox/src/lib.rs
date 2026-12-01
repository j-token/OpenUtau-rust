//! VOICEVOX singers, renderer and phonemizers (C# `OpenUtau.Core.Voicevox`).

pub mod client;
pub mod config;
pub mod f0_smoother;
pub mod phonemizer;
pub mod renderer;
pub mod singer;
pub mod utils;

use std::sync::Arc;

use openutau_classic::SingerManager;
use openutau_core::api::{register_factories, PhonemizerFactory};
use openutau_core::ustx::USingerType;

pub use client::{VoicevoxClient, VoicevoxError};
pub use config::VoicevoxConfig;
pub use phonemizer::{SimpleVoicevoxEnToJaPhonemizer, SimpleVoicevoxPhonemizer, VoicevoxPhonemizer};
pub use renderer::VoicevoxRenderer;
pub use singer::VoicevoxSinger;

pub fn phonemizer_factories() -> Vec<PhonemizerFactory> {
    vec![
        PhonemizerFactory::new("OpenUtau.Core.Voicevox.VoicevoxPhonemizer", "Voicevox Japanese Phonemizer", "VOICEVOX JA", "", "JA", || {
            Box::new(VoicevoxPhonemizer::default())
        }),
        PhonemizerFactory::new("Voicevox.SimpleVoicevoxPhonemizer", "Simple Voicevox Japanese Phonemizer", "S-VOICEVOX JA", "", "JA", || {
            Box::new(SimpleVoicevoxPhonemizer)
        }),
        PhonemizerFactory::new(
            "OpenUtau.Core.Voicevox.SimpleVoicevoxENtoJAPhonemizer",
            "Simple Voicevox ENtoJA Phonemizer",
            "S-VOICEVOX EN to JA",
            "TUBS & ROKU10SHI",
            "EN",
            || Box::new(SimpleVoicevoxEnToJaPhonemizer::default()),
        ),
    ]
}

/// Registers the singer type, the renderer and the phonemizers. Call it after the builtin
/// phonemizers, so the ENtoJA factory with the dictionary step replaces theirs.
pub fn register_all() {
    SingerManager::inst().register_voicebank_factory(USingerType::Voicevox, Arc::new(VoicevoxSinger::create));
    openutau_render::renderers::register_renderer(openutau_render::renderers::VOICEVOX, Arc::new(VoicevoxRenderer));
    register_factories(phonemizer_factories());
}

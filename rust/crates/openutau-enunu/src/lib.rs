//! ENUNU singers, renderer and phonemizers (C# `OpenUtau.Core.Enunu`), and the ENUNU X phonemizers
//! (C# `OpenUtau.Plugin.Builtin.EnunuOnnx`).

pub mod client;
pub mod config;
pub mod connection;
mod korean_setting;
mod npy;
pub mod onnx;
pub mod phonemizer;
pub mod renderer;
pub mod singer;
pub mod utils;

use std::sync::Arc;

use openutau_classic::SingerManager;
use openutau_core::api::{register_factories, PhonemizerFactory};
use openutau_core::ustx::USingerType;

pub use onnx::phonemizer::EnunuOnnxPhonemizer;
pub use phonemizer::{EnunuLanguage, EnunuPhonemizer};
pub use renderer::EnunuRenderer;
pub use singer::EnunuSinger;

pub fn phonemizer_factories() -> Vec<PhonemizerFactory> {
    vec![
        PhonemizerFactory::new("OpenUtau.Core.Enunu.EnunuPhonemizer", "Enunu Phonemizer", "ENUNU", "", "", || {
            Box::new(EnunuPhonemizer::new(EnunuLanguage::Japanese))
        }),
        PhonemizerFactory::new("OpenUtau.Core.Enunu.EnunuEnglishPhonemizer", "Enunu English Phonemizer", "ENUNU EN", "O3", "EN", || {
            Box::new(EnunuPhonemizer::new(EnunuLanguage::English))
        }),
        PhonemizerFactory::new("OpenUtau.Core.Enunu.EnunuKoreanPhonemizer", "Enunu Korean Phonemizer", "ENUNU KO", "EX3", "KO", || {
            Box::new(EnunuPhonemizer::new(EnunuLanguage::Korean))
        }),
        PhonemizerFactory::new("OpenUtau.Plugin.Builtin.EnunuOnnxPhonemizer", "Enunu Onnx Phonemizer", "ENUNU X", "", "", || {
            Box::new(EnunuOnnxPhonemizer::new(false))
        }),
        PhonemizerFactory::new("OpenUtau.Plugin.Builtin.EnunuOnnxEnglishPhonemizer", "Enunu Onnx English Phonemizer", "ENUNU X EN", "", "EN", || {
            Box::new(EnunuOnnxPhonemizer::new(true))
        }),
    ]
}

/// Registers the singer type, the renderer and the phonemizers.
pub fn register_all() {
    SingerManager::inst().register_voicebank_factory(USingerType::Enunu, Arc::new(EnunuSinger::create));
    openutau_render::renderers::register_renderer(openutau_render::renderers::ENUNU, Arc::new(EnunuRenderer));
    register_factories(phonemizer_factories());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factories_use_the_csharp_type_names() {
        let ids: Vec<String> = phonemizer_factories().iter().map(|f| f.id.clone()).collect();

        assert_eq!(
            ids,
            vec![
                "OpenUtau.Core.Enunu.EnunuPhonemizer",
                "OpenUtau.Core.Enunu.EnunuEnglishPhonemizer",
                "OpenUtau.Core.Enunu.EnunuKoreanPhonemizer",
                "OpenUtau.Plugin.Builtin.EnunuOnnxPhonemizer",
                "OpenUtau.Plugin.Builtin.EnunuOnnxEnglishPhonemizer",
            ]
        );
    }
}

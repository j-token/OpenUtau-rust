//! Vogen singers, renderer and phonemizers (C# `OpenUtau.Core.Vogen`).

mod data;
mod npy;
pub mod phonemizer;
pub mod renderer;
pub mod singer;
mod trie;

use std::sync::Arc;

use openutau_classic::SingerManager;
use openutau_core::api::{register_factories, PhonemizerFactory};

pub use phonemizer::{VogenLanguage, VogenPhonemizer};
pub use renderer::VogenRenderer;
pub use singer::{install, VogenSinger, VogenSingerLoader};

pub fn phonemizer_factories() -> Vec<PhonemizerFactory> {
    vec![
        PhonemizerFactory::new("OpenUtau.Core.Vogen.VogenMandarinPhonemizer", "Vogen Chinese Mandarin Phonemizer", "VOGEN ZH", "", "ZH", || {
            Box::new(VogenPhonemizer::new(VogenLanguage::Mandarin))
        }),
        PhonemizerFactory::new("OpenUtau.Core.Vogen.VogenYuePhonemizer", "Vogen Chinese Yue Phonemizer", "VOGEN ZH-YUE", "", "ZH-YUE", || {
            Box::new(VogenPhonemizer::new(VogenLanguage::Yue))
        }),
    ]
}

/// Registers the singer loader, the renderer and the phonemizers.
pub fn register_all() {
    SingerManager::inst().register_loader(Arc::new(VogenSingerLoader));
    openutau_render::renderers::register_renderer(openutau_render::renderers::VOGEN, Arc::new(VogenRenderer));
    register_factories(phonemizer_factories());
}

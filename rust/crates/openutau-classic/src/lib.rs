//! UTAU voicebanks: oto, prefix maps, presamp and the classic singer.

pub mod classic_singer;
pub mod error_checker;
pub mod flags;
pub mod frq;
pub mod ini;
pub mod installer;
pub mod plugin;
pub mod presamp;
pub mod publisher;
pub mod resampler_manifest;
pub mod romaji;
pub mod singer_manager;
pub mod text;
pub mod tools_manager;
pub mod voicebank;
pub mod voicebank_config;
pub mod voicebank_files;
pub mod voicebank_loader;
pub mod watcher;

pub use classic_singer::ClassicSinger;
pub use singer_manager::SingerManager;
pub use voicebank::{FileTrace, Oto, OtoSet, Voicebank};
pub use voicebank_config::{Subbank, VoicebankConfig};
pub use voicebank_loader::VoicebankLoader;

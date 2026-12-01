//! `VoicevoxSinger`: a voicebank folder written for an engine singer, whose styles and assets
//! come from the engine.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use indexmap::IndexSet;
use openutau_classic::{text, Voicebank};
use openutau_core::ustx::{Singer, SingerRef, TextEncoding, UOto, USingerType, USubbank};
use parking_lot::RwLock;

use crate::config::VoicevoxConfig;
use crate::utils::PHONEME_LIST;

#[derive(Default)]
struct LoadedState {
    config: Option<VoicevoxConfig>,
    phonemes: IndexSet<String>,
    subbanks: Vec<Arc<USubbank>>,
    otos: Vec<Arc<UOto>>,
    /// Never cleared, as in C#: a reload lists no otos for aliases it has seen before.
    oto_aliases: HashSet<String>,
    avatar_data: Option<Arc<Vec<u8>>>,
}

pub struct VoicevoxSinger {
    voicebank: RwLock<Voicebank>,
    state: RwLock<LoadedState>,
    loaded: AtomicBool,
}

impl VoicevoxSinger {
    pub fn new(voicebank: Voicebank) -> Arc<Self> {
        Arc::new(Self { voicebank: RwLock::new(voicebank), state: RwLock::default(), loaded: AtomicBool::new(false) })
    }

    pub fn create(voicebank: Voicebank) -> SingerRef {
        Self::new(voicebank)
    }

    pub fn location_path(&self) -> PathBuf {
        self.voicebank.read().dir()
    }

    /// The engine's config of this singer, once loaded.
    pub fn voicevox_config(&self) -> Option<VoicevoxConfig> {
        self.state.read().config.clone()
    }

    fn resolve(&self, file: &Option<String>) -> Option<PathBuf> {
        file.as_ref().map(|f| self.location_path().join(f))
    }

    fn first_style_info(&self, field: impl Fn(&crate::config::StyleInfos) -> &String) -> Option<String> {
        let state = self.state.read();
        let first = state.config.as_ref()?.style_infos.as_ref()?.first()?;
        Some(field(first).clone()).filter(|path| !path.is_empty())
    }

    /// An image named in character.yaml, else the first style's, else `{name}_{suffix}` if it exists.
    fn image_path(&self, configured: &Option<String>, style_file: Option<String>, suffix: &str) -> Option<PathBuf> {
        if let Some(path) = self.resolve(configured) {
            return Some(path);
        }
        if let Some(path) = style_file {
            return Some(PathBuf::from(path));
        }
        let fallback = self.location_path().join(format!("{}_{suffix}", self.name()));
        fallback.is_file().then_some(fallback)
    }

    fn avatar_path(&self) -> Option<PathBuf> {
        let image = self.voicebank.read().image.clone();
        self.image_path(&image, self.first_style_info(|info| &info.icon), "icon.png")
    }

    fn portrait_path(&self) -> Option<PathBuf> {
        let portrait = self.voicebank.read().portrait.clone();
        self.image_path(&portrait, self.first_style_info(|info| &info.portrait), "portrait.png")
    }

    fn load_avatar(&self) {
        let data = match self.avatar_path().filter(|p| p.is_file()) {
            None => {
                log::error!("Avatar can't be found");
                None
            }
            Some(path) => match std::fs::read(&path) {
                Ok(bytes) => Some(Arc::new(bytes)),
                Err(e) => {
                    log::error!("Failed to load avatar data. {e}");
                    None
                }
            },
        };
        self.state.write().avatar_data = data;
    }

    fn reload_voicebank(&self) {
        let mut voicebank = self.voicebank.write();
        if let Err(e) = voicebank.reload() {
            log::error!("Failed to reload {}: {e:#}", voicebank.file.display());
        }
    }

    fn load(&self, mut config: VoicevoxConfig) {
        if config.version == "1.15.0" {
            log::error!("It differs from the supported version.");
        }
        let location = self.location_path();
        if config.style_infos.is_none() {
            if let Err(e) = config.load_info(&location) {
                log::error!("Failed to load singer info for {}: {e:#}", config.name);
            }
        }

        let mut state = self.state.write();
        let state = &mut *state;
        state.phonemes.clear();
        state.otos.clear();
        state.phonemes.extend(PHONEME_LIST.vowels.iter().map(|s| s.to_string()));
        state.phonemes.extend(PHONEME_LIST.consonants.iter().map(|s| s.to_string()));
        state.phonemes.extend(PHONEME_LIST.kanas.keys().cloned());
        state.phonemes.extend(PHONEME_LIST.paus.keys().cloned());

        let all_tones = ["C1-B7".to_string()];
        state.subbanks = vec![Arc::new(USubbank::new("", "", "", &all_tones))];
        for style in &config.styles {
            let color = if style.kind == "frame_decode" { style.name.clone() } else { format!("{}_{}", style.name, style.kind) };
            state.subbanks.push(Arc::new(USubbank::new(&color, "", &color, &all_tones)));
        }

        for phone in &state.phonemes {
            for _ in &state.subbanks {
                if state.oto_aliases.insert(phone.clone()) {
                    state.otos.push(Arc::new(UOto::dummy(phone)));
                }
            }
        }
        state.config = Some(config);
    }
}

impl Singer for VoicevoxSinger {
    fn id(&self) -> String {
        self.voicebank.read().id.clone()
    }
    fn name(&self) -> String {
        self.voicebank.read().name.clone()
    }
    fn localized_names(&self) -> Option<HashMap<String, String>> {
        let voicebank = self.voicebank.read();
        (!voicebank.localized_names.is_empty()).then(|| voicebank.localized_names.clone())
    }
    fn search_terms(&self) -> Vec<String> {
        self.voicebank.read().search_terms.clone()
    }
    fn singer_type(&self) -> USingerType {
        self.voicebank.read().singer_type
    }
    fn base_path(&self) -> String {
        self.voicebank.read().base_path.to_string_lossy().into_owned()
    }
    fn author(&self) -> String {
        self.voicebank.read().author.clone()
    }
    fn voice(&self) -> String {
        self.voicebank.read().voice.clone()
    }
    fn location(&self) -> String {
        self.location_path().to_string_lossy().into_owned()
    }
    fn web(&self) -> String {
        self.voicebank.read().web.clone()
    }
    fn version(&self) -> String {
        self.voicebank.read().version.clone()
    }
    fn other_info(&self) -> String {
        self.voicebank.read().other_info.clone()
    }
    fn avatar(&self) -> String {
        self.avatar_path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    }
    fn avatar_data(&self) -> Option<Arc<Vec<u8>>> {
        self.state.read().avatar_data.clone()
    }
    fn portrait(&self) -> String {
        self.portrait_path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    }
    fn portrait_opacity(&self) -> f32 {
        self.voicebank.read().portrait_opacity
    }
    fn portrait_height(&self) -> i32 {
        self.voicebank.read().portrait_height
    }
    fn sample(&self) -> String {
        let sample = self.voicebank.read().sample.clone();
        self.resolve(&sample).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    }
    fn default_phonemizer(&self) -> String {
        self.voicebank.read().default_phonemizer.clone()
    }
    fn text_file_encoding(&self) -> TextEncoding {
        text::to_text_encoding(self.voicebank.read().text_file_encoding)
    }
    fn subbanks(&self) -> Vec<Arc<USubbank>> {
        self.state.read().subbanks.clone()
    }
    fn otos(&self) -> Vec<Arc<UOto>> {
        self.state.read().otos.clone()
    }
    fn found(&self) -> bool {
        true
    }
    fn loaded(&self) -> bool {
        self.loaded.load(Ordering::SeqCst)
    }

    fn ensure_loaded(&self) {
        if !self.loaded() {
            self.reload();
        }
    }

    /// character.yaml and the images are local, so the avatar shows even when the engine is
    /// unreachable.
    fn reload(&self) {
        self.reload_voicebank();
        self.load_avatar();
        let (location, name, version) = {
            let voicebank = self.voicebank.read();
            (voicebank.dir(), voicebank.name.clone(), voicebank.version.clone())
        };
        match VoicevoxConfig::load(&location, &name, &version) {
            Ok(config) => {
                self.reload_voicebank();
                self.load(config);
                self.load_avatar();
                self.loaded.store(true, Ordering::SeqCst);
            }
            Err(e) => log::error!("Failed to load {}: {e:#}", self.voicebank.read().file.display()),
        }
    }

    fn try_get_oto(&self, phoneme: &str) -> Option<Arc<UOto>> {
        let state = self.state.read();
        phoneme.split(char::is_whitespace).all(|part| state.phonemes.contains(part)).then(|| Arc::new(UOto::dummy(phoneme)))
    }

    fn load_portrait(&self) -> Option<Vec<u8>> {
        self.portrait_path().filter(|p| p.is_file()).and_then(|p| std::fs::read(p).ok())
    }

    fn load_sample(&self) -> Option<Vec<u8>> {
        let sample = self.sample();
        if sample.is_empty() {
            return None;
        }
        std::fs::read(Path::new(&sample)).ok()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn singer_with_phonemes() -> Arc<VoicevoxSinger> {
        let singer = VoicevoxSinger::new(Voicebank::default());
        singer.state.write().phonemes = ["か", "a", "pau"].iter().map(|s| s.to_string()).collect();
        singer
    }

    #[test]
    fn oto_exists_when_every_space_separated_part_is_a_phoneme() {
        let singer = singer_with_phonemes();

        assert_eq!(singer.try_get_oto("か a").unwrap().alias, "か a");
        assert!(singer.try_get_oto("か ka").is_none());
    }

    #[test]
    fn styles_become_subbanks_named_by_decode_type() {
        let singer = VoicevoxSinger::new(Voicebank::default());
        let config = VoicevoxConfig {
            styles: vec![
                crate::config::Styles { name: "ノーマル".into(), id: 3000, kind: "frame_decode".into() },
                crate::config::Styles { name: "ノーマル".into(), id: 3001, kind: "sing".into() },
            ],
            style_infos: Some(Vec::new()),
            ..Default::default()
        };

        singer.load(config);

        let suffixes: Vec<String> = singer.subbanks().iter().map(|s| s.suffix.clone()).collect();
        assert_eq!(suffixes, vec!["", "ノーマル", "ノーマル_sing"]);
        assert!(singer.try_get_oto("きゃ").is_some());
        assert_eq!(singer.otos()[0].alias, "a");
    }
}

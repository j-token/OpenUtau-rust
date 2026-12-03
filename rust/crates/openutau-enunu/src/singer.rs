//! `EnunuSinger`: a voicebank folder with an NNSVS model the ENUNU server runs. Phonemes come from
//! the question file (.hed) and lyrics from the table.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use once_cell::sync::Lazy;
use openutau_classic::{text, Voicebank};
use openutau_core::ustx::{Singer, SingerRef, TextEncoding, UOto, USingerType, USubbank};
use parking_lot::RwLock;
use regex::Regex;

use crate::config::EnunuConfig;
use crate::utils::{read_lines, split_whitespace_keep_empty, HashWriter};

static QUESTION_PATTERN: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^\s*QS\s+"(.*)"\s+\{(.*)\}"#).unwrap());

#[derive(Default)]
struct LoadedState {
    config: Option<EnunuConfig>,
    voicebank_name_hash: u64,
    phonemes: IndexSet<String>,
    timbres: IndexSet<String>,
    table: IndexMap<String, Vec<String>>,
    /// Phonemes on the right side of the table.
    table_phonemes: HashSet<String>,
    subbanks: Vec<Arc<USubbank>>,
    otos: Vec<Arc<UOto>>,
    /// Never cleared, as in C#: a reload lists no otos for aliases it has seen before.
    oto_aliases: HashSet<String>,
    avatar_data: Option<Arc<Vec<u8>>>,
}

pub struct EnunuSinger {
    voicebank: RwLock<Voicebank>,
    state: RwLock<LoadedState>,
    loaded: AtomicBool,
}

/// Phonemes and timbres named by the `QS` questions: `*^x-*`, `*-x+*` and `*+x=*` name phonemes,
/// `*^x_*` names timbres.
fn read_question_set(text: &str, phonemes: &mut IndexSet<String>, timbres: &mut IndexSet<String>) {
    for line in read_lines(text) {
        let Some(captures) = QUESTION_PATTERN.captures(line) else {
            continue;
        };
        for part in captures[2].split(',') {
            let value = part.trim();
            let inner = || value.get(2..value.len().saturating_sub(2)).unwrap_or("").to_string();
            let names_phoneme = (value.starts_with("*^") && value.ends_with("-*"))
                || (value.starts_with("*-") && value.ends_with("+*"))
                || (value.starts_with("*+") && value.ends_with("=*"));
            if names_phoneme {
                phonemes.insert(inner());
            } else if value.starts_with("*^") && value.ends_with("_*") {
                timbres.insert(inner());
            }
        }
    }
}

/// Lines with `#` are comments; each other line is a lyric followed by its phonemes.
fn read_table(text: &str, table: &mut IndexMap<String, Vec<String>>, table_phonemes: &mut HashSet<String>) {
    for line in read_lines(text) {
        if line.contains('#') {
            continue;
        }
        let parts = split_whitespace_keep_empty(line.trim());
        let phonemes: Vec<String> = parts[1..].iter().map(|p| p.to_string()).collect();
        table_phonemes.extend(phonemes.iter().cloned());
        table.insert(parts[0].to_string(), phonemes);
    }
}

/// Whether the server can turn the lyric into phonemes: every space-separated part is a table key
/// (kana, R) or a phoneme in the table. The server passes other parts on as phoneme names the
/// model does not know. True when the table could not be loaded, since then nothing can be checked.
pub fn is_known_lyric(lyric: &str, table: &IndexMap<String, Vec<String>>, table_phonemes: &HashSet<String>) -> bool {
    if table.is_empty() {
        return true;
    }
    // Split as utaupy does when it converts the UST (ustnote2htsnote).
    let separated = lyric.replace('っ', " っ ");
    let parts: Vec<&str> = separated.split_whitespace().collect();
    !parts.is_empty() && parts.iter().all(|p| table.contains_key(*p) || table_phonemes.contains(*p))
}

impl EnunuSinger {
    pub fn new(voicebank: Voicebank) -> Arc<Self> {
        Arc::new(Self { voicebank: RwLock::new(voicebank), state: RwLock::default(), loaded: AtomicBool::new(false) })
    }

    pub fn create(voicebank: Voicebank) -> SingerRef {
        Self::new(voicebank)
    }

    pub fn location_path(&self) -> PathBuf {
        self.voicebank.read().dir()
    }

    /// xxHash64 of the name and the ENUNU type, which tells the server which voicebank a request is for.
    pub fn voicebank_name_hash(&self) -> u64 {
        self.state.read().voicebank_name_hash
    }

    pub fn is_known_lyric(&self, lyric: &str) -> bool {
        let state = self.state.read();
        is_known_lyric(lyric, &state.table, &state.table_phonemes)
    }

    fn avatar_path(&self) -> Option<PathBuf> {
        let image = self.voicebank.read().image.clone()?;
        Some(self.location_path().join(image))
    }

    fn resolve(&self, file: Option<String>) -> String {
        file.map(|f| self.location_path().join(f).to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub(crate) fn load(&self) -> anyhow::Result<()> {
        let location = self.location_path();
        let config = EnunuConfig::load(&location)?;
        let mut hash = HashWriter::default();
        hash.string(&self.name());
        hash.string(&config.enunu_type);

        let mut phonemes = IndexSet::new();
        let mut timbres = IndexSet::new();
        match std::fs::read(location.join(&config.question_path)) {
            Ok(bytes) => read_question_set(&encoding_rs::UTF_8.decode(&bytes).0, &mut phonemes, &mut timbres),
            Err(e) => log::error!("Failed to load hed for {}: {e}", self.name()),
        }

        let voicebank_subbanks = self.voicebank.read().subbanks.clone();
        let all_tones = ["C1-B7".to_string()];
        let use_timbre_subbanks = voicebank_subbanks.is_empty()
            || (voicebank_subbanks.len() == 1 && voicebank_subbanks[0].color.is_empty() && !config.unload_subbanks);
        let subbanks: Vec<Arc<USubbank>> = if use_timbre_subbanks {
            std::iter::once(Arc::new(USubbank::new("", "", "", &all_tones)))
                .chain(timbres.iter().map(|flag| Arc::new(USubbank::new(flag, "", flag, &all_tones))))
                .collect()
        } else {
            voicebank_subbanks
                .iter()
                .map(|s| Arc::new(USubbank::new(&s.color, &s.prefix, &s.suffix, s.tone_ranges.as_deref().unwrap_or(&[]))))
                .collect()
        };

        let mut table = IndexMap::new();
        let mut table_phonemes = HashSet::new();
        match std::fs::read(location.join(&config.table_path)) {
            Ok(bytes) => read_table(&encoding_rs::UTF_8.decode(&bytes).0, &mut table, &mut table_phonemes),
            Err(e) => log::error!("Failed to load table for {}: {e}", self.name()),
        }

        {
            let mut guard = self.state.write();
            let state = &mut *guard;
            state.otos.clear();
            for phone in &phonemes {
                for _ in &subbanks {
                    if state.oto_aliases.insert(phone.clone()) {
                        state.otos.push(Arc::new(UOto::dummy(phone)));
                    }
                }
            }
            state.voicebank_name_hash = hash.digest();
            state.phonemes = phonemes;
            state.timbres = timbres;
            state.subbanks = subbanks;
            state.table = table;
            state.table_phonemes = table_phonemes;
            state.config = Some(config);
        }
        self.load_avatar();
        Ok(())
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
}

impl Singer for EnunuSinger {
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
        let portrait = self.voicebank.read().portrait.clone();
        self.resolve(portrait)
    }
    fn portrait_opacity(&self) -> f32 {
        self.voicebank.read().portrait_opacity
    }
    fn portrait_height(&self) -> i32 {
        self.voicebank.read().portrait_height
    }
    fn sample(&self) -> String {
        let sample = self.voicebank.read().sample.clone();
        self.resolve(sample)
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

    fn reload(&self) {
        let reloaded = self.voicebank.write().reload().and_then(|_| self.load());
        match reloaded {
            Ok(()) => self.loaded.store(true, Ordering::SeqCst),
            Err(e) => log::error!("Failed to load {}: {e:#}", self.voicebank.read().file.display()),
        }
    }

    fn try_get_oto(&self, phoneme: &str) -> Option<Arc<UOto>> {
        let state = self.state.read();
        phoneme.split(char::is_whitespace).all(|part| state.phonemes.contains(part)).then(|| Arc::new(UOto::dummy(phoneme)))
    }

    fn get_suggestions(&self, text: &str, _is_alias: bool) -> Vec<(String, Arc<UOto>)> {
        let text = text.to_lowercase().replace(' ', "");
        self.state
            .read()
            .table
            .keys()
            .filter(|key| text.is_empty() || key.contains(&text))
            .map(|key| (key.clone(), Arc::new(UOto::dummy(key))))
            .collect()
    }

    fn load_portrait(&self) -> Option<Vec<u8>> {
        let portrait = self.portrait();
        (!portrait.is_empty()).then(|| std::fs::read(Path::new(&portrait)).ok()).flatten()
    }

    fn load_sample(&self) -> Option<Vec<u8>> {
        let sample = self.sample();
        (!sample.is_empty()).then(|| std::fs::read(Path::new(&sample)).ok()).flatten()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> (IndexMap<String, Vec<String>>, HashSet<String>) {
        let mut table = IndexMap::new();
        let mut phonemes = HashSet::new();
        read_table("あ a\nさ s a\nっ cl\nR pau\n息 br\n", &mut table, &mut phonemes);
        phonemes.extend(["i".to_string(), "B".to_string()]);
        (table, phonemes)
    }

    #[test]
    fn lyrics_outside_the_table_are_unknown() {
        let (table, phonemes) = table();

        assert!(is_known_lyric("あ", &table, &phonemes));
        assert!(is_known_lyric("i B", &table, &phonemes));
        assert!(is_known_lyric("a R", &table, &phonemes));
        assert!(is_known_lyric("さっ", &table, &phonemes));
        assert!(!is_known_lyric("さ子音", &table, &phonemes));
        assert!(!is_known_lyric("息_あ", &table, &phonemes));
        assert!(!is_known_lyric("xi", &table, &phonemes));
        assert!(!is_known_lyric("", &table, &phonemes));
        assert!(is_known_lyric("xi", &IndexMap::new(), &phonemes));
    }

    #[test]
    fn question_set_names_phonemes_and_timbres() {
        let mut phonemes = IndexSet::new();
        let mut timbres = IndexSet::new();

        read_question_set(
            "QS \"C-Phone_a\" {*-a+*}\n  QS \"L-Phone_k\" {*^k-*,*+s=*}\nQS \"Timbre\" {*^Soft_*}\nCQS \"x\" {*-b+*}\n",
            &mut phonemes,
            &mut timbres,
        );

        assert_eq!(phonemes.iter().collect::<Vec<_>>(), vec!["a", "k", "s"]);
        assert_eq!(timbres.iter().collect::<Vec<_>>(), vec!["Soft"]);
    }

    #[test]
    fn table_skips_comment_lines_and_later_lines_replace_earlier_ones() {
        let mut table = IndexMap::new();
        let mut phonemes = HashSet::new();

        read_table("# kana\nか k a\nき k i\nか g a\n", &mut table, &mut phonemes);

        assert_eq!(table.keys().collect::<Vec<_>>(), vec!["か", "き"]);
        assert_eq!(table["か"], vec!["g", "a"]);
        assert!(phonemes.contains("k"));
    }

    fn voicebank_in(dir: &Path) -> Voicebank {
        Voicebank { file: dir.join("character.txt"), name: "Test".into(), singer_type: USingerType::Enunu, ..Default::default() }
    }

    #[test]
    fn loaded_singer_offers_question_phonemes_and_timbre_subbanks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("enuconfig.yaml"), "table_path: kana.table\nquestion_path: qst.hed\n").unwrap();
        std::fs::write(dir.path().join("kana.table"), "か k a\nさ s a\n").unwrap();
        std::fs::write(dir.path().join("qst.hed"), "QS \"a\" {*-a+*,*-k+*}\nQS \"t\" {*^Soft_*}\n").unwrap();
        let singer = EnunuSinger::new(voicebank_in(dir.path()));

        singer.load().unwrap();

        let suffixes: Vec<String> = singer.subbanks().iter().map(|s| s.suffix.clone()).collect();
        assert_eq!(suffixes, vec!["", "Soft"]);
        assert!(singer.try_get_oto("k a").is_some());
        assert!(singer.try_get_oto("k i").is_none());
        assert_eq!(singer.get_suggestions("K", false).iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), Vec::<&str>::new());
        assert_eq!(singer.get_suggestions("", false).len(), 2);
        assert!(!singer.is_known_lyric("ぬ"));
        assert_ne!(singer.voicebank_name_hash(), 0);
    }

    #[test]
    #[ignore = "needs an ENUNU voicebank: set ENUNU_TEST_VOICE to its folder"]
    fn installed_voicebank_loads() {
        let dir = PathBuf::from(std::env::var("ENUNU_TEST_VOICE").unwrap());
        let singer = EnunuSinger::new(voicebank_in(&dir));

        singer.load().unwrap();

        assert!(!singer.otos().is_empty());
    }
}

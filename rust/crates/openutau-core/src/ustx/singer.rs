use std::any::Any;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use crate::util::music_math;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct USubbank {
    pub color: String,
    pub prefix: String,
    pub suffix: String,
    pub tone_ranges: Vec<String>,
    pub tone_set: BTreeSet<i32>,
}

impl USubbank {
    pub fn new(color: &str, prefix: &str, suffix: &str, tone_ranges: &[String]) -> Self {
        let mut subbank = USubbank {
            color: color.into(),
            prefix: prefix.into(),
            suffix: suffix.into(),
            tone_ranges: Vec::new(),
            tone_set: BTreeSet::new(),
        };
        subbank.set_tone_ranges(tone_ranges.to_vec());
        subbank
    }

    pub fn tone_ranges_string(&self) -> String {
        self.tone_ranges.join(",")
    }

    pub fn set_tone_ranges(&mut self, ranges: Vec<String>) {
        self.tone_set.clear();
        for range in &ranges {
            if let Some((start, end)) = music_math::try_parse_tone_range(range) {
                self.tone_set.extend(start..=end);
            }
        }
        self.tone_ranges = ranges;
    }

    pub fn set_tone_ranges_string(&mut self, value: &str) {
        self.set_tone_ranges(value.split(',').filter(|s| !s.is_empty()).map(String::from).collect());
    }
}

impl std::fmt::Display for USubbank {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "color:{}, suffix:{}", self.color, self.suffix)
    }
}

/// Frequency data attached to an oto (from a .frq file).
#[derive(Clone, Debug, Default)]
pub struct OtoFrq {
    pub hop_size: i32,
    pub average_f0: f64,
    pub f0: Vec<f64>,
    pub amp: Vec<f64>,
    pub tone_diffs: Vec<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct UOto {
    pub alias: String,
    pub phonetic: String,
    pub set: String,
    pub subbanks: Vec<Arc<USubbank>>,
    /// Absolute path of the sample.
    pub file: String,
    pub display_file: String,
    pub offset: f64,
    pub consonant: f64,
    pub cutoff: f64,
    pub preutter: f64,
    pub overlap: f64,
    pub frq: Option<Arc<OtoFrq>>,
    pub search_terms: Vec<String>,
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round_ties_even() / 1000.0
}

impl UOto {
    pub fn dummy(alias: &str) -> Self {
        UOto { alias: alias.into(), phonetic: alias.into(), ..Default::default() }
    }

    pub fn color(&self) -> String {
        self.subbanks
            .iter()
            .map(|s| if s.color.trim().is_empty() { "(main)".to_string() } else { s.color.clone() })
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn prefix(&self) -> &str {
        self.subbanks.first().map(|s| s.prefix.as_str()).unwrap_or("")
    }

    pub fn suffix(&self) -> &str {
        self.subbanks.first().map(|s| s.suffix.as_str()).unwrap_or("")
    }

    pub fn is_color_match(&self, color: &str) -> bool {
        self.subbanks.iter().any(|s| s.color == color)
    }

    pub fn set_offset(&mut self, v: f64) {
        self.offset = round3(v).max(0.0);
    }
    pub fn set_consonant(&mut self, v: f64) {
        self.consonant = round3(v).max(0.0);
    }
    pub fn set_cutoff(&mut self, v: f64) {
        self.cutoff = round3(v);
    }
    pub fn set_preutter(&mut self, v: f64) {
        self.preutter = round3(v).max(0.0);
    }
    pub fn set_overlap(&mut self, v: f64) {
        self.overlap = round3(v);
    }
}

impl std::fmt::Display for UOto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.alias)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum USingerType {
    #[default]
    Classic,
    Enunu,
    Vogen,
    DiffSinger,
    Voicevox,
}

impl USingerType {
    pub fn name(self) -> &'static str {
        match self {
            USingerType::Classic => "utau",
            USingerType::Enunu => "enunu",
            USingerType::Vogen => "vogen",
            USingerType::DiffSinger => "diffsinger",
            USingerType::Voicevox => "voicevox",
        }
    }

    pub fn from_name(name: &str) -> Option<USingerType> {
        Some(match name {
            "utau" => USingerType::Classic,
            "enunu" => USingerType::Enunu,
            "diffsinger" => USingerType::DiffSinger,
            "voicevox" => USingerType::Voicevox,
            _ => return None,
        })
    }
}

/// Text encodings that voicebank text files may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextEncoding {
    #[default]
    Utf8,
    ShiftJis,
    Gbk,
    EucKr,
    Big5,
    Other(&'static encoding_rs::Encoding),
}

impl TextEncoding {
    pub fn encoding(self) -> &'static encoding_rs::Encoding {
        match self {
            TextEncoding::Utf8 => encoding_rs::UTF_8,
            TextEncoding::ShiftJis => encoding_rs::SHIFT_JIS,
            TextEncoding::Gbk => encoding_rs::GBK,
            TextEncoding::EucKr => encoding_rs::EUC_KR,
            TextEncoding::Big5 => encoding_rs::BIG5,
            TextEncoding::Other(e) => e,
        }
    }
}

/// A voicebank. Implementations use interior mutability for lazy loading.
pub trait Singer: Send + Sync + Any {
    fn id(&self) -> String;
    fn name(&self) -> String;
    fn localized_names(&self) -> Option<HashMap<String, String>> {
        None
    }
    fn search_terms(&self) -> Vec<String> {
        Vec::new()
    }
    fn singer_type(&self) -> USingerType;
    fn base_path(&self) -> String {
        String::new()
    }
    fn author(&self) -> String {
        String::new()
    }
    fn voice(&self) -> String {
        String::new()
    }
    /// Directory of the voicebank.
    fn location(&self) -> String {
        String::new()
    }
    fn web(&self) -> String {
        String::new()
    }
    fn version(&self) -> String {
        String::new()
    }
    fn other_info(&self) -> String {
        String::new()
    }
    fn errors(&self) -> Vec<String> {
        Vec::new()
    }
    fn avatar(&self) -> String {
        String::new()
    }
    fn avatar_data(&self) -> Option<Arc<Vec<u8>>> {
        None
    }
    fn portrait(&self) -> String {
        String::new()
    }
    fn portrait_opacity(&self) -> f32 {
        1.0
    }
    fn portrait_height(&self) -> i32 {
        0
    }
    fn sample(&self) -> String {
        String::new()
    }
    fn default_phonemizer(&self) -> String {
        String::new()
    }
    fn text_file_encoding(&self) -> TextEncoding {
        TextEncoding::Utf8
    }
    fn subbanks(&self) -> Vec<Arc<USubbank>> {
        Vec::new()
    }
    fn otos(&self) -> Vec<Arc<UOto>> {
        Vec::new()
    }

    fn found(&self) -> bool;
    fn loaded(&self) -> bool;
    fn oto_dirty(&self) -> bool {
        false
    }
    fn set_oto_dirty(&self, _dirty: bool) {}

    fn ensure_loaded(&self) {}
    fn reload(&self) {}
    fn save(&self) {}
    fn try_get_oto(&self, _phoneme: &str) -> Option<Arc<UOto>> {
        None
    }
    fn try_get_mapped_oto(&self, phoneme: &str, _tone: i32, _color: Option<&str>) -> Option<Arc<UOto>> {
        self.try_get_oto(phoneme)
    }
    fn get_suggestions(&self, _text: &str, _is_alias: bool) -> Vec<(String, Arc<UOto>)> {
        Vec::new()
    }
    fn load_portrait(&self) -> Option<Vec<u8>> {
        None
    }
    fn load_sample(&self) -> Option<Vec<u8>> {
        None
    }
    /// Called when the singer is no longer used; it may be used again later.
    fn free_memory(&self) {}
    fn as_any(&self) -> &dyn Any;
}

pub type SingerRef = Arc<dyn Singer>;

/// Display name honoring the user's sorting language, prefixed when missing.
pub fn localized_name(singer: &dyn Singer, language: &str) -> String {
    let name = singer
        .localized_names()
        .filter(|_| !language.is_empty())
        .and_then(|names| names.get(language).cloned())
        .unwrap_or_else(|| singer.name());
    if singer.found() {
        name
    } else {
        format!("[Missing] {name}")
    }
}

/// Stand-in for a singer referenced by a project but not installed.
pub struct MissingSinger {
    name: String,
}

impl MissingSinger {
    pub fn create(name: &str) -> SingerRef {
        Arc::new(MissingSinger { name: name.into() })
    }
}

impl Singer for MissingSinger {
    fn id(&self) -> String {
        self.name.clone()
    }
    fn name(&self) -> String {
        self.name.clone()
    }
    fn singer_type(&self) -> USingerType {
        USingerType::Classic
    }
    fn found(&self) -> bool {
        false
    }
    fn loaded(&self) -> bool {
        false
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

pub fn same_singer(a: Option<&SingerRef>, b: Option<&SingerRef>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.id() == b.id(),
        _ => false,
    }
}

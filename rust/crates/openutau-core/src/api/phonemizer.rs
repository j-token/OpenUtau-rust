use std::path::PathBuf;
use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::RwLock;
use unicode_segmentation::UnicodeSegmentation;

use crate::ustx::{abbr, ExpressionTable, SingerRef};
use crate::util::TimeAxis;

/// Input note. `lyric` excludes the `[...]` phonetic hint.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    pub lyric: String,
    pub phonetic_hint: Option<String>,
    /// C4 = 60.
    pub tone: i32,
    /// Position in project ticks.
    pub position: i32,
    pub duration: i32,
    /// Not guaranteed to exist or be ordered.
    pub phoneme_attributes: Vec<PhonemeAttributes>,
}

impl Note {
    pub fn end(&self) -> i32 {
        self.position + self.duration
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhonemeAttributes {
    pub index: i32,
    pub consonant_stretch_ratio: Option<f64>,
    pub tone_shift: Option<i32>,
    pub alternate: Option<i32>,
    pub voice_color: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhonemeExpression {
    pub abbr: String,
    pub value: f32,
}

/// Output phoneme; `position` is in ticks relative to the leading note.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Phoneme {
    pub index: Option<i32>,
    pub phoneme: String,
    pub position: i32,
    pub error: Option<String>,
    pub expressions: Vec<PhonemeExpression>,
}

impl Phoneme {
    pub fn new(phoneme: impl Into<String>, position: i32) -> Self {
        Phoneme { phoneme: phoneme.into(), position, ..Default::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhonemizerResult {
    pub phonemes: Vec<Phoneme>,
}

impl PhonemizerResult {
    pub fn simple(phoneme: impl Into<String>) -> Self {
        PhonemizerResult { phonemes: vec![Phoneme::new(phoneme, 0)] }
    }
}

/// What a phonemizer may read of the project while running on its worker thread.
#[derive(Clone, Debug, Default)]
pub struct PhonemizerContext {
    pub time_axis: TimeAxis,
    pub exp_table: Arc<ExpressionTable>,
    pub dictionaries_path: PathBuf,
    pub plugin_dir: PathBuf,
}

impl PhonemizerContext {
    pub fn bpm(&self) -> f64 {
        self.time_axis.get_bpm_at_tick(0)
    }

    pub fn tick_to_ms(&self, tick: i32) -> f64 {
        self.time_axis.tick_pos_to_ms_pos(tick as f64)
    }

    pub fn ms_to_tick(&self, ms: f64) -> i32 {
        self.time_axis.ms_pos_to_tick_pos(ms)
    }

    pub fn parent_consonant_stretch_ratio(&self) -> f64 {
        match self.exp_table.get(abbr::VEL) {
            Some(d) => 2f64.powf(1.0 - d.custom_default_value() as f64 / 100.0),
            None => 1.0,
        }
    }

    pub fn parent_tone_shift(&self) -> i32 {
        self.exp_table.get(abbr::SHFT).map(|d| d.custom_default_value() as i32).unwrap_or(0)
    }

    pub fn parent_alternate(&self) -> Option<i32> {
        self.exp_table
            .get(abbr::ALT)
            .map(|d| d.custom_default_value())
            .filter(|&v| v != 0.0)
            .map(|v| v as i32)
    }

    pub fn parent_voice_color(&self) -> String {
        let Some(d) = self.exp_table.get(abbr::CLR) else {
            return String::new();
        };
        let index = d.custom_default_value() as i32;
        usize::try_from(index)
            .ok()
            .and_then(|i| d.option_list().get(i).cloned())
            .unwrap_or_default()
    }
}

/// Phonemizer plugin interface. All methods are called from one background thread, never concurrently.
pub trait Phonemizer: Send {
    /// Called when the singer changes; may block while loading singer resources.
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()>;

    /// Legacy behaviour of further mapping outputs to pitched aliases. New phonemizers keep false.
    fn legacy_mapping(&self) -> bool {
        false
    }

    fn set_up(&mut self, _notes: &[Vec<Note>], _ctx: &PhonemizerContext) -> anyhow::Result<()> {
        Ok(())
    }

    /// Phonemizes a note and its extender notes (always one or more).
    /// `prevs` holds the previous neighbour with its extender notes, empty when not adjacent.
    #[allow(clippy::too_many_arguments)]
    fn process(
        &mut self,
        notes: &[Note],
        prev: Option<&Note>,
        next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult>;

    fn clean_up(&mut self) {}
}

/// Splits text into user-perceived characters, like .NET `StringInfo` text elements.
pub fn to_unicode_elements(lyric: &str) -> Vec<String> {
    lyric.graphemes(true).map(String::from).collect()
}

/// Maps an alias to a pitched one via the singer's prefix map, trying `phoneme + alt` first.
pub fn map_phoneme(phoneme: &str, tone: i32, color: &str, alt: &str, singer: &SingerRef) -> String {
    let color = Some(color);
    if let Some(oto) = singer.try_get_mapped_oto(&format!("{phoneme}{alt}"), tone, color) {
        return oto.alias.clone();
    }
    if let Some(oto) = singer.try_get_mapped_oto(phoneme, tone, color) {
        return oto.alias.clone();
    }
    phoneme.to_string()
}

pub type PhonemizerConstructor = Arc<dyn Fn() -> Box<dyn Phonemizer> + Send + Sync>;

#[derive(Clone)]
pub struct PhonemizerFactory {
    /// Identifies the phonemizer in projects and preferences: the original C# full type name.
    pub id: String,
    pub name: String,
    pub tag: String,
    pub author: String,
    pub language: String,
    pub create: PhonemizerConstructor,
}

impl PhonemizerFactory {
    pub fn new(
        id: &str,
        name: &str,
        tag: &str,
        author: &str,
        language: &str,
        create: impl Fn() -> Box<dyn Phonemizer> + Send + Sync + 'static,
    ) -> Self {
        PhonemizerFactory {
            id: id.into(),
            name: name.into(),
            tag: tag.into(),
            author: author.into(),
            language: language.into(),
            create: Arc::new(create),
        }
    }

    pub fn create(&self) -> Box<dyn Phonemizer> {
        (self.create)()
    }
}

impl std::fmt::Display for PhonemizerFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.author.is_empty() {
            write!(f, "[{}] {}", self.tag, self.name)
        } else {
            write!(f, "[{}] {} (Contributed by {})", self.tag, self.name, self.author)
        }
    }
}

impl std::fmt::Debug for PhonemizerFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PhonemizerFactory({})", self.id)
    }
}

static FACTORIES: Lazy<RwLock<Vec<PhonemizerFactory>>> = Lazy::new(|| RwLock::new(Vec::new()));

/// Registers factories, replacing any with the same id.
pub fn register_factories(factories: impl IntoIterator<Item = PhonemizerFactory>) {
    let mut all = FACTORIES.write();
    for factory in factories {
        all.retain(|f| f.id != factory.id);
        all.push(factory);
    }
}

pub fn unregister_where(predicate: impl Fn(&PhonemizerFactory) -> bool) {
    FACTORIES.write().retain(|f| !predicate(f));
}

/// All factories in a stable order by tag, as the phonemizer menu shows them.
pub fn all_factories() -> Vec<PhonemizerFactory> {
    let mut all = FACTORIES.read().clone();
    all.sort_by(|a, b| tag_order(&a.tag, &b.tag));
    all
}

/// .NET's default string comparison is culture-aware; for the ASCII tags and languages used here
/// a case-insensitive comparison that falls back to ordinal reproduces its order.
pub fn tag_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

pub fn find_factory(id: &str) -> Option<PhonemizerFactory> {
    FACTORIES.read().iter().find(|f| f.id == id).cloned()
}

pub const DEFAULT_PHONEMIZER_ID: &str = crate::ustx::track::DEFAULT_PHONEMIZER_ID;

/// Passes the leading note's lyric through as the phoneme, mapped to a pitched alias.
/// Extender notes (`+`) all map to that single phoneme.
#[derive(Default)]
pub struct DefaultPhonemizer {
    singer: Option<SingerRef>,
}

impl Phonemizer for DefaultPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.singer = singer;
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        _prev_neighbour: Option<&Note>,
        _next_neighbour: Option<&Note>,
        _prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let note = &notes[0];
        let attr0 = note.phoneme_attributes.iter().find(|a| a.index == 0).cloned().unwrap_or_default();
        let color = attr0.voice_color.unwrap_or_else(|| ctx.parent_voice_color());
        let shift = attr0.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
        let alt = attr0.alternate.or_else(|| ctx.parent_alternate()).map(|a| a.to_string()).unwrap_or_default();
        let mut alias = note.lyric.clone();
        if let Some(singer) = &self.singer {
            if let Some(oto) = singer.try_get_mapped_oto(&format!("{}{alt}", note.lyric), note.tone + shift, Some(&color)) {
                alias = oto.alias.clone();
            }
        }
        Ok(PhonemizerResult::simple(alias))
    }
}

pub fn default_phonemizer_factory() -> PhonemizerFactory {
    PhonemizerFactory::new(DEFAULT_PHONEMIZER_ID, "Default Phonemizer", "Select Phonemizer", "", "", || {
        Box::new(DefaultPhonemizer::default())
    })
}

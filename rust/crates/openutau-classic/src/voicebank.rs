use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use encoding_rs::Encoding;
use openutau_core::ustx::USingerType;

use crate::voicebank_config::Subbank;

/// Where a parsed line came from. `file` is shared by every oto of an oto.ini.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileTrace {
    pub file: Arc<str>,
    pub line_number: usize,
    pub line: String,
}

impl std::fmt::Display for FileTrace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "\"{}\"\nat line {}:\n\"{}\"", self.file, self.line_number + 1, self.line)
    }
}

/// One oto.ini entry.
///
/// Wav layout:
/// `|-offset-|-consonant-(fixed)-|-stretched-|-cutoff-|`, with preutter and overlap measured from the offset.
/// A negative cutoff is the length of (consonant + stretched) instead of the right blank.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Oto {
    pub alias: String,
    pub phonetic: String,
    pub wav: String,
    pub offset: f64,
    pub consonant: f64,
    pub cutoff: f64,
    pub preutter: f64,
    pub overlap: f64,
    pub is_valid: bool,
    pub error: String,
    pub file_trace: Option<FileTrace>,
}

impl std::fmt::Display for Oto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.alias)
    }
}

#[derive(Clone, Debug, Default)]
pub struct OtoSet {
    pub file: PathBuf,
    pub name: String,
    pub otos: Vec<Oto>,
}

#[derive(Clone, Debug)]
pub struct Voicebank {
    pub base_path: PathBuf,
    /// Path of character.txt.
    pub file: PathBuf,
    pub name: String,
    pub localized_names: HashMap<String, String>,
    pub search_terms: Vec<String>,
    pub image: Option<String>,
    pub portrait: Option<String>,
    pub portrait_opacity: f32,
    pub portrait_height: i32,
    pub author: String,
    pub voice: String,
    pub web: String,
    pub version: String,
    pub sample: Option<String>,
    pub other_info: String,
    pub default_phonemizer: String,
    pub text_file_encoding: &'static Encoding,
    pub singer_type: USingerType,
    pub oto_sets: Vec<OtoSet>,
    pub subbanks: Vec<Subbank>,
    pub id: String,
    pub use_filename_as_alias: Option<bool>,
}

impl Default for Voicebank {
    fn default() -> Self {
        Voicebank {
            base_path: PathBuf::new(),
            file: PathBuf::new(),
            name: String::new(),
            localized_names: HashMap::new(),
            search_terms: Vec::new(),
            image: None,
            portrait: None,
            portrait_opacity: 0.0,
            portrait_height: 0,
            author: String::new(),
            voice: String::new(),
            web: String::new(),
            version: String::new(),
            sample: None,
            other_info: String::new(),
            default_phonemizer: String::new(),
            text_file_encoding: encoding_rs::SHIFT_JIS,
            singer_type: USingerType::Classic,
            oto_sets: Vec::new(),
            subbanks: Vec::new(),
            id: String::new(),
            use_filename_as_alias: None,
        }
    }
}

impl Voicebank {
    pub fn new(file: impl Into<PathBuf>, base_path: impl Into<PathBuf>) -> Self {
        Voicebank { file: file.into(), base_path: base_path.into(), ..Default::default() }
    }

    /// Clears what loading sets and loads the voicebank again. The C# `Reload` keeps the
    /// default phonemizer, so a removed `default_phonemizer` stays until restart.
    pub fn reload(&mut self) -> anyhow::Result<()> {
        let mut fresh = Voicebank::new(std::mem::take(&mut self.file), std::mem::take(&mut self.base_path));
        fresh.default_phonemizer = std::mem::take(&mut self.default_phonemizer);
        *self = fresh;
        crate::voicebank_loader::load_voicebank(self)
    }

    pub fn dir(&self) -> PathBuf {
        crate::text::dir_of(&self.file)
    }
}

impl std::fmt::Display for Voicebank {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

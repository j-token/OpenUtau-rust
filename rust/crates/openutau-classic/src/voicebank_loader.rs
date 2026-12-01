use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{Context, Result};
use encoding_rs::Encoding;
use indexmap::IndexMap;
use openutau_core::ustx::USingerType;
use openutau_core::util::{music_math, preferences};
use unicode_normalization::{is_nfc, UnicodeNormalization};

use crate::text;
use crate::voicebank::{FileTrace, Oto, OtoSet, Voicebank};
use crate::voicebank_config::{Subbank, VoicebankConfig};

pub const CHAR_TXT: &str = "character.txt";
pub const CHAR_YAML: &str = "character.yaml";
pub const ENUCONFIG_YAML: &str = "enuconfig.yaml";
pub const DSCONFIG_YAML: &str = "dsconfig.yaml";
pub const CONFIG_YAML: &str = "config.yaml";
pub const OTO_INI: &str = "oto.ini";

static IS_TEST: AtomicBool = AtomicBool::new(false);

/// Tests skip the sound file existence check, since test voicebanks ship without samples.
pub fn set_is_test(value: bool) {
    IS_TEST.store(value, Ordering::Relaxed);
}

pub fn is_test() -> bool {
    IS_TEST.load(Ordering::Relaxed)
}

pub struct VoicebankLoader {
    base_path: PathBuf,
}

impl VoicebankLoader {
    pub fn new(base_path: impl Into<PathBuf>) -> Self {
        VoicebankLoader { base_path: base_path.into() }
    }

    /// Reads the info of every voicebank under the base path, without otos.
    pub fn search_all(&self) -> Vec<Voicebank> {
        if !self.base_path.is_dir() {
            return Vec::new();
        }
        let mut files = Vec::new();
        if preferences::get().load_deep_folder_singer {
            find_files_recursive(&self.base_path, CHAR_TXT, &mut files);
        } else {
            for dir in text::list_dirs(&self.base_path) {
                files.extend(text::list_files(&dir, |name| text::file_name_eq(name, CHAR_TXT)));
            }
        }
        files
            .into_iter()
            .filter_map(|file_path| {
                let mut voicebank = Voicebank::default();
                match load_info(&mut voicebank, &file_path, &self.base_path) {
                    Ok(()) => Some(voicebank),
                    Err(e) => {
                        log::error!("Failed to load {} info. {e:#}", file_path.display());
                        None
                    }
                }
            })
            .collect()
    }
}

fn find_files_recursive(dir: &Path, name: &str, out: &mut Vec<PathBuf>) {
    out.extend(text::list_files(dir, |n| text::file_name_eq(n, name)));
    for sub in text::list_dirs(dir) {
        find_files_recursive(&sub, name, out);
    }
}

pub fn load_voicebank(voicebank: &mut Voicebank) -> Result<()> {
    let file = voicebank.file.clone();
    let base_path = voicebank.base_path.clone();
    load_info(voicebank, &file, &base_path)?;
    load_subbanks(voicebank);
    load_oto_sets(voicebank, &text::dir_of(&file))
}

pub fn load_info(voicebank: &mut Voicebank, file_path: &Path, base_path: &Path) -> Result<()> {
    let dir = text::dir_of(file_path);
    let yaml_file = dir.join(CHAR_YAML);
    let mut bank_config = None;
    if yaml_file.is_file() {
        match VoicebankConfig::load(&yaml_file) {
            Ok(config) => bank_config = config,
            Err(e) => log::error!("Failed to load yaml {}: {e:#}", yaml_file.display()),
        }
    }
    let singer_type = bank_config.as_ref().and_then(|c| c.singer_type.as_deref()).unwrap_or("");
    match singer_type_from_name(singer_type) {
        Some(t) => voicebank.singer_type = t,
        None => {
            // Legacy detection. Do not add more here.
            if dir.join(ENUCONFIG_YAML).is_file() {
                voicebank.singer_type = USingerType::Enunu;
            } else if dir.join(DSCONFIG_YAML).is_file() {
                voicebank.singer_type = USingerType::DiffSinger;
            } else if voicebank.singer_type != USingerType::Enunu {
                voicebank.singer_type = USingerType::Classic;
            }
        }
    }
    let mut encoding = encoding_rs::SHIFT_JIS;
    if let Some(name) = bank_config.as_ref().and_then(|c| c.text_file_encoding.as_deref()).filter(|n| !n.is_empty()) {
        encoding = text::encoding_for_name(name).with_context(|| format!("Unknown encoding {name}"))?;
    }
    let bytes = std::fs::read(file_path).with_context(|| format!("Failed to read {}", file_path.display()))?;
    parse_character_txt(voicebank, &bytes, file_path, base_path, encoding);
    if let Some(config) = &bank_config {
        apply_config(voicebank, config);
    }
    Ok(())
}

/// The names character.yaml accepts for `singer_type` (C# `SingerTypeUtils.SingerTypeFromName`).
pub fn singer_type_from_name(name: &str) -> Option<USingerType> {
    Some(match name {
        "utau" => USingerType::Classic,
        "enunu" => USingerType::Enunu,
        "diffsinger" => USingerType::DiffSinger,
        "voicevox" => USingerType::Voicevox,
        _ => return None,
    })
}

/// Keys and values are not trimmed: the C# trims a copy and discards it.
pub fn parse_character_txt(
    voicebank: &mut Voicebank,
    bytes: &[u8],
    file_path: &Path,
    base_path: &Path,
    encoding: &'static Encoding,
) {
    voicebank.base_path = base_path.to_path_buf();
    voicebank.file = file_path.to_path_buf();
    voicebank.text_file_encoding = encoding;
    let content = text::decode(bytes, encoding);
    let mut other_lines = Vec::new();
    for raw in text::lines(&content) {
        let line = raw.trim();
        let pair = line.split_once('=').or_else(|| line.split_once(':')).or_else(|| line.split_once('：'));
        let Some((key, value)) = pair else {
            other_lines.push(line);
            continue;
        };
        let key = key.to_lowercase();
        if key == "name" {
            voicebank.name = value.to_string();
        } else if key == "名前" && voicebank.name.is_empty() {
            voicebank.name = value.to_string();
        } else if key == "image" {
            voicebank.image = Some(value.to_string());
        } else if key == "author" || key == "created by" {
            voicebank.author = value.to_string();
        } else if key.starts_with("voice") || key == "cv" {
            voicebank.voice = value.to_string();
        } else if key == "sample" {
            voicebank.sample = Some(value.to_string());
        } else if key == "web" {
            voicebank.web = value.to_string();
        } else if key == "version" {
            voicebank.version = value.to_string();
        } else {
            other_lines.push(line);
        }
    }
    voicebank.other_info = other_lines.join("\n");
    voicebank.id = text::relative_path(base_path, &text::dir_of(file_path));
    if voicebank.name.is_empty() {
        voicebank.name = format!("No Name ({})", voicebank.id);
    }
}

pub fn apply_config(bank: &mut Voicebank, config: &VoicebankConfig) {
    fn non_blank(value: &Option<String>) -> Option<&String> {
        value.as_ref().filter(|v| !v.trim().is_empty())
    }
    if let Some(name) = non_blank(&config.name) {
        bank.name = name.clone();
    }
    if let Some(names) = &config.localized_names {
        bank.localized_names.extend(names.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    if let Some(terms) = &config.search_terms {
        bank.search_terms.extend(terms.iter().filter(|t| !t.trim().is_empty()).cloned());
    }
    if let Some(image) = non_blank(&config.image) {
        bank.image = Some(image.clone());
    }
    if let Some(portrait) = non_blank(&config.portrait) {
        bank.portrait = Some(portrait.clone());
        bank.portrait_opacity = config.portrait_opacity;
        bank.portrait_height = config.portrait_height;
    }
    if let Some(author) = non_blank(&config.author) {
        bank.author = author.clone();
    }
    if let Some(voice) = non_blank(&config.voice) {
        bank.voice = voice.clone();
    }
    if let Some(web) = non_blank(&config.web) {
        bank.web = web.clone();
    }
    if let Some(version) = non_blank(&config.version) {
        bank.version = version.clone();
    }
    if let Some(sample) = non_blank(&config.sample) {
        bank.sample = Some(sample.clone());
    }
    if let Some(phonemizer) = non_blank(&config.default_phonemizer) {
        bank.default_phonemizer = phonemizer.clone();
    }
    if let Some(subbanks) = config.subbanks.as_ref().filter(|s| !s.is_empty()) {
        bank.subbanks.extend(subbanks.iter().cloned());
    }
    if bank.singer_type == USingerType::Classic && config.use_filename_as_alias.is_some() {
        bank.use_filename_as_alias = config.use_filename_as_alias;
    }
}

pub fn load_subbanks(voicebank: &mut Voicebank) {
    if voicebank.subbanks.is_empty() {
        load_prefix_map(voicebank);
    }
    if voicebank.subbanks.is_empty() {
        voicebank.subbanks.push(Subbank { tone_ranges: Some(Vec::new()), ..Default::default() });
    }
}

pub fn load_prefix_map(voicebank: &mut Voicebank) {
    let dir = voicebank.dir();
    let file_path = dir.join("prefix.map");
    if file_path.is_file() {
        load_map(voicebank, &file_path, "");
    }
    // Per-color maps used with presamp.
    let map_dir = dir.join("prefix");
    if map_dir.is_dir() {
        for map_path in text::list_files(&map_dir, |name| text::has_extension(name, "map")) {
            let color = text::file_stem(&map_path);
            load_map(voicebank, &map_path, &color);
        }
    }
}

pub fn load_map(voicebank: &mut Voicebank, file_path: &Path, color: &str) {
    let bytes = match std::fs::read(file_path) {
        Ok(bytes) => bytes,
        Err(e) => {
            log::error!("Failed to load {}: {e}", file_path.display());
            return;
        }
    };
    let map = parse_prefix_map(&bytes, voicebank.text_file_encoding);
    for ((prefix, suffix), tones) in map {
        voicebank.subbanks.push(Subbank {
            color: color.to_string(),
            prefix,
            suffix: format!("{color}{suffix}"),
            tone_ranges: Some(tone_ranges_of(&tones)),
        });
    }
}

/// Collapses consecutive tones into "C4" or "C4-E4" ranges.
fn tone_ranges_of(tones: &BTreeSet<i32>) -> Vec<String> {
    let mut ranges = Vec::new();
    let mut range_start: Option<i32> = None;
    let mut range_end: Option<i32> = None;
    for i in 0..=music_math::TONE_COUNT {
        if tones.contains(&i) && i < music_math::TONE_COUNT {
            if range_start.is_none() {
                range_start = Some(i);
            } else {
                range_end = Some(i);
            }
        } else if let Some(start) = range_start {
            match range_end {
                Some(end) => ranges.push(format!("{}-{}", music_math::get_tone_name(start), music_math::get_tone_name(end))),
                None => ranges.push(music_math::get_tone_name(start)),
            }
            range_start = None;
            range_end = None;
        }
    }
    ranges
}

/// Maps (prefix, suffix) to the tones using it, in order of first appearance.
pub fn parse_prefix_map(bytes: &[u8], encoding: &'static Encoding) -> IndexMap<(String, String), BTreeSet<i32>> {
    let content = text::decode(bytes, encoding);
    let mut result: IndexMap<(String, String), BTreeSet<i32>> = IndexMap::new();
    for line in text::lines(&content) {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() == 3 {
            let tone = music_math::name_to_tone(parts[0]);
            result.entry((parts[1].to_string(), parts[2].to_string())).or_default().insert(tone);
        }
    }
    result
}

pub fn load_oto_sets(voicebank: &mut Voicebank, dir_path: &Path) -> Result<()> {
    let oto_file = dir_path.join(OTO_INI);
    if oto_file.is_file() {
        let mut oto_set = parse_oto_set_file(&oto_file, voicebank.text_file_encoding, voicebank.use_filename_as_alias)
            .with_context(|| format!("Failed to load {}", oto_file.display()))?;
        let name = text::relative_path(&voicebank.dir(), dir_path);
        oto_set.name = if name == "." { String::new() } else { name };
        voicebank.oto_sets.push(oto_set);
    }
    for dir in text::list_dirs(dir_path) {
        load_oto_sets(voicebank, &dir)?;
    }
    Ok(())
}

pub fn parse_oto_set_file(file_path: &Path, encoding: &'static Encoding, use_filename_as_alias: Option<bool>) -> Result<OtoSet> {
    let bytes = std::fs::read(file_path)?;
    let encoding = oto_declared_encoding(&bytes).unwrap_or(encoding);
    let mut oto_set = parse_oto_set(&bytes, &file_path.to_string_lossy(), encoding);
    oto_set.file = file_path.to_path_buf();
    if !is_test() {
        check_wav_exist(&mut oto_set);
    }
    add_alias_for_missing_files(&mut oto_set);
    if use_filename_as_alias == Some(true) {
        add_filename_alias(&mut oto_set);
    }
    Ok(oto_set)
}

/// An oto.ini may declare its encoding in a `#Charset:` line within its first 10 lines.
fn oto_declared_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
    let content = text::decode(bytes, encoding_rs::SHIFT_JIS);
    for line in text::lines(&content).into_iter().take(10) {
        let line = line.trim();
        if line.starts_with("#Charset:") {
            return text::encoding_for_name(&line.replace("#Charset:", ""));
        }
    }
    None
}

pub fn parse_oto_set(bytes: &[u8], file_path: &str, encoding: &'static Encoding) -> OtoSet {
    let content = text::decode(bytes, encoding);
    let file: Arc<str> = Arc::from(file_path);
    let mut oto_set = OtoSet { file: PathBuf::from(file_path), ..Default::default() };
    for (line_number, raw) in text::lines(&content).into_iter().enumerate() {
        let trace = FileTrace { file: file.clone(), line_number, line: raw.trim().to_string() };
        let oto = parse_oto(trace);
        if !oto.error.is_empty() {
            log::error!("Failed to parse\n{}", oto.error);
        }
        oto_set.otos.push(oto);
    }
    oto_set
}

const OTO_FORMAT: &str = "<wav>=<alias>,<offset>,<consonant>,<cutoff>,<preutter>,<overlap>";

fn parse_oto(trace: FileTrace) -> Oto {
    let mut oto = Oto::default();
    let line = trace.line.clone();
    if line.trim().is_empty() {
        oto.file_trace = Some(trace);
        return oto;
    }
    let parts: Vec<&str> = line.split('=').collect();
    if parts.len() < 2 {
        oto.error = format!("Line does not match format {OTO_FORMAT}.");
        oto.file_trace = Some(trace);
        return oto;
    }
    oto.wav = parts[0].trim().to_string();
    let fields: Vec<&str> = parts[1].split(',').collect();
    oto.alias = fields.first().copied().unwrap_or("").to_string();
    if oto.alias.is_empty() {
        oto.alias = remove_extension(&oto.wav).to_string();
    }
    oto.phonetic = oto.alias.clone();
    let names = ["offset", "consonant", "cutoff", "preutter", "overlap"];
    let mut values = [0.0; 5];
    for (i, name) in names.iter().enumerate() {
        let field = fields.get(i + 1).copied().unwrap_or("");
        if field.is_empty() {
            continue;
        }
        match text::parse_double(field) {
            Some(v) => values[i] = v,
            None => {
                oto.error = format!("{trace}\nFailed to parse {name}. Format is {OTO_FORMAT}.");
                // Fields parsed before the failure are kept, like the C# out parameters.
                [oto.offset, oto.consonant, oto.cutoff, oto.preutter, oto.overlap] = values;
                oto.file_trace = Some(trace);
                return oto;
            }
        }
    }
    [oto.offset, oto.consonant, oto.cutoff, oto.preutter, oto.overlap] = values;
    oto.is_valid = true;
    oto.file_trace = Some(trace);
    oto
}

fn remove_extension(file_path: &str) -> &str {
    let ext = text::extension(file_path);
    &file_path[..file_path.len() - ext.len()]
}

/// Sound files not in the oto get an alias of their file name.
fn add_alias_for_missing_files(oto_set: &mut OtoSet) {
    let known_files: HashSet<String> = oto_set.otos.iter().filter(|o| o.is_valid).map(|o| o.wav.clone()).collect();
    let dir = text::dir_of(&oto_set.file);
    for wav in text::list_files(&dir, |name| text::has_extension(name, "wav")) {
        let file = text::file_name(&wav);
        if !known_files.contains(&file) {
            let alias = text::file_stem(&wav);
            oto_set.otos.push(Oto { phonetic: alias.clone(), alias, wav: file, ..Default::default() });
        }
    }
}

/// Marks otos whose sound file is missing, and repoints otos whose file name is stored in NFD on disk.
fn check_wav_exist(oto_set: &mut OtoSet) {
    let dir = text::dir_of(&oto_set.file);
    let nfd_files: std::collections::HashMap<String, String> = text::list_files(&dir, |name| text::has_extension(name, "wav"))
        .iter()
        .map(|f| text::file_name(f))
        .filter(|name| !is_nfc(name))
        .map(|name| (name.nfc().collect::<String>(), name))
        .collect();
    let mut groups: IndexMap<String, Vec<usize>> = IndexMap::new();
    for (i, oto) in oto_set.otos.iter().enumerate().filter(|(_, o)| o.is_valid) {
        groups.entry(oto.wav.clone()).or_default().push(i);
    }
    for (wav, indices) in groups {
        let path = dir.join(&wav);
        if path.exists() {
            continue;
        }
        if let Some(nfd_file) = nfd_files.get(&wav.nfc().collect::<String>()) {
            for i in indices {
                oto_set.otos[i].wav = nfd_file.clone();
            }
            continue;
        }
        let message = format!("Sound file missing. {}", path.display());
        log::error!("{message}");
        for i in indices {
            let oto = &mut oto_set.otos[i];
            if oto.error.is_empty() {
                oto.error = message.clone();
            }
            oto.is_valid = false;
        }
    }
}

/// Adds the file name of each sample as an alias, copying the timing of its earliest oto.
fn add_filename_alias(oto_set: &mut OtoSet) {
    let mut files: Vec<String> = Vec::new();
    for oto in oto_set.otos.iter().filter(|o| o.is_valid) {
        if !files.contains(&oto.wav) {
            files.push(oto.wav.clone());
        }
    }
    for wav in files {
        let filename = remove_extension(&wav);
        let filename = filename.rsplit(['/', '\\']).next().unwrap_or(filename).to_string();
        if oto_set.otos.iter().any(|o| o.alias == filename) {
            continue;
        }
        let mut by_offset: Vec<&Oto> = oto_set.otos.iter().collect();
        by_offset.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        let Some(reference) = by_offset.into_iter().find(|o| o.wav == wav) else {
            continue;
        };
        let oto = Oto {
            alias: filename.clone(),
            phonetic: filename,
            wav: wav.clone(),
            offset: reference.offset,
            consonant: reference.consonant,
            cutoff: reference.cutoff,
            preutter: reference.preutter,
            overlap: reference.overlap,
            is_valid: true,
            error: reference.error.clone(),
            file_trace: reference.file_trace.clone(),
        };
        oto_set.otos.push(oto);
    }
}

pub fn write_oto_sets(voicebank: &Voicebank) -> Result<()> {
    for oto_set in &voicebank.oto_sets {
        std::fs::write(&oto_set.file, write_oto_set(oto_set, voicebank.text_file_encoding))?;
        log::info!("Write oto set {}", oto_set.name);
    }
    Ok(())
}

/// Invalid lines are written back as they were read; otos made up from file names are written as new lines.
pub fn write_oto_set(oto_set: &OtoSet, encoding: &'static Encoding) -> Vec<u8> {
    let mut out = String::new();
    for oto in &oto_set.otos {
        if let (false, Some(trace)) = (oto.is_valid, &oto.file_trace) {
            out.push_str(&trace.line);
            out.push('\n');
            continue;
        }
        out.push_str(&format!(
            "{}={},{},{},{},{},{}\n",
            oto.wav,
            oto.alias,
            text::format_double(oto.offset),
            text::format_double(oto.consonant),
            text::format_double(oto.cutoff),
            text::format_double(oto.preutter),
            text::format_double(oto.overlap)
        ));
    }
    text::encode_with_preamble(&out, encoding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oto_set_round_trip() {
        let input = "a.wav=,,,,,
a.wav=- a,
a.wav=a R,500,,,
!@#$!@#$
aoieu.wav=- a,,,,,,,,,

aoieu.wav=a o,,
aoieu.wav=o i,,,
aoieu.wav=i e,,100,150,,,
aoieu.wav=e u,20,
aoieu.wav=u R,5,,33,44,,
";
        let expected = "a.wav=a,0,0,0,0,0
a.wav=- a,0,0,0,0,0
a.wav=a R,500,0,0,0,0
!@#$!@#$
aoieu.wav=- a,0,0,0,0,0

aoieu.wav=a o,0,0,0,0,0
aoieu.wav=o i,0,0,0,0,0
aoieu.wav=i e,0,100,150,0,0
aoieu.wav=e u,20,0,0,0,0
aoieu.wav=u R,5,0,33,44,0
";

        let oto_set = parse_oto_set(input.as_bytes(), "oto.ini", encoding_rs::SHIFT_JIS);
        let written = write_oto_set(&oto_set, encoding_rs::SHIFT_JIS);

        assert_eq!(String::from_utf8(written).unwrap(), expected);
    }

    #[test]
    fn invalid_number_keeps_the_line_as_error() {
        let oto_set = parse_oto_set(b"a.wav=a,x,1", "oto.ini", encoding_rs::SHIFT_JIS);

        let oto = &oto_set.otos[0];
        assert!(!oto.is_valid);
        assert!(oto.error.ends_with(&format!("Failed to parse offset. Format is {OTO_FORMAT}.")));
    }

    #[test]
    fn prefix_map_collapses_tone_ranges() {
        let map = parse_prefix_map(b"C4\t\t_C4\nC#4\t\t_C4\nD4\t\t_C4\nF4\t\t_F4\n", encoding_rs::SHIFT_JIS);

        let ranges: Vec<Vec<String>> = map.values().map(tone_ranges_of).collect();
        assert_eq!(ranges, vec![vec!["C4-D4".to_string()], vec!["F4".to_string()]]);
    }

    #[test]
    fn character_txt_falls_back_to_id_name() {
        let mut bank = Voicebank::default();
        let base = std::env::temp_dir();
        let file = base.join("bank").join(CHAR_TXT);

        parse_character_txt(&mut bank, "author=me\r\nfoo".as_bytes(), &file, &base, encoding_rs::SHIFT_JIS);

        assert_eq!(bank.name, "No Name (bank)");
        assert_eq!(bank.author, "me");
        assert_eq!(bank.other_info, "foo");
    }
}

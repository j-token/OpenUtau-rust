//! presamp.ini, specification: https://delta-kimigatame.hatenablog.jp/entry/ar483589

use std::path::Path;

use encoding_rs::Encoding;
use indexmap::IndexMap;
use once_cell::sync::Lazy;
use regex::Regex;

use crate::text;

#[derive(Clone, Debug, PartialEq)]
pub struct PresampPhoneme {
    pub phoneme: String,
    pub vowel: String,
    pub vowel_vol: i32,
    pub consonant: String,
    pub not_clossfade: bool,
    pub is_priority: bool,
}

impl Default for PresampPhoneme {
    fn default() -> Self {
        PresampPhoneme {
            phoneme: String::new(),
            vowel: String::new(),
            vowel_vol: 100,
            consonant: String::new(),
            not_clossfade: false,
            is_priority: false,
        }
    }
}

impl PresampPhoneme {
    pub fn has_vowel(&self) -> bool {
        !self.vowel.is_empty()
    }
    pub fn has_consonant(&self) -> bool {
        !self.consonant.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PresampVowel {
    pub vowel_lower: String,
    pub vowel_upper: String,
    pub phonemes: Vec<String>,
    pub vol: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresampConsonant {
    pub consonant: String,
    pub phonemes: Vec<String>,
    pub not_clossfade: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PresampAliasRules {
    pub vcpad: String,
    pub vcvpad: String,
    vcv: String,
    pub begining_cv: String,
    pub cross_cv: String,
    pub vc: String,
    pub cv: String,
    pub c: String,
    pub long_v: String,
    pub ending1: String,
    pub ending2: String,
}

impl Default for PresampAliasRules {
    fn default() -> Self {
        PresampAliasRules {
            vcpad: " ".into(),
            vcvpad: " ".into(),
            vcv: "%v%%VCVPAD%%CV%".into(),
            begining_cv: "-%VCVPAD%%CV%".into(),
            cross_cv: "*%VCVPAD%%CV%".into(),
            vc: "%v%%vcpad%%c%,%c%%vcpad%%c%".into(),
            cv: "%CV%,%c%%V%".into(),
            c: "%c%".into(),
            long_v: "%V%ー".into(),
            ending1: "%v%%VCPAD%R".into(),
            ending2: "-".into(),
        }
    }
}

impl PresampAliasRules {
    /// The VCV rule with its pads filled in.
    pub fn vcv(&self) -> String {
        self.vcv.replace("%CVPAD%", &self.vcpad).replace("%VCVPAD%", &self.vcvpad)
    }
    pub fn set_vcv(&mut self, value: &str) {
        self.vcv = value.to_string();
    }
}

#[derive(Clone, Debug)]
pub struct Presamp {
    pub file_exists: bool,
    pub vowels: IndexMap<String, PresampVowel>,
    pub consonants: IndexMap<String, PresampConsonant>,
    pub priorities: Vec<String>,
    pub replace: IndexMap<String, String>,
    pub alias_rules: PresampAliasRules,
    pub prefixs: Vec<String>,
    pub suffix_order: Vec<String>,
    pub nums: Vec<String>,
    pub appends: Vec<String>,
    pub pitches: Vec<String>,
    pub alias_priority_default: Vec<String>,
    pub alias_priority_dif_append: Vec<String>,
    pub alias_priority_dif_pitch: Vec<String>,
    pub split: bool,
    pub must_vc: bool,
    pub c_flags: String,
    pub vc_length_from_cv: bool,
    /// 0: none, 1: add an ending note, 2: convert the last note.
    pub add_ending: i32,
    pub phoneme_list: IndexMap<String, PresampPhoneme>,
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

impl Default for Presamp {
    fn default() -> Self {
        Presamp::new()
    }
}

impl Presamp {
    pub fn new() -> Presamp {
        let mut presamp = Presamp {
            file_exists: false,
            vowels: IndexMap::new(),
            consonants: IndexMap::new(),
            priorities: Vec::new(),
            replace: IndexMap::new(),
            alias_rules: PresampAliasRules::default(),
            prefixs: Vec::new(),
            suffix_order: Vec::new(),
            nums: Vec::new(),
            appends: Vec::new(),
            pitches: Vec::new(),
            alias_priority_default: Vec::new(),
            alias_priority_dif_append: Vec::new(),
            alias_priority_dif_pitch: Vec::new(),
            split: true,
            must_vc: false,
            c_flags: String::new(),
            vc_length_from_cv: true,
            add_ending: 1,
            phoneme_list: IndexMap::new(),
        };
        presamp.reset();
        presamp.make_phoneme_list();
        presamp
    }

    pub fn reset(&mut self) {
        self.set_vowels(&DEF_VOWELS.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        self.set_consonants(&DEF_CONSONANTS.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        self.priorities = strings(&["k", "ky", "g", "gy", "t", "ty", "d", "dy", "ch", "ts", "b", "by", "p", "py", "r", "ry"]);
        self.replace = DEF_REPLACE.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        self.alias_rules = PresampAliasRules::default();
        self.prefixs = Vec::new();
        self.suffix_order = strings(&["%num%", "%append%", "%pitch%"]);
        self.nums = strings(&DEF_NUMS);
        self.appends = strings(&DEF_APPENDS);
        self.pitches = DEF_PITCHES.iter().map(|s| s.to_string()).collect();
        self.alias_priority_default = strings(&["VCV", "CVVC", "CROSS_CV", "CV", "BEGINING_CV"]);
        self.alias_priority_dif_append = strings(&["CVVC", "VCV", "CROSS_CV", "CV", "BEGINING_CV"]);
        self.alias_priority_dif_pitch = strings(&["CVVC", "VCV", "CROSS_CV", "CV", "BEGINING_CV"]);
        self.split = true;
        self.must_vc = false;
        self.c_flags = "p0".into();
        self.vc_length_from_cv = true;
        self.add_ending = 1;
    }

    /// Loads `dir_path/presamp.ini`, keeping defaults for sections the file lacks.
    pub fn read_presamp_ini(&mut self, dir_path: &Path, text_file_encoding: &'static Encoding) {
        self.reset();
        let ini_path = dir_path.join("presamp.ini");
        if !ini_path.is_file() {
            self.file_exists = false;
            self.make_phoneme_list();
            return;
        }
        self.file_exists = true;
        match std::fs::read(&ini_path) {
            Ok(bytes) => {
                let encoding = detect_encoding(&bytes, text_file_encoding);
                let content = text::decode(&bytes, encoding);
                self.parse(&content);
            }
            Err(e) => log::error!("failed to load presamp.ini: {e}"),
        }
        self.make_phoneme_list();
    }

    /// Lines keep their case and spacing; section names are matched upper-cased.
    fn parse(&mut self, content: &str) {
        let mut current_block = String::new();
        let mut vowel_lines: Option<Vec<String>> = None;
        let mut consonant_lines: Option<Vec<String>> = None;
        for line in text::lines(content) {
            if line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                current_block = line.to_uppercase();
                match current_block.as_str() {
                    "[VOWEL]" => self.vowels.clear(),
                    "[CONSONANT]" => self.consonants.clear(),
                    "[PRIORITY]" => self.priorities.clear(),
                    "[REPLACE]" => self.replace.clear(),
                    "[PRE]" => self.prefixs.clear(),
                    "[NUM]" => self.nums.clear(),
                    "[APPEND]" => self.appends.clear(),
                    "[PITCH]" => self.pitches.clear(),
                    "[ALIAS_PRIORITY]" => self.alias_priority_default.clear(),
                    "[ALIAS_PRIORITY_DIFAPPEND]" => self.alias_priority_dif_append.clear(),
                    "[ALIAS_PRIORITY_DIFPITCH]" => self.alias_priority_dif_pitch.clear(),
                    "[CFLAGS]" => self.c_flags.clear(),
                    _ => {}
                }
                continue;
            }
            self.parse_line(&current_block, line, &mut vowel_lines, &mut consonant_lines);
        }
        if let Some(lines) = vowel_lines {
            self.set_vowels(&lines);
        }
        if let Some(lines) = consonant_lines {
            self.set_consonants(&lines);
        }
    }

    fn parse_line(&mut self, block: &str, line: &str, vowel_lines: &mut Option<Vec<String>>, consonant_lines: &mut Option<Vec<String>>) {
        static SUFFIX_ORDER: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(?:%num%|%append%|%pitch%)+$").unwrap());
        static SUFFIX_TOKEN: Lazy<Regex> = Lazy::new(|| Regex::new(r"%num%|%append%|%pitch%").unwrap());
        static AT_MARKER: Lazy<Regex> = Lazy::new(|| Regex::new(r"^@.+@$").unwrap());
        match block {
            "[VOWEL]" => vowel_lines.get_or_insert_with(Vec::new).push(line.to_string()),
            "[CONSONANT]" => consonant_lines.get_or_insert_with(Vec::new).push(line.to_string()),
            "[PRIORITY]" => self.priorities.extend(line.split(',').map(String::from)),
            "[REPLACE]" => {
                if let Some((key, value)) = line.split_once('=') {
                    self.replace.insert(key.to_string(), value.to_string());
                }
            }
            "[ALIAS]" => {
                let Some((key, value)) = line.split_once('=') else {
                    return;
                };
                let rules = &mut self.alias_rules;
                match key.to_uppercase().as_str() {
                    "VCV" => rules.vcv = value.into(),
                    "BEGINING_CV" => rules.begining_cv = value.into(),
                    "CROSS_CV" => rules.cross_cv = value.into(),
                    "VC" => rules.vc = value.into(),
                    "CV" => rules.cv = value.into(),
                    "C" => rules.c = value.into(),
                    "LONG_V" => rules.long_v = value.into(),
                    "VCPAD" if !value.is_empty() => rules.vcpad = value.into(),
                    "VCVPAD" if !value.is_empty() => rules.vcvpad = value.into(),
                    "ENDING1" => rules.ending1 = value.into(),
                    "ENDING2" => rules.ending2 = value.into(),
                    _ => {}
                }
            }
            "[ENDTYPE]" | "[ENDTYPE1]" => self.alias_rules.ending1 = line.into(),
            "[ENDTYPE2]" => self.alias_rules.ending2 = line.into(),
            "[VCPAD]" => {
                if !line.is_empty() {
                    self.alias_rules.vcpad = line.into();
                }
            }
            "[PRE]" => {
                if !self.prefixs.iter().any(|p| p == line) {
                    self.prefixs.push(line.into());
                }
            }
            "[SU]" => {
                let has_all = line.contains("%num%") && line.contains("%append%") && line.contains("%pitch%");
                if has_all && SUFFIX_ORDER.is_match(line) {
                    self.suffix_order = SUFFIX_TOKEN.find_iter(line).map(|m| m.as_str().to_string()).collect();
                }
            }
            "[NUM]" => {
                if !AT_MARKER.is_match(line) {
                    self.nums.push(line.into());
                }
            }
            "[APPEND]" => {
                if !AT_MARKER.is_match(line) {
                    self.appends.push(line.into());
                }
            }
            "[PITCH]" => {
                if !AT_MARKER.is_match(line) {
                    self.pitches.push(line.into());
                }
            }
            // A list with the default 5 entries is replaced by the single custom entry.
            "[ALIAS_PRIORITY]" => replace_if_default_size(&mut self.alias_priority_default, line),
            "[ALIAS_PRIORITY_DIFAPPEND]" => replace_if_default_size(&mut self.alias_priority_dif_append, line),
            "[ALIAS_PRIORITY_DIFPITCH]" => replace_if_default_size(&mut self.alias_priority_dif_pitch, line),
            "[SPLIT]" => match line {
                "0" => self.split = false,
                "1" => self.split = true,
                _ => {}
            },
            "[MUSTVC]" => match line {
                "0" => self.must_vc = false,
                "1" => self.must_vc = true,
                _ => {}
            },
            "[CFLAGS]" => self.c_flags = line.into(),
            "[VCLENGTH]" => match line {
                "0" => self.vc_length_from_cv = true,
                "1" => self.vc_length_from_cv = false,
                _ => {}
            },
            "[ENDFLAG]" => {
                if let Some(value) = parse_dotnet_int(line) {
                    self.add_ending = value;
                }
            }
            _ => {}
        }
    }

    fn make_phoneme_list(&mut self) {
        self.phoneme_list.clear();
        for pc in self.consonants.values() {
            let consonant_entry = PresampPhoneme {
                phoneme: pc.consonant.clone(),
                consonant: pc.consonant.clone(),
                not_clossfade: pc.not_clossfade,
                ..Default::default()
            };
            self.phoneme_list.entry(pc.consonant.clone()).or_insert(consonant_entry);
            for phoneme in &pc.phonemes {
                self.phoneme_list.entry(phoneme.clone()).or_insert_with(|| PresampPhoneme {
                    phoneme: phoneme.clone(),
                    consonant: pc.consonant.clone(),
                    not_clossfade: pc.not_clossfade,
                    ..Default::default()
                });
            }
        }
        for pv in self.vowels.values() {
            for phoneme in &pv.phonemes {
                let pp = self
                    .phoneme_list
                    .entry(phoneme.clone())
                    .or_insert_with(|| PresampPhoneme { phoneme: phoneme.clone(), ..Default::default() });
                pp.vowel = pv.vowel_lower.clone();
                pp.vowel_vol = pv.vol;
            }
        }
        // Contracted sounds take their vowel from the small kana they end with.
        for i in 0..self.phoneme_list.len() {
            let pp = &self.phoneme_list[i];
            if pp.has_vowel() {
                continue;
            }
            let Some(last) = pp.phoneme.chars().last() else {
                continue;
            };
            if let Some(vowel) = self.phoneme_list.get(last.to_string().as_str()) {
                let (vowel_name, vowel_vol) = (vowel.vowel.clone(), vowel.vowel_vol);
                let pp = &mut self.phoneme_list[i];
                pp.vowel = vowel_name;
                pp.vowel_vol = vowel_vol;
            }
        }
        for p in &self.priorities {
            if let Some(phoneme) = self.phoneme_list.get_mut(p) {
                phoneme.is_priority = true;
            }
        }
    }

    /// Breaks a lyric down into `[pre-vowel, phoneme, suffix]`.
    pub fn parse_alias(&self, lyric: &str) -> [String; 3] {
        let mut pre_vowel = String::new();
        let mut phoneme = lyric.to_string();
        let mut suffix = String::new();

        let rules = &self.alias_rules;
        let pad = if !rules.vcpad.is_empty() && phoneme.contains(&rules.vcpad) {
            Some(&rules.vcpad)
        } else if !rules.vcvpad.is_empty() && phoneme.contains(&rules.vcvpad) {
            Some(&rules.vcvpad)
        } else {
            None
        };
        if let Some(pad) = pad {
            let split = dotnet_split(&phoneme, pad);
            if split.len() > 1 {
                pre_vowel = split[0].to_string();
                phoneme = split[1].to_string();
            }
        }
        if phoneme.is_empty() {
            return [pre_vowel, phoneme, suffix];
        }

        let first_len = phoneme.chars().next().map(char::len_utf8).unwrap_or(0);
        let saving = phoneme[..first_len].to_string();
        phoneme = phoneme[first_len..].to_string();

        for marker in self.nums.iter().chain(&self.appends).chain(&self.pitches) {
            if phoneme.contains(marker.as_str()) {
                let head = dotnet_split(&phoneme, marker)[0].to_string();
                suffix = remove_first_match(&phoneme, &head) + &suffix;
                phoneme = head;
            }
        }
        if phoneme.contains('_') {
            let head = phoneme.split('_').next().unwrap_or("").to_string();
            suffix = remove_first_match(&phoneme, &head) + &suffix;
            phoneme = head;
        }
        [pre_vowel, saving + &phoneme, suffix]
    }

    pub fn set_vowels(&mut self, list: &[String]) {
        let mut dict = IndexMap::new();
        for line in list {
            let parts: Vec<&str> = line.split('=').collect();
            if parts.len() < 3 {
                continue;
            }
            let mut vowel = PresampVowel {
                vowel_lower: parts[0].into(),
                vowel_upper: parts[1].into(),
                phonemes: parts[2].split(',').map(String::from).collect(),
                vol: 100,
            };
            if let Some(vol) = parts.get(3).and_then(|v| parse_dotnet_int(v)) {
                vowel.vol = vol;
            }
            dict.insert(vowel.vowel_lower.clone(), vowel);
        }
        self.vowels = dict;
    }

    pub fn set_consonants(&mut self, list: &[String]) {
        let mut dict = IndexMap::new();
        for line in list {
            let parts: Vec<&str> = line.split('=').collect();
            if parts.len() < 2 {
                continue;
            }
            let consonant = PresampConsonant {
                consonant: parts[0].into(),
                phonemes: parts[1].split(',').map(String::from).collect(),
                not_clossfade: parts.get(2) == Some(&"1"),
            };
            dict.insert(consonant.consonant.clone(), consonant);
        }
        self.consonants = dict;
    }
}

fn replace_if_default_size(list: &mut Vec<String>, line: &str) {
    if list.len() >= 5 {
        list.clear();
        list.push(line.into());
    }
}

/// `int.TryParse` with the default integer style: surrounding white space and a leading sign.
fn parse_dotnet_int(s: &str) -> Option<i32> {
    s.trim().parse().ok()
}

/// Picks the encoding the way the C# auto-detection does: strict UTF-8, then the singer's encoding,
/// then Shift-JIS, GBK, EUC-KR and Big5; the singer's encoding if none decodes cleanly.
fn detect_encoding(bytes: &[u8], text_file_encoding: &'static Encoding) -> &'static Encoding {
    if std::str::from_utf8(bytes).is_ok() {
        return encoding_rs::UTF_8;
    }
    if decodes_strictly(bytes, text_file_encoding) {
        return text_file_encoding;
    }
    [932, 936, 949, 950]
        .into_iter()
        .filter_map(text::encoding_for_code_page)
        .find(|enc| decodes_strictly(bytes, enc))
        .unwrap_or(text_file_encoding)
}

fn decodes_strictly(bytes: &[u8], encoding: &'static Encoding) -> bool {
    encoding.decode_without_bom_handling_and_without_replacement(bytes).is_some()
}

/// `string.Split(new[] { separator }, StringSplitOptions.None)`; an empty separator splits on white space.
fn dotnet_split<'a>(s: &'a str, separator: &str) -> Vec<&'a str> {
    if separator.is_empty() {
        s.split(char::is_whitespace).collect()
    } else {
        s.split(separator).collect()
    }
}

/// `new Regex(pattern).Replace(input, "", 1)`. The C# treats the text as a pattern; a pattern
/// that does not compile (the C# would throw) is removed literally instead.
fn remove_first_match(input: &str, pattern: &str) -> String {
    match Regex::new(pattern) {
        Ok(regex) => regex.replacen(input, 1, "").into_owned(),
        Err(_) => input.replacen(pattern, "", 1),
    }
}

const DEF_VOWELS: [&str; 7] = [
    "a=あ=ぁ,あ,か,が,さ,ざ,た,だ,な,は,ば,ぱ,ま,ゃ,や,ら,わ,ァ,ア,カ,ガ,サ,ザ,タ,ダ,ナ,ハ,バ,パ,マ,ャ,ヤ,ラ,ワ=100",
    "i=い=ぃ,い,き,ぎ,し,じ,ち,ぢ,に,ひ,び,ぴ,み,り,ゐ,ィ,イ,キ,ギ,シ,ジ,チ,ヂ,ニ,ヒ,ビ,ピ,ミ,リ,ヰ=100",
    "u=う=ぅ,う,く,ぐ,す,ず,つ,づ,ぬ,ふ,ぶ,ぷ,む,ゅ,ゆ,る,ゥ,ウ,ク,グ,ス,ズ,ツ,ヅ,ヌ,フ,ブ,プ,ム,ュ,ユ,ル,ヴ=100",
    "e=え=ぇ,え,け,げ,せ,ぜ,て,で,ね,へ,べ,ぺ,め,れ,ゑ,ェ,エ,ケ,ゲ,セ,ゼ,テ,デ,ネ,ヘ,ベ,ペ,メ,レ,ヱ=100",
    "o=お=ぉ,お,こ,ご,そ,ぞ,と,ど,の,ほ,ぼ,ぽ,も,ょ,よ,ろ,を,ォ,オ,コ,ゴ,ソ,ゾ,ト,ド,ノ,ホ,ボ,ポ,モ,ョ,ヨ,ロ,ヲ=100",
    "n=ん=ん=100",
    "N=ン=ン=100",
];

const DEF_CONSONANTS: [&str; 30] = [
    "ch=ch,ち,ちぇ,ちゃ,ちゅ,ちょ=1",
    "gy=gy,ぎ,ぎぇ,ぎゃ,ぎゅ,ぎょ=1",
    "ts=ts,つ,つぁ,つぃ,つぇ,つぉ=1",
    "ty=ty,てぃ,てぇ,てゃ,てゅ,てょ=1",
    "py=py,ぴ,ぴぇ,ぴゃ,ぴゅ,ぴょ=1",
    "ry=ry,り,りぇ,りゃ,りゅ,りょ=1",
    "ny=ny,に,にぇ,にゃ,にゅ,にょ=0",
    "r=r,ら,る,れ,ろ=1",
    "hy=hy,ひ,ひぇ,ひゃ,ひゅ,ひょ=0",
    "dy=dy,でぃ,でぇ,でゃ,でゅ,でょ=1",
    "by=by,び,びぇ,びゃ,びゅ,びょ=1",
    "b=b,ば,ぶ,べ,ぼ=1",
    "d=d,だ,で,ど,どぅ=1",
    "g=g,が,ぐ,げ,ご=1",
    "f=f,ふ,ふぁ,ふぃ,ふぇ,ふぉ=0",
    "h=h,は,へ,ほ=0",
    "k=k,か,く,け,こ=1",
    "j=j,じ,じぇ,じゃ,じゅ,じょ=0",
    "m=m,ま,む,め,も=0",
    "n=n,な,ぬ,ね,の=0",
    "p=p,ぱ,ぷ,ぺ,ぽ=1",
    "s=s,さ,す,すぃ,せ,そ=0",
    "sh=sh,し,しぇ,しゃ,しゅ,しょ=0",
    "t=t,た,て,と,とぅ=1",
    "w=w,うぃ,うぅ,うぇ,うぉ,わ,を=0",
    "v=v,ヴ,ヴぁ,ヴぃ,ヴぅ,ヴぇ,ヴぉ=0",
    "y=y,いぃ,いぇ,や,ゆ,よ,ゐ,ゑ=0",
    "ky=ky,き,きぇ,きゃ,きゅ,きょ=1",
    "z=z,ざ,ず,ずぃ,ぜ,ぞ=0",
    "my=my,み,みぇ,みゃ,みゅ,みょ=0",
];

const DEF_REPLACE: [(&str, &str); 167] = [
    ("N", "ン"), ("a", "あ"), ("ba", "ば"), ("be", "べ"), ("bi", "び"), ("bo", "ぼ"), ("bu", "ぶ"),
    ("bya", "びゃ"), ("bye", "びぇ"), ("byi", "び"), ("byo", "びょ"), ("byu", "びゅ"),
    ("cha", "ちゃ"), ("che", "ちぇ"), ("chi", "ち"), ("cho", "ちょ"), ("chu", "ちゅ"),
    ("da", "だ"), ("de", "で"), ("dha", "でゃ"), ("dhe", "でぇ"), ("dhi", "でぃ"), ("dho", "でょ"), ("dhu", "でゅ"),
    ("di", "でぃ"), ("do", "ど"), ("du", "どぅ"), ("e", "え"),
    ("fa", "ふぁ"), ("fe", "ふぇ"), ("fi", "ふぃ"), ("fo", "ふぉ"), ("fu", "ふ"), ("fyu", "ふゅ"),
    ("ga", "が"), ("ge", "げ"), ("gi", "ぎ"), ("go", "ご"), ("gu", "ぐ"),
    ("gya", "ぎゃ"), ("gye", "ぎぇ"), ("gyi", "ぎ"), ("gyo", "ぎょ"), ("gyu", "ぎゅ"),
    ("ha", "は"), ("he", "へ"), ("hi", "ひ"), ("ho", "ほ"), ("hu", "ふ"),
    ("hya", "ひゃ"), ("hye", "ひぇ"), ("hyi", "ひ"), ("hyo", "ひょ"), ("hyu", "ひゅ"),
    ("i", "い"), ("ja", "じゃ"), ("je", "じぇ"), ("ji", "じ"), ("jo", "じょ"), ("ju", "じゅ"),
    ("ka", "か"), ("ke", "け"), ("ki", "き"), ("ko", "こ"), ("ku", "く"),
    ("kya", "きゃ"), ("kye", "きぇ"), ("kyi", "き"), ("kyo", "きょ"), ("kyu", "きゅ"),
    ("ma", "ま"), ("me", "め"), ("mi", "み"), ("mo", "も"), ("mu", "む"),
    ("mya", "みゃ"), ("mye", "みぇ"), ("myi", "み"), ("myo", "みょ"), ("myu", "みゅ"),
    ("n", "ん"), ("na", "な"), ("ne", "ね"), ("ni", "に"), ("no", "の"), ("nu", "ぬ"),
    ("nya", "にゃ"), ("nye", "にぇ"), ("nyi", "に"), ("nyo", "にょ"), ("nyu", "にゅ"),
    ("o", "お"), ("pa", "ぱ"), ("pe", "ぺ"), ("pi", "ぴ"), ("po", "ぽ"), ("pu", "ぷ"),
    ("pya", "ぴゃ"), ("pye", "ぴぇ"), ("pyi", "ぴ"), ("pyo", "ぴょ"), ("pyu", "ぴゅ"),
    ("ra", "ら"), ("re", "れ"), ("ri", "り"), ("ro", "ろ"), ("ru", "る"),
    ("rya", "りゃ"), ("rye", "りぇ"), ("ryi", "り"), ("ryo", "りょ"), ("ryu", "りゅ"),
    ("sa", "さ"), ("se", "せ"), ("sha", "しゃ"), ("she", "しぇ"), ("shi", "し"), ("sho", "しょ"), ("shu", "しゅ"),
    ("si", "すぃ"), ("so", "そ"), ("su", "す"),
    ("ta", "た"), ("te", "て"), ("ti", "てぃ"), ("to", "と"),
    ("tsa", "つぁ"), ("tse", "つぇ"), ("tsi", "つぃ"), ("tso", "つぉ"), ("tsu", "つ"), ("tu", "とぅ"),
    ("tya", "てゃ"), ("tye", "てぇ"), ("tyi", "てぃ"), ("tyo", "てょ"), ("tyu", "てゅ"),
    ("u", "う"), ("va", "ヴぁ"), ("ve", "ヴぇ"), ("vi", "ヴぃ"), ("vo", "ヴぉ"), ("vu", "ヴ"), ("vyu", "ヴゅ"),
    ("wa", "わ"), ("we", "うぇ"), ("wi", "うぃ"), ("wo", "うぉ"), ("wu", "うぅ"),
    ("ya", "や"), ("ye", "いぇ"), ("yi", "い"), ("yo", "よ"), ("yu", "ゆ"),
    ("za", "ざ"), ("ze", "ぜ"), ("zi", "ずぃ"), ("zo", "ぞ"), ("zu", "ず"),
    ("zya", "じゃ"), ("zye", "じぇ"), ("zyi", "じ"), ("zyo", "じょ"), ("zyu", "じゅ"),
    ("を", "お"), ("ぢ", "じ"), ("づ", "ず"),
];

const DEF_NUMS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];

const DEF_APPENDS: [&str; 20] =
    ["強", "弱", "暗", "明", "囁", "叫", "超", "幼", "甘", "笑", "瞭", "憂", "優", "感", "張", "抗", "泣叫", "癖", "元気", "艶"];

static DEF_PITCHES: Lazy<Vec<String>> = Lazy::new(|| {
    let mut pitches = Vec::new();
    for octave in 1..=7 {
        for key in ["C", "C#", "Db", "D", "D#", "EB", "E", "F", "F#", "Gb", "G", "G#", "Ab", "A", "A#", "Bb", "B"] {
            // The C# list spells it "Eb1" in octave 1 only.
            let key = if octave == 1 && key == "EB" { "Eb" } else { key };
            pitches.push(format!("{key}{octave}"));
        }
    }
    pitches.extend(["↑", "↓", "→", "←", "high", "low", "mid"].iter().map(|s| s.to_string()));
    pitches
});

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn load(dir_name: &str, encoding: &'static Encoding) -> Presamp {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../OpenUtau.Test/Files/presampini").join(dir_name);
        let mut presamp = Presamp::new();
        presamp.read_presamp_ini(&dir, encoding);
        presamp
    }

    #[test]
    fn default_presamp_ini() {
        let presamp = load("default", encoding_rs::SHIFT_JIS);

        assert!(presamp.file_exists);
        assert_eq!(presamp.vowels["a"].vowel_upper, "あ");
        assert!(presamp.consonants["k"].not_clossfade);
        assert_eq!(presamp.phoneme_list["しゃ"].consonant, "sh");
        assert_eq!(presamp.replace["a"], "あ");
        assert!(presamp.priorities.contains(&"k".to_string()));
        assert_eq!(presamp.alias_rules.vcpad, " ");
    }

    #[test]
    fn blank_presamp_ini() {
        let presamp = load("blank", encoding_rs::SHIFT_JIS);

        assert!(presamp.file_exists);
        assert!(presamp.vowels.is_empty());
        assert!(presamp.consonants.is_empty());
        assert!(presamp.priorities.is_empty());
        assert!(presamp.replace.is_empty());
        assert_eq!(presamp.suffix_order[0], "%num%");
        assert!(presamp.nums.is_empty());
        assert!(presamp.appends.is_empty());
        assert!(presamp.pitches.is_empty());
        assert!(presamp.phoneme_list.is_empty());
        assert_eq!(presamp.c_flags, "");
        assert_eq!(presamp.alias_rules.vcpad, " ");
    }

    #[test]
    fn empty_presamp_ini() {
        let presamp = load("empty", encoding_rs::SHIFT_JIS);

        assert!(presamp.file_exists);
        assert_eq!(presamp.vowels.len(), 7);
        assert_eq!(presamp.vowels["a"].vowel_upper, "あ");
        assert_eq!(presamp.consonants.len(), 30);
        assert!(presamp.consonants["k"].not_clossfade);
        assert_eq!(presamp.phoneme_list["しゃ"].consonant, "sh");
        assert_eq!(presamp.replace["a"], "あ");
        assert!(presamp.priorities.contains(&"k".to_string()));
        assert_eq!(presamp.alias_rules.vcpad, " ");
    }

    #[test]
    fn customized_presamp_ini() {
        let presamp = load("tricky_symbols", encoding_rs::SHIFT_JIS);

        assert!(presamp.file_exists);
        assert!(presamp.vowels["a"].phonemes.contains(&"'".to_string()));
        assert!(presamp.vowels["a"].phonemes.contains(&"\"".to_string()));
        assert!(presamp.consonants["ch"].phonemes.contains(&"ちぇ".to_string()));
        assert!(!presamp.priorities.contains(&"g".to_string()));
        assert_eq!(presamp.replace["a N"], "a ン");
        assert_eq!(presamp.replace["あ'"], "あ・");
        assert_eq!(presamp.replace[" a"], " あ");
        assert_eq!(presamp.suffix_order, vec!["%append%", "%pitch%", "%num%"]);
        assert!(presamp.nums.contains(&"L".to_string()));
        assert!(!presamp.appends.contains(&"@NOREPEAT@".to_string()));
        assert!(!presamp.pitches.contains(&"@UNDERBAR@".to_string()));
        assert!(!presamp.split);
        assert!(!presamp.must_vc);
        assert_eq!(presamp.add_ending, 0);
    }

    #[test]
    fn xsampa_presamp_ini() {
        let presamp = load("xsampa", encoding_rs::UTF_8);

        assert!(presamp.file_exists);
        assert!(presamp.consonants["tS"].phonemes.contains(&"ちぇ".to_string()));
        assert!(!presamp.consonants.contains_key("ch"));
        assert_eq!(presamp.phoneme_list["しゃ"].consonant, "S");
        assert_eq!(presamp.phoneme_list["り"].consonant, "4'");
        assert_eq!(presamp.phoneme_list["ふぁ"].consonant, "p\\");
        assert!(presamp.priorities.contains(&"p\\".to_string()));
        assert_eq!(presamp.replace["dho"], "でょ");
    }

    #[test]
    fn missing_presamp_ini_keeps_defaults() {
        let presamp = load("dummy", encoding_rs::SHIFT_JIS);

        assert!(!presamp.file_exists);
        assert_eq!(presamp.vowels["a"].vowel_upper, "あ");
        assert!(presamp.consonants["k"].not_clossfade);
        assert_eq!(presamp.phoneme_list["しゃ"].consonant, "sh");
        assert_eq!(presamp.replace["a"], "あ");
        assert!(presamp.priorities.contains(&"k".to_string()));
        assert_eq!(presamp.alias_rules.vcpad, " ");
    }

    #[test]
    fn contracted_sound_takes_vowel_of_small_kana() {
        let presamp = Presamp::new();

        assert_eq!(presamp.phoneme_list["きゃ"].vowel, "a");
        assert!(presamp.phoneme_list["k"].is_priority);
    }

    #[test]
    fn parse_alias_splits_pre_vowel_and_suffix() {
        let presamp = Presamp::new();

        assert_eq!(presamp.parse_alias("a か強C4"), ["a".to_string(), "か".to_string(), "強C4".to_string()]);
        assert_eq!(presamp.parse_alias("か_2"), ["".to_string(), "か".to_string(), "_2".to_string()]);
    }

    #[test]
    fn default_pitch_list_matches_csharp() {
        assert_eq!(DEF_PITCHES.len(), 17 * 7 + 7);
        assert_eq!(DEF_PITCHES[5], "Eb1");
        assert_eq!(DEF_PITCHES[17 + 5], "EB2");
    }
}

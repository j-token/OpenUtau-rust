//! `EnglishVCCVPhonemizer` (cubialpha & Mim, V3 by cadlaxa), with automatic ConVel.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::Path;

use once_cell::sync::OnceCell;
use openutau_core::api::{
    Note, Phoneme, PhonemeAttributes, PhonemeExpression, Phonemizer, PhonemizerContext, PhonemizerResult,
};
use openutau_core::ustx::SingerRef;
use regex::Regex;

use super::syllable_helpers::{contains_standalone_symbol, replacement_map, split_list};
use crate::base::syllable_based::{
    default_get_symbols, default_sync_attributes, default_validate_alias, Ending, Syllable, SyllableBased,
    SyllableBasedPhonemizer, SyllableBasedState,
};
use crate::data;
use crate::g2p::{arpabet_g2p, G2pRef};

const YAML_FILE_NAME: &str = "envccv.yaml";

const VC_EXCEPTIONS: [(&str, &str); 23] = [
    ("i ng", "1 ng"), ("ing", "1ng"), ("0 r", "0r-"), ("9r", "0r"), ("9r-", "0r-"), ("er-", "Ar-"), ("er", "Ar"),
    ("@m", "&m"), ("@n", "&n"), ("@m-", "&m-"), ("@n-", "&n-"), ("@ ng", "Ang-"), ("@ng", "Ang"), ("ang", "9ng"),
    ("a ng", "9ng-"), ("al", "9l"), ("al-", "9l-"), ("0 l", "0l-"), ("Ol", "0l"), ("ir", "Er"), ("ir-", "Er-"),
    ("6r-", "or-"), ("6r", "or"),
];

const VV_EXCEPTIONS: [(&str, &str); 11] = [
    ("o", "w"), ("O", "w"), ("8", "w"), ("W", "w"), ("A", "y"), ("I", "y"), ("Y", "y"), ("E", "y"), ("Q", "y"),
    ("i", "y"), ("3", "r"),
];

const CC_FALLBACK: [(&str, &str); 8] =
    [("z", "s"), ("g", "k"), ("zh", "sh"), ("j", "ch"), ("b", "p"), ("v", "f"), ("d", "t"), ("dh", "th")];

const CCC_EXCEPTIONS: [&str; 8] = ["spr", "spl", "skr", "str", "skw", "sky", "spy", "skt"];
const VCCC_EXCEPTIONS: [(&str, &str); 8] = [
    ("spr", "sp"), ("spl", "sp"), ("skr", "sk"), ("str", "st"), ("skw", "sk"), ("sky", "sk"), ("spy", "sp"), ("skt", "sk"),
];
const CC_NO_PARSING: [&str; 6] = ["sk", "sm", "sn", "sp", "st", "hy"];
const STOP_CS: [&str; 6] = ["b", "d", "g", "k", "p", "t"];
const UCV_CS: [&str; 5] = ["r", "l", "w", "y", "f"];
const STARLIGHT_CCS: [&str; 4] = ["rl", "ll", "nn", "mm"];

fn lookup<'a>(table: &'a [(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    table.iter().find(|(from, _)| *from == key).map(|(_, to)| *to)
}

fn check_vc_exceptions(vc: String) -> String {
    lookup(&VC_EXCEPTIONS, &vc).map(String::from).unwrap_or(vc)
}

fn is_transition(alias_type: &str) -> bool {
    matches!(alias_type, "VC" | "V C" | "VC-" | "VCC" | "VCC-" | "codaCC" | "C C" | "VC C" | "V-" | "CC-")
}

/// The part notes ConVel reads. OpenUtau passes no project to Rust phonemizers, so these are the
/// notes given to `set_up`, like the C# fallback for test fixtures without a part.
#[derive(Clone, Copy, Debug)]
struct TimedNote {
    position: i32,
    duration: i32,
}

pub struct EnglishVccv {
    state: SyllableBasedState,
    use_convel: bool,
    base_bpm: u32,
    vc_vowels: HashMap<String, String>,
    unotes: Vec<TimedNote>,
    patterns: OnceCell<Vec<(Regex, &'static str)>>,
    classify_cache: RefCell<HashMap<String, &'static str>>,
    syllable_of_index: RefCell<Vec<usize>>,
}

impl Default for EnglishVccv {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a,@,u,0,8,I,e,3,A,i,E,O,Q,6,o,1ng,9,&,x,1,Y,L,W,8n,Ang,9l", ',');
        state.consonants = split_list("b,ch,d,dh,f,g,h,j,k,l,m,n,ng,p,r,s,sh,t,th,v,w,y,z,zh,dd,hh,sp,st", ',');
        state.dictionary_replacements = replacement_map(
            "ax=x;aa=a;ae=@;ah=u;ao=9;aw=8;ay=I;\
             b=b;ch=ch;d=d;dh=dh;eh=e;er=3;ey=A;f=f;g=g;hh=h;hhy=hh;ih=i;iy=E;jh=j;k=k;l=l;m=m;n=n;ng=ng;ow=O;oy=Q;\
             p=p;r=r;s=s;sh=sh;t=t;th=th;uh=6;uw=o;v=v;w=w;y=y;z=z;zh=zh;dx=dd;",
            ';',
        );
        EnglishVccv {
            state,
            use_convel: true,
            base_bpm: 120,
            vc_vowels: HashMap::new(),
            unotes: Vec::new(),
            patterns: OnceCell::new(),
            classify_cache: RefCell::new(HashMap::new()),
            syllable_of_index: RefCell::new(Vec::new()),
        }
    }
}

impl EnglishVccv {
    fn va(&self, alias: &str) -> String {
        self.validate_alias(alias, 0)
    }

    fn is_glide_consonant(&self, consonant: &str) -> bool {
        let base = self.base();
        let validated = self.va(consonant);
        [consonant, validated.as_str()]
            .iter()
            .any(|c| base.liquid.iter().any(|l| l == c) || base.semivowel.iter().any(|s| s == c))
    }

    /// The custom `vcvowels`, `useconvel` and `basebpm` keys, read from the singer's YAML when the
    /// singer has a folder, otherwise from the plugin folder.
    fn load_vccv_features(&mut self) {
        let singer_dir = self
            .base()
            .singer
            .as_ref()
            .filter(|s| s.found() && s.loaded() && !s.location().is_empty())
            .map(|s| Path::new(&s.location()).join(YAML_FILE_NAME));
        let plugin_dir = &self.base().ctx.plugin_dir;
        let file = singer_dir.or_else(|| (!plugin_dir.as_os_str().is_empty()).then(|| plugin_dir.join(YAML_FILE_NAME)));
        let Some(file) = file.filter(|f| f.exists()) else {
            return;
        };
        let parsed = std::fs::read_to_string(&file)
            .map_err(anyhow::Error::from)
            .and_then(|text| serde_yaml::from_str::<serde_yaml::Value>(&text).map_err(anyhow::Error::from));
        let data = match parsed {
            Ok(data) => data,
            Err(e) => {
                log::error!("Failed to load vccv specific features from {YAML_FILE_NAME}: {e}");
                return;
            }
        };
        let vc_vowels = data.get("vcvowels");
        if !vc_vowels.is_some_and(serde_yaml::Value::is_null) {
            self.vc_vowels.clear();
            for (key, value) in vc_vowels.and_then(|v| v.as_mapping()).into_iter().flatten() {
                if let (Some(key), Some(value)) = (yaml_scalar(key), yaml_scalar(value)) {
                    if !key.is_empty() && !value.is_empty() {
                        self.vc_vowels.insert(key, value);
                    }
                }
            }
        }
        if let Some(use_convel) = data.get("useconvel").and_then(serde_yaml::Value::as_bool) {
            self.use_convel = use_convel;
        }
        if let Some(base_bpm) = data.get("basebpm").and_then(serde_yaml::Value::as_u64) {
            self.base_bpm = base_bpm as u32;
        }
    }

    /// Built once from the symbols present at the first call, like the C# lazily built patterns.
    fn patterns(&self) -> &[(Regex, &'static str)] {
        self.patterns.get_or_init(|| {
            let alternation = |symbols: &[String]| {
                let mut escaped: Vec<String> = symbols.iter().map(|s| regex::escape(s)).collect();
                escaped.sort_by_key(|s| Reverse(s.chars().count()));
                format!("({})", escaped.join("|"))
            };
            let v = alternation(&self.base().vowels);
            let c = alternation(&self.base().consonants);
            let c2 = alternation(&UCV_CS.map(String::from));
            [
                (format!("^-{v}$"), "-V"),
                (format!("^_{v}$"), "_V"),
                (format!("^{v}-$"), "V-"),
                (format!("^-{c}{v}$"), "-CV"),
                (format!("^-{c}{c2}$"), "-CC"),
                (format!("^_{c}{v}$"), "_CV"),
                (format!("^{v}{c}{c}-$"), "VCC-"),
                (format!("^{v}{c}{c}$"), "VCC"),
                (format!("^{v}{c}-$"), "VC-"),
                (format!("^{c}{c}-$"), "CC-"),
                (format!("^{v} {c}$"), "V C"),
                (format!("^{c} {c}$"), "C C"),
                (format!("^{v}{c} {c}$"), "VC C"),
                (format!("^{v}{c}$"), "VC"),
                (format!("^{c}{c2}$"), "onsetCC"),
                (format!("^{c}{c}$"), "codaCC"),
                (format!("^{c}{v}$"), "CV"),
                (format!("^{v}$"), "V"),
            ]
            .into_iter()
            .map(|(pattern, alias_type)| (Regex::new(&pattern).expect("escaped symbol alternation"), alias_type))
            .collect()
        })
    }

    fn classify(&self, alias: &str) -> &'static str {
        if let Some(cached) = self.classify_cache.borrow().get(alias) {
            return cached;
        }
        let alias_type = if STARLIGHT_CCS.contains(&alias) {
            "codaCC"
        } else {
            self.patterns().iter().find(|(pattern, _)| pattern.is_match(alias)).map(|(_, t)| *t).unwrap_or("Unknown")
        };
        self.classify_cache.borrow_mut().insert(alias.to_string(), alias_type);
        alias_type
    }

    fn is_base_alias(&self, alias: &str) -> bool {
        if alias.is_empty() {
            return false;
        }
        match self.classify(alias) {
            "-V" | "_V" | "V" | "-CV" | "_CV" | "CV" => true,
            "Unknown" => self.base().vowels.iter().any(|v| alias.ends_with(v.as_str())),
            _ => false,
        }
    }

    fn calc_convel(&self, note: Option<TimedNote>) -> f32 {
        let Some(note) = note else {
            return 100.0;
        };
        let ctx = &self.base().ctx;
        let bpm = ctx.time_axis.get_bpm_at_tick(note.position) as f32;
        let base_convel = 100.0 * (bpm / self.base_bpm as f32);
        let vel = ctx.exp_table.get("vel");
        let vel_min = vel.map(|d| d.min).unwrap_or(0.0);
        let vel_max = vel.map(|d| d.max).unwrap_or(200.0);
        let duration = note.duration as f32;
        let final_convel = if note.duration >= 480 {
            base_convel + (50.0 - 100.0 * (duration / 960.0))
        } else {
            base_convel + (100.0 - 100.0 * (duration / 480.0))
        };
        // Math.Clamp throws when min > max; f32::clamp panics, so order the bounds by hand.
        final_convel.max(vel_min).min(vel_max)
    }

    /// The part note under `position` and its index, falling back to the first note.
    fn unote_at(&self, position: i32) -> Option<usize> {
        if self.unotes.is_empty() {
            return None;
        }
        Some(self.unotes.iter().rposition(|n| n.position <= position).unwrap_or(0))
    }

    fn unote(&self, index: Option<usize>) -> Option<TimedNote> {
        index.and_then(|i| self.unotes.get(i).copied())
    }

    fn apply_convel(&self, notes: &[Note], phonemes: &mut [Phoneme]) {
        if self.unotes.is_empty() || !self.use_convel {
            return;
        }
        let current = self.unote_at(notes[0].position);
        let mut prev_vel = current.filter(|&i| i > 0).map(|i| self.calc_convel(Some(self.unotes[i - 1])));
        let mut next_vel = current.and_then(|i| self.unotes.get(i + 1).copied()).map(|n| self.calc_convel(Some(n)));
        let note_at = |position: i32| {
            notes.iter().find(|n| n.position <= position && position < n.end()).unwrap_or(&notes[0])
        };

        for i in 0..phonemes.len() {
            let position = notes[0].position + phonemes[i].position;
            let note_vel = self.calc_convel(self.unote(self.unote_at(position)));
            if let Some(next) = phonemes.get(i + 1) {
                let next_note = self.unote(self.unote_at(notes[0].position + next.position));
                if next_note.is_some() {
                    next_vel = Some(self.calc_convel(next_note));
                }
            }

            let vel = match self.classify(&phonemes[i].phoneme) {
                "V C" | "VC" | "VC-" | "VCC" | "VCC-" | "codaCC" | "C C" | "VC C" | "V-" | "CC-" => {
                    if note_at(position).lyric.starts_with('+') {
                        note_vel
                    } else {
                        prev_vel.unwrap_or(note_vel)
                    }
                }
                "onsetCC" | "-CC" => next_vel.unwrap_or(note_vel),
                _ => note_vel,
            };
            phonemes[i].expressions = vec![PhonemeExpression { abbr: "vel".to_string(), value: vel }];
            prev_vel = Some(vel);
        }
    }

    fn process_vcv_two_consonants(
        &mut self,
        syllable: &Syllable,
        prev_v: &str,
        cc: &[String],
        v: &str,
        phonemes: &mut Vec<Option<String>>,
        base_phoneme: &mut String,
    ) {
        let vt = syllable.vowel_tone;
        let last_c_prev_word = syllable.prev_word_consonants_count;
        let (c0, c1) = (cc[0].as_str(), cc[1].as_str());
        let ex_ing = (prev_v == "i" || prev_v == "1") && c0 == "ng" || prev_v == "1" && c0 == "n";
        let mut parsing_vcc = format!("{prev_v}{c0}-");

        let cc_no_parse = format!("{c0}{c1}");
        let dont_parse = cc.len() as isize - last_c_prev_word as isize > 1 && CC_NO_PARSING.contains(&cc_no_parse.as_str());
        if dont_parse {
            *base_phoneme = if cc_no_parse == "hy" { format!("hhy{v}") } else { format!("{cc_no_parse}{v}") };
            if !self.has_oto(base_phoneme, vt) {
                *base_phoneme = format!("_{v}");
            }
            let vc = if cc_no_parse == "hy" { format!("{prev_v} hh") } else { format!("{prev_v} {cc_no_parse}") };
            phonemes.push(Some(vc));
        }

        let mut vcc_exceptions = format!("{prev_v}{c0} {c1}");
        if ex_ing {
            vcc_exceptions = format!("1ng {c1}");
            if c1 == "k" && last_c_prev_word != 1 {
                vcc_exceptions = "1nk-".to_string();
            }
        }
        if self.has_oto(&vcc_exceptions, vt) {
            phonemes.push(Some(vcc_exceptions));
        }
        if !phonemes.is_empty() {
            return;
        }

        let onset_cc = format!("{c0}{c1}");
        if self.has_oto(&onset_cc, vt)
            && last_c_prev_word != 1
            && UCV_CS.contains(&c1)
            && !STARLIGHT_CCS.contains(&onset_cc.as_str())
        {
            parsing_vcc = format!("{prev_v} {c0}");
            *base_phoneme = format!("_{c1}{v}");
            if last_c_prev_word == cc.len() {
                parsing_vcc = format!("{prev_v}{c0}-");
                if STOP_CS.contains(&c1) {
                    *base_phoneme = format!("-{v}");
                }
            }
            if c0 == "s" && c1 == "p" {
                parsing_vcc = format!("{prev_v} sp");
            }
            phonemes.push(Some(parsing_vcc));
            phonemes.push(Some(onset_cc.clone()));
            if self.is_glide_consonant(c1) {
                self.glides(&onset_cc);
            }
            return;
        }

        let mut parsing_cc = format!("{c0} {c1}");
        if !self.has_oto(&parsing_cc, vt) {
            if let Some(fallback) = lookup(&CC_FALLBACK, c1) {
                parsing_cc = format!("{c0} {fallback}");
            }
        }
        if self.has_oto(&parsing_cc, vt) {
            if !self.has_oto(&parsing_vcc, vt) {
                parsing_vcc = check_vc_exceptions(parsing_vcc);
            }
            if !self.has_oto(&parsing_vcc, vt) {
                parsing_vcc = format!("{prev_v} {c0}");
            }
            if c0 == "s" && c1 == "p" {
                parsing_vcc = format!("{prev_v} sp");
            }
            phonemes.push(Some(parsing_vcc));
            phonemes.push(Some(parsing_cc));
            return;
        }

        parsing_cc = String::new();
        parsing_vcc = if c0 == "s" && c1 == "p" { format!("{prev_v} sp") } else { format!("{prev_v}{c0}") };
        if !self.has_oto(&parsing_vcc, vt) {
            if let Some(vc_vowel) = self.vc_vowels.get(prev_v) {
                parsing_vcc = format!("{prev_v}-");
                parsing_cc = format!("{vc_vowel}{c0}");
                if !self.has_oto(&parsing_cc, vt) && parsing_cc.contains("ng") && c0 == "k" {
                    parsing_cc = "nk".to_string();
                }
            }
        }
        phonemes.push(Some(parsing_vcc));
        if !parsing_cc.is_empty() && self.has_oto(&parsing_cc, vt) {
            phonemes.push(Some(parsing_cc));
        }
    }

    fn process_vcv_more_consonants(
        &mut self,
        syllable: &Syllable,
        prev_v: &str,
        cc: &[String],
        v: &str,
        phonemes: &mut Vec<Option<String>>,
        base_phoneme: &mut String,
    ) {
        let vt = syllable.vowel_tone;
        let n = cc.len() as isize;
        let last_c_prev_word = syllable.prev_word_consonants_count as isize;
        let ex_ing = (prev_v == "i" || prev_v == "1") && cc[0] == "ng" || prev_v == "1" && cc[0] == "n";
        let vc_vowel = self.vc_vowels.get(prev_v).cloned();

        let mut vcc_exceptions = format!("{prev_v}{}{} {}", cc[0], cc[1], cc[2]);
        let mut starting_c: isize = 2;
        let mut ing = false;
        if ex_ing {
            vcc_exceptions = format!("1ng {}", cc[1]);
            ing = true;
            starting_c = 1;
            if last_c_prev_word == 2 {
                vcc_exceptions = format!("1ng{}", cc[1]);
            }
            if cc[1] == "k" && last_c_prev_word >= 2 {
                vcc_exceptions = "1nk".to_string();
                starting_c = 2;
                if cc[2] == "s" && last_c_prev_word == 3 {
                    vcc_exceptions = "1nks".to_string();
                    starting_c = 3;
                }
            }
        }

        let last = cc[cc.len() - 1].as_str();
        let mut cc_no_parse = format!("{}{}{}", cc[cc.len() - 3], cc[cc.len() - 2], last);
        let mut dont_parse = false;
        let mut last_c_for_loop = n - 1;
        let mut leading_c_before_cluster = false;

        if CCC_EXCEPTIONS.contains(&cc_no_parse.as_str()) && n - 3 >= last_c_prev_word {
            let mut vc = if vc_vowel.is_some() { format!("{prev_v}-") } else { format!("{prev_v}{}-", cc[0]) };
            if n == 3 {
                let shortened = lookup(&VCCC_EXCEPTIONS, &cc_no_parse).unwrap_or_default();
                vc = format!("{prev_v} {shortened}");
            }
            if n == 4 {
                if self.has_oto(&format!("{} {}", cc[0], cc[1]), vt) {
                    vc = format!("{prev_v}{}-", cc[0]);
                    leading_c_before_cluster = true;
                } else {
                    vc = format!("{prev_v}{}", cc[0]);
                    last_c_for_loop = 0;
                }
            }
            if vc == "ing" {
                vc = "1ng".to_string();
            }
            phonemes.push(Some(vc));
            starting_c = 0;
            last_c_for_loop -= 2;
            if self.is_glide_consonant(last) {
                self.glides(&cc_no_parse);
            }
        } else {
            cc_no_parse = format!("{}{}", cc[cc.len() - 2], last);
            let cc_sp = format!("{}{}", cc[0], cc[1]);
            if n - last_c_prev_word > 1 {
                dont_parse = CC_NO_PARSING.contains(&cc_no_parse.as_str());
                if self.is_glide_consonant(&cc[1]) {
                    self.glides(&cc_no_parse);
                }
            }
            if dont_parse {
                let is_hy = cc_no_parse == "hy";
                *base_phoneme = if is_hy { format!("hhy{v}") } else { format!("{cc_no_parse}{v}") };
                vcc_exceptions = if is_hy { "1ng hhy".to_string() } else { format!("1ng {}{}", cc[1], cc[2]) };
                if ing && self.has_oto(&vcc_exceptions, vt) {
                    phonemes.push(Some(vcc_exceptions.clone()));
                    starting_c = 2;
                } else {
                    vcc_exceptions = format!("{prev_v}{}-", cc[0]);
                    if vcc_exceptions == "ing-" {
                        vcc_exceptions = "1ng-".to_string();
                    }
                    phonemes.push(Some(vcc_exceptions.clone()));
                    let c_cc = format!("{} {}{}", cc[0], cc[1], cc[2]);
                    if self.has_oto(&c_cc, vt) {
                        phonemes.push(Some(c_cc));
                        starting_c = 2;
                    } else {
                        *base_phoneme = if is_hy { format!("-hhy{v}") } else { format!("-{cc_no_parse}{v}") };
                        starting_c = 0;
                    }
                }
            }

            if phonemes.is_empty() {
                if self.has_oto(&vcc_exceptions, vt) {
                    phonemes.push(Some(vcc_exceptions.clone()));
                } else {
                    starting_c = 0;
                }
                if phonemes.is_empty() {
                    let first_pair_exists = self.has_oto(&format!("{} {}", cc[0], cc[1]), vt);
                    let mut parsing_vcc = format!("{prev_v}{}-", cc[0]);
                    if n - last_c_prev_word - 1 > 0 && !dont_parse && !first_pair_exists && last_c_prev_word == 0 {
                        parsing_vcc = format!("{prev_v}{}", cc[0]);
                    }
                    if !self.has_oto(&parsing_vcc, vt) {
                        parsing_vcc = check_vc_exceptions(format!("{prev_v}{}", cc[0])) + "-";
                        if !self.has_oto(&parsing_vcc, vt) {
                            parsing_vcc = format!("{prev_v} {}", cc[0]);
                        }
                        if vc_vowel.is_some() {
                            parsing_vcc = format!("{prev_v}-");
                        }
                    }
                    if last_c_prev_word == 1 && STOP_CS.contains(&cc[0].as_str()) && !first_pair_exists && vc_vowel.is_none() {
                        parsing_vcc = format!("{prev_v}{}", cc[0]);
                    }
                    if cc_sp == "sp" {
                        parsing_vcc = format!("{prev_v} sp");
                    }
                    phonemes.push(Some(parsing_vcc));
                }
            }
        }

        let mut i = starting_c;
        while i < last_c_for_loop {
            let iu = i as usize;
            let (ci, cn) = (cc[iu].as_str(), cc[iu + 1].as_str());
            let mut parsing_cc = format!("{ci}{cn}-");
            if let Some(vc_vowel) = vc_vowel.as_deref().filter(|_| phonemes.len() == 1) {
                let mut vc_vowel_cc = format!("{vc_vowel}{ci}-");
                if i == last_c_prev_word - 1 && !self.has_oto(&format!("{ci} {cn}"), vt) {
                    vc_vowel_cc = format!("{vc_vowel}{ci}");
                }
                phonemes.push(Some(vc_vowel_cc.replace("ngk", "nk")));
            }
            if dont_parse && i == n - 3 {
                parsing_cc = match vc_vowel.as_deref() {
                    Some(vc_vowel) => format!("{vc_vowel} {ci}{cn}"),
                    None => format!("{ci} {cn}{}", cc[iu + 2]),
                };
            }

            if i == last_c_prev_word - 1 || (leading_c_before_cluster && i == 0) {
                parsing_cc = format!("{ci} {cn}");
                if vc_vowel.is_some() && i > 0 {
                    let prev_pair = format!("{}{ci}", cc[iu - 1]);
                    if !phonemes.contains(&Some(prev_pair.clone())) {
                        parsing_cc = prev_pair;
                    }
                }
            }

            if i == last_c_prev_word - 2 {
                parsing_cc = format!("{ci}{cn}");
                if let Some(vc_vowel) = vc_vowel.as_deref().filter(|_| phonemes.len() < iu + 1) {
                    parsing_cc = format!("{vc_vowel}{ci}");
                }
                if iu + 2 < cc.len() && self.has_oto(&format!("{cn} {}", cc[iu + 2]), vt) {
                    parsing_cc = format!("{ci}{cn}-");
                }
                if *base_phoneme == format!("{cn}{v}") {
                    parsing_cc = format!("{ci}{cn}-");
                }
                if !self.has_oto(&parsing_cc, vt) {
                    parsing_cc = match vc_vowel.as_deref() {
                        Some(vc_vowel) => format!("{vc_vowel}{ci}-"),
                        None => format!("{ci}{cn}-"),
                    };
                    if !self.has_oto(&parsing_cc, vt) {
                        parsing_cc = format!("{ci} {cn}");
                    }
                }
            }
            if !self.has_oto(&parsing_cc, vt) && i != last_c_prev_word - 1 {
                parsing_cc = format!("{ci}{cn}");
                let spaced = format!("{ci} {cn}");
                if !self.has_oto(&parsing_cc, vt) && self.has_oto(&spaced, vt) {
                    parsing_cc = spaced;
                }
                if self.is_glide_consonant(cn) {
                    self.glides(&parsing_cc);
                }
            }
            if dont_parse && i == n - 2 {
                parsing_cc = String::new();
            }
            parsing_cc = parsing_cc.replace("ngk", "nk");
            if !parsing_cc.is_empty() && self.has_oto(&parsing_cc, vt) {
                phonemes.push(Some(parsing_cc));
            }
            i += 1;
        }

        if n - last_c_prev_word - 1 > 0 && !dont_parse {
            *base_phoneme = format!("_{last}{v}");
        }
        if CCC_EXCEPTIONS.contains(&cc_no_parse.as_str()) {
            phonemes.push(Some(cc_no_parse));
        }
    }
}

fn yaml_scalar(value: &serde_yaml::Value) -> Option<String> {
    match value {
        serde_yaml::Value::String(s) => Some(s.clone()),
        serde_yaml::Value::Number(n) => Some(n.to_string()),
        serde_yaml::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

impl SyllableBased for EnglishVccv {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn yaml_file_name(&self) -> Option<&'static str> {
        Some(YAML_FILE_NAME)
    }

    fn yaml_template(&self) -> Option<&'static [u8]> {
        Some(data::ENVCCV_TEMPLATE)
    }

    fn yaml_version(&self) -> Option<&'static str> {
        Some("1.2")
    }

    fn get_base_g2ps(&self) -> Vec<G2pRef> {
        vec![arpabet_g2p()]
    }

    fn init(&mut self) {
        self.load_vccv_features();
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        let original = default_get_symbols(self, note);
        if self.state.tails.contains(&note.lyric) {
            return Some(vec![note.lyric.clone()]);
        }
        let mut processed = Vec::new();
        for symbol in original? {
            let symbol = self.state.dictionary_replacements.get(&symbol).cloned().unwrap_or(symbol);
            let splits = (symbol == "tr" || symbol == "dr")
                && !self.has_oto(&symbol, note.tone)
                && !self.has_oto(&format!("A {symbol}"), note.tone);
            if splits {
                processed.extend(symbol.chars().map(String::from));
            } else {
                processed.push(symbol);
            }
        }
        Some(processed)
    }

    fn process_syllable(&mut self, mut syllable: Syllable) -> Vec<Option<String>> {
        if self.state.tails.contains(&syllable.prev_v) {
            syllable.prev_v = String::new();
        }
        let tone = syllable.tone;
        let vt = syllable.vowel_tone;
        let prev_v = self.replace_phoneme(&syllable.prev_v, tone);
        let cc: Vec<String> = syllable.cc.iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let v = self.replace_phoneme(&syllable.v, vt);
        let current_word_cc: Vec<String> = syllable.current_word_cc().iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let previous_word_cc: Vec<String> =
            syllable.previous_word_cc().iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let last_c_prev_word = syllable.prev_word_consonants_count;
        let mut phonemes: Vec<Option<String>> = Vec::new();

        let mut base_phoneme: String;
        if syllable.is_starting_v() {
            base_phoneme = format!("-{v}");
        } else if syllable.is_vv() {
            base_phoneme = format!("{prev_v}{v}");
            if !self.has_oto(&base_phoneme, vt) {
                base_phoneme = format!("{prev_v} {v}");
                if let Some(glide) = lookup(&VV_EXCEPTIONS, &prev_v).filter(|_| prev_v != v) {
                    let mut vc = format!("{prev_v} {glide}");
                    if !self.has_oto(&vc, vt) {
                        vc = format!("{prev_v}{glide}");
                    }
                    phonemes.push(Some(vc));
                    base_phoneme = format!("{glide}{v}");
                }
                if self.vc_vowels.contains_key(&prev_v) && !self.has_oto(&base_phoneme, vt) {
                    phonemes.push(Some(prev_v.clone()));
                    base_phoneme = format!("_{v}");
                }
                if !self.has_oto(&base_phoneme, vt) {
                    base_phoneme = v.clone();
                }
            }
        } else if syllable.is_starting_cv_with_one_consonant() {
            base_phoneme = format!("-{}{v}", cc[0]);
            if !self.has_oto(&base_phoneme, tone) {
                base_phoneme = if cc[0] == "h" && v == "E" { "-hhE".to_string() } else { format!("{}{v}", cc[0]) };
            }
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            let last = &cc[cc.len() - 1];
            base_phoneme = format!("_{last}{v}");
            if !self.has_oto(&base_phoneme, tone) {
                base_phoneme = format!("{last}{v}");
            }

            let mut ccv = String::new();
            if cc.len() == 2 {
                ccv = format!("-{}{}{v}", cc[0], cc[1]);
                if self.has_oto(&ccv, tone) {
                    base_phoneme = ccv.clone();
                } else if cc[0] == "h" {
                    ccv = format!("-hh{}{v}", cc[1]);
                    if self.has_oto(&ccv, tone) {
                        base_phoneme = ccv.clone();
                    }
                }
            }
            if cc.len() == 3 {
                ccv = format!("-{}{}{}", cc[0], cc[1], cc[2]);
                if self.has_oto(&ccv, tone) {
                    phonemes.push(Some(ccv.clone()));
                } else if cc[0] == "h" {
                    ccv = format!("-hh{}{v}", cc[1]);
                    if self.has_oto(&ccv, tone) {
                        base_phoneme = ccv.clone();
                    }
                }
                if self.is_glide_consonant(&cc[2]) {
                    self.glides(&ccv);
                }
            }

            if !self.has_oto(&ccv, tone) {
                for i in 0..cc.len() - 1 {
                    let mut current_cc = format!("{}{}", cc[i], cc[i + 1]);
                    let starting_cc = format!("-{current_cc}");
                    if i == 0 && self.has_oto(&starting_cc, tone) {
                        current_cc = starting_cc;
                    }
                    if self.has_oto(&current_cc, tone) {
                        phonemes.push(Some(current_cc.clone()));
                    }
                    if self.is_glide_consonant(&cc[i + 1]) {
                        self.glides(&current_cc);
                    }
                }
            }
        } else if syllable.is_vcv_with_one_consonant() {
            let last = &cc[cc.len() - 1];
            base_phoneme = format!("{last}{v}");
            let spaced_vc = format!("{prev_v} {last}");
            let mut vc = if self.has_oto(&spaced_vc, vt) { spaced_vc } else { format!("{prev_v}{last}") };
            if !self.has_oto(&base_phoneme, vt) {
                if last == "ng" {
                    base_phoneme = format!("_{v}");
                }
                if cc[0] == "h" && v == "E" {
                    base_phoneme = "hhE".to_string();
                }
            }

            if last_c_prev_word == 1 && current_word_cc.is_empty() {
                let coda = &previous_word_cc[previous_word_cc.len() - 1];
                if coda == "r" || coda == "l" {
                    let coda_vc = format!("{prev_v}{coda}-");
                    let coda_cv = format!("{coda} {v}");
                    if self.has_oto(&coda_vc, vt) && self.has_oto(&coda_cv, vt) {
                        base_phoneme = coda_cv;
                    }
                    vc = coda_vc;
                }
            }

            let mut parsing_cc = String::new();
            if !self.has_oto(&vc, vt) {
                if let Some(vc_vowel) = self.vc_vowels.get(&prev_v) {
                    vc = format!("{prev_v}-");
                    parsing_cc = format!("{vc_vowel} {}", cc[0]);
                }
            }
            phonemes.push(Some(check_vc_exceptions(vc)));
            if !parsing_cc.is_empty() {
                phonemes.push(Some(parsing_cc));
            }
        } else {
            base_phoneme = format!("{}{v}", cc[cc.len() - 1]);
            if cc.len() == 2 {
                self.process_vcv_two_consonants(&syllable, &prev_v, &cc, &v, &mut phonemes, &mut base_phoneme);
            }
            if cc.len() > 2 && phonemes.is_empty() {
                self.process_vcv_more_consonants(&syllable, &prev_v, &cc, &v, &mut phonemes, &mut base_phoneme);
            }
        }

        if !self.has_oto(&base_phoneme, vt) {
            base_phoneme = match cc.last() {
                Some(last) => format!("{last}{v}"),
                None => v.clone(),
            };
        }
        phonemes.push(Some(base_phoneme));
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let tone = ending.tone;
        let cc: Vec<String> = ending.cc.iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let v = self.replace_phoneme(&ending.prev_v, tone);
        let mut phonemes: Vec<Option<String>> = Vec::new();

        if ending.is_ending_v() {
            self.try_add_phoneme(&mut phonemes, tone, &[format!("{v}-")]);
            return phonemes;
        }

        let vc_vowel = self.vc_vowels.get(&v).cloned();
        let has_ending_vc_vowel = self.vc_vowels.contains_key(&ending.prev_v);

        if ending.is_ending_vc_with_one_consonant() {
            let mut vc = check_vc_exceptions(format!("{v}{}", cc[0])) + "-";
            let mut current_cc = String::new();
            if !self.has_oto(&vc, tone) {
                if has_ending_vc_vowel {
                    vc = format!("{v}-");
                }
                if let Some(vc_vowel) = &vc_vowel {
                    current_cc = format!("{vc_vowel}{}-", cc[0]);
                    if current_cc == "ngk-" {
                        current_cc = "nk-".to_string();
                    }
                }
            }
            phonemes.push(Some(vc));
            if !current_cc.is_empty() {
                phonemes.push(Some(current_cc));
            }
            return phonemes;
        }

        let mut vc;
        let mut starting_c = 0;
        let mut vcc = String::new();
        let new_v = if v == "i" && cc[0] == "ng" { "1".to_string() } else { v.clone() };

        if cc.len() > 2 {
            vcc = format!("{new_v}{}{}{}-", cc[0], cc[1], cc[2]);
            vc = vcc.clone();
            starting_c = 2;
            if vcc == "1ngks-" {
                vcc = "1nks-".to_string();
            }
            if !self.has_oto(&vcc, tone) {
                vcc = format!("{}{}{}-", cc[0], cc[1], cc[2]);
                vc = format!("{new_v}{}-", cc[0]);
            }
        } else {
            vc = String::new();
        }
        if !self.has_oto(&vcc, tone) || vcc.is_empty() {
            vcc = format!("{new_v}{}{}-", cc[0], cc[1]);
            vc = vcc.clone();
            starting_c = 1;
            if vcc == "1ngk-" {
                vcc = "1nk-".to_string();
            }
        }
        if !self.has_oto(&vcc, tone) {
            vcc = format!("{new_v}{}-", cc[0]);
            vc = vcc.clone();
            starting_c = 0;
        }
        if cc[0] == "s" && cc[1] == "p" {
            vcc = format!("{new_v} {}{}", cc[0], cc[1]);
            vc = vcc.clone();
            starting_c = 1;
        }
        if vc_vowel.is_some() {
            vc = format!("{v}-");
            vcc = vc.clone();
            starting_c = 0;
        }
        if self.has_oto(&vcc, tone) {
            if self.has_oto(&vc, tone) {
                phonemes.push(Some(vc.clone()));
            }
            if vc != vcc && !vcc.is_empty() {
                phonemes.push(Some(vcc));
            }
        }

        for i in starting_c..cc.len() - 1 {
            let (ci, cn) = (&cc[i], &cc[i + 1]);
            let mut current_cc = format!("{ci}{cn}-");
            if let Some(vc_vowel) = vc_vowel.as_deref().filter(|_| phonemes.len() == 1) {
                phonemes.push(Some(format!("{vc_vowel}{ci}-").replace("ngk", "nk")));
            }
            if !self.has_oto(&current_cc, tone) {
                current_cc = format!("{ci}{cn}");
                if let Some(vc_vowel) = vc_vowel.as_deref().filter(|_| phonemes.len() == 1) {
                    phonemes.push(Some(format!("{vc_vowel}{ci}")));
                }
            }
            if !self.has_oto(&current_cc, tone) {
                current_cc = format!("{ci} {cn}");
                if let Some(vc_vowel) = vc_vowel.as_deref().filter(|_| phonemes.len() == 1) {
                    phonemes.push(Some(format!("{vc_vowel} {ci}")));
                }
            }
            if !self.has_oto(&current_cc, tone) {
                current_cc = format!("{ci}x");
                if let Some(vc_vowel) = vc_vowel.as_deref().filter(|_| phonemes.len() == 1) {
                    phonemes.push(Some(format!("{vc_vowel}x")));
                }
                if i == cc.len() - 2 {
                    phonemes.push(Some(current_cc));
                    current_cc = format!("{cn}x");
                    if vc_vowel.is_some() && phonemes.len() == 1 {
                        phonemes.push(Some(format!("{ci}x")));
                    }
                }
            }
            current_cc = current_cc.replace("ngk", "nk");
            if self.has_oto(&current_cc, tone) {
                phonemes.push(Some(current_cc));
            }
        }
        phonemes
    }

    fn validate_alias(&self, alias: &str, tone: i32) -> String {
        if self.has_oto(alias, tone) {
            return alias.to_string();
        }
        let base_resolved = default_validate_alias(self, alias, tone);
        if !base_resolved.is_empty() && base_resolved != alias {
            if self.has_oto(&base_resolved, tone) {
                return base_resolved;
            }
            return base_resolved.replace("6r", "3");
        }
        alias.replace("6r", "3")
    }

    fn sync_attributes(&self, notes: &[Note], symbols: &[Option<String>], start: usize, attrs: &mut Vec<PhonemeAttributes>) {
        let mut bases = 0;
        let syllable_of_index = symbols
            .iter()
            .map(|symbol| {
                let owner = bases;
                if self.is_base_alias(symbol.as_deref().unwrap_or("")) {
                    bases += 1;
                }
                owner
            })
            .collect();
        *self.syllable_of_index.borrow_mut() = syllable_of_index;
        default_sync_attributes(self, notes, symbols, start, attrs);
    }

    fn get_dynamic_phoneme_attributes(
        &self,
        alias: &str,
        index: i32,
        mut current: PhonemeAttributes,
        notes: &[Note],
    ) -> PhonemeAttributes {
        if self.unotes.is_empty() || !self.use_convel {
            return current;
        }
        if current.consonant_stretch_ratio.is_some_and(|ratio| (ratio - 1.0).abs() > 0.0001) {
            return current;
        }
        let syllable_of_index = self.syllable_of_index.borrow();
        let mut j = usize::try_from(index).ok().and_then(|i| syllable_of_index.get(i).copied()).unwrap_or(0) as i32;
        if is_transition(self.classify(alias)) {
            j -= 1;
        }
        j = j.min(notes.len() as i32 - 1);

        let target = if j >= 0 {
            self.unote(self.unote_at(notes[j as usize].position))
        } else {
            let own = self.unote_at(notes[0].position);
            self.unote(own.map(|i| i.saturating_sub(1)))
        };
        let vel = self.calc_convel(target);
        current.consonant_stretch_ratio = Some(2f64.powf((100.0 - vel as f64) / 100.0));
        current
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        let oto_length = self.get_transition_basic_length_ms_by_oto(alias, tone, attr);
        let mut overrides: Vec<(&String, &f64)> = self.state.phoneme_overrides.iter().collect();
        overrides.sort_by_key(|(symbol, _)| Reverse(symbol.chars().count()));
        for (symbol, value) in overrides {
            if contains_standalone_symbol(alias, symbol) {
                return self.get_transition_basic_length_ms_by_constant() * value;
            }
        }
        oto_length
    }
}

/// The C# class overrides `Process` and `SetUp` to add ConVel, so the syllable-based core is wrapped.
pub struct EnglishVccvPhonemizer {
    inner: SyllableBasedPhonemizer<EnglishVccv>,
}

impl Default for EnglishVccvPhonemizer {
    fn default() -> Self {
        EnglishVccvPhonemizer { inner: SyllableBasedPhonemizer(EnglishVccv::default()) }
    }
}

impl Phonemizer for EnglishVccvPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.inner.set_singer(singer)
    }

    fn set_up(&mut self, notes: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.inner.set_up(notes, ctx)?;
        let mut unotes: Vec<TimedNote> =
            notes.iter().flatten().map(|n| TimedNote { position: n.position, duration: n.duration }).collect();
        unotes.sort_by_key(|n| n.position);
        self.inner.0.unotes = unotes;
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        prev: Option<&Note>,
        next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let mut result = self.inner.process(notes, prev, next, prev_neighbour, next_neighbour, prevs, ctx)?;
        self.inner.0.apply_convel(notes, &mut result.phonemes);
        Ok(result)
    }
}

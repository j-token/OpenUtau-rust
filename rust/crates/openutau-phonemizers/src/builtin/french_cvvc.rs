//! `FrenchCVVCPhonemizer` by Mim (petit mot connotation), with automatic Fraloids support.

use std::collections::HashMap;

use openutau_core::api::{Note, PhonemeAttributes};

use super::syllable_helpers::{at, replacement_map, replacement_pairs, split_list, validate_alias_then};
use crate::base::syllable_based::{
    default_get_symbols, Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState,
};

const NO_ALIAS_FOUND: &str = "no alias found";
const NO_COE_ENDING: &str = "no Coe Ending";

const ARPABET_TO_PETIT_MOT: [(&str, &str); 28] = [
    ("aa", "ah"), ("ai", "ae"), ("ei", "eh"), ("eu", "ee"), ("ii", "ih"), ("au", "oh"), ("uu", "uh"), ("an", "en"),
    ("un", "in"), ("uy", "ui"), ("bb", "b"), ("dd", "d"), ("ff", "f"), ("gg", "g"), ("jj", "j"), ("kk", "k"),
    ("ll", "l"), ("mm", "m"), ("nn", "n"), ("pp", "p"), ("rr", "r"), ("ss", "s"), ("ch", "sh"), ("tt", "t"),
    ("vv", "v"), ("ww", "w"), ("yy", "y"), ("zz", "z"),
];

const FRALOIDS_VC_CONFLICTS: [(&str, &str); 4] = [("o n", "on2"), ("e n", "en2"), ("i n", "in2"), ("u n", "un2")];

/// `(first, last)` indexes into the alias affix table tried by `check_alias_formatting`, both inclusive.
fn alias_format_range(format_type: &str) -> (usize, usize) {
    match format_type {
        "end" => (3, 4),
        "endC" => (2, 3),
        "endVc" => (3, 5),
        "vc" | "endcc" | "cc" => (6, 7),
        "rcv" => (0, 1),
        "vv" => (6, 9),
        "vvFr" => (7, 10),
        "endccOe" => (10, 14),
        "endcOe" => (12, 14),
        "blank" => (2, 2),
        "cv" => (0, 2),
        _ => (0, 14),
    }
}

/// How many leading consonants of the word the last alias contains; 0 when there is no alias.
fn find_last_valid_alias(aliases: &[Option<String>], consonants: &[String]) -> usize {
    let Some(last) = aliases.last() else {
        return 0;
    };
    let last = last.as_deref().unwrap_or("");
    consonants.iter().take_while(|c| last.contains(c.as_str())).count()
}

pub struct FrenchCvvc {
    state: SyllableBasedState,
    dictionary_replacements: HashMap<String, String>,
    fraloids_replacement: Vec<(String, String)>,
    uses_fraloids: bool,
}

impl Default for FrenchCvvc {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("ah,ae,eh,ee,oe,ih,oh,oo,ou,uh,en,in,on,oi,ui,a,ai,e,i,o,u,eu", ',');
        state.consonants = split_list("b,d,f,g,j,k,l,m,n,p,r,s,sh,t,v,w,y,z,gn,.,-,R,BR,_hh", ',');
        FrenchCvvc {
            state,
            dictionary_replacements: replacement_map(
                "aa=ah;ai=ae;ei=eh;eu=ee;ee=ee;oe=oe;ii=ih;au=oh;oo=oo;ou=ou;uu=uh;an=en;in=in;un=in;on=on;uy=ui;\
                 bb=b;dd=d;ff=f;gg=g;jj=j;kk=k;ll=l;mm=m;nn=n;pp=p;rr=r;ss=s;ch=sh;tt=t;vv=v;ww=w;yy=y;zz=z;gn=gn;4=l;hh=h;",
                ';',
            ),
            fraloids_replacement: replacement_pairs("ah=a;ae=ai;ee=e;ih=i;oh=o;uh=u;oe=eu;", ';'),
            uses_fraloids: false,
        }
    }
}

pub fn french_cvvc_phonemizer() -> SyllableBasedPhonemizer<FrenchCvvc> {
    SyllableBasedPhonemizer(FrenchCvvc::default())
}

impl FrenchCvvc {
    fn va(&self, alias: &str) -> String {
        self.validate_alias(alias, 0)
    }

    /// Tries the affixes of `format_type` around `alias`: suffixes for `end*` types, prefixes otherwise.
    fn check_alias_formatting(&self, alias: &str, format_type: &str, tone: i32, prev_v: &str) -> String {
        let alias_formats: [String; 15] = [
            "-".into(),
            "- ".into(),
            "".into(),
            "-".into(),
            " -".into(),
            "".into(),
            prev_v.into(),
            format!("{prev_v} "),
            "_".into(),
            "".into(),
            prev_v.into(),
            format!(" {prev_v}"),
            "".into(),
            "oe".into(),
            "eu".into(),
        ];
        let (first, last) = alias_format_range(format_type);
        let is_ending = format_type.contains("end");
        for affix in &alias_formats[first..=last] {
            let candidate = if is_ending { format!("{alias}{affix}") } else { format!("{affix}{alias}") };
            if self.has_oto(&candidate, tone) {
                return candidate;
            }
        }
        NO_ALIAS_FOUND.to_string()
    }

    fn replace_fraloids_conflict(&self, vc: String, tone: i32) -> String {
        if self.has_oto(&vc, tone) || vc == "ai n" {
            return vc;
        }
        FRALOIDS_VC_CONFLICTS.iter().fold(vc, |vc, (from, to)| vc.replace(from, to))
    }

    fn check_coe_ending(&self, cv: &str, tone: i32) -> &'static str {
        if self.has_oto(cv, tone) && cv.contains("oe") {
            "oe"
        } else if cv.contains("eu") {
            "eu"
        } else {
            NO_COE_ENDING
        }
    }

    fn y_sound_exception(&self, consonant: &str) -> String {
        if self.uses_fraloids {
            format!("{consonant}i")
        } else {
            format!("{consonant}ih")
        }
    }

    /// The Fraloids `V n` alias, or nothing when the voicebank is not Fraloids or lacks it.
    fn fraloids_vc(&self, prev_v: &str, consonant: &str, tone: i32) -> Option<String> {
        if !self.uses_fraloids {
            return None;
        }
        let vc = self.replace_fraloids_conflict(format!("{prev_v} {consonant}"), tone);
        self.has_oto(&vc, tone).then_some(vc)
    }

    /// The longest `C..CV` alias, trying ever shorter clusters; returns the alias and how many were tried.
    fn longest_ccv(&self, cc: &[String], v: &str, attempts: usize, tone: i32, vowel_tone: i32) -> (Option<String>, usize) {
        for i in 0..attempts {
            let mut ccv = format!("{}{v}", cc[i..].concat());
            if !self.has_oto(&ccv, tone) {
                ccv = self.va(&ccv);
            }
            if self.has_oto(&ccv, vowel_tone) {
                return (Some(ccv), i);
            }
        }
        (None, attempts)
    }
}

impl SyllableBased for FrenchCvvc {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_fr.txt".to_string())
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        self.dictionary_replacements.clone()
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        let original = default_get_symbols(self, note)?;
        let mut modified = Vec::with_capacity(original.len());
        for s in original {
            let converted = ARPABET_TO_PETIT_MOT.iter().find(|(arpabet, _)| *arpabet == s).map(|(_, p)| p.to_string());
            match converted.unwrap_or(s) {
                gn if gn == "gn" => modified.extend(["n".to_string(), "y".to_string()]),
                other => modified.push(other),
            }
        }
        Some(modified)
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let cc = &syllable.cc;
        let tone = syllable.tone;
        let vowel_tone = syllable.vowel_tone;
        let mut v = syllable.v.clone();
        let mut prev_v = if syllable.prev_v == "ui" { "ih".to_string() } else { syllable.prev_v.clone() };
        let mut phonemes: Vec<Option<String>> = Vec::new();

        if self.has_oto("a", tone) {
            self.uses_fraloids = true;
            v = self.va(&v);
            prev_v = self.va(&prev_v);
        }

        let base_phoneme: Option<String>;
        if syllable.is_starting_v() {
            base_phoneme = Some(self.check_alias_formatting(&v, "cv", vowel_tone, ""));
        } else if syllable.is_vv() {
            if self.can_make_alias_extension(&syllable) {
                base_phoneme = None;
            } else if self.uses_fraloids && format!("{prev_v}{v}") == "ai" {
                base_phoneme = Some(self.check_alias_formatting(&v, "vvFr", vowel_tone, &prev_v));
            } else {
                let mut base = self.check_alias_formatting(&v, "vv", vowel_tone, &prev_v);
                if base == v {
                    if prev_v == "ih" || prev_v == "i" {
                        base = format!("y{v}");
                    }
                    if prev_v == "ou" {
                        base = format!("w{v}");
                    }
                    if !self.has_oto(&base, tone) {
                        base = v.clone();
                    }
                }
                base_phoneme = Some(base);
            }
        } else if syllable.is_starting_cv_with_one_consonant() {
            let base = self.check_alias_formatting(&format!("{}{v}", cc[0]), "cv", tone, "");
            if !base.contains('-') {
                let rc = self.check_alias_formatting(&cc[0], "rcv", tone, "");
                self.try_add_phoneme(&mut phonemes, tone, &[rc]);
            }
            base_phoneme = Some(base);
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            let rccv = self.check_alias_formatting(&format!("{}{v}", cc.concat()), "rcv", tone, "");
            if self.has_oto(&rccv, vowel_tone) {
                base_phoneme = Some(rccv);
            } else {
                let mut base = format!("{}{v}", cc[cc.len() - 1]);
                for max in (1..=cc.len()).rev() {
                    let rcc = self.check_alias_formatting(&cc[..max].concat(), "rcv", tone, "");
                    if self.has_oto(&rcc, tone) {
                        phonemes.push(Some(rcc));
                        break;
                    }
                }

                if find_last_valid_alias(&phonemes, cc) != cc.len() - 1 {
                    let mut min = cc.len() - find_last_valid_alias(&phonemes, cc);
                    let (ccv, tried) = self.longest_ccv(cc, &v, min, tone, vowel_tone);
                    if let Some(ccv) = ccv {
                        base = ccv;
                    }
                    let max = cc.len() - tried;

                    let underscore_cv = format!("_{}{v}", cc[cc.len() - 1]);
                    if self.has_oto(&underscore_cv, vowel_tone) && max == cc.len() - min {
                        base = underscore_cv;
                    }

                    for _ in 0..cc.len() - max {
                        let rcc = cc[..min].concat();
                        if self.has_oto(&rcc, tone) {
                            phonemes.push(Some(rcc));
                            break;
                        }
                        min -= 1;
                    }

                    if find_last_valid_alias(&phonemes, cc) != cc.len() - 1 {
                        let start = find_last_valid_alias(&phonemes, cc);
                        for i in start..cc.len() - max {
                            let mut ccc = self.check_alias_formatting(&cc[i], "endccOe", tone, &cc[i]);
                            if at(cc, i + 1) == "y" && ccc.contains(self.check_coe_ending(&ccc, tone)) {
                                ccc = self.y_sound_exception(&cc[i]);
                            }
                            phonemes.push(Some(ccc));
                        }
                    }
                }
                base_phoneme = Some(base);
            }
        } else if syllable.is_vcv_with_one_consonant() {
            let vcv = format!("{prev_v} {}{v}", cc[0]);
            if self.has_oto(&vcv, vowel_tone) {
                base_phoneme = Some(vcv);
            } else {
                base_phoneme = Some(format!("{}{v}", cc[0]));
                if self.uses_fraloids {
                    match self.fraloids_vc(&prev_v, &cc[0], tone) {
                        Some(vc) => phonemes.push(Some(vc)),
                        None => {
                            let vc = format!("{prev_v}{}", cc[0]);
                            if self.has_oto(&vc, tone) {
                                phonemes.push(Some(vc));
                            }
                        }
                    }
                }
                if phonemes.is_empty() {
                    let vc = self.check_alias_formatting(&cc[0], "vc", tone, &prev_v);
                    if self.has_oto(&vc, tone) {
                        phonemes.push(Some(vc));
                    }
                }
            }
        } else {
            let mut base = format!("{}{v}", cc[cc.len() - 1]);
            if let Some(vc) = self.fraloids_vc(&prev_v, &cc[0], tone) {
                phonemes.push(Some(vc));
            }
            if phonemes.is_empty() {
                for i in 0..cc.len() {
                    let vcc = self.check_alias_formatting(&cc[..cc.len() - i].concat(), "vc", tone, &prev_v);
                    if self.has_oto(&vcc, tone) {
                        phonemes.push(Some(vcc));
                        break;
                    }
                }
            }

            let min = cc.len() - find_last_valid_alias(&phonemes, cc);
            let (ccv, tried) = self.longest_ccv(cc, &v, min, tone, vowel_tone);
            if let Some(ccv) = ccv {
                base = ccv;
            }
            let max = cc.len() - tried;

            let underscore_cv = format!("_{}{v}", cc[cc.len() - 1]);
            if self.has_oto(&underscore_cv, vowel_tone) && max == cc.len() - min {
                base = underscore_cv;
            }

            let covered = find_last_valid_alias(&phonemes, cc);
            if covered != cc.len() {
                let start = covered as isize - 1;
                let mut i = start;
                while i < (cc.len() - max) as isize {
                    // C# indexes `cc[i]` here even when `i` is -1, which throws.
                    let Ok(iu) = usize::try_from(i) else {
                        break;
                    };
                    if iu + 1 >= cc.len() {
                        break;
                    }
                    let mut ccc = self.check_alias_formatting(&cc[iu], "endccOe", tone, &cc[iu + 1]);
                    if ccc.contains(self.check_coe_ending(&ccc, tone)) || ccc == cc[iu] {
                        if cc[iu] == cc[iu + 1] {
                            break;
                        }
                        if iu == 0 && cc[iu + 1] != "y" {
                            i += 1;
                            continue;
                        }
                    }
                    if cc[iu + 1] == "y" && ccc.contains(self.check_coe_ending(&ccc, tone)) {
                        ccc = self.y_sound_exception(&cc[iu]);
                    }
                    if ccc == cc[iu] && iu + 2 <= cc.len() {
                        break;
                    }
                    phonemes.push(Some(ccc));
                    i += 1;
                }
            }
            base_phoneme = Some(base);
        }

        phonemes.push(base_phoneme);
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let cc = &ending.cc;
        let tone = ending.tone;
        let mut v = ending.prev_v.clone();
        let mut phonemes: Vec<Option<String>> = Vec::new();

        if self.has_oto("a", tone) {
            v = self.va(&v);
        }

        if ending.is_ending_v() {
            let end_v = self.check_alias_formatting(&v, "end", tone, "");
            let fallbacks = [end_v, format!("{v} R"), format!("{v} BR"), format!("{v}_hh")];
            for alias in fallbacks {
                if self.try_add_phoneme(&mut phonemes, tone, &[alias]) {
                    break;
                }
            }
        } else if ending.is_ending_vc_with_one_consonant() {
            let mut vc = String::new();
            if self.uses_fraloids {
                vc = self.replace_fraloids_conflict(format!("{v} {}", cc[0]), tone);
                if self.has_oto(&vc, tone) {
                    phonemes.push(Some(vc.clone()));
                }
            }
            if phonemes.is_empty() {
                vc = self.check_alias_formatting(&format!("{v}{}", cc[0]), "endVc", tone, "");
                if !self.has_oto(&vc, tone) {
                    vc = self.check_alias_formatting(&cc[0], "vc", tone, &v);
                }
                phonemes.push(Some(vc.clone()));
            }
            if !vc.contains('-') {
                let end = self.check_alias_formatting(&cc[0], "end", tone, "");
                self.try_add_phoneme(&mut phonemes, tone, &[end]);
            }
        } else {
            let mut max = cc.len();
            if self.uses_fraloids {
                let vc = self.replace_fraloids_conflict(format!("{v} {}", cc[0]), tone);
                if self.has_oto(&vc, tone) {
                    phonemes.push(Some(vc));
                }
            }
            if phonemes.is_empty() {
                for i in 0..cc.len() {
                    let format_type = if i > 0 { "blank" } else { "endVc" };
                    let vcc = cc[..cc.len() - i].concat();
                    let joined_vcc = self.check_alias_formatting(&format!("{v}{vcc}"), format_type, tone, "");
                    if self.has_oto(&joined_vcc, tone) {
                        phonemes.push(Some(joined_vcc));
                        break;
                    }
                    let spaced_vcc = self.check_alias_formatting(&format!("{v} {vcc}"), format_type, tone, "");
                    if self.has_oto(&spaced_vcc, tone) {
                        phonemes.push(Some(spaced_vcc));
                        break;
                    }
                    max -= 1;
                }
            }

            if find_last_valid_alias(&phonemes, cc) == cc.len() {
                let end = self.check_alias_formatting(&cc[cc.len() - 1], "end", tone, "");
                self.try_add_phoneme(&mut phonemes, tone, &[end]);
            } else {
                // C# starts at `cc[-1]` when no VC alias exists, which throws.
                let start = max.saturating_sub(1);
                let mut i = start;
                while i < cc.len() {
                    let mut ccc = cc[i].clone();
                    if i + 1 == cc.len() - 1 {
                        ccc = self.check_alias_formatting(&format!("{}{}", cc[i], cc[i + 1]), "end", tone, "");
                        if self.has_oto(&ccc, tone) {
                            phonemes.push(Some(ccc));
                            break;
                        }
                    }
                    if i + 1 < cc.len() {
                        ccc = self.check_alias_formatting(&cc[i], "endcc", tone, &cc[i + 1]);
                        if self.has_oto(&ccc, tone) {
                            phonemes.push(Some(ccc));
                            i += 1;
                            continue;
                        }
                    }
                    if i > 0 {
                        ccc = self.check_alias_formatting(&cc[i], "endcOe", tone, "");
                    }
                    if self.has_oto(&ccc, tone) {
                        phonemes.push(Some(ccc));
                    }
                    i += 1;
                }
            }
        }
        phonemes
    }

    fn validate_alias(&self, alias: &str, tone: i32) -> String {
        validate_alias_then(self, alias, tone, |mut alias| {
            if self.uses_fraloids {
                for (from, to) in &self.fraloids_replacement {
                    alias = alias.replace(from.as_str(), to);
                }
            }
            for oi in ["wah", "wa"] {
                alias = alias.replace(oi, "oi");
            }
            alias
        })
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

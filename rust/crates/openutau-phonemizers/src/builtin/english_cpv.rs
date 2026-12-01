//! `EnglishCpVPhonemizer` (Cadlaxa): C+V banks, ARPAbet symbols.

use std::cmp::Reverse;
use std::collections::HashSet;

use openutau_core::api::Note;

use super::syllable_helpers::{contains_standalone_symbol, split_list};
use crate::base::syllable_based::{
    default_get_symbols, Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState,
};
use crate::data;
use crate::g2p::{arpabet_plus_g2p, G2pRef};

const VOWELS: &str = "aa,ax,ae,ah,ao,aw,ay,eh,er,ey,ih,iy,ow,oy,uh,uw,a,e,i,o,u,ai,ei,oi,au,ou,ix,ux,\
aar,ar,axr,aer,ahr,aor,or,awr,aur,ayr,air,ehr,eyr,eir,ihr,iyr,ir,owr,our,oyr,oir,uhr,uwr,ur,\
aal,al,axl,ael,ahl,aol,ol,awl,aul,ayl,ail,ehl,el,eyl,eil,ihl,iyl,il,owl,oul,oyl,oil,uhl,uwl,ul,\
aan,an,axn,aen,ahn,aon,on,awn,aun,ayn,ain,ehn,en,eyn,ein,ihn,iyn,in,own,oun,oyn,oin,uhn,uwn,un,\
aang,ang,axng,aeng,ahng,aong,ong,awng,aung,ayng,aing,ehng,eng,eyng,eing,ihng,iyng,ing,owng,oung,oyng,oing,uhng,uwng,ung,\
aam,am,axm,aem,ahm,aom,om,awm,aum,aym,aim,ehm,em,eym,eim,ihm,iym,im,owm,oum,oym,oim,uhm,uwm,um,oh,\
eu,oe,yw,yx,wx,ox,ex,ea,ia,oa,ua,ean,eam,eang,N,nn,mm,ll";

const MISSING_C_PHONEMES: [(&str, &str); 10] = [
    ("nx", "n"), ("tx", "t"), ("dx", "d"), ("zh", "sh"), ("z", "s"), ("ng", "n"), ("cl", "q"), ("vf", "q"), ("dd", "d"),
    ("lx", "l"),
];

const CCV_EXCEPTION: [&str; 15] = ["ch", "dh", "dx", "fh", "gh", "hh", "jh", "kh", "ph", "ng", "sh", "th", "vh", "wh", "zh"];
const ROMAJI_EXCEPTION: [&str; 5] = ["a", "e", "i", "o", "u"];
const DEFAULT_CONTINUOUS: [&str; 19] =
    ["l", "r", "w", "y", "f", "v", "th", "dh", "s", "z", "sh", "zh", "m", "n", "ng", "hh", "ll", "mm", "nn"];

const VOWEL_FALLBACKS: [(&str, &[&str]); 26] = [
    ("aa", &["a", "ah"]),
    ("ae", &["a", "eh"]),
    ("ah", &["a", "aa"]),
    ("ao", &["o", "ow"]),
    ("aw", &["ae", "a"]),
    ("ax", &["ah", "a"]),
    ("ay", &["ai", "a"]),
    ("eh", &["e", "ae"]),
    ("er", &["r", "e"]),
    ("ey", &["eh", "e"]),
    ("ih", &["i", "iy"]),
    ("iy", &["i", "ih"]),
    ("ow", &["ao", "o"]),
    ("oy", &["ow", "ao", "o"]),
    ("uh", &["u", "uw"]),
    ("uw", &["u", "uh"]),
    ("a", &["aa", "ah"]),
    ("e", &["eh"]),
    ("i", &["iy", "ih"]),
    ("o", &["ao", "ow"]),
    ("u", &["uw", "uh"]),
    ("ay-", &["iy-", "y", "iy", "i"]),
    ("ey-", &["iy-", "y", "iy", "i"]),
    ("oy-", &["iy-", "y", "iy", "i"]),
    ("aw-", &["uw-", "w", "uw", "uh", "u"]),
    ("ow-", &["uw-", "w", "uw", "uh", "u"]),
];

/// Affixes tried by `alias_format`; `None` for types the C# table does not know.
fn alias_formats(format_type: &str, t: &str) -> Option<Vec<String>> {
    let formats: Vec<String> = match format_type {
        "startingV" => vec!["-".into(), "- ".into(), "_".into(), "".into()],
        "vv" => vec!["-".into(), "".into(), "_".into(), "- ".into()],
        "vvExtend" => vec!["".into(), "_".into(), "-".into(), "- ".into()],
        "cv" => vec!["-".into(), "".into(), "*".into(), "_".into()],
        "ending" => vec![format!(" {t}"), t.into()],
        "ending_mix" => vec![t.into(), format!(" {t}"), "_".into(), "--".into()],
        "cc" => vec!["".into(), "-".into(), "- ".into(), "_".into()],
        "cc_start" => vec!["- ".into(), "-".into(), "".into(), "_".into()],
        "cc_end" => vec![format!(" {t}"), t.into(), "".into()],
        "cc_mix" => vec![
            format!(" {t}"),
            format!(" {t}"),
            t.into(),
            "".into(),
            "_".into(),
            "- ".into(),
            "-".into(),
        ],
        "cc1_mix" => vec!["".into(), " -".into(), "-".into(), " R".into(), "_".into(), "- ".into(), "-".into()],
        "diph_mix" => vec![
            t.into(),
            "_".into(),
            "".into(),
            format!(" {t}"),
            "".into(),
            "_".into(),
            "- ".into(),
            "-".into(),
        ],
        _ => return None,
    };
    Some(formats)
}

pub struct EnglishCpv {
    state: SyllableBasedState,
    is_missing_c_phonemes: bool,
}

impl Default for EnglishCpv {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list(VOWELS, ',');
        state.consonants = split_list("b,ch,d,dh,dr,dx,f,g,hh,jh,k,l,m,n,ng,p,q,r,s,sh,t,th,tr,v,w,y,z", ',');
        state.diphthong_tails = ["ay", "ey", "oy", "aw", "ow"].iter().map(|d| (d.to_string(), format!("{d}-"))).collect();
        EnglishCpv { state, is_missing_c_phonemes: false }
    }
}

pub fn english_cpv_phonemizer() -> SyllableBasedPhonemizer<EnglishCpv> {
    SyllableBasedPhonemizer(EnglishCpv::default())
}

impl EnglishCpv {
    fn va(&self, alias: &str) -> String {
        self.validate_alias(alias, 0)
    }

    fn has(&self, alias: &str, tone: i32) -> bool {
        self.has_oto(alias, tone) || self.has_oto(&self.va(alias), tone)
    }

    fn with_validated(&self, alias: String) -> [String; 2] {
        let validated = self.va(&alias);
        [alias, validated]
    }

    fn existing_or_validated(&self, candidate: String, tone: i32) -> Option<String> {
        if self.has_oto(&candidate, tone) {
            return Some(candidate);
        }
        let validated = self.va(&candidate);
        self.has_oto(&validated, tone).then_some(validated)
    }

    fn alias_format(&self, alias: &str, format_type: &str, tone: i32, t: &str) -> String {
        let Some(formats) = alias_formats(format_type, t) else {
            return alias.to_string();
        };
        let is_mix = format_type.contains("mix");
        let is_ending = format_type.contains("end") || format_type.contains("End") && !format_type.contains("dynEnd");
        for (counter, format) in formats.iter().enumerate() {
            let candidate = if is_mix && counter < 4 {
                if counter % 2 == 0 {
                    format!("{alias}{format}")
                } else {
                    format!("{format}{alias}")
                }
            } else if is_ending {
                format!("{alias}{format}")
            } else {
                format!("{format}{alias}")
            };
            if let Some(found) = self.existing_or_validated(candidate, tone) {
                return found;
            }
        }
        alias.to_string()
    }

    fn is_glide_consonant(&self, consonant: &str) -> bool {
        let base = self.base();
        let validated = self.va(consonant);
        [consonant, validated.as_str()]
            .iter()
            .any(|c| base.liquid.iter().any(|l| l == c) || base.semivowel.iter().any(|s| s == c))
    }

    fn is_continuous_consonant(&self, consonant: &str) -> bool {
        if consonant.is_empty() {
            return false;
        }
        let validated = self.va(consonant);
        let in_group = |group: &[String]| group.iter().any(|c| *c == consonant || *c == validated);
        let base = self.base();
        [&base.liquid, &base.semivowel, &base.fricative, &base.nasal, &base.aspirate].iter().any(|g| in_group(g))
            || DEFAULT_CONTINUOUS.contains(&consonant)
            || DEFAULT_CONTINUOUS.contains(&validated.as_str())
    }

    fn ending_consonant(&self, consonant: &str, tone: i32, t: &str) -> Option<String> {
        [format!("{consonant} {t}"), format!("{consonant}{t}"), format!("{consonant} -"), format!("{consonant}-")]
            .into_iter()
            .find_map(|candidate| {
                if self.has_oto(&candidate, tone) {
                    return Some(candidate);
                }
                let validated = self.validate_alias(&candidate, tone);
                self.has_oto(&validated, tone).then_some(validated)
            })
    }

    fn is_ending_alias(&self, alias: &str) -> bool {
        if alias.is_empty() {
            return false;
        }
        let trimmed = alias.trim();
        trimmed.ends_with('-')
            || trimmed.ends_with('R')
            || self.state.tails.iter().any(|t| !t.is_empty() && (trimmed.ends_with(t.as_str()) || trimmed.ends_with(&format!(" {t}"))))
    }

    /// The `[C2C3..]` cluster and the CCV / CV base updates shared by both halves of the C# CC loop.
    fn update_cluster(
        &mut self,
        syllable: &Syllable,
        cc: &[String],
        v: &str,
        i: usize,
        cc1: &mut String,
        base_phoneme: &mut Option<String>,
        last_c: &mut usize,
    ) {
        let (tone, vt) = (syllable.tone, syllable.vowel_tone);
        let current_word_cc = syllable.current_word_cc().len();
        if current_word_cc >= 2 {
            let rest = self.alias_format(&cc[i + 1..].concat(), "cc", tone, "-");
            let has_vowel = [v.to_string(), format!("- {v}"), format!("-{v}")].iter().any(|a| self.has_oto(a, vt));
            if has_vowel && self.has_oto(&rest, vt) {
                *base_phoneme = Some(self.alias_format(v, "cv", vt, "-"));
                *last_c = i;
            } else if self.has_oto(&self.alias_format(v, "cv", tone, "-"), vt) && self.has_oto(cc1, vt) {
                *base_phoneme = Some(self.alias_format(v, "cv", vt, "-"));
            }
            if self.has_oto(&rest, vt) {
                *cc1 = rest;
            }
            if self.is_glide_consonant(&cc[i + 1]) {
                self.glides(cc1);
            }
        } else if current_word_cc == 1 && syllable.previous_word_cc().len() == 1 {
            *base_phoneme = Some(self.alias_format(v, "cv", vt, "-"));
            if !self.has_oto(cc1, tone) {
                *cc1 = self.alias_format(&cc[i + 1], "cc", tone, "-");
            }
        }
    }
}

impl SyllableBased for EnglishCpv {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn yaml_file_name(&self) -> Option<&'static str> {
        Some("en-cPv.yaml")
    }

    fn yaml_template(&self) -> Option<&'static [u8]> {
        Some(data::EN_CPV_TEMPLATE)
    }

    fn yaml_version(&self) -> Option<&'static str> {
        Some("1.1.1")
    }

    fn get_base_g2ps(&self) -> Vec<G2pRef> {
        vec![arpabet_plus_g2p()]
    }

    fn init(&mut self) {
        let mut exceptions: Vec<String> = self.state.stop.iter().chain(&self.state.tap).cloned().collect();
        let mut seen = HashSet::new();
        exceptions.retain(|c| seen.insert(c.clone()));
        self.state.cons_exceptions = exceptions;
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        let original = default_get_symbols(self, note)?;
        let mut processed = Vec::with_capacity(original.len());
        for symbol in original {
            // C# probes `"{str} {vowels}"`, which formats the vowel array's type name and never exists.
            let splits = (symbol == "dr" || symbol == "tr") && !self.has_oto(&format!("ay {symbol}"), note.tone);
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
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let mut last_c = cc.len().saturating_sub(1);
        let mut first_c = 0;

        if MISSING_C_PHONEMES.iter().any(|(c, fallback)| !self.has_oto(c, tone) && !self.has_oto(fallback, tone)) {
            self.is_missing_c_phonemes = true;
        }

        let mut base_phoneme: Option<String>;
        if syllable.is_starting_v() {
            base_phoneme = Some(self.alias_format(&v, "startingV", vt, "-"));
        } else if syllable.is_vv() {
            base_phoneme = if self.can_make_alias_extension(&syllable) {
                None
            } else if self.has(&format!("{prev_v} {v}"), vt) {
                Some(format!("{prev_v} {v}"))
            } else if self.state.diphthong_splits.contains_key(&prev_v) || self.state.diphthong_tails.contains_key(&prev_v) {
                let cv;
                if let Some(split) = self.state.diphthong_splits.get(&prev_v).cloned() {
                    let vc = split.first().map(|s| s.replace("{v}", &v)).unwrap_or_default();
                    cv = self.alias_format(&split.get(1).map(|s| s.replace("{v}", &v)).unwrap_or_default(), "vv", vt, "-");
                    let targets = self.with_validated(vc);
                    self.try_add_phoneme(&mut phonemes, tone, &targets);
                } else {
                    let tail = self.state.diphthong_tails[&prev_v].clone();
                    let vc_space = format!("{prev_v} {tail}");
                    let vc_no_space = format!("{prev_v}{tail}");
                    let target = if self.has(&vc_space, vt) {
                        vc_space
                    } else if self.has(&vc_no_space, vt) {
                        vc_no_space
                    } else {
                        self.alias_format(&tail, "diph_mix", vt, "-")
                    };
                    let targets = self.with_validated(target);
                    self.try_add_phoneme(&mut phonemes, tone, &targets);
                    cv = self.alias_format(&v, "vv", vt, "-");
                }
                Some(if self.has(&cv, vt) {
                    cv
                } else if self.has(&v, vt) {
                    v.clone()
                } else {
                    self.alias_format(&v, "vv", vt, "-")
                })
            } else if self.has(&v, vt) {
                Some(v.clone())
            } else {
                Some(self.alias_format(&v, "vv", vt, "-"))
            };
        } else if syllable.is_starting_cv_with_one_consonant() {
            base_phoneme = Some(self.alias_format(&v, "cv", vt, "-"));
            let start = self.alias_format(&cc[0], "cc_start", tone, "-");
            self.try_add_phoneme(&mut phonemes, tone, &[start]);
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            base_phoneme = Some(self.alias_format(&v, "cv", vt, "-"));
            // The C# loop breaks after its first pass, so only the whole cluster is tried.
            let cluster_start = self.alias_format(&cc.concat(), "cc_start", tone, "-");
            if self.try_add_phoneme(&mut phonemes, tone, &[cluster_start]) {
                first_c = cc.len() - 1;
            }
            if phonemes.is_empty() {
                let start = self.alias_format(&cc[0], "cc_start", tone, "-");
                self.try_add_phoneme(&mut phonemes, tone, &[start]);
            }
        } else {
            base_phoneme = Some(self.alias_format(&v, "cv", vt, "-"));
            let vc = format!("{prev_v} {}", cc[0]);
            let cluster = cc.concat();
            let has_ccv = syllable.current_word_cc().len() >= 2
                && !CCV_EXCEPTION.contains(&cc[0].as_str())
                && [cluster.clone(), format!("- {cluster}"), format!("-{cluster}")].iter().any(|a| self.has_oto(a, vt));
            for i in (0..=last_c + 1).rev() {
                if i == 0 && !self.has_oto(&vc, tone) {
                    let c = self.alias_format(&cc[0], "cc", tone, "-");
                    self.try_add_phoneme(&mut phonemes, tone, &[c]);
                    break;
                } else if self.has(&vc, tone) {
                    let targets = self.with_validated(vc.clone());
                    self.try_add_phoneme(&mut phonemes, tone, &targets);
                    break;
                } else if let Some(tail) = self.state.diphthong_tails.get(&prev_v).cloned() {
                    // Both C# branches for diphthongs, with or without vowel endings, add the same aliases.
                    let mix = self.alias_format(&tail, "diph_mix", vt, "-");
                    self.try_add_phoneme(&mut phonemes, vt, &[mix]);
                    let c = self.alias_format(&cc[0], "cc", tone, "-");
                    self.try_add_phoneme(&mut phonemes, tone, &[c]);
                    break;
                } else if has_ccv {
                    let targets = self.with_validated(vc.clone());
                    self.try_add_phoneme(&mut phonemes, tone, &targets);
                    let c = self.alias_format(&cluster, "cc", tone, "-");
                    self.try_add_phoneme(&mut phonemes, tone, &[c]);
                    first_c = 1;
                    break;
                }
            }
        }

        let mut i = first_c;
        while i < last_c {
            // C# starts from `$"{cc.Skip(i)}"`, the iterator's type name, which never names an alias.
            let mut cc1 = self.alias_format(&cc[i + 1], "cc", tone, "-");
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1);
            }
            self.update_cluster(&syllable, &cc, &v, i, &mut cc1, &mut base_phoneme, &mut last_c);
            if i + 1 < last_c {
                if !self.has_oto(&cc1, tone) {
                    cc1 = self.va(&cc1);
                }
                if !self.has_oto(&cc1, tone) {
                    cc1 = self.alias_format(&cc[i + 1], "cc", tone, "-");
                }
                if !self.has_oto(&cc1, tone) {
                    cc1 = self.va(&cc1);
                }
                self.update_cluster(&syllable, &cc, &v, i, &mut cc1, &mut base_phoneme, &mut last_c);
                let release = format!("{}{}{} -", cc[i], cc[i + 1], cc[i + 2]);
                if self.try_add_phoneme(&mut phonemes, tone, &[release]) {
                    i += 2;
                } else if self.has_oto(&cc1, tone) {
                    phonemes.push(Some(cc1));
                }
            } else {
                self.try_add_phoneme(&mut phonemes, tone, &[cc1]);
            }
            i += 1;
        }

        phonemes.push(base_phoneme);
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let tone = ending.tone;
        let prev_v = self.replace_phoneme(&ending.prev_v, tone);
        let cc: Vec<String> = ending.cc.iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let v = prev_v.clone();
        let t = if ending.has_tail() { self.replace_phoneme(&ending.tail, tone) } else { "-".to_string() };
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let diphthong_mix = |this: &Self| {
            this.state.diphthong_tails.get(&prev_v).map(|tail| this.alias_format(tail, "diph_mix", tone, &t))
        };

        if ending.is_ending_v() {
            if self.has(&format!("{v} {t}"), tone) || self.has(&format!("{v}{t}"), tone) {
                let end = self.alias_format(&v, "ending", tone, &t);
                self.try_add_phoneme(&mut phonemes, tone, &[end]);
            } else if let Some(tail) = self.state.diphthong_tails.get(&prev_v).cloned() {
                let end = self.alias_format(&tail, "cv", tone, &t);
                self.try_add_phoneme(&mut phonemes, tone, &[end]);
            }
            return phonemes;
        }

        if ending.is_ending_vc_with_one_consonant() {
            let c = cc[0].clone();
            if ROMAJI_EXCEPTION.contains(&c.as_str()) {
                return phonemes;
            }
            let vc = format!("{v} {c}");
            let vcr = format!("{v} {c}{t}");
            let vcr2 = format!("{v}{c} {t}");
            if self.has(&vcr, tone) {
                let targets = self.with_validated(vcr);
                self.try_add_phoneme(&mut phonemes, tone, &targets);
            } else if self.has(&vcr2, tone) {
                let targets = self.with_validated(vcr2);
                self.try_add_phoneme(&mut phonemes, tone, &targets);
            } else {
                let mut vc_added = false;
                if self.has(&vc, tone) {
                    let targets = self.with_validated(vc);
                    vc_added = self.try_add_phoneme(&mut phonemes, tone, &targets);
                } else if let Some(mix) = diphthong_mix(self) {
                    self.try_add_phoneme(&mut phonemes, tone, &[mix]);
                }
                if let Some(end) = self.ending_consonant(&c, tone, &t) {
                    if self.is_continuous_consonant(&c) && !vc_added {
                        let targets = self.with_validated(c.clone());
                        self.try_add_phoneme(&mut phonemes, tone, &targets);
                    }
                    self.try_add_phoneme(&mut phonemes, tone, &[end]);
                } else if !vc_added {
                    let targets = self.with_validated(c);
                    self.try_add_phoneme(&mut phonemes, tone, &targets);
                }
            }
            return phonemes;
        }

        let mut first_c = 0;
        if !ROMAJI_EXCEPTION.contains(&cc[0].as_str()) {
            let first_two = &cc[..2];
            let allows_cluster = !CCV_EXCEPTION.contains(&cc[0].as_str());
            let cluster_endings = [
                format!("{v} {}{t}", first_two.concat()),
                format!("{v}{} {t}", first_two.join(" ")),
                format!("{v}{}", first_two.join(" ")),
                format!("{v} {}", first_two.concat()),
            ];
            let vc = format!("{v} {}", cc[0]);
            if let Some(vcc) = cluster_endings.into_iter().find(|a| allows_cluster && self.has(a, tone)) {
                let targets = self.with_validated(vcc);
                self.try_add_phoneme(&mut phonemes, tone, &targets);
                first_c = 2;
            } else if self.has(&vc, tone) {
                let targets = self.with_validated(vc);
                self.try_add_phoneme(&mut phonemes, tone, &targets);
                first_c = 1;
            } else if let Some(mix) = diphthong_mix(self) {
                self.try_add_phoneme(&mut phonemes, tone, &[mix]);
            }
        }

        for i in first_c..cc.len() {
            if i + 1 < cc.len() {
                if i + 2 == cc.len() {
                    let end_pairs = [format!("{} {}{t}", cc[i], cc[i + 1]), format!("{}{}{t}", cc[i], cc[i + 1])];
                    if let Some(pair) = end_pairs.into_iter().find(|p| self.has(p, tone)) {
                        let targets = self.with_validated(pair);
                        self.try_add_phoneme(&mut phonemes, tone, &targets);
                        break;
                    }
                }
                let targets = self.with_validated(cc[i].clone());
                self.try_add_phoneme(&mut phonemes, tone, &targets);
            } else if let Some(end) = self.ending_consonant(&cc[i], tone, &t) {
                if self.is_continuous_consonant(&cc[i]) {
                    let targets = self.with_validated(cc[i].clone());
                    self.try_add_phoneme(&mut phonemes, tone, &targets);
                }
                self.try_add_phoneme(&mut phonemes, tone, &[end]);
            } else {
                let targets = self.with_validated(cc[i].clone());
                self.try_add_phoneme(&mut phonemes, tone, &targets);
            }
        }
        phonemes
    }

    fn get_hardcoded_fallback(&self, alias: &str, tone: i32, suppressed: &HashSet<String>) -> Option<String> {
        if alias.is_empty() {
            return Some(String::new());
        }
        if !self.has_oto(alias, tone) {
            let contextual = VOWEL_FALLBACKS
                .iter()
                .find(|(vowel, _)| *vowel == alias)
                .and_then(|(_, fallbacks)| fallbacks.iter().find(|fb| self.has_oto(fb, tone)));
            if let Some(contextual) = contextual {
                return Some(contextual.to_string());
            }
        }

        let mut current = alias.to_string();
        if self.is_missing_c_phonemes {
            let mut by_length: Vec<&(&str, &str)> = MISSING_C_PHONEMES.iter().collect();
            by_length.sort_by_key(|(c, _)| Reverse(c.len()));
            for (c, fallback) in by_length {
                if !suppressed.contains(*c) {
                    current = current.replace(c, fallback);
                }
            }
        }
        (current != alias).then_some(current)
    }

    fn get_transition_multiplier(&self, alias: &str) -> f64 {
        let base_multiplier = self.state.phoneme_overrides.get(alias).copied().unwrap_or(1.0);
        if self.is_ending_alias(alias) {
            return 1.0;
        }
        if base_multiplier != 1.0 {
            return base_multiplier;
        }

        let mut overrides: Vec<(&String, &f64)> = self.state.phoneme_overrides.iter().collect();
        overrides.sort_by_key(|(symbol, _)| Reverse(symbol.chars().count()));
        if let Some((_, value)) = overrides.into_iter().find(|(symbol, _)| contains_standalone_symbol(alias, symbol)) {
            return base_multiplier * value;
        }

        let base = self.base();
        let defaults: [(&[String], f64); 8] = [
            (&base.fricative, 1.8),
            (&base.aspirate, 1.2),
            (&base.semivowel, 1.2),
            (&base.liquid, 1.2),
            (&base.nasal, 1.3),
            (&base.stop, 1.3),
            (&base.tap, 0.5),
            (&base.affricate, 1.3),
        ];
        defaults
            .iter()
            .find(|(group, _)| group.iter().any(|c| !c.is_empty() && alias.ends_with(c.as_str())))
            .map_or(1.0, |(_, multiplier)| *multiplier)
    }
}

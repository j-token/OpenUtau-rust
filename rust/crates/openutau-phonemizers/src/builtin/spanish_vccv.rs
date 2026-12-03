//! `SpanishVCCVPhonemizer` (Lotte V): the nJokis method, with consonant substitutes such as seseo
//! applied through alias validation.

use std::collections::HashSet;

use openutau_core::api::{Note, PhonemeAttributes};

use super::syllable_helpers::{joined, replacement_map, split_list};
use crate::base::syllable_based::{
    default_get_symbols, Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState,
};
use crate::data;
use crate::g2p::{spanish_g2p, G2pRef};

const FALLBACK_RULES: [(&str, &str); 21] = [
    ("I", "y"), ("U", "w"), ("BB", "B"), ("DD", "D"), ("ff", "f"), ("GG", "G"), ("ll", "l"), ("mm", "m"),
    ("nn", "n"), ("rrr", "rr"), ("ss", "s"), ("E", "e"), (" k", " t"), (" p", " t"), (" ch", " t"), ("b", "B"),
    ("d", "D"), ("g", "G"), ("z", "s"), ("jj", "sh"), ("x", "h"),
];

pub struct SpanishVccv {
    state: SyllableBasedState,
}

impl Default for SpanishVccv {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a,e,i,o,u,BB,DD,ff,GG,ll,mm,nn,rrr,ss,xx", ',');
        state.consonants = split_list("b,B,ch,d,D,E,f,g,G,h,I,jj,k,l,L,m,n,nJ,p,r,rr,s,sh,t,U,w,x,y,z", ',');
        state.dictionary_replacements = replacement_map(
            "a=a;e=e;i=i;o=o;u=u;\
             b=b;ch=ch;d=d;f=f;g=g;gn=nJ;k=k;l=l;ll=jj;m=m;n=n;p=p;r=r;rr=rr;s=s;t=t;w=w;x=x;y=y;z=z;I=I;U=U;B=B;D=D;G=G;Y=y",
            ';',
        );
        SpanishVccv { state }
    }
}

pub fn spanish_vccv_phonemizer() -> SyllableBasedPhonemizer<SpanishVccv> {
    SyllableBasedPhonemizer(SpanishVccv::default())
}

impl SpanishVccv {
    fn va(&self, alias: &str) -> String {
        self.validate_alias(alias, 0)
    }

    /// `HasOto(alias, tone) || HasOto(ValidateAlias(alias), tone)`.
    fn has(&self, alias: &str, tone: i32) -> bool {
        self.has_oto(alias, tone) || self.has_oto(&self.va(alias), tone)
    }

    fn existing_or_validated(&self, alias: &str, tone: i32) -> String {
        if self.has_oto(alias, tone) {
            alias.to_string()
        } else {
            self.va(alias)
        }
    }

    /// A cluster alias that does not collapse into the single CV after validation.
    fn is_distinct_cluster(&self, alias: &str, validated: &str, single_cv: &str, tone: i32) -> bool {
        self.has(alias, tone) && validated != single_cv && validated != self.va(single_cv)
    }

    fn add_starting_cluster(&self, phonemes: &mut Vec<Option<String>>, cc: &[String], tone: i32, longest: usize) -> isize {
        for i in (2..=longest).rev() {
            let rcc = format!("-{}", joined(cc, 0, i));
            if self.try_add_phoneme(phonemes, tone, &[rcc.clone(), self.va(&rcc)]) {
                return i as isize - 1;
            }
        }
        let spaced = format!("- {}", cc[0]);
        let joined_rc = format!("-{}", cc[0]);
        self.try_add_phoneme(phonemes, tone, &[spaced.clone(), self.va(&spaced), joined_rc.clone(), self.va(&joined_rc)]);
        0
    }
}

impl SyllableBased for SpanishVccv {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_es.txt".to_string())
    }

    fn yaml_file_name(&self) -> Option<&'static str> {
        Some("njokis_vccv.yaml")
    }

    fn yaml_template(&self) -> Option<&'static [u8]> {
        Some(data::NJOKIS_TEMPLATE)
    }

    fn yaml_version(&self) -> Option<&'static str> {
        Some("1.1")
    }

    fn get_base_g2ps(&self) -> Vec<G2pRef> {
        vec![spanish_g2p()]
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        let mut original = default_get_symbols(self, note)?;
        for symbol in &mut original {
            if let Some(replaced) = self.state.dictionary_replacements.get(symbol.as_str()) {
                *symbol = replaced.clone();
            }
        }
        Some(original)
    }

    fn process_syllable(&mut self, mut syllable: Syllable) -> Vec<Option<String>> {
        if self.state.tails.contains(&syllable.prev_v) {
            syllable.prev_v = String::new();
        }
        let tone = syllable.tone;
        let vowel_tone = syllable.vowel_tone;
        let prev_v = self.replace_phoneme(&syllable.prev_v, tone);
        let cc: Vec<String> = syllable.cc.iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let v = self.replace_phoneme(&syllable.v, vowel_tone);
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let mut last_c = cc.len() as isize - 1;
        let mut first_c: isize = 0;

        let base_phoneme: Option<String>;
        if syllable.is_starting_v() {
            let rv = format!("- {v}");
            base_phoneme = Some(if self.has_oto(&rv, vowel_tone) { rv } else { format!("-{v}") });
        } else if syllable.is_vv() {
            let vv = format!("{prev_v} {v}");
            let vv2 = self.va(&format!("{prev_v}{v}"));
            base_phoneme = if self.can_make_alias_extension(&syllable) {
                None
            } else if self.has_oto(&vv, vowel_tone) {
                Some(vv)
            } else if self.has_oto(&vv2, vowel_tone) {
                Some(vv2)
            } else {
                Some(v.clone())
            };
        } else if syllable.is_starting_cv_with_one_consonant() {
            let rcv = format!("-{}{v}", cc[0]);
            if self.has_oto(&rcv, vowel_tone) {
                base_phoneme = Some(rcv);
            } else {
                base_phoneme = Some(format!("{}{v}", cc[0]));
                if self.state.consonants.contains(&cc[0]) {
                    let rc = format!("-{}", cc[0]);
                    self.try_add_phoneme(&mut phonemes, tone, &[rc.clone(), self.va(&rc)]);
                }
            }
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            let last = &cc[cc.len() - 1];
            let rccv = format!("-{}{v}", cc.concat());
            let ccv = format!("{}{v}", cc.concat());
            let underscore_cv = format!("_{last}{v}");
            let single_cv = format!("{last}{v}");
            let valid_rccv = self.existing_or_validated(&rccv, vowel_tone);
            let valid_ccv = self.existing_or_validated(&ccv, vowel_tone);

            if self.is_distinct_cluster(&rccv, &valid_rccv, &single_cv, vowel_tone) {
                base_phoneme = Some(valid_rccv);
                first_c = cc.len() as isize - 1;
                last_c = cc.len() as isize - 1;
            } else if self.is_distinct_cluster(&ccv, &valid_ccv, &single_cv, vowel_tone) {
                base_phoneme = Some(valid_ccv);
                last_c = 0;
                first_c = self.add_starting_cluster(&mut phonemes, &cc, tone, cc.len() - 1);
            } else {
                let validated_underscore_cv = self.va(&underscore_cv);
                base_phoneme = Some(if self.has_oto(&underscore_cv, vowel_tone) {
                    underscore_cv
                } else if self.has_oto(&validated_underscore_cv, vowel_tone) {
                    validated_underscore_cv
                } else if self.has_oto(&single_cv, vowel_tone) {
                    single_cv
                } else {
                    self.va(&single_cv)
                });
                first_c = self.add_starting_cluster(&mut phonemes, &cc, tone, cc.len());
            }
        } else {
            let last = &cc[cc.len() - 1];
            let cv = format!("{last}{v}");
            let underscore_cv = format!("_{last}{v}");
            let validated_underscore_cv = self.va(&underscore_cv);
            let mut base = if self.has_oto(&underscore_cv, vowel_tone) && cc.len() >= 2 {
                underscore_cv
            } else if self.has_oto(&validated_underscore_cv, vowel_tone) && cc.len() >= 2 {
                validated_underscore_cv
            } else if self.has_oto(&cv, vowel_tone) {
                cv
            } else {
                self.va(&cv)
            };

            if cc.len() as isize - first_c > 1 {
                for i in first_c as usize..cc.len() - 1 {
                    let ccv = format!("{}{v}", joined(&cc, i, usize::MAX));
                    let rccv = format!("-{}{v}", cc.concat());
                    let single_cv = format!("{last}{v}");
                    let valid_ccv = self.existing_or_validated(&ccv, vowel_tone);
                    let valid_rccv = self.existing_or_validated(&rccv, vowel_tone);
                    if self.is_distinct_cluster(&ccv, &valid_ccv, &single_cv, vowel_tone) {
                        last_c = i as isize;
                        base = valid_ccv;
                        break;
                    } else if self.is_distinct_cluster(&rccv, &valid_rccv, &single_cv, vowel_tone) {
                        last_c = i as isize;
                        base = valid_rccv;
                        break;
                    }
                }
            }
            base_phoneme = Some(base);

            let mut i = last_c + 1;
            while i >= 0 {
                let taken = joined(&cc, 0, i as usize);
                let vcc = format!("{prev_v} {taken}");
                let vcc2 = format!("{prev_v}{taken}");
                let vc = format!("{prev_v} {}", cc[0]);
                let vc2 = format!("{prev_v}{}", cc[0]);
                if i == 0 {
                    self.try_add_phoneme(&mut phonemes, tone, &[self.va(&vcc), self.va(&vc)]);
                } else if self.has_oto(&vcc, tone) {
                    phonemes.push(Some(vcc));
                    break;
                } else if self.has_oto(&self.va(&vcc), tone) {
                    phonemes.push(Some(self.va(&vcc)));
                    break;
                } else if self.has_oto(&vcc2, tone) {
                    phonemes.push(Some(vcc2));
                    break;
                } else if self.has_oto(&self.va(&vcc2), tone) {
                    phonemes.push(Some(self.va(&vcc2)));
                    break;
                } else if self.has_oto(&vc, tone) {
                    phonemes.push(Some(vc));
                    break;
                } else if self.has_oto(&self.va(&vc), tone) {
                    phonemes.push(Some(self.va(&vc)));
                    break;
                } else if self.has_oto(&vc2, tone) && self.has_oto(&self.va(&vc2), tone) {
                    phonemes.push(Some(vc2));
                    break;
                }
                i -= 1;
            }
        }

        let mut i = first_c;
        while i < last_c {
            let iu = i as usize;
            let rccv = format!("-{}{v}", cc.concat());
            if !self.has(&rccv, vowel_tone) {
                let underscored = format!("_{}{}_", cc[iu], cc[iu + 1]);
                let spaced = format!("{} {}", cc[iu], cc[iu + 1]);
                let pair = format!("{}{}", cc[iu], cc[iu + 1]);
                let prefers_underscored = cc.len() >= 3 || iu + 3 == cc.len();
                // `None` re-validates the current candidate.
                let (mut cc1, chain): (String, Vec<Option<&String>>) = if prefers_underscored {
                    (underscored, vec![None, Some(&spaced), None, Some(&pair), None])
                } else {
                    (spaced.clone(), vec![None, Some(&pair), None, None])
                };
                for step in chain {
                    if !self.has_oto(&cc1, tone) {
                        cc1 = match step {
                            Some(alias) => alias.clone(),
                            None => self.va(&cc1),
                        };
                    }
                }
                self.try_add_phoneme(&mut phonemes, tone, &[cc1]);
            }
            i += 1;
        }

        phonemes.push(base_phoneme);
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let tone = ending.tone;
        let cc: Vec<String> = ending.cc.iter().map(|c| self.replace_phoneme(c, tone)).collect();
        let v = self.replace_phoneme(&ending.prev_v, tone);
        let t = if ending.has_tail() { self.replace_phoneme(&ending.tail, tone) } else { "-".to_string() };
        let mut phonemes: Vec<Option<String>> = Vec::new();

        if ending.is_ending_v() {
            let vt = format!("{v}{t}");
            self.try_add_phoneme(&mut phonemes, tone, &[vt.clone(), self.va(&vt)]);
        } else if ending.is_ending_vc_with_one_consonant() {
            let vcr = format!("{v}{}{t}", cc[0]);
            if self.has_oto(&vcr, tone) {
                phonemes.push(Some(vcr));
            } else {
                phonemes.push(Some(format!("{v} {}", cc[0])));
                let ct = format!("{}{t}", cc[0]);
                self.try_add_phoneme(&mut phonemes, tone, &[ct.clone(), self.va(&ct)]);
            }
        } else {
            let vcc1 = format!("{v} {}", cc.concat());
            let vcc2 = format!("{v}{}", cc.join(" "));
            let vc1 = format!("{v}{}", cc[0]);
            let vc2 = format!("{v} {}", cc[0]);
            // Each C# branch tests the validated form of the previous candidate again.
            let candidates = [vcc1, vcc2, vc1, vc2];
            let mut previous_validated_missing = true;
            for candidate in &candidates {
                let validated = self.va(candidate);
                if previous_validated_missing && self.has_oto(candidate, tone) {
                    phonemes.push(Some(candidate.clone()));
                    break;
                }
                if !self.has_oto(candidate, tone) && self.has_oto(&validated, tone) {
                    phonemes.push(Some(validated));
                    break;
                }
                previous_validated_missing = !self.has_oto(&validated, tone);
            }
            let last_t = format!("{}{t}", cc[cc.len() - 1]);
            for pair in cc.windows(2) {
                let mut cc1 = format!("{} {}", pair[0], pair[1]);
                if !self.has_oto(&cc1, tone) {
                    cc1 = self.va(&cc1);
                }
                if !self.has_oto(&cc1, tone) {
                    cc1 = format!("{}{}", pair[0], pair[1]);
                }
                if !self.has_oto(&cc1, tone) {
                    cc1 = self.va(&cc1);
                }
                self.try_add_phoneme(&mut phonemes, tone, &[cc1.clone(), self.va(&cc1)]);
                self.try_add_phoneme(&mut phonemes, tone, &[last_t.clone(), self.va(&last_t)]);
            }
        }
        phonemes
    }

    fn get_hardcoded_fallback(&self, alias: &str, tone: i32, suppressed: &HashSet<String>) -> Option<String> {
        let mut candidate = alias.to_string();
        let mut rules = FALLBACK_RULES.to_vec();
        rules.sort_by_key(|(from, _)| std::cmp::Reverse(from.chars().count()));
        for (from, to) in rules {
            if !suppressed.contains(from.trim()) {
                candidate = candidate.replace(from, to);
            }
        }
        if !suppressed.contains("h") {
            candidate = candidate.replace('h', "x");
        }
        candidate = candidate.replace("xx", "x");
        if !suppressed.contains("jj") {
            candidate = candidate.replace("jj", "L");
        }
        (candidate != alias && self.has_oto(&candidate, tone)).then_some(candidate)
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

//! `EnXSampaPhonemizer`: English for X-SAMPA voicebanks (Delta style and others).

use std::collections::{HashMap, HashSet};

use openutau_core::api::{Note, PhonemeAttributes};

use crate::base::syllable_based::{
    default_get_symbols, default_validate_alias, Ending, Syllable, SyllableBased, SyllableBasedPhonemizer,
    SyllableBasedState,
};
use crate::data;
use crate::g2p::{arpabet_g2p, G2pRef};

fn pairs(table: &str, entry_separator: char) -> Vec<(String, String)> {
    table
        .split(entry_separator)
        .filter_map(|entry| {
            let parts: Vec<&str> = entry.split('=').collect();
            (parts.len() == 2 && parts[0] != parts[1]).then(|| (parts[0].to_string(), parts[1].to_string()))
        })
        .collect()
}

fn strings(list: &str) -> Vec<String> {
    list.split(',').map(String::from).collect()
}

fn join(items: &[String]) -> String {
    items.concat()
}

const DIPHTHONGS: [&str; 15] = ["aI", "eI", "OI", "aU", "oU", "VI", "VU", "@U", "ai", "ei", "Oi", "au", "ou", "Ou", "@u"];
const VV_EXCEPTIONS: [(&str, &str); 15] = [
    ("aI", "j"), ("eI", "j"), ("OI", "j"), ("aU", "w"), ("oU", "w"), ("VI", "j"), ("VU", "w"), ("@U", "w"),
    ("ai", "j"), ("Oi", "j"), ("au", "w"), ("ou", "w"), ("Ou", "w"), ("@u", "w"), ("3", "r"),
];

/// Alias spellings of voicebank families, applied by `get_hardcoded_fallback` once detected.
struct Dialects {
    voca_sampa: Vec<(String, String)>,
    simple_delta: Vec<(String, String)>,
    canadian_raising: Vec<(String, String)>,
    mini_delta: Vec<(String, String)>,
    en_plus_ja: Vec<(String, String)>,
    true_xsampa: Vec<(String, String)>,
    salem_list: Vec<(String, String)>,
    velar_nasal_fallback: Vec<(String, String)>,
    teto_exception: Vec<(String, String)>,
    dark_l_vowel: Vec<(String, String)>,
}

impl Dialects {
    fn new() -> Self {
        Dialects {
            voca_sampa: pairs(
                "A=Q;E=e;i=i:;u=u:;O=O:;3=@r;oU=@U;Ar=Q@;Qr=Q@;Er=e@;er=e@;Ir=I@;ir=I@;i:r=I@;Or=O@;O:r=O@;Ur=U@;ur=U@;u:r=U@",
                ';',
            ),
            simple_delta: pairs("E=e;V=@;o=O", ';'),
            canadian_raising: pairs("VI=aI;VU=aU", ';'),
            mini_delta: pairs("I=i;U=u", ';'),
            en_plus_ja: pairs("j=y;dZ=j;r=r\\;tS=ch", ';'),
            true_xsampa: pairs("r=r\\;3=@`", ';'),
            salem_list: pairs("3=@r;Ar=ar;aIr=ar;aUr=ar;Or=or;aIl=al", ';'),
            velar_nasal_fallback: pairs("N g=n g;N k=n k", ';'),
            teto_exception: pairs("V=@", ';'),
            // The C# table separates entries with ',' but splits on ';', so it never matches anything.
            dark_l_vowel: pairs("@l=@5,ul=u5,Ol=O5,Al=A5,El=E5,Il=I5,il=i5,", ';'),
        }
    }
}

#[derive(Default)]
struct DetectedDialects {
    voca_sampa: bool,
    simple_delta: bool,
    missing_canadian_raising: bool,
    mini_delta: bool,
    en_plus_ja: bool,
    true_xsampa: bool,
    salem_list: bool,
    velar_nasal_fallback: bool,
    teto_exception: bool,
    dark_l_vowel: bool,
}

pub struct EnXSampa {
    state: SyllableBasedState,
    dialects: Dialects,
    detected: DetectedDialects,
    vv_exceptions: HashMap<&'static str, &'static str>,
    delta5_vv_exceptions: HashMap<&'static str, &'static str>,
}

impl Default for EnXSampa {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = strings(
            "a,A,@,{,V,O,aU,aI,E,3,eI,I,i,oU,OI,U,u,Q,Ol,Ql,aUn,e@,eN,IN,e,o,Ar,Qr,Er,Ir,Or,Ur,ir,ur,aIr,aUr,A@,Q@,E@,I@,\
             O@,U@,i@,u@,aI@,aU@,@r,@l,@m,@n,@N,1,e@m,e@n,y,I\\,M,U\\,Y,@\\,@`,3`,A`,Q`,E`,I`,O`,U`,i`,u`,aI`,aU`,},2,3\\,\
             6,7,8,9,&,{~,I~,aU~,VI,VU,@U,ai,ei,Oi,au,ou,Ou,@u,i:,u:,O:,e@0,E~,e~,3r,ar,or,{l,Al,al,El,Il,il,ol,ul,Ul,oUl,\
             @5,u5,O5,A5,E5,I5,i5,mm,nn,ll,NN",
        );
        state.consonants = strings("b,tS,d,D,4,f,g,h,dZ,k,l,m,n,N,p,r,s,S,t,T,v,w,W,j,z,Z,t_},・,_");
        state.dictionary_replacements = pairs(
            "aa=A;ae={;ah=V;ao=O;aw=aU;ax=@;ay=aI;b=b;ch=tS;d=d;dh=D;dx=4;eh=E;el=@l;em=@m;en=@n;eng=@N;er=3;ey=eI;\
             f=f;g=g;hh=h;ih=I;iy=i;jh=dZ;k=k;l=l;m=m;n=n;ng=N;ow=oU;oy=OI;p=p;q=・;r=r;s=s;sh=S;t=t;th=T;uh=U;uw=u;\
             v=v;w=w;y=j;z=z;zh=Z",
            ';',
        )
        .into_iter()
        .collect();
        let delta5_vv_exceptions = HashMap::from([
            ("aI", "I"), ("eI", "I"), ("OI", "I"), ("aU", "U"), ("oU", "U"), ("VI", "I"), ("VU", "U"), ("@U", "U"),
            ("ai", "i"), ("Oi", "i"), ("au", "u"), ("ou", "u"), ("Ou", "u"), ("@u", "u"), ("3", "r"),
        ]);
        EnXSampa {
            state,
            dialects: Dialects::new(),
            detected: DetectedDialects::default(),
            vv_exceptions: VV_EXCEPTIONS.into_iter().collect(),
            delta5_vv_exceptions,
        }
    }
}

pub fn en_xsampa_phonemizer() -> SyllableBasedPhonemizer<EnXSampa> {
    SyllableBasedPhonemizer(EnXSampa::default())
}

/// `Regex.IsMatch(alias, (?<![a-zA-Z])symbol(?![a-zA-Z]))`.
fn contains_standalone(alias: &str, symbol: &str) -> bool {
    (0..=alias.len()).filter(|&start| alias.is_char_boundary(start)).any(|start| {
        alias[start..].starts_with(symbol)
            && !alias[..start].chars().next_back().is_some_and(|c| c.is_ascii_alphabetic())
            && !alias[start + symbol.len()..].chars().next().is_some_and(|c| c.is_ascii_alphabetic())
    })
}

impl EnXSampa {
    /// `HasOto(alias, tone) || HasOto(ValidateAlias(alias), tone)`.
    fn has(&self, alias: &str, tone: i32) -> bool {
        self.has_oto(alias, tone) || self.has_oto(&self.validate_alias(alias, 0), tone)
    }

    fn va(&self, alias: &str) -> String {
        self.validate_alias(alias, 0)
    }

    fn try_add(&self, phonemes: &mut Vec<Option<String>>, tone: i32, targets: &[String]) -> bool {
        self.try_add_phoneme(phonemes, tone, targets)
    }

    fn detect_dialects(&mut self, prev_v: &str, tone: i32, vowel_tone: i32) {
        let h = |alias: &str, tone: i32| self.has_oto(alias, tone);
        let detected = DetectedDialects {
            voca_sampa: h("- i:", tone) || h("i:", tone) || (!h("- 3", tone) && !h("3", tone)),
            missing_canadian_raising: !h("- VI", tone) || h("VI", tone) || (!h("- VU", tone) && !h("VU", tone)),
            simple_delta: !h("- V", vowel_tone) && !h("V", vowel_tone),
            teto_exception: !h("- bV", vowel_tone) && !h("bV", vowel_tone),
            mini_delta: (!h("- I", vowel_tone) && !h("I", vowel_tone)) || (!h("- U", vowel_tone) && !h("U", vowel_tone)),
            en_plus_ja: h("あ", vowel_tone) || h("- あ", vowel_tone),
            true_xsampa: h(&format!("{prev_v} r\\"), tone),
            salem_list: !h("- 3", tone) && !h("3", tone) && !h("- @`", tone) && !h("@`", tone),
            velar_nasal_fallback: (!h("N g", tone) || !h("N g-", tone)) && (!h("N k", tone) || !h("N k-", tone)),
            dark_l_vowel: ["@5", "u5", "O5", "A5", "E5", "I5", "i5"]
                .iter()
                .any(|v| h(v, vowel_tone) || h(&format!("- {v}"), vowel_tone)),
        };

        // The C# flags are only ever switched on.
        let flags = &mut self.detected;
        flags.voca_sampa |= detected.voca_sampa;
        flags.missing_canadian_raising |= detected.missing_canadian_raising;
        flags.simple_delta |= detected.simple_delta;
        flags.teto_exception |= detected.teto_exception;
        flags.mini_delta |= detected.mini_delta;
        flags.en_plus_ja |= detected.en_plus_ja;
        flags.true_xsampa |= detected.true_xsampa;
        flags.salem_list |= detected.salem_list;
        flags.velar_nasal_fallback |= detected.velar_nasal_fallback;
        flags.dark_l_vowel |= detected.dark_l_vowel;
    }

    /// The VV fallbacks through a glide: `[V1 C] [CV2]`, or `[V1 -] [- V2]` when nothing fits.
    fn vv_through_tail(&self, phonemes: &mut Vec<Option<String>>, prev_v: &str, tail: &str, v: &str, syllable: &Syllable) -> String {
        let vc_space = format!("{prev_v} {tail}");
        let vc_no_space = format!("{prev_v}{tail}");
        let cv = format!("{tail}{v}");
        let cv_space = format!("{tail} {v}");
        self.try_add(phonemes, syllable.tone, &[vc_space.clone(), self.va(&vc_space), vc_no_space.clone(), self.va(&vc_no_space)]);
        if self.has(&cv, syllable.vowel_tone) {
            cv
        } else if self.has(&cv_space, syllable.vowel_tone) {
            cv_space
        } else if self.has(v, syllable.vowel_tone) {
            v.to_string()
        } else {
            phonemes.push(Some(format!("{prev_v} -")));
            self.va(&format!("- {v}"))
        }
    }

    fn process_vv(&self, phonemes: &mut Vec<Option<String>>, prev_v: &str, v: &str, syllable: &Syllable) -> String {
        let spaced = format!("{prev_v} {v}");
        let joined = format!("{prev_v}{v}");
        if self.has(&spaced, syllable.vowel_tone) {
            return spaced;
        }
        if self.has(&joined, syllable.vowel_tone) {
            return joined;
        }
        if let Some(tail) = self.vv_exceptions.get(prev_v) {
            return self.vv_through_tail(phonemes, prev_v, tail, v, syllable);
        }
        if let Some(tail) = self.delta5_vv_exceptions.get(prev_v) {
            return self.vv_through_tail(phonemes, prev_v, tail, v, syllable);
        }
        let base = &self.state;
        if base.diphthong_splits.contains_key(prev_v) || base.diphthong_tails.contains_key(prev_v) {
            let cv = match base.diphthong_splits.get(prev_v) {
                Some(split) => {
                    let vc = split[0].replace("{v}", v);
                    self.try_add(phonemes, syllable.tone, &[vc.clone(), self.va(&vc)]);
                    split[1].replace("{v}", v)
                }
                None => {
                    let tail = &base.diphthong_tails[prev_v];
                    let vc_space = format!("{prev_v} {tail}");
                    let vc_no_space = format!("{prev_v}{tail}");
                    self.try_add(
                        phonemes,
                        syllable.tone,
                        &[vc_space.clone(), self.va(&vc_space), vc_no_space.clone(), self.va(&vc_no_space)],
                    );
                    format!("{tail}{v}")
                }
            };
            if self.has(&cv, syllable.vowel_tone) {
                return cv;
            }
            // C# indexes diphthongTails here even when only a split override exists, which throws.
            let tail = base.diphthong_tails.get(prev_v).cloned().unwrap_or_default();
            return format!("{tail} {v}");
        }
        if self.has(v, syllable.vowel_tone) {
            return v.to_string();
        }
        phonemes.push(Some(format!("{prev_v} -")));
        self.va(&format!("- {v}"))
    }
}

impl SyllableBased for EnXSampa {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some(String::new())
    }

    fn yaml_file_name(&self) -> Option<&'static str> {
        Some("en-xsampa.yaml")
    }

    fn yaml_template(&self) -> Option<&'static [u8]> {
        Some(data::EN_XSAMPA_TEMPLATE)
    }

    fn get_base_g2ps(&self) -> Vec<G2pRef> {
        vec![arpabet_g2p()]
    }

    fn no_gap(&self) -> bool {
        true
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        let mut original = default_get_symbols(self, note)?;
        for symbol in &mut original {
            if let Some(replaced) = self.state.dictionary_replacements.get(symbol.as_str()) {
                *symbol = replaced.clone();
            }
        }
        let all_diphthongs: HashSet<&str> =
            DIPHTHONGS.iter().copied().chain(self.state.diphthong_tails.keys().map(String::as_str)).collect();
        let tone = note.tone;
        let mut processed = Vec::new();
        for s in &original {
            let missing_b_form = !self.has_oto(&format!("b{s}"), tone) && !self.has_oto(&self.va(&format!("b{s}")), tone);
            let missing_standalone = !self.has_oto(&format!("- {s}"), tone)
                && !self.has_oto(s, tone)
                && !self.has_oto(&self.va(&format!("- {s}")), tone)
                && !self.has_oto(&self.va(s), tone);
            let is_affricate = s == "dZ" || s == "tS";
            let mut chars = s.chars();
            if all_diphthongs.contains(s.as_str()) && (missing_b_form || missing_standalone) {
                let first = chars.next().map(String::from).unwrap_or_default();
                let second = chars.next().map(String::from).unwrap_or_default();
                processed.push(first);
                processed.push(format!("{second}^"));
            } else if is_affricate
                && !self.has_oto(&format!("{s}A"), tone)
                && !self.has_oto(&format!("{s} A"), tone)
                && !self.has_oto(&format!("{s}Q"), tone)
                && !self.has_oto(&format!("{s} Q"), tone)
            {
                processed.extend(chars.map(String::from));
            } else {
                processed.push(s.clone());
            }
        }
        Some(processed)
    }

    fn process_syllable(&mut self, mut syllable: Syllable) -> Vec<Option<String>> {
        if self.state.tails.contains(&syllable.prev_v) {
            syllable.prev_v = String::new();
        }
        let prev_v = self.replace_phoneme(&syllable.prev_v, syllable.tone);
        let cc: Vec<String> = syllable.cc.iter().map(|c| self.replace_phoneme(c, syllable.tone)).collect();
        let v = self.replace_phoneme(&syllable.v, syllable.vowel_tone);
        let current_word_cc: Vec<String> =
            syllable.current_word_cc().iter().map(|c| self.replace_phoneme(c, syllable.tone)).collect();
        let previous_word_cc: Vec<String> =
            syllable.previous_word_cc().iter().map(|c| self.replace_phoneme(c, syllable.tone)).collect();
        let prev_word_consonants_count = syllable.prev_word_consonants_count;
        let tone = syllable.tone;
        let vowel_tone = syllable.vowel_tone;
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let mut last_c = cc.len() as isize - 1;
        let mut first_c: isize = 0;

        self.detect_dialects(&prev_v, tone, vowel_tone);

        let last_cc = cc.last().cloned().unwrap_or_default();
        let mut base_phoneme: Option<String>;
        if syllable.is_starting_v() {
            let rv = format!("- {v}");
            base_phoneme = Some(if self.has(&rv, vowel_tone) { rv } else { v.clone() });
        } else if syllable.is_vv() {
            base_phoneme = if self.can_make_alias_extension(&syllable) {
                None
            } else {
                Some(self.process_vv(&mut phonemes, &prev_v, &v, &syllable))
            };
        } else if syllable.is_starting_cv_with_one_consonant() {
            let rcv = format!("- {}{v}", cc[0]);
            let crv = format!("{} {v}", cc[0]);
            let rc = format!("- {}", cc[0]);
            if self.has(&rcv, vowel_tone) {
                base_phoneme = Some(rcv);
            } else {
                base_phoneme = Some(if self.has(&crv, vowel_tone) { crv } else { format!("{}{v}", cc[0]) });
                self.try_add(&mut phonemes, tone, &[rc.clone(), self.va(&rc)]);
            }
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            let rccv = format!("- {}{v}", join(&cc));
            let crv = format!("{last_cc} {v}");
            let ucv = format!("_{last_cc}{v}");
            if self.has(&rccv, vowel_tone) {
                base_phoneme = Some(rccv);
                last_c = 0;
            } else {
                base_phoneme = Some(if self.has(&ucv, vowel_tone) {
                    ucv.clone()
                } else if self.has(&crv, vowel_tone) {
                    crv.clone()
                } else {
                    format!("{last_cc}{v}")
                });
                for i in (2..=cc.len()).rev() {
                    let rcc = format!("- {}", join(&cc[..i]));
                    if self.try_add(&mut phonemes, tone, &[rcc.clone(), self.va(&rcc)]) {
                        first_c = i as isize - 1;
                        break;
                    }
                }
                if phonemes.is_empty() {
                    let rc = format!("- {}", cc[0]);
                    self.try_add(&mut phonemes, tone, &[rc.clone(), self.va(&rc)]);
                }
                if first_c < cc.len() as isize - 1 {
                    let i = first_c as usize;
                    let ccv = format!("{}{v}", join(&cc[i..]));
                    if self.has(&ccv, vowel_tone) {
                        base_phoneme = Some(ccv);
                        last_c = i as isize;
                    } else if self.has(&ucv, vowel_tone) {
                        base_phoneme = Some(ucv);
                    } else if self.has(&crv, vowel_tone) {
                        base_phoneme = Some(crv);
                    } else {
                        base_phoneme = Some(format!("{last_cc}{v}"));
                    }
                }
            }
        } else {
            let vcv = format!("{prev_v} {}{v}", cc[0]);
            let vcv_end = format!("{prev_v}{} {v}", cc[0]);
            let vccv = format!("{prev_v} {}{v}", join(&cc));
            let crv = format!("{last_cc} {v}");
            let one_consonant = syllable.is_vcv_with_one_consonant();
            if one_consonant && self.has(&vcv, vowel_tone) && prev_word_consonants_count == 0 && current_word_cc.len() == 1 {
                base_phoneme = Some(vcv);
            } else if one_consonant
                && prev_word_consonants_count == 1
                && current_word_cc.is_empty()
                && self.has(&vcv_end, vowel_tone)
            {
                base_phoneme = Some(vcv_end);
            } else if one_consonant && !self.has(&vcv_end, vowel_tone) && self.has(&vcv, vowel_tone) {
                base_phoneme = Some(vcv);
            } else if syllable.is_vcv_with_more_than_one_consonant()
                && self.has(&vccv, vowel_tone)
                && prev_word_consonants_count == 0
            {
                base_phoneme = Some(vccv);
                last_c = 0;
            } else {
                let cv = format!("{last_cc}{v}");
                base_phoneme = Some(if !self.has(&cv, vowel_tone) && self.has(&crv, vowel_tone) { crv } else { cv });
                if cc.len() as isize - first_c > 1 && current_word_cc.len() >= 2 && first_c < cc.len() as isize {
                    let ccv = format!("{}{v}", join(&cc));
                    let rccv = format!("- {}{v}", join(&cc));
                    let ucv = format!("_{last_cc}{v}");
                    if self.has(&ccv, vowel_tone) {
                        last_c = 0;
                        base_phoneme = Some(ccv);
                    } else if self.has(&rccv, vowel_tone) {
                        last_c = 0;
                        base_phoneme = Some(rccv);
                    } else if self.has(&ucv, vowel_tone) {
                        base_phoneme = Some(ucv);
                    }
                }
                let take2 = join(&cc[..cc.len().min(2)]);
                let vr = format!("{prev_v} -");
                let vcc = format!("{prev_v} {take2}");
                let vcc2 = format!("{prev_v}{}", cc[..cc.len().min(2)].join(" "));
                let vc = format!("{prev_v} {}", cc[0]);
                let mut i = last_c + 1;
                while i >= 0 {
                    if i == 0 {
                        if self.has(&vr, tone) {
                            phonemes.push(Some(vr.clone()));
                        }
                    } else if self.has(&vcc, tone) && !self.state.affricate.contains(&take2) {
                        phonemes.push(Some(vcc));
                        first_c = 1;
                        break;
                    } else if self.has(&vcc2, tone) {
                        phonemes.push(Some(vcc2));
                        first_c = 1;
                        break;
                    } else if self.has(&vc, tone) {
                        phonemes.push(Some(vc));
                        break;
                    }
                    i -= 1;
                }
            }
        }

        let liquid_or_semivowel = |this: &Self, c: &str| {
            let validated = this.va(c);
            let base = &this.state;
            base.liquid.iter().any(|l| l == c || *l == validated) || base.semivowel.iter().any(|s| s == c || *s == validated)
        };
        let mut i = first_c;
        while i < last_c {
            let iu = i as usize;
            let skip_i = join(&cc[iu..]);
            let ccv = format!("{}{v}", join(&cc[iu + 1..]));
            let rccv = format!("- {}{v}", join(&cc[iu + 1..]));
            let ucv = format!("_{last_cc}{v}");
            let crv = format!("{last_cc} {v}");
            let cv = format!("{last_cc}{v}");
            let spaced_pair = format!("{} {}", cc[iu], cc[iu + 1]);
            let mut cc1 = spaced_pair.clone();
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1);
            }
            if current_word_cc.len() >= 2 && !previous_word_cc.contains(&cc1) {
                cc1 = skip_i.clone();
            }
            if current_word_cc.len() >= 2 && liquid_or_semivowel(self, &last_cc) {
                self.glides(&cc1);
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1);
            }
            if !self.has_oto(&cc1, tone) && current_word_cc.len() >= 2 && current_word_cc.contains(&cc1) {
                cc1 = format!("{}{}", cc[iu], cc[iu + 1]);
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1);
            }
            if !self.has_oto(&cc1, tone) || previous_word_cc.contains(&cc1) {
                cc1 = spaced_pair.clone();
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1);
            }
            if self.has(&ucv, vowel_tone) && !cc1.contains(spaced_pair.as_str()) {
                base_phoneme = Some(ucv.clone());
            }
            if i + 1 < last_c {
                let next_pair = format!("{} {}", cc[iu + 1], cc[iu + 2]);
                let mut cc2 = next_pair.clone();
                if !self.has_oto(&cc2, tone) {
                    cc2 = self.va(&cc2);
                }
                if current_word_cc.len() >= 2 && !previous_word_cc.contains(&cc2) {
                    cc2 = skip_i.clone();
                }
                if !self.has_oto(&cc2, tone) {
                    cc2 = self.va(&cc2);
                }
                if current_word_cc.len() >= 2 && liquid_or_semivowel(self, &cc[iu + 1]) {
                    self.glides(&cc1);
                }
                if !self.has_oto(&cc2, tone) && current_word_cc.len() >= 2 && current_word_cc.contains(&cc2) {
                    cc2 = format!("{}{}", cc[iu + 1], cc[iu + 2]);
                }
                if !self.has_oto(&cc2, tone) {
                    cc2 = self.va(&cc2);
                }
                if !self.has_oto(&cc2, tone) || previous_word_cc.contains(&cc2) {
                    cc2 = next_pair.clone();
                }
                if !self.has_oto(&cc2, tone) {
                    cc2 = self.va(&cc2);
                }
                let rest_after_i = join(&cc[iu + 1..]);
                let rest_is_own_cluster = current_word_cc.len() >= 2 && !previous_word_cc.contains(&rest_after_i);
                if self.has(&ccv, vowel_tone) && rest_is_own_cluster {
                    last_c = i;
                    base_phoneme = Some(ccv);
                } else if self.has(&rccv, vowel_tone) && rest_is_own_cluster {
                    last_c = i;
                    base_phoneme = Some(rccv);
                } else if self.has(&ucv, vowel_tone)
                    && self.has_oto(&cc2, vowel_tone)
                    && !cc2.contains(next_pair.as_str())
                    && current_word_cc.len() >= 2
                {
                    base_phoneme = Some(ucv);
                } else if self.has(&crv, vowel_tone) {
                    base_phoneme = Some(crv);
                } else {
                    base_phoneme = Some(cv);
                }
                if self.has_oto(&cc1, tone) && self.has_oto(&cc2, tone) && !cc1.contains(skip_i.as_str()) {
                    phonemes.push(Some(cc1));
                } else if self.try_add(&mut phonemes, tone, &[cc1.clone()]) {
                    if cc1.contains(skip_i.as_str()) {
                        i += 1;
                    }
                } else if (previous_word_cc.contains(&cc1) == current_word_cc.contains(&cc1))
                    && !self.state.affricate.contains(&cc1)
                {
                    // C# reassigns cc1 here without using it.
                } else {
                    let validated = self.va(&cc[iu]);
                    self.try_add(&mut phonemes, tone, &[cc1, cc[iu].clone(), validated]);
                }
            } else {
                let validated = self.va(&cc[iu]);
                self.try_add(&mut phonemes, tone, &[cc1, cc[iu].clone(), validated]);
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
        let vr = format!("{v} {t}");
        let last_c = cc.len() as isize - 1;
        let mut first_c: isize = 0;
        let is_affricate = |this: &Self, c: &str| this.state.affricate.iter().any(|a| a == c);

        if ending.is_ending_v() {
            self.try_add(&mut phonemes, tone, &[vr.clone(), self.va(&vr)]);
            return phonemes;
        }
        if ending.is_ending_vc_with_one_consonant() {
            let c = &cc[0];
            let vc = format!("{v} {c}");
            let vcr = format!("{v} {c}{t}");
            let vcr2 = format!("{v}{c} {t}");
            if self.has(&vcr, tone) {
                phonemes.push(Some(vcr));
            } else if self.has(&vcr2, tone) {
                phonemes.push(Some(vcr2));
            } else {
                phonemes.push(Some(vc));
                let ct = format!("{c} {t}");
                if is_affricate(self, c) {
                    self.try_add(&mut phonemes, tone, &[ct, c.clone()]);
                } else {
                    let validated = self.va(&ct);
                    self.try_add(&mut phonemes, tone, &[ct, validated]);
                }
            }
            return phonemes;
        }

        let last = cc[cc.len() - 1].clone();
        let take2 = &cc[..2];
        let vcc = format!("{v} {}{t}", join(take2));
        let vcc2 = format!("{v}{}{t}", take2.join(" "));
        let vcc3 = format!("{v}{}", take2.join(" "));
        let vcc4 = format!("{v} {}", join(take2));
        let vc = format!("{v} {}", cc[0]);
        let add_last_tail = |this: &Self, phonemes: &mut Vec<Option<String>>| {
            let lt = format!("{last} {t}");
            let mut targets = vec![lt.clone(), this.va(&lt)];
            if is_affricate(this, &last) {
                targets.push(last.clone());
                targets.push(this.va(&last));
            }
            this.try_add(phonemes, tone, &targets);
        };
        let mut i = last_c;
        while i >= 0 {
            if i == 0 {
                if self.has(&vr, tone) {
                    phonemes.push(Some(vr.clone()));
                }
            } else if self.has(&vcc, tone) && last_c == 1 {
                phonemes.push(Some(vcc));
                first_c = 1;
                break;
            } else if self.has(&vcc2, tone) && last_c == 1 {
                phonemes.push(Some(vcc2));
                first_c = 1;
                break;
            } else if self.has(&vcc3, tone) {
                phonemes.push(Some(vcc3.clone()));
                if vcc3.ends_with(last.as_str()) && last_c == 1 {
                    add_last_tail(self, &mut phonemes);
                }
                first_c = 1;
                break;
            } else if self.has(&vcc4, tone) {
                phonemes.push(Some(vcc4.clone()));
                if vcc4.ends_with(last.as_str()) && last_c == 1 {
                    add_last_tail(self, &mut phonemes);
                }
                first_c = 1;
                break;
            } else {
                phonemes.push(Some(vc));
                break;
            }
            i -= 1;
        }

        let mut i = first_c;
        while i < last_c {
            let iu = i as usize;
            let (c1, c2) = (&cc[iu], &cc[iu + 1]);
            let with_validated = |this: &Self, a: String, b: String| -> Vec<String> {
                vec![a.clone(), this.va(&a), b.clone(), this.va(&b)]
            };
            let mut cc1 = format!("{c1} {c2}");
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1);
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = format!("{c1}{c2}");
            }
            if !self.has_oto(&cc1, tone) {
                cc1 = self.va(&cc1);
            }
            if iu + 2 < cc.len() {
                let c3 = &cc[iu + 2];
                let mut cc2 = format!("{c2} {c3}");
                if !self.has_oto(&cc2, tone) {
                    cc2 = self.va(&cc2);
                }
                if !self.has_oto(&cc2, tone) {
                    cc2 = format!("{c2}{c3}");
                }
                if !self.has_oto(&cc2, tone) {
                    cc2 = self.va(&cc2);
                }
                let c1_c2c3t = format!("{c1} {c2}{c3}{t}");
                let c2_c3t = format!("{c2} {c3}{t}");
                let c2c3_ending = self.has_oto(&cc2, tone) || self.has_oto(&c2_c3t, tone) || self.has_oto(&self.va(&c2_c3t), tone);
                if self.try_add(&mut phonemes, tone, &[c1_c2c3t.clone(), self.va(&c1_c2c3t)]) {
                    i += 1;
                } else if self.has_oto(&cc1, tone) && c2c3_ending {
                    phonemes.push(Some(cc1));
                } else if self.has_oto(c1, tone) || (self.has_oto(&self.va(c1), tone) && c2c3_ending) {
                    phonemes.push(Some(c1.clone()));
                } else if self.try_add(&mut phonemes, tone, &[c2_c3t.clone(), self.va(&c2_c3t)]) {
                    i += 1;
                } else if self.try_add(&mut phonemes, tone, &[format!("{c2}{c3}"), self.va(&format!("{c2}{c3}"))]) {
                    i += 1;
                } else if self.try_add(&mut phonemes, tone, &[cc1.clone(), self.va(&cc1)]) {
                    i += 1;
                } else {
                    self.try_add(&mut phonemes, tone, &with_validated(self, c1.clone(), format!("{c1} {t}")));
                    self.try_add(&mut phonemes, tone, &with_validated(self, c2.clone(), format!("{c2} {t}")));
                    i += 1;
                }
            } else {
                let c1_c2t = format!("{c1} {c2}{t}");
                let c2t = format!("{c2} {t}");
                if self.try_add(&mut phonemes, tone, &[c1_c2t.clone(), self.va(&c1_c2t)]) {
                    i += 1;
                } else if self.try_add(&mut phonemes, tone, &[cc1.clone(), self.va(&cc1)]) {
                    self.try_add(&mut phonemes, tone, &with_validated(self, c2t.clone(), c2.clone()));
                    i += 1;
                } else if self.try_add(&mut phonemes, tone, &[format!("{c1}{c2}"), self.va(&format!("{c1}{c2}"))]) {
                    self.try_add(&mut phonemes, tone, &with_validated(self, c2t.clone(), c2.clone()));
                    i += 1;
                } else {
                    self.try_add(&mut phonemes, tone, &with_validated(self, c1.clone(), format!("{c1} {t}")));
                    self.try_add(&mut phonemes, tone, &with_validated(self, c2t.clone(), c2.clone()));
                    i += 1;
                }
            }
            i += 1;
        }
        phonemes
    }

    fn validate_alias(&self, alias: &str, tone: i32) -> String {
        if self.has_oto(alias, tone) {
            return alias.to_string();
        }
        let mut alias = alias.to_string();
        let base_resolved = default_validate_alias(self, &alias, tone);
        if !base_resolved.is_empty() && base_resolved != alias {
            if self.has_oto(&base_resolved, tone) {
                return base_resolved;
            }
            alias = base_resolved;
        }
        alias.replace("U^", "U").replace("I^", "I").replace("u^", "u").replace("i^", "i")
    }

    fn get_hardcoded_fallback(&self, alias: &str, tone: i32, suppressed: &HashSet<String>) -> Option<String> {
        let mut candidate = alias.to_string();
        let mut apply = |table: &[(String, String)]| {
            let mut sorted: Vec<&(String, String)> = table.iter().collect();
            sorted.sort_by_key(|(from, _)| std::cmp::Reverse(from.chars().count()));
            for (from, to) in sorted {
                if !suppressed.contains(from) {
                    candidate = candidate.replace(from.as_str(), to);
                }
            }
        };
        let (d, f) = (&self.dialects, &self.detected);
        let tables = [
            (f.voca_sampa, &d.voca_sampa),
            (f.simple_delta, &d.simple_delta),
            (f.mini_delta, &d.mini_delta),
            (f.en_plus_ja, &d.en_plus_ja),
            (f.true_xsampa, &d.true_xsampa),
            (f.salem_list, &d.salem_list),
            (f.velar_nasal_fallback, &d.velar_nasal_fallback),
            (f.teto_exception, &d.teto_exception),
            (f.missing_canadian_raising, &d.canadian_raising),
            (f.dark_l_vowel, &d.dark_l_vowel),
        ];
        for (enabled, table) in tables {
            if enabled {
                apply(table);
            }
        }
        if !candidate.contains("@r") && !candidate.contains("3r") {
            for r in ["r ", "r\\ "] {
                for consonant in &self.state.consonants {
                    candidate = candidate.replace(&format!("{r}{consonant}"), &format!("3 {consonant}"));
                }
            }
        }
        (candidate != alias && self.has_oto(&candidate, tone)).then_some(candidate)
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        let oto_length = self.get_transition_basic_length_ms_by_oto(alias, tone, attr);
        let mut overrides: Vec<(&String, &f64)> = self.state.phoneme_overrides.iter().collect();
        overrides.sort_by_key(|(symbol, _)| std::cmp::Reverse(symbol.chars().count()));
        for (symbol, value) in overrides {
            if contains_standalone(alias, symbol) {
                return self.get_transition_basic_length_ms_by_constant() * value;
            }
        }
        oto_length
    }
}

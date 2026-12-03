//! German phonemizers by Lotte V: `GermanDiphonePhonemizer` (CMUSphinx based, Arpasing style) and
//! `GermanVCCVPhonemizer` (UTAU Felix's VCCV list).

use std::collections::{HashMap, HashSet};

use openutau_core::api::{Note, PhonemeAttributes, PhonemizerContext};
use openutau_core::ustx::SingerRef;

use super::english::load_yaml_g2ps;
use super::syllable_helpers::{joined, replacement_map, split_list};
use crate::base::phoneme_based::{parse_vowel_fallbacks, AliasStyle, PhonemeBased, PhonemeBasedPhonemizer};
use crate::base::syllable_based::{
    default_get_symbols, Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState,
};
use crate::data;
use crate::g2p::{german_g2p, G2pRef};

#[derive(Default)]
pub struct GermanDiphone;

impl PhonemeBased for GermanDiphone {
    const STYLE: AliasStyle = AliasStyle::LatinDiphone;

    fn load_g2p(&self, singer: Option<&SingerRef>, ctx: &PhonemizerContext) -> G2pRef {
        load_yaml_g2ps("german.yaml", Some(data::GERMAN_TEMPLATE), singer, ctx, german_g2p())
    }

    fn load_vowel_fallbacks(&self) -> HashMap<String, Vec<String>> {
        parse_vowel_fallbacks(
            "aa=ex;ex=aa;ah=ax,aa;ae=eh;eh=ae,ee;ee=eh;ao=ooh;ooh=ao;er=ex,ax;ih=iy;iy=ih;uh=uw;uw=uh;yy=ue;ue=yy;\
             ohh=oe;oe=ohh;ax=eh;cc=x;x=cc;dh=z;jh=ch;r=rr;th=s;w=v;zh=sh",
        )
    }
}

pub type GermanDiphonePhonemizer = PhonemeBasedPhonemizer<GermanDiphone>;

const DIPHTHONGS: [&str; 3] = ["aU", "OY", "aI"];

pub struct GermanVccv {
    state: SyllableBasedState,
}

impl Default for GermanVccv {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a,6,e,E,2,9,i,I,y,Y,u,U,o,O,@,aU,OY,aI", ',');
        state.consonants =
            split_list("-,b,C,d,f,g,h,j,k,kh,l,m,n,N,p,ph,R;,s,S,t,th,v,x,z,Z,dZ,ks,pf,st,St,tS,w", ',');
        state.dictionary_replacements = replacement_map(
            "aa=a,ae=E,ah=@,ao=O,aw=aU,ax=@,ay=aI,b=b,cc=C,ch=tS,d=d,dh=z,ee=e,eh=E,er=6,ex=6,\
             f=f,g=g,hh=h,ih=I,iy=i,jh=dZ,k=k,l=l,m=m,n=n,ng=N,oe=9,ohh=2,ooh=o,oy=OY,\
             p=p,pf=pf,q=-,r=R;,rr=R;,s=s,sh=S,t=t,th=s,ts=ts,ue=y,uh=U,uw=u,v=v,w=w,x=x,y=j,yy=Y,z=z,zh=Z",
            ',',
        );
        GermanVccv { state }
    }
}

pub fn german_vccv_phonemizer() -> SyllableBasedPhonemizer<GermanVccv> {
    SyllableBasedPhonemizer(GermanVccv::default())
}

impl GermanVccv {
    fn va(&self, alias: &str) -> String {
        self.validate_alias(alias, 0)
    }

    /// `HasOto(alias, tone) || HasOto(ValidateAlias(alias), tone)`.
    fn has(&self, alias: &str, tone: i32) -> bool {
        self.has_oto(alias, tone) || self.has_oto(&self.va(alias), tone)
    }

    /// Walks the C# fallback chain: each named alias replaces a missing candidate and is re-validated.
    fn first_existing(&self, start: String, fallbacks: &[String], tone: i32) -> String {
        let mut candidate = start;
        if !self.has_oto(&candidate, tone) {
            candidate = self.va(&candidate);
        }
        for fallback in fallbacks {
            if !self.has_oto(&candidate, tone) {
                candidate = fallback.clone();
            }
            if !self.has_oto(&candidate, tone) {
                candidate = self.va(&candidate);
            }
        }
        candidate
    }
}

impl SyllableBased for GermanVccv {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_de.txt".to_string())
    }

    fn yaml_file_name(&self) -> Option<&'static str> {
        Some("de_vccv.yaml")
    }

    fn yaml_template(&self) -> Option<&'static [u8]> {
        Some(data::DE_VCCV_TEMPLATE)
    }

    fn get_base_g2ps(&self) -> Vec<G2pRef> {
        vec![german_g2p()]
    }

    fn get_symbols(&mut self, note: &Note) -> Option<Vec<String>> {
        let original = default_get_symbols(self, note)?;
        let mut processed = Vec::with_capacity(original.len());
        for s in original {
            let s = self.state.dictionary_replacements.get(&s).cloned().unwrap_or(s);
            if DIPHTHONGS.contains(&s.as_str()) {
                let mut chars = s.chars();
                let first = chars.next().map(String::from).unwrap_or_default();
                let second = chars.next().map(String::from).unwrap_or_default();
                processed.push(first);
                processed.push(format!("{second}^"));
            } else {
                processed.push(s);
            }
        }
        Some(processed)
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

        let mut base_phoneme: Option<String>;
        if syllable.is_starting_v() {
            base_phoneme = Some(format!("- {v}"));
        } else if syllable.is_vv() {
            let vv = format!("{prev_v} {v}");
            base_phoneme = if self.can_make_alias_extension(&syllable) {
                None
            } else if self.has(&vv, vowel_tone) {
                Some(vv)
            } else {
                phonemes.push(Some(format!("{prev_v} -")));
                Some(format!("-{v}"))
            };
        } else if syllable.is_starting_cv_with_one_consonant() {
            let rcv = format!("- {}{v}", cc[0]);
            base_phoneme = Some(if self.has_oto(&rcv, vowel_tone) { rcv } else { format!("{} {v}", cc[0]) });
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            let rccv = format!("- {}{v}", cc.concat());
            if self.has_oto(&rccv, vowel_tone) {
                base_phoneme = Some(rccv);
            } else {
                base_phoneme = Some(format!("{}{v}", cc[cc.len() - 1]));
                for i in (2..=cc.len()).rev() {
                    let rcc = format!("- {}", joined(&cc, 0, i));
                    if self.try_add_phoneme(&mut phonemes, tone, &[rcc.clone(), format!("{rcc}@")]) {
                        first_c = i as isize - 1;
                        break;
                    }
                }
                if phonemes.is_empty() {
                    self.try_add_phoneme(&mut phonemes, tone, &[format!("- {}@", cc[0])]);
                }
            }
        } else {
            let last = &cc[cc.len() - 1];
            let crv = format!("{last} {v}");
            base_phoneme = Some(if self.has(&crv, vowel_tone) { crv } else { format!("{last}{v}") });
            if cc.len() as isize - first_c > 1 {
                for i in first_c as usize..cc.len() {
                    let ccv = format!("{}{v}", joined(&cc, i, usize::MAX));
                    if self.has(&ccv, vowel_tone) {
                        last_c = i as isize;
                        base_phoneme = Some(ccv);
                        break;
                    }
                }
            }
            let vcc = format!("{prev_v} {}", joined(&cc, 0, 3));
            let vcc2 = format!("{prev_v}{}", joined(&cc, 0, 2));
            let vc = format!("{prev_v} {}", cc[0]);
            let vc2 = format!("{prev_v}{}", cc[0]);
            let mut i = last_c + 1;
            while i >= 0 {
                if i == 0 {
                    phonemes.push(Some(vc.clone()));
                } else if self.has(&vcc, tone) {
                    phonemes.push(Some(vcc));
                    first_c = 1;
                    break;
                } else if self.has(&vcc2, tone) {
                    phonemes.push(Some(vcc2));
                    first_c = 1;
                    break;
                } else if self.has(&vc2, tone) {
                    phonemes.push(Some(vc2));
                    break;
                } else if self.has(&vc, tone) {
                    phonemes.push(Some(vc));
                    break;
                }
                i -= 1;
            }
        }

        let mut i = first_c;
        while i < last_c {
            let iu = i as usize;
            let rccv = format!("- {}{v}", cc.concat());
            let rest = joined(&cc, iu, usize::MAX);
            let ccv = format!("{rest}{v}");
            if !self.has_oto(&rccv, vowel_tone) {
                let (c1, c2) = (&cc[iu], &cc[iu + 1]);
                let cc1 = self.first_existing(
                    rest.clone(),
                    &[format!("{c1}{c2} -"), format!("{c1}{c2}"), format!("{c1} {c2}"), format!("{c1}{c2}@")],
                    tone,
                );
                if self.has_oto(&ccv, vowel_tone) {
                    base_phoneme = Some(ccv.clone());
                }
                if i + 1 < last_c {
                    let c3 = &cc[iu + 2];
                    let cc2 = self.first_existing(
                        rest.clone(),
                        &[format!("{c2}{c3} -"), format!("{c2}{c3}"), format!("{c2} {c3}"), format!("{c2}{c3}@")],
                        tone,
                    );
                    if self.has_oto(&ccv, vowel_tone) {
                        base_phoneme = Some(ccv);
                    }
                    if self.try_add_phoneme(&mut phonemes, tone, &[format!("{c1}{c2}{c3} -")]) {
                        i += 1;
                    } else if self.has_oto(&cc1, tone) && self.has_oto(&cc2, tone) {
                        phonemes.push(Some(cc1));
                    } else {
                        self.try_add_phoneme(&mut phonemes, tone, &[cc1]);
                    }
                } else {
                    self.try_add_phoneme(&mut phonemes, tone, &[cc1]);
                }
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
        let last_c = cc.len() as isize - 1;
        let mut first_c: isize = 0;
        let mut phonemes: Vec<Option<String>> = Vec::new();

        if ending.is_ending_v() {
            let vr = format!("{v}{t}");
            phonemes.push(Some(if self.has_oto(&vr, tone) { vr } else { format!("{v} {t}") }));
        } else if ending.is_ending_vc_with_one_consonant() {
            phonemes.push(Some(format!("{v}{}", cc[0])));
        } else {
            let vcc = format!("{v}{}", joined(&cc, 0, 2));
            if self.has_oto(&vcc, tone) {
                phonemes.push(Some(vcc));
                first_c = 1;
            } else {
                phonemes.push(Some(format!("{v}{}", cc[0])));
            }
            let with_validated = |this: &Self, alias: String| [alias.clone(), this.va(&alias)];
            let mut i = first_c;
            while i < last_c {
                let iu = i as usize;
                let (c1, c2) = (&cc[iu], &cc[iu + 1]);
                let cc1 = self.first_existing(
                    format!("{c1}{c2} {t}"),
                    &[format!("{c1} {c2}"), format!("{c1}{c2}"), format!("{c1}{c2}@")],
                    tone,
                );
                if iu + 2 < cc.len() {
                    let c3 = &cc[iu + 2];
                    let cc2 = self.first_existing(
                        format!("{c2}{c3} {t}"),
                        &[format!("{c2} {c3}"), format!("{c2}{c3}"), format!("{c2}{c3}@")],
                        tone,
                    );
                    if self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, format!("{c1}{c2}{c3} {t}"))) {
                        i += 1;
                    } else if self.has_oto(&cc1, tone) && self.has_oto(&cc2, tone) {
                        phonemes.push(Some(cc1));
                    } else if self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, format!("{c2}{c3} {t}")))
                        || self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, format!("{c2}{c3}")))
                        || self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, format!("{c2}{c3}@")))
                        || self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, cc1.clone()))
                    {
                        i += 1;
                    }
                } else if self.try_add_phoneme(&mut phonemes, tone, &with_validated(self, cc1)) {
                    i += 1;
                }
                i += 1;
            }
        }
        phonemes
    }

    fn get_hardcoded_fallback(&self, alias: &str, tone: i32, suppressed: &HashSet<String>) -> Option<String> {
        let mut candidate = alias.to_string();
        let rules: [(&str, &str, &[&str]); 14] = [
            ("a 6", "a a", &["6"]),
            ("a6", "a a", &["6"]),
            ("n S", "n tS", &["S"]),
            ("l S", "l tS", &["S"]),
            ("nS", "ntS", &["S"]),
            ("lS", "ltS", &["S"]),
            ("n s", "n ts", &["s"]),
            ("l s", "l ts", &["s"]),
            ("ns", "nts", &["s"]),
            ("ls", "lts", &["s"]),
            ("st", "tst", &["s", "t"]),
            ("U^", "U", &["U^"]),
            ("I^", "I", &["I^"]),
            ("Y^", "Y", &["Y^"]),
        ];
        for (from, to, source_tokens) in rules {
            if !source_tokens.iter().any(|t| suppressed.contains(*t)) {
                candidate = candidate.replace(from, to);
            }
        }
        (candidate != alias && self.has_oto(&candidate, tone)).then_some(candidate)
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

//! French phonemizers: `FrenchCMUSphinxPhonemizer` (diphone) and `FrenchVCCVPhonemizer` (m2RUg, by Mim).

use std::collections::HashMap;

use openutau_core::api::{Note, PhonemeAttributes, PhonemizerContext};
use openutau_core::ustx::SingerRef;

use super::english::load_yaml_g2ps;
use super::syllable_helpers::{replacement_map, split_list};
use crate::base::phoneme_based::{AliasStyle, PhonemeBased, PhonemeBasedPhonemizer};
use crate::base::syllable_based::{
    default_get_symbols, Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState,
};
use crate::g2p::{french_g2p, G2pRef};

#[derive(Default)]
pub struct FrenchCmuSphinx;

impl PhonemeBased for FrenchCmuSphinx {
    const STYLE: AliasStyle = AliasStyle::LatinDiphone;

    fn load_g2p(&self, singer: Option<&SingerRef>, ctx: &PhonemizerContext) -> G2pRef {
        load_yaml_g2ps("french.yaml", None, singer, ctx, french_g2p())
    }

    fn load_vowel_fallbacks(&self) -> HashMap<String, Vec<String>> {
        HashMap::new()
    }
}

pub type FrenchCmuSphinxPhonemizer = PhonemeBasedPhonemizer<FrenchCmuSphinx>;

const ARPABET_TO_M2RUG: [(&str, &str); 35] = [
    ("aa", "A"), ("ai", "E"), ("ei", "e"), ("eu", "2"), ("ee", "2"), ("oe", "9"), ("ii", "i"), ("au", "o"),
    ("oo", "O"), ("ou", "u"), ("uu", "y"), ("an", "a"), ("in", "U"), ("un", "U"), ("on", "0"), ("uy", "H"),
    ("bb", "b"), ("dd", "d"), ("ff", "f"), ("gg", "g"), ("jj", "Z"), ("kk", "k"), ("ll", "l"), ("mm", "m"),
    ("nn", "n"), ("pp", "p"), ("rr", "R"), ("ss", "s"), ("ch", "S"), ("tt", "t"), ("vv", "v"), ("ww", "w"),
    ("yy", "j"), ("zz", "z"), ("gn", "J"),
];

pub struct FrenchVccv {
    state: SyllableBasedState,
    dictionary_replacements: HashMap<String, String>,
    hard_consonants: Vec<String>,
}

impl Default for FrenchVccv {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("A,E,e,2,9,i,o,O,u,y,a,U,0,A',E',e',2',9',i',o',O',u',y',a',U',0'", ',');
        state.consonants = split_list("b,d,f,g,Z,k,l,m,n,p,R,s,S,t,v,w,j,z,J,H,h,4,r,_hh", ',');
        FrenchVccv {
            state,
            dictionary_replacements: replacement_map(
                "aa=A;ai=E;ei=e;eu=2;ee=2;oe=9;ii=i;au=o;oo=O;ou=u;uu=y;an=a;in=U;un=U;on=0;uy=H;\
                 bb=b;dd=d;ff=f;gg=g;jj=Z;kk=k;ll=l;mm=m;nn=n;pp=p;rr=R;ss=s;ch=S;tt=t;vv=v;ww=w;yy=j;zz=z;gn=J;4=4;hh=h;",
                ';',
            ),
            hard_consonants: split_list("t,k,g,p,d,b", ','),
        }
    }
}

pub fn french_vccv_phonemizer() -> SyllableBasedPhonemizer<FrenchVccv> {
    SyllableBasedPhonemizer(FrenchVccv::default())
}

impl SyllableBased for FrenchVccv {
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
        Some(
            original
                .into_iter()
                .map(|s| match ARPABET_TO_M2RUG.iter().find(|(arpabet, _)| *arpabet == s) {
                    Some((_, m2rug)) => m2rug.to_string(),
                    None => s,
                })
                .collect(),
        )
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let cc = &syllable.cc;
        let v = &syllable.v;
        let tone = syllable.tone;
        let prev_v = syllable.prev_v.replace('\'', "");
        let mut phonemes: Vec<Option<String>> = Vec::new();

        let mut base_phoneme: String;
        if syllable.is_starting_v() {
            base_phoneme = format!("- {v}");
        } else if syllable.is_vv() {
            base_phoneme = format!("{prev_v} {v}");
        } else if syllable.is_starting_cv_with_one_consonant() {
            base_phoneme = format!("- {}{v}", cc[0]);
            if !self.has_oto(&base_phoneme, tone) {
                self.try_add_phoneme(&mut phonemes, tone, &[format!("- {}", cc[0])]);
                base_phoneme = format!("{}{v}", cc[0]);
            }
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            if !self.hard_consonants.contains(&cc[0]) {
                phonemes.push(Some(format!("- {}", cc[0])));
            }
            let last = &cc[cc.len() - 1];
            base_phoneme = format!("{last}{v}");
            let ccv = format!("{}{last}{v}", cc[cc.len() - 2]);
            if self.has_oto(&ccv, tone) {
                base_phoneme = ccv.clone();
                for i in 0..cc.len() - 2 {
                    let mut cci = if i == 0 { format!("- {}{}_", cc[i], cc[i + 1]) } else { format!("{} {}", cc[i], cc[i + 1]) };
                    if !self.has_oto(&cci, tone) {
                        cci = format!("{}{}_", cc[i], cc[i + 1]);
                        if i + 1 == cc.len() - 2 && self.has_oto(&format!("_{ccv}"), tone) {
                            base_phoneme = format!("_{ccv}");
                        }
                    }
                    self.try_add_phoneme(&mut phonemes, tone, &[cci]);
                }
            } else {
                for i in 0..cc.len() - 1 {
                    let mut cci = format!("{}{}_", cc[i], cc[i + 1]);
                    if i == 0 {
                        cci = format!("- {}{}_", cc[i], cc[i + 1]);
                        if !self.has_oto(&cci, tone) {
                            cci = format!("{}{}_", cc[i], cc[i + 1]);
                        }
                    }
                    if self.has_oto(&cci, tone) {
                        phonemes.push(Some(cci));
                        let underscore_cv = format!("_{last}{v}");
                        if i + 1 == cc.len() - 1 && self.has_oto(&underscore_cv, tone) {
                            base_phoneme = underscore_cv;
                        }
                    } else {
                        self.try_add_phoneme(&mut phonemes, tone, &[format!("{} {}", cc[i], cc[i + 1])]);
                    }
                }
            }
        } else if syllable.is_vcv_with_one_consonant() {
            phonemes.push(Some(format!("{prev_v} {}", cc[0])));
            base_phoneme = format!("{}{v}", cc[0]);
        } else {
            phonemes.push(Some(format!("{prev_v} {}", cc[0])));
            let last = &cc[cc.len() - 1];
            let second_last = &cc[cc.len() - 2];
            base_phoneme = format!("{last}{v}");
            let ccv = format!("{second_last}{last}{v}");
            if self.has_oto(&ccv, tone) {
                base_phoneme = ccv.clone();
                for i in 0..cc.len() - 2 {
                    let mut cci = format!("{} {}", cc[i], cc[i + 1]);
                    if !self.has_oto(&cci, tone) {
                        cci = format!("{}{}_", cc[i], cc[i + 1]);
                        if i + 1 == cc.len() - 2 && self.has_oto(&format!("_{ccv}"), tone) {
                            base_phoneme = format!("_{ccv}");
                        }
                    }
                    self.try_add_phoneme(&mut phonemes, tone, &[cci]);
                }
            } else {
                for i in 0..cc.len() - 1 {
                    let cci = format!("{}{}_", cc[i], cc[i + 1]);
                    if self.has_oto(&cci, tone) {
                        phonemes.push(Some(cci));
                        let underscore_cv = format!("_{last}{v}");
                        if i + 1 == cc.len() - 1 && self.has_oto(&underscore_cv, tone) {
                            base_phoneme = underscore_cv;
                        }
                    } else {
                        let mut cci = format!("{} {}", cc[i], cc[i + 1]);
                        if !self.has_oto(&cci, tone) {
                            cci = format!("{}{}", cc[i], cc[i + 1]);
                        }
                        self.try_add_phoneme(&mut phonemes, tone, &[cci]);
                    }
                }
            }
            if last == "j" && second_last == "n" {
                base_phoneme = format!("J{v}");
            }
        }

        phonemes.push(Some(base_phoneme));
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let cc = &ending.cc;
        let v = &ending.prev_v;
        let tone = ending.tone;
        let mut phonemes: Vec<Option<String>> = Vec::new();
        if ending.is_ending_v() {
            phonemes.push(Some(format!("{v} -")));
        } else if ending.is_ending_vc_with_one_consonant() {
            let vcr = format!("{v}{} -", cc[0]);
            if self.has_oto(&vcr, tone) {
                phonemes.push(Some(vcr));
            } else {
                phonemes.push(Some(format!("{v} {}", cc[0])));
                phonemes.push(Some(format!("{} -", cc[0])));
            }
        } else {
            phonemes.push(Some(format!("{v} {}", cc[0])));
            let mut has_ending = false;
            for i in 0..cc.len() - 1 {
                let mut cci = format!("{} {}", cc[i], cc[i + 1]);
                if i == cc.len() - 2 {
                    cci = format!("{}{} -", cc[i], cc[i + 1]);
                    has_ending = true;
                }
                if !self.has_oto(&cci, tone) {
                    cci = format!("{}{}_", cc[i], cc[i + 1]);
                    has_ending = false;
                }
                if !self.has_oto(&cci, tone) {
                    cci = format!("{}{}", cc[i], cc[i + 1]);
                    has_ending = false;
                }
                self.try_add_phoneme(&mut phonemes, tone, &[cci]);
            }
            if !has_ending {
                self.try_add_phoneme(&mut phonemes, tone, &[format!("{} -", cc[cc.len() - 1])]);
            }
        }
        phonemes
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

//! `BrazilianPortugueseCVCPhonemizer` by HAI-D (BRAPA connotation).

use std::collections::HashMap;

use super::syllable_helpers::{replacement_map, split_list, validate_alias_then};
use crate::base::syllable_based::{Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState};
use crate::g2p::{portuguese_g2p, G2pRef};

const SHORT_CONSONANTS: [&str; 1] = ["r"];
const LONG_CONSONANTS: [&str; 2] = ["s", "sh"];

pub struct BrazilianPortugueseCvc {
    state: SyllableBasedState,
    burst_consonants: Vec<String>,
    dictionary_replacements: HashMap<String, String>,
}

impl Default for BrazilianPortugueseCvc {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a,oa,ah,ahn,ax,an,e,en,eh,ehn,ae,aen,i,in,i0,o,on,oh,ohn,u,un,u0", ',');
        state.consonants =
            split_list("b,bv,ch,d,dj,f,g,gv,h,hr,k,l,l0,lh,m,n,ng,nh,p,r,rr,rw,s,sh,t,v,w,x,y,z,rh", ',');
        BrazilianPortugueseCvc {
            state,
            burst_consonants: split_list("b,ch,d,dj,g,k,p,t", ','),
            dictionary_replacements: replacement_map(
                "a=a;e=e;i=i;o=o;u=u;E=eh;O=oh;a~=an;e~=en;i~=in;o~=on;u~=un;\
                 b=b;tS=ch;d=d;dZ=dj;f=f;g=g;h=h;X=h;R=h;Z=j;k=k;l=l;L=lh;m=m;n=n;J=nh;p=p;r=r;s=s;S=sh;t=t;v=v;w=w;w~=w;j=y;j~=y;z=z",
                ';',
            ),
        }
    }
}

pub fn brazilian_portuguese_cvc_phonemizer() -> SyllableBasedPhonemizer<BrazilianPortugueseCvc> {
    SyllableBasedPhonemizer(BrazilianPortugueseCvc::default())
}

impl SyllableBased for BrazilianPortugueseCvc {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_ptbr.txt".to_string())
    }

    fn load_base_dictionary(&self) -> G2pRef {
        portuguese_g2p()
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        self.dictionary_replacements.clone()
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let prev_v = &syllable.prev_v;
        let cc = &syllable.cc;
        let v = &syllable.v;
        let mut phonemes = Vec::new();
        let base_phoneme = if syllable.is_starting_v() {
            Some(format!("- {v}"))
        } else if syllable.is_vv() {
            if self.can_make_alias_extension(&syllable) {
                None
            } else {
                let vv = format!("{prev_v} {v}");
                let underscore_v = format!("_{v}");
                Some(if self.has_oto(&vv, syllable.vowel_tone) {
                    vv
                } else if self.has_oto(&underscore_v, syllable.vowel_tone) {
                    underscore_v
                } else {
                    v.clone()
                })
            }
        } else if syllable.is_starting_cv() {
            for c in &cc[..cc.len() - 1] {
                phonemes.push(Some(format!("- {c}")));
            }
            Some(format!("-{} {v}", cc[cc.len() - 1]))
        } else {
            let last = &cc[cc.len() - 1];
            let base = if cc.len() == 1 || self.is_short_syllable(&syllable) || last == "`" {
                format!("{last} {v}")
            } else {
                format!("-{last} {v}")
            };
            phonemes.push(Some(format!("{prev_v} {}", cc[0])));
            let offset = if self.burst_consonants.contains(&cc[0]) { 0 } else { 1 };
            for c in cc.iter().take(cc.len() - 1).skip(offset) {
                let cr = format!("{c} -");
                phonemes.push(Some(if self.has_oto(&cr, syllable.tone) { cr } else { c.clone() }));
            }
            Some(base)
        };
        phonemes.push(base_phoneme);
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let cc = &ending.cc;
        let v = &ending.prev_v;
        if ending.is_ending_v() {
            return vec![Some(format!("{v} -"))];
        }
        let mut phonemes = vec![Some(format!("{v} {}-", cc[0]))];
        for c in &cc[1..] {
            let cr = format!("{c} -");
            phonemes.push(Some(if self.has_oto(&cr, ending.tone) { cr } else { c.clone() }));
        }
        phonemes
    }

    /// `rh` only exists as VC, so `r` makes the CV connection.
    fn validate_alias(&self, alias: &str, tone: i32) -> String {
        validate_alias_then(self, alias, tone, |mut alias| {
            for vowel in &self.state.vowels {
                alias = alias.replace(&format!("rh {vowel}"), &format!("r {vowel}"));
            }
            alias
        })
    }

    fn get_transition_basic_length_ms(&self, alias: &str) -> f64 {
        let base = self.get_transition_basic_length_ms_by_constant();
        if SHORT_CONSONANTS.iter().any(|c| alias.ends_with(c)) {
            return base * 0.75;
        }
        if LONG_CONSONANTS.iter().any(|c| alias.ends_with(c)) {
            return base * 1.5;
        }
        base
    }
}

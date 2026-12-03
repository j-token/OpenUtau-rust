//! Russian phonemizers: `RussianCVCPhonemizer` and `RussianVCCVPhonemizer`.

use std::collections::HashMap;

use openutau_core::api::PhonemeAttributes;

use super::syllable_helpers::{replacement_map, split_list, validate_alias_then};
use crate::base::syllable_based::{Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState};
use crate::g2p::{russian_g2p, G2pRef};

fn contains(list: &[String], item: &str) -> bool {
    list.iter().any(|s| s == item)
}

pub struct RussianCvc {
    state: SyllableBasedState,
    aliases_fallback: HashMap<String, String>,
    burst_consonants: Vec<String>,
    dictionary_replacements: HashMap<String, String>,
    hard_consonants: Vec<String>,
}

impl Default for RussianCvc {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a,e,o,u,y,i,M,N", ',');
        state.consonants =
            split_list("b',b,v',v,g',g,d',d,z',z,k',k,l',l,m',m,n',n,p',p,r',r,s',s,t',t,f',f,h',h,w',w,j,~,c,4',", ',');
        RussianCvc {
            state,
            aliases_fallback: "ic=yc;y4'=i4';ij=yj;ic-=yc-;y4'-=i4'-;ij-=yj-"
                .split(';')
                .map(|entry| {
                    let mut parts = entry.split('=');
                    (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string())
                })
                .collect(),
            burst_consonants: split_list("t,t',k,k',p,p',4',c,b,b',g,g',d,d'", ','),
            dictionary_replacements: replacement_map(
                "a=a;aa=a;ay=a;b=b;bb=b';c=c;ch=4';d=d;dd=d';ee=e;f=f;ff=f';\
                 g=g;gg=g';h=h;hh=h';i=i;ii=i;j=~;ja=a;je=e;jo=o;ju=u;k=k;kk=k';l=l;ll=l';m=m;mm=m';n=n;nn=n';oo=o;p=p;pp=p';r=r;rr=r';ae=e;\
                 s=s;sch=w';sh=w;ss=s';t=t;tt=t';u=u;uj=u;uu=u;v=v;vv=v';y=y;yy=y;z=z;zh=j;zz=z'",
                ';',
            ),
            hard_consonants: split_list("b,v,g,d,z,k,l,m,n,p,r,s,t,f,h,w,c", ','),
        }
    }
}

pub fn russian_cvc_phonemizer() -> SyllableBasedPhonemizer<RussianCvc> {
    SyllableBasedPhonemizer(RussianCvc::default())
}

impl SyllableBased for RussianCvc {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_ru.txt".to_string())
    }

    fn load_base_dictionary(&self) -> G2pRef {
        russian_g2p()
    }

    fn get_aliases_fallback(&self) -> Option<&HashMap<String, String>> {
        Some(&self.aliases_fallback)
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        self.dictionary_replacements.clone()
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let cc = &syllable.cc;
        let v = &syllable.v;
        let mut phonemes = Vec::new();
        let base_phoneme = if syllable.is_starting_v() {
            Some(format!("-{v}"))
        } else if syllable.is_vv() {
            (!self.can_make_alias_extension(&syllable)).then(|| v.clone())
        } else if syllable.is_starting_cv() {
            for c in &cc[..cc.len() - 1] {
                phonemes.push(Some(format!("-{c}")));
            }
            Some(format!("-{}{v}", cc[cc.len() - 1]))
        } else {
            let last = &cc[cc.len() - 1];
            let base = if cc.len() == 1 || self.is_short_syllable(&syllable) || last == "`" {
                format!("{last}{v}")
            } else {
                format!("-{last}{v}")
            };
            phonemes.push(Some(format!("{}{}", syllable.prev_v, cc[0])));
            let offset = if contains(&self.burst_consonants, &cc[0]) { 0 } else { 1 };
            for c in cc.iter().take(cc.len() - 1).skip(offset) {
                let cr = format!("{c}-");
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
            return vec![Some(format!("{v}-"))];
        }
        let mut phonemes = vec![Some(format!("{v}{}-", cc[0]))];
        for c in &cc[1..] {
            let cr = format!("{c}-");
            phonemes.push(Some(if self.has_oto(&cr, ending.tone) { cr } else { c.clone() }));
        }
        phonemes
    }

    fn validate_alias(&self, alias: &str, tone: i32) -> String {
        validate_alias_then(self, alias, tone, |mut alias| {
            for consonant in ["'", "~"] {
                alias = alias.replace(&format!("{consonant}y"), &format!("{consonant}i"));
            }
            for consonant in &self.hard_consonants {
                alias = alias.replace(&format!("{consonant}i"), &format!("{consonant}y"));
            }
            self.aliases_fallback.get(&alias).cloned().unwrap_or(alias)
        })
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

pub struct RussianVccv {
    state: SyllableBasedState,
    burst_consonants: Vec<String>,
    dictionary_replacements: HashMap<String, String>,
    no_start_consonants: Vec<String>,
    hard_consonants: Vec<String>,
}

impl Default for RussianVccv {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a,e,o,u,y,i,M,N,ex,ax,x", ',');
        state.consonants =
            split_list("sh',sh,zh,j,ts,ch,b',b,v',v,g',g,d',d,z',z,k',k,l',l,m',m,n',n,p',p,r',r,s',s,t',t,f',f,h',h", ',');
        RussianVccv {
            state,
            burst_consonants: split_list("t,t',k,k',p,p',ch,ts,b,b',g,g',d,d'", ','),
            dictionary_replacements: replacement_map(
                "a=ax;aa=a;ay=a;b=b;bb=b';c=ts;ch=ch;d=d;dd=d';ee=e;\
                 f=f;ff=f';g=g;gg=g';h=h;hh=h';i=x;ii=i;j=j;ja=a;je=e;jo=o;ju=u;k=k;kk=k';l=l;ll=l';m=m;mm=m';n=n;nn=n';oo=o;ae=e;\
                 p=p;pp=p';r=r;rr=r';s=s;sch=sh';sh=sh;ss=s';t=t;tt=t';u=u;uj=u;uu=u;v=v;vv=v';y=ex;yy=y;z=z;zh=zh;zz=z'",
                ';',
            ),
            no_start_consonants: split_list("t,t',k,k',p,p',ch,ts", ','),
            hard_consonants: split_list("b,v,g,d,z,k,l,m,n,p,r,s,t,f,h,sh,ts", ','),
        }
    }
}

pub fn russian_vccv_phonemizer() -> SyllableBasedPhonemizer<RussianVccv> {
    SyllableBasedPhonemizer(RussianVccv::default())
}

impl SyllableBased for RussianVccv {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_ru.txt".to_string())
    }

    fn load_base_dictionary(&self) -> G2pRef {
        russian_g2p()
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        self.dictionary_replacements.clone()
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let cc = &syllable.cc;
        let v = &syllable.v;
        let tone = syllable.tone;
        let mut phonemes = Vec::new();
        let base_phoneme = if syllable.is_starting_v() {
            Some(format!("- {v}"))
        } else if syllable.is_vv() {
            (!self.can_make_alias_extension(&syllable)).then(|| format!("{} {v}", syllable.prev_v))
        } else if syllable.is_starting_cv_with_one_consonant() {
            let rcv = format!("- {}{v}", cc[0]);
            if self.has_oto(&rcv, tone) {
                Some(rcv)
            } else {
                if !contains(&self.no_start_consonants, &cc[0]) {
                    phonemes.push(Some(format!("- {}", cc[0])));
                }
                Some(format!("{}{v}", cc[0]))
            }
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            if !contains(&self.no_start_consonants, &cc[0]) {
                phonemes.push(Some(format!("- {}", cc[0])));
            }
            Some(format!("{}{v}", cc[cc.len() - 1]))
        } else {
            phonemes.push(Some(format!("{} {}", syllable.prev_v, cc[0])));
            Some(format!("{}{v}", cc[cc.len() - 1]))
        };
        for pair in cc.windows(2) {
            let current_cc = format!("{} {}", pair[0], pair[1]);
            if self.has_oto(&current_cc, tone) {
                phonemes.push(Some(current_cc));
            }
        }
        phonemes.push(base_phoneme);
        phonemes
    }

    fn process_ending(&mut self, ending: Ending) -> Vec<Option<String>> {
        let cc = &ending.cc;
        let v = &ending.prev_v;
        let tone = ending.tone;
        let mut phonemes = Vec::new();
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
            for pair in cc.windows(2) {
                let current_cc = format!("{} {}", pair[0], pair[1]);
                if self.has_oto(&current_cc, tone) {
                    phonemes.push(Some(current_cc));
                }
            }
            let last = &cc[cc.len() - 1];
            if contains(&self.burst_consonants, last) {
                phonemes.push(Some(format!("{last} -")));
            }
        }
        phonemes
    }

    fn validate_alias(&self, alias: &str, tone: i32) -> String {
        validate_alias_then(self, alias, tone, |mut alias| {
            for consonant in ["'", "ch", "j"] {
                for vowel in ["ax", "ex"] {
                    alias = alias.replace(&format!("{consonant}{vowel}"), &format!("{consonant}x"));
                }
                alias = alias.replace(&format!("{consonant}y"), &format!("{consonant}i"));
            }
            for consonant in &self.hard_consonants {
                alias = alias.replace(&format!("{consonant}i"), &format!("{consonant}y"));
            }
            alias
        })
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

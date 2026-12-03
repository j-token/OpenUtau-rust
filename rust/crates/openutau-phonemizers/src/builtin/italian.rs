//! Italian phonemizers: `ItalianCVVCPhonemizer` (DJ-001) and `ItalianSyllableBasedPhonemizer` (Lotte V).

use std::collections::HashMap;

use once_cell::sync::Lazy;
use openutau_core::api::{
    to_unicode_elements, Note, Phoneme, PhonemeAttributes, Phonemizer, PhonemizerContext, PhonemizerResult,
};
use openutau_core::ustx::SingerRef;

use super::syllable_helpers::{
    joined, replacement_map, replacement_pairs, singer_yaml_dictionary, split_list, validate_alias_then,
};
use crate::base::syllable_based::{Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState};
use crate::base::{attr_at, mapped_oto};
use crate::g2p::{italian_g2p, G2pFallbacks, G2pRef};

const PLAIN_VOWELS: [&str; 7] = ["a", "e", "i", "o", "u", "3", "0"];
const SIMPLE_ONSETS: [&str; 23] = [
    "p", "b", "t", "d", "k", "g", "ts", "dz", "tS", "dZ", "f", "v", "s", "z", "S", "r", "l", "j", "y", "w", "n", "m",
    "gn",
];
const CLUSTER_ONSETS: [&str; 12] = ["st", "sk", "sp", "sf", "zd", "zb", "zg", "zv", "zr", "zl", "zm", "zn"];
const PALATAL_ONSETS: [&str; 16] = ["p", "b", "t", "d", "k", "g", "ts", "dz", "f", "v", "s", "z", "r", "l", "n", "m"];
const LABIAL_ONSETS: [&str; 18] =
    ["p", "b", "t", "d", "k", "g", "ts", "dz", "f", "v", "s", "z", "r", "l", "j", "y", "n", "m"];
const NASAL_ONSETS: [&str; 2] = ["N", "M"];

/// The C# `vowels` table (every CV of the reclist mapped to its vowel), generated from the onset lists
/// it is written with instead of being spelled out.
static VOWEL_LOOKUP: Lazy<HashMap<String, &'static str>> = Lazy::new(|| {
    let mut lookup = HashMap::new();
    for vowel in PLAIN_VOWELS {
        lookup.insert(vowel.to_string(), vowel);
        for onset in SIMPLE_ONSETS.iter().chain(&CLUSTER_ONSETS).chain(&NASAL_ONSETS) {
            lookup.insert(format!("{onset}{vowel}"), vowel);
        }
        for onset in PALATAL_ONSETS.iter().chain(&NASAL_ONSETS) {
            lookup.insert(format!("{onset}y{vowel}"), vowel);
        }
        for onset in LABIAL_ONSETS.iter().chain(&NASAL_ONSETS) {
            lookup.insert(format!("{onset}w{vowel}"), vowel);
        }
    }
    lookup
});

/// The C# `consonants` table: every CV mapped to its leading consonant.
static CONSONANT_LOOKUP: Lazy<HashMap<String, &'static str>> = Lazy::new(|| {
    let mut lookup = HashMap::new();
    for onset in SIMPLE_ONSETS.iter().chain(&NASAL_ONSETS).copied() {
        lookup.insert(onset.to_string(), onset);
        let has_palatal = !matches!(onset, "y" | "w" | "gn");
        let has_labial = !matches!(onset, "w" | "gn");
        for vowel in PLAIN_VOWELS {
            lookup.insert(format!("{onset}{vowel}"), onset);
            if has_palatal {
                lookup.insert(format!("{onset}y{vowel}"), onset);
            }
            if has_labial {
                lookup.insert(format!("{onset}w{vowel}"), onset);
            }
        }
    }
    lookup.insert("R".to_string(), "R");
    lookup.insert("-".to_string(), "-");
    lookup
});

#[derive(Default)]
pub struct ItalianCvvcPhonemizer {
    singer: Option<SingerRef>,
}

impl Phonemizer for ItalianCvvcPhonemizer {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.singer = singer;
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        _prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        // C# dereferences the singer unconditionally and throws without one.
        let singer = self.singer.clone().ok_or_else(|| anyhow::anyhow!("no singer"))?;
        let note = &notes[0];
        let current_unicode = to_unicode_elements(&note.lyric);
        let attr0 = attr_at(note, 0);
        let attr1 = attr_at(note, 1);
        let color0 = attr0.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color());
        let tone0 = note.tone + attr0.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
        let mut current_lyric = note.lyric.clone();

        match prev_neighbour {
            None => {
                if let Some(oto) = mapped_oto(&singer, &format!("-{current_lyric}"), tone0, &color0) {
                    current_lyric = oto.alias.clone();
                }
            }
            Some(prev) if PLAIN_VOWELS.contains(&current_lyric.as_str()) => {
                let prev_unicode = to_unicode_elements(&prev.lyric);
                if let Some(vowel) = VOWEL_LOOKUP.get(prev_unicode.last().map(String::as_str).unwrap_or("")) {
                    current_lyric = format!("{vowel} {current_lyric}");
                    if let Some(oto) = mapped_oto(&singer, &current_lyric, tone0, &color0) {
                        current_lyric = oto.alias.clone();
                    }
                }
            }
            Some(_) => {
                if let Some(oto) = mapped_oto(&singer, &current_lyric, tone0, &color0) {
                    current_lyric = oto.alias.clone();
                }
            }
        }

        let Some(next) = next_neighbour else {
            return Ok(PhonemizerResult::simple(current_lyric));
        };
        let next_unicode = to_unicode_elements(&next.lyric);
        let next_lyric = next_unicode.concat();
        let next_first = next_unicode.first().map(String::as_str).unwrap_or("");
        if next_unicode.len() < 2 && PLAIN_VOWELS.contains(&next_first) {
            return Ok(PhonemizerResult::simple(current_lyric));
        }

        let vowel = VOWEL_LOOKUP.get(current_unicode.last().map(String::as_str).unwrap_or("")).copied().unwrap_or("");
        let consonant = CONSONANT_LOOKUP
            .get(next_first)
            .or_else(|| (next_unicode.len() >= 2).then(|| CONSONANT_LOOKUP.get(&next_unicode[..2].concat())).flatten())
            .copied()
            .unwrap_or("");
        if consonant.is_empty() {
            return Ok(PhonemizerResult::simple(current_lyric));
        }

        let color1 = attr1.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color());
        let tone1 = note.tone + attr1.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
        let Some(vc_oto) = mapped_oto(&singer, &format!("{vowel} {consonant}"), tone1, &color1) else {
            return Ok(PhonemizerResult::simple(current_lyric));
        };

        let total_duration: i32 = notes.iter().map(|n| n.duration).sum();
        let next_attr = attr_at(next, 0);
        let next_color = next_attr.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color());
        let next_tone = next.tone + next_attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
        let vc_length = match mapped_oto(&singer, &next_lyric, next_tone, &next_color) {
            Some(oto) => ctx.ms_to_tick(oto.preutter),
            None => 120,
        };
        let vc_length = (total_duration / 2).min(vc_length);
        Ok(PhonemizerResult {
            phonemes: vec![
                Phoneme::new(current_lyric, 0),
                Phoneme::new(vc_oto.alias.clone(), total_duration - vc_length),
            ],
        })
    }
}

pub struct ItalianSyllableBased {
    state: SyllableBasedState,
    dictionary_replacements: HashMap<String, String>,
    fallbacks: Vec<(String, String)>,
    is_fallback: bool,
}

impl Default for ItalianSyllableBased {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a,e,i,o,u,3,0", ',');
        state.consonants =
            split_list("b,d,dz,dZ,f,g,gn,j,k,l,m,M,n,N,p,r,rr,s,S,t,ts,tS,v,w,y,z,B,D,G,h,T,x,Y,'", ',');
        ItalianSyllableBased {
            state,
            dictionary_replacements: replacement_map(
                "a=a;e=e;i=i;o=o;u=u;EE=3;OO=0;b=b;d=d;dz=dz;dZZ=dZ;f=f;g=g;j=y;\
                 JJ=gn;k=k;l=l;LL=j;m=m;n=n;nf=M;ng=N;p=p;r=r;s=s;SS=S;t=t;ts=ts;tSS=tS;v=v;w=w;z=z",
                ';',
            ),
            fallbacks: replacement_pairs("dz=d;ts=t;dZ=d;tS=t", ';'),
            is_fallback: false,
        }
    }
}

pub fn italian_syllable_based_phonemizer() -> SyllableBasedPhonemizer<ItalianSyllableBased> {
    SyllableBasedPhonemizer(ItalianSyllableBased::default())
}

impl SyllableBased for ItalianSyllableBased {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn get_dictionary_name(&self) -> Option<String> {
        Some("cmudict_it.txt".to_string())
    }

    fn get_dictionary_phonemes_replacement(&self) -> HashMap<String, String> {
        self.dictionary_replacements.clone()
    }

    fn load_base_dictionary(&self) -> G2pRef {
        let g2ps = singer_yaml_dictionary(self, "it-syl.yaml").into_iter().chain([italian_g2p()]).collect();
        std::sync::Arc::new(G2pFallbacks::new(g2ps))
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let prev_v = &syllable.prev_v;
        let cc = &syllable.cc;
        let v = &syllable.v;
        let tone = syllable.tone;
        let vowel_tone = syllable.vowel_tone;
        let mut phonemes: Vec<Option<String>> = Vec::new();
        let mut last_c = cc.len() as isize - 1;
        let mut first_c: isize = 0;

        for cn in cc {
            let has_affricate_transition = ["dz", "dZ", "ts", "tS"].iter().any(|a| self.has_oto(&format!("{cn} {a}"), tone));
            if !has_affricate_transition {
                self.is_fallback = true;
            }
        }

        let mut base_phoneme: Option<String>;
        if syllable.is_starting_v() {
            base_phoneme = Some(format!("-{v}"));
        } else if syllable.is_vv() {
            base_phoneme = (!self.can_make_alias_extension(&syllable)).then(|| format!("{prev_v} {v}"));
        } else if syllable.is_starting_cv_with_one_consonant() {
            let rcv = format!("-{}{v}", cc[0]);
            base_phoneme = Some(if self.has_oto(&rcv, vowel_tone) { rcv } else { format!("{}{v}", cc[0]) });
        } else if syllable.is_starting_cv_with_more_than_one_consonant() {
            let rccv = format!("-{}{v}", cc.concat());
            if self.has_oto(&rccv, vowel_tone) && !rccv.contains("-bre") {
                base_phoneme = Some(rccv);
            } else {
                let underscore_cv = format!("_{}{v}", cc[cc.len() - 1]);
                base_phoneme = Some(if self.has_oto(&underscore_cv, tone) {
                    underscore_cv
                } else {
                    format!("{}{v}", cc[cc.len() - 1])
                });
                for i in (2..=cc.len()).rev() {
                    if self.try_add_phoneme(&mut phonemes, tone, &[format!("-{}", joined(cc, 0, i))]) {
                        first_c = i as isize;
                        break;
                    }
                }
            }
        } else {
            base_phoneme = Some(format!("{}{v}", cc[cc.len() - 1]));
            if cc.len() as isize - first_c > 1 {
                for i in first_c as usize..cc.len() {
                    let ccv = format!("{}{v}", joined(cc, i, usize::MAX));
                    if self.has_oto(&ccv, vowel_tone) && !ccv.contains("bre") {
                        last_c = i as isize;
                        base_phoneme = Some(ccv);
                        break;
                    }
                }
            }
            // The C# loop always exits on its first iteration.
            let vcc = format!("{prev_v} {}", joined(cc, 0, 2));
            if self.has_oto(&vcc, tone) || self.has_oto(&self.validate_alias(&vcc, 0), tone) {
                phonemes.push(Some(vcc));
                first_c = 1;
            } else {
                phonemes.push(Some(format!("{prev_v} {}", cc[0])));
            }
        }

        let mut i = first_c;
        while i < last_c {
            let iu = i as usize;
            let rccv = format!("-{}{v}", cc.concat());
            if !self.has_oto(&rccv, vowel_tone) {
                let underscore_cv = format!("_{}{v}", cc[cc.len() - 1]);
                let rest = joined(cc, iu, usize::MAX);
                let pair = format!("{}{}", cc[iu], cc[iu + 1]);
                let spaced_pair = format!("{} {}", cc[iu], cc[iu + 1]);
                let mut cc1 = rest.clone();
                if !self.has_oto(&cc1, tone) {
                    cc1 = pair.clone();
                }
                if !self.has_oto(&pair, tone) && !self.has_oto(&rest, tone) {
                    cc1 = self.validate_alias(&spaced_pair, 0);
                }
                if self.has_oto(&underscore_cv, vowel_tone) && self.has_oto(&cc1, tone) && !cc1.contains(&spaced_pair) {
                    base_phoneme = Some(underscore_cv.clone());
                }
                if i + 1 < last_c {
                    let next_pair = format!("{}{}", cc[iu + 1], cc[iu + 2]);
                    let mut cc2 = joined(cc, 0, iu);
                    if !self.has_oto(&cc2, tone) {
                        cc2 = next_pair.clone();
                    }
                    if !self.has_oto(&next_pair, tone) && !self.has_oto(&rest, tone) {
                        cc2 = self.validate_alias(&format!("{} {}", cc[iu + 1], cc[iu + 2]), 0);
                    }
                    let spaced_next_pair = format!("{} {}", cc[iu + 1], cc[iu + 2]);
                    if self.has_oto(&underscore_cv, vowel_tone)
                        && self.has_oto(&cc2, vowel_tone)
                        && !cc2.contains(&spaced_next_pair)
                    {
                        base_phoneme = Some(underscore_cv);
                    }
                    if self.has_oto(&cc1, tone) && self.has_oto(&cc2, tone) && !cc1.contains(&rest) {
                        phonemes.push(Some(cc1));
                    } else if self.try_add_phoneme(&mut phonemes, tone, &[cc1]) {
                        i += 1;
                    } else {
                        self.try_add_phoneme(&mut phonemes, tone, &[format!("{pair}-")]);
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
        let cc = &ending.cc;
        let v = &ending.prev_v;
        let tone = ending.tone;
        let mut phonemes = Vec::new();
        if ending.is_ending_v() {
            phonemes.push(Some(format!("{v} R")));
        } else if ending.is_ending_vc_with_one_consonant() {
            let vcr = format!("{v}{}-", cc[0]);
            phonemes.push(Some(if self.has_oto(&vcr, tone) { vcr } else { format!("{v} {}", cc[0]) }));
        } else {
            phonemes.push(Some(format!("{v} {}", cc[0])));
            for pair in cc.windows(2) {
                let cc1 = format!("{}{}-", pair[0], pair[1]);
                if self.has_oto(&cc1, tone) {
                    phonemes.push(Some(cc1));
                }
            }
        }
        phonemes
    }

    fn validate_alias(&self, alias: &str, tone: i32) -> String {
        validate_alias_then(self, alias, tone, |mut alias| {
            if self.is_fallback {
                for (from, to) in &self.fallbacks {
                    alias = alias.replace(from.as_str(), to);
                }
            }
            alias
        })
    }

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

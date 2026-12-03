//! `PolishCVCPhonemizer`: a syllable-based phonemizer without a dictionary (reclist by haku).

use openutau_core::api::PhonemeAttributes;

use super::syllable_helpers::split_list;
use crate::base::syllable_based::{Ending, Syllable, SyllableBased, SyllableBasedPhonemizer, SyllableBasedState};

pub struct PolishCvc {
    state: SyllableBasedState,
}

impl Default for PolishCvc {
    fn default() -> Self {
        let mut state = SyllableBasedState::default();
        state.vowels = split_list("a A e E i o u y", ' ');
        PolishCvc { state }
    }
}

pub fn polish_cvc_phonemizer() -> SyllableBasedPhonemizer<PolishCvc> {
    SyllableBasedPhonemizer(PolishCvc::default())
}

impl SyllableBased for PolishCvc {
    fn base(&self) -> &SyllableBasedState {
        &self.state
    }

    fn base_mut(&mut self) -> &mut SyllableBasedState {
        &mut self.state
    }

    fn process_syllable(&mut self, syllable: Syllable) -> Vec<Option<String>> {
        let cc = &syllable.cc;
        let v = &syllable.v;
        let mut phonemes = Vec::new();
        let base_phoneme = if syllable.is_starting_v() {
            Some(format!("- {v}"))
        } else if syllable.is_starting_cv() {
            for c in &cc[..cc.len() - 1] {
                phonemes.push(Some(format!("- {c}")));
            }
            Some(format!("- {}{v}", cc[cc.len() - 1]))
        } else if syllable.is_vv() {
            (!self.can_make_alias_extension(&syllable)).then(|| v.clone())
        } else {
            phonemes.push(Some(format!("{} {}", syllable.prev_v, cc[0])));
            for c in &cc[..cc.len() - 1] {
                phonemes.push(Some(c.clone()));
            }
            Some(format!("{}{v}", cc[cc.len() - 1]))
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

    fn get_transition_basic_length_ms_with_attr(&self, alias: &str, tone: i32, attr: &PhonemeAttributes) -> f64 {
        self.get_transition_basic_length_ms_by_oto(alias, tone, attr)
    }
}

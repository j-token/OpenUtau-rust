//! `PhonemeBasedPhonemizer` and its `LatinDiphonePhonemizer` / `MonophonePhonemizer` alias styles:
//! phonemes come from a G2P and are spread over the notes, vowels aligned to note starts.

use std::collections::HashMap;

use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use super::{first_attr, attr_at, mapped_oto};
use crate::g2p::{G2pRef, G2pSymbols};
use crate::util::{split_whitespace_keep_empty, to_lower_invariant};

/// How a symbol and its predecessor become an alias.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AliasStyle {
    /// `LatinDiphonePhonemizer`: `"{prev} {symbol}"`, with a `"- {symbol}"` fallback and a tail note.
    LatinDiphone,
    /// `MonophonePhonemizer`: the symbol alone, without an automatic tail.
    Monophone,
}

/// What a concrete phoneme-based phonemizer provides.
pub trait PhonemeBased: Send + Sync + 'static {
    const STYLE: AliasStyle;

    /// `LoadG2p`; called again whenever the singer changes.
    fn load_g2p(&self, singer: Option<&SingerRef>, ctx: &PhonemizerContext) -> G2pRef;

    fn load_vowel_fallbacks(&self) -> HashMap<String, Vec<String>>;
}

/// Parses `"aa=ah,ae;ae=ah,aa"` style fallback tables.
pub fn parse_vowel_fallbacks(table: &str) -> HashMap<String, Vec<String>> {
    table
        .split(';')
        .map(|entry| {
            let mut parts = entry.split('=');
            let vowel = parts.next().unwrap_or("").to_string();
            let fallbacks = parts.next().unwrap_or("").split(',').map(String::from).collect();
            (vowel, fallbacks)
        })
        .collect()
}

pub struct PhonemeBasedPhonemizer<T: PhonemeBased> {
    inner: T,
    singer: Option<SingerRef>,
    g2p: Option<G2pRef>,
    vowel_fallback: HashMap<String, Vec<String>>,
    pub consonant_length: i32,
    pub add_tail: bool,
}

impl<T: PhonemeBased> PhonemeBasedPhonemizer<T> {
    pub fn new(inner: T) -> Self {
        let vowel_fallback = inner.load_vowel_fallbacks();
        PhonemeBasedPhonemizer {
            inner,
            singer: None,
            g2p: None,
            vowel_fallback,
            consonant_length: 60,
            add_tail: T::STYLE == AliasStyle::LatinDiphone,
        }
    }

    fn g2p(&mut self, ctx: &PhonemizerContext) -> G2pRef {
        self.g2p.get_or_insert_with(|| self.inner.load_g2p(self.singer.as_ref(), ctx)).clone()
    }

    fn symbols_of(g2p: &G2pRef, note: &Note) -> Option<Vec<String>> {
        match note.phonetic_hint.as_deref().filter(|h| !h.is_empty()) {
            None => g2p.query(&to_lower_invariant(&note.lyric)),
            Some(hint) => {
                Some(split_whitespace_keep_empty(hint).into_iter().filter(|s| g2p.is_valid_symbol(s)).map(String::from).collect())
            }
        }
    }

    fn phoneme_or_fallback(&self, singer: &SingerRef, prev_symbol: &str, symbol: &str, tone: i32, color: &str, alt: &str) -> String {
        let alias_of = |s: &str| match T::STYLE {
            AliasStyle::LatinDiphone => format!("{prev_symbol} {s}"),
            AliasStyle::Monophone => s.to_string(),
        };
        let hit = |alias: &str| mapped_oto(singer, alias, tone, color).map(|o| o.alias.clone());
        if !alt.is_empty() {
            if let Some(alias) = hit(&format!("{}{alt}", alias_of(symbol))) {
                return alias;
            }
        }
        if let Some(alias) = hit(&alias_of(symbol)) {
            return alias;
        }
        if let Some(fallbacks) = self.vowel_fallback.get(symbol) {
            if let Some(alias) = fallbacks.iter().find_map(|f| hit(&alias_of(f))) {
                return alias;
            }
        }
        if T::STYLE == AliasStyle::LatinDiphone {
            if let Some(alias) = hit(&format!("- {symbol}")) {
                return alias;
            }
        }
        format!("{}{alt}", alias_of(symbol))
    }
}

impl<T: PhonemeBased> G2pSymbols for PhonemeBasedPhonemizer<T> {
    fn get_symbols(&self, note: &Note) -> Option<Vec<String>> {
        Self::symbols_of(self.g2p.as_ref()?, note)
    }
}

fn is_syllable_vowel_extension_note(note: &Note) -> bool {
    note.lyric.starts_with("+~") || note.lyric.starts_with("+*")
}

/// Spreads phonemes between two alignment points. Consonants get a fixed length but together no more
/// than half the span when vowels exist; otherwise they share the span evenly.
fn distribute_duration(
    is_vowel: &[bool],
    phonemes: &mut [Phoneme],
    range: std::ops::Range<usize>,
    start_tick: i32,
    end_tick: i32,
    consonant_length: i32,
) {
    if range.is_empty() {
        return;
    }
    let vowels = is_vowel[range.clone()].iter().filter(|v| **v).count() as i32;
    let consonants = range.len() as i32 - vowels;
    let duration = end_tick - start_tick;
    let consonant_duration = if vowels > 0 {
        if consonants > 0 { consonant_length.min(duration / 2 / consonants) } else { 0 }
    } else {
        duration / consonants
    };
    let vowel_duration = if vowels > 0 { (duration - consonant_duration * consonants) / vowels } else { 0 };
    let mut position = start_tick;
    for i in range {
        phonemes[i].position = position;
        position += if is_vowel[i] { vowel_duration } else { consonant_duration };
    }
}

/// `(phoneme index, tick from the lyric note, set manually with "+n")`.
type Alignment = (usize, i32, bool);

fn resolve_alignments(mut alignments: Vec<Alignment>) -> Vec<Alignment> {
    alignments.sort_by_key(|a| a.0);
    let mut i = 0;
    while i < alignments.len() {
        if alignments[i].2 {
            while i > 0 && (alignments[i - 1].1 >= alignments[i].1 || alignments[i - 1].0 == alignments[i].0) {
                alignments.remove(i - 1);
                i -= 1;
            }
            while i + 1 < alignments.len()
                && (alignments[i + 1].1 <= alignments[i].1 || alignments[i + 1].0 == alignments[i].0)
            {
                alignments.remove(i + 1);
            }
        }
        i += 1;
    }
    alignments
}

impl<T: PhonemeBased> Phonemizer for PhonemeBasedPhonemizer<T> {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.singer = singer;
        self.g2p = None;
        Ok(())
    }

    fn set_up(&mut self, _notes: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.g2p(ctx);
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let g2p = self.g2p(ctx);
        let note = &notes[0];
        if let Some(alias) = note.lyric.strip_prefix('?') {
            return Ok(PhonemizerResult::simple(alias));
        }
        let singer = self.singer.clone().ok_or_else(|| anyhow::anyhow!("no singer"))?;

        let prev_symbols = prev_neighbour.and_then(|n| Self::symbols_of(&g2p, n));
        if note.lyric == "-" {
            if let Some(prev_symbols) = &prev_symbols {
                let color = first_attr(note).voice_color.unwrap_or_else(|| ctx.parent_voice_color());
                let alias = format!("{} -", prev_symbols.last().map(String::as_str).unwrap_or(""));
                let mapped = mapped_oto(&singer, &alias, note.tone, &color).map(|o| o.alias.clone());
                return Ok(PhonemizerResult::simple(mapped.unwrap_or(alias)));
            }
        }

        let mut symbols = Self::symbols_of(&g2p, note);
        if self.add_tail && next_neighbour.is_none() {
            // C# appends to a possibly null array here, which throws.
            let mut with_tail = symbols.ok_or_else(|| anyhow::anyhow!("no symbols for '{}'", note.lyric))?;
            with_tail.push("-".to_string());
            symbols = Some(with_tail);
        }
        let symbols = match symbols {
            Some(s) if !s.is_empty() => s,
            _ => return Ok(PhonemizerResult::simple(note.lyric.clone())),
        };

        let is_vowel: Vec<bool> = symbols.iter().map(|s| g2p.is_vowel(s)).collect();
        let is_glide: Vec<bool> = symbols.iter().map(|s| g2p.is_glide(s)).collect();
        let mut phonemes = vec![Phoneme::default(); symbols.len()];

        let non_extension_notes: Vec<&Note> = notes.iter().filter(|n| !is_syllable_vowel_extension_note(n)).collect();
        let mut alignments: Vec<Alignment> = Vec::new();
        for i in 0..symbols.len() {
            if is_vowel[i] && alignments.len() < non_extension_notes.len() {
                let tick = non_extension_notes[alignments.len()].position - notes[0].position;
                let anchored_on_glide = i >= 2 && is_glide[i - 1] && !is_vowel[i - 2];
                alignments.push((if anchored_on_glide { i - 1 } else { i }, tick, false));
            }
        }
        let mut position = notes[0].duration;
        for extension in &notes[1..] {
            let manual_index = extension.lyric.get(1..).and_then(|s| s.trim().parse::<i32>().ok());
            if let Some(index) = manual_index.and_then(|i| usize::try_from(i - 1).ok()) {
                alignments.push((index, position, true));
            }
            position += extension.duration;
        }
        alignments.push((phonemes.len(), position, true));

        let mut start_index = 0;
        let first_vowel = is_vowel.iter().position(|v| *v).map(|i| i as i32).unwrap_or(-1);
        let mut start_tick = -self.consonant_length * first_vowel;
        for (index, tick, _) in resolve_alignments(alignments) {
            let end_index = index.min(phonemes.len());
            if start_index < end_index {
                distribute_duration(&is_vowel, &mut phonemes, start_index..end_index, start_tick, tick, self.consonant_length);
            }
            start_index = index;
            start_tick = tick;
        }

        let mut note_index = 0;
        let mut prev_symbol = prev_symbols.and_then(|s| s.last().cloned()).unwrap_or_else(|| "-".to_string());
        for (i, symbol) in symbols.iter().enumerate() {
            let attr = attr_at(note, i as i32);
            let alt = attr.alternate.or_else(|| ctx.parent_alternate()).map(|a| a.to_string()).unwrap_or_default();
            let color = attr.voice_color.unwrap_or_else(|| ctx.parent_voice_color());
            let tone_shift = attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift());
            while note_index < notes.len() - 1 && notes[note_index].position - note.position < phonemes[i].position {
                note_index += 1;
            }
            let tone = match prevs.last() {
                Some(prev) if i == 0 => prev.tone,
                _ => notes[note_index].tone,
            };
            phonemes[i].phoneme = self.phoneme_or_fallback(&singer, &prev_symbol, symbol, tone + tone_shift, &color, &alt);
            prev_symbol = symbol.clone();
        }
        Ok(PhonemizerResult { phonemes })
    }
}

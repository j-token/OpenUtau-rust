//! `BaseChinesePhonemizer`: hanzi lyrics are romanized in `SetUp`, before the notes are phonemized.

use std::collections::HashMap;

use openutau_core::api::{Note, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

use crate::pinyin::{ChineseG2p, JYUTPING, PINYIN};
use crate::util::utf16_len;

/// Converts the first lyric of every note group, in order.
pub type Romanize = fn(&[String]) -> Vec<String>;

/// `BaseChinesePhonemizer.Romanize`: single-character hanzi lyrics become pinyin.
pub fn romanize(lyrics: &[String]) -> Vec<String> {
    romanize_single_hanzi(&PINYIN, lyrics)
}

/// `CantoneseSyoPhonemizer.JyutpingConversion.Romanize`: single-character hanzi lyrics become jyutping.
pub fn romanize_jyutping(lyrics: &[String]) -> Vec<String> {
    romanize_single_hanzi(&JYUTPING, lyrics)
}

/// Every hanzi lyric is converted together, so phrases can span notes, but only lyrics of one UTF-16
/// unit take a reading. A hanzi lyric of two units (outside the BMP) still uses up a reading, so the
/// lyrics after it receive the reading of the one before, as in C#.
fn romanize_single_hanzi(g2p: &ChineseG2p, lyrics: &[String]) -> Vec<String> {
    let hanzi: Vec<&str> = lyrics.iter().map(String::as_str).filter(|lyric| g2p.is_hanzi(lyric)).collect();
    let mut readings = g2p.hanzi_to_pinyin(&hanzi).into_iter();
    lyrics
        .iter()
        .map(|lyric| {
            if utf16_len(lyric) == 1 && g2p.is_hanzi(lyric) {
                readings.next().unwrap_or_default()
            } else {
                lyric.clone()
            }
        })
        .collect()
}

/// Runs the inner phonemizer's set-up, then romanizes the first lyric of every group, like
/// `BaseChinesePhonemizer.SetUp`. C# replaces the notes in place, so `Process` and the neighbour
/// notes passed to it see the new lyrics. Here the new lyric is recorded under the note's position
/// and original lyric and put into every note handed to `process`.
pub struct RomanizingPhonemizer<P> {
    pub inner: P,
    romanize: Romanize,
    lyrics: HashMap<(i32, String), String>,
}

impl<P: Phonemizer> RomanizingPhonemizer<P> {
    pub fn new(inner: P, romanize: Romanize) -> Self {
        RomanizingPhonemizer { inner, romanize, lyrics: HashMap::new() }
    }

    fn romanized(&self, note: &Note) -> Note {
        let mut note = note.clone();
        if let Some(lyric) = self.lyrics.get(&(note.position, note.lyric.clone())) {
            note.lyric = lyric.clone();
        }
        note
    }

    fn romanized_group(&self, group: &[Note]) -> Vec<Note> {
        let mut group = group.to_vec();
        if let Some(first) = group.first_mut() {
            *first = self.romanized(first);
        }
        group
    }
}

impl<P: Phonemizer> Phonemizer for RomanizingPhonemizer<P> {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.inner.set_singer(singer)
    }

    fn legacy_mapping(&self) -> bool {
        self.inner.legacy_mapping()
    }

    fn set_up(&mut self, groups: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.inner.set_up(groups, ctx)?;
        // `Enumerable.Zip(groups, lyrics, ChangeLyric).Last()` throws on an empty part.
        anyhow::ensure!(!groups.is_empty(), "Sequence contains no elements");
        let lyrics: Vec<String> = groups.iter().map(|group| group[0].lyric.clone()).collect();
        let romanized = (self.romanize)(&lyrics);
        self.lyrics = groups
            .iter()
            .zip(lyrics)
            .zip(romanized)
            .map(|((group, lyric), romanized)| ((group[0].position, lyric), romanized))
            .collect();
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        prev: Option<&Note>,
        next: Option<&Note>,
        prev_neighbour: Option<&Note>,
        next_neighbour: Option<&Note>,
        prevs: &[Note],
        ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let notes = self.romanized_group(notes);
        let prevs = self.romanized_group(prevs);
        let prev = prev.map(|note| self.romanized(note));
        let next = next.map(|note| self.romanized(note));
        let prev_neighbour = prev_neighbour.map(|note| self.romanized(note));
        let next_neighbour = next_neighbour.map(|note| self.romanized(note));
        self.inner.process(
            &notes,
            prev.as_ref(),
            next.as_ref(),
            prev_neighbour.as_ref(),
            next_neighbour.as_ref(),
            &prevs,
            ctx,
        )
    }

    fn clean_up(&mut self) {
        self.inner.clean_up();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn romanize_converts_single_hanzi_and_keeps_other_lyrics() {
        let lyrics = strings(&["鸡", "ni", "tai", "美", "中国", "+"]);

        assert_eq!(romanize(&lyrics), strings(&["ji", "ni", "tai", "mei", "中国", "+"]));
    }

    #[test]
    fn romanize_jyutping_converts_to_cantonese() {
        let lyrics = strings(&["香", "港", "a"]);

        assert_eq!(romanize_jyutping(&lyrics), strings(&["hoeng", "gong", "a"]));
    }
}

//! `MachineLearningPhonemizer`: runs a timing model once per phrase in `set_up` and serves the stored
//! results from `process`.

use std::collections::HashMap;

use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext, PhonemizerResult};
use openutau_core::ustx::SingerRef;

/// Phonemes of one note, `(alias, tick relative to the note)`.
pub type NotePhonemes = Vec<(String, i32)>;

/// Results of a phrase, keyed by the tick position of each lyric note.
#[derive(Default)]
pub struct PartResults {
    pub phonemes: HashMap<i32, NotePhonemes>,
    /// Notes whose lyric the model did not recognise; an empty lyric means no phoneme was found.
    pub unrecognized_lyrics: HashMap<i32, String>,
}

pub trait MachineLearning: Send + 'static {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()>;

    /// Lyric romanization before the phrases are processed; identity by default.
    fn romanize(&self, lyrics: Vec<String>) -> Vec<String> {
        lyrics
    }

    /// Runs the timing model over one phrase of connected note groups.
    fn process_part(&mut self, phrase: &[Vec<Note>], ctx: &PhonemizerContext, results: &mut PartResults) -> anyhow::Result<()>;
}

pub struct MachineLearningPhonemizer<T: MachineLearning> {
    pub inner: T,
    results: PartResults,
    last_error: Option<String>,
}

impl<T: MachineLearning> MachineLearningPhonemizer<T> {
    pub fn new(inner: T) -> Self {
        MachineLearningPhonemizer { inner, results: PartResults::default(), last_error: None }
    }

    fn process_phrase(&mut self, phrase: &[Vec<Note>], ctx: &PhonemizerContext) {
        if let Err(e) = self.inner.process_part(phrase, ctx, &mut self.results) {
            let lyrics: Vec<&str> = phrase.iter().map(|g| g[0].lyric.as_str()).collect();
            log::error!("Failed to phonemize sentence {}: {e}", lyrics.join(" "));
            self.last_error = Some(e.to_string());
        }
    }
}

impl<T: MachineLearning> Phonemizer for MachineLearningPhonemizer<T> {
    fn set_singer(&mut self, singer: Option<SingerRef>) -> anyhow::Result<()> {
        self.inner.set_singer(singer)
    }

    fn set_up(&mut self, groups: &[Vec<Note>], ctx: &PhonemizerContext) -> anyhow::Result<()> {
        self.last_error = None;
        self.results = PartResults::default();
        if groups.is_empty() {
            return Ok(());
        }
        let lyrics = self.inner.romanize(groups.iter().map(|g| g[0].lyric.clone()).collect());
        let groups: Vec<Vec<Note>> = groups
            .iter()
            .zip(lyrics)
            .map(|(group, lyric)| {
                let mut group = group.clone();
                group[0].lyric = lyric;
                group
            })
            .collect();

        let mut phrase_start = 0;
        for i in 1..groups.len() {
            let connected = groups[i - 1].last().is_some_and(|n| n.end() == groups[i][0].position);
            if !connected {
                self.process_phrase(&groups[phrase_start..i], ctx);
                phrase_start = i;
            }
        }
        self.process_phrase(&groups[phrase_start..], ctx);
        Ok(())
    }

    fn process(
        &mut self,
        notes: &[Note],
        _prev: Option<&Note>,
        _next: Option<&Note>,
        _prev_neighbour: Option<&Note>,
        _next_neighbour: Option<&Note>,
        _prevs: &[Note],
        _ctx: &PhonemizerContext,
    ) -> anyhow::Result<PhonemizerResult> {
        let position = notes[0].position;
        if let Some(lyric) = self.results.unrecognized_lyrics.get(&position) {
            if lyric.is_empty() {
                anyhow::bail!("Phoneme not found for this note");
            }
            anyhow::bail!("Unrecognized phoneme \"{lyric}\"");
        }
        let Some(phonemes) = self.results.phonemes.get(&position) else {
            match &self.last_error {
                Some(cause) => anyhow::bail!("Phonemizer failed to process. {cause}"),
                None => anyhow::bail!("Part result not found"),
            }
        };
        Ok(PhonemizerResult { phonemes: phonemes.iter().map(|(alias, tick)| Phoneme::new(alias.clone(), *tick)).collect() })
    }

    fn clean_up(&mut self) {
        self.results = PartResults::default();
    }
}

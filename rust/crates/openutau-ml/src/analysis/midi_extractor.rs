//! Audio to notes (C# `Analysis/MidiExtractor.cs`): slices a wave part at its silences, runs a
//! transcription model per chunk (or per batch of chunks), and lays the notes out in a voice part.

use openutau_core::ustx::{UProject, UVoicePart, UWavePart};

use super::audio_slicer::{self, Chunk};
use super::transcribed_note::TranscribedNote;
use super::{resample, to_mono_range};

/// A transcription stopped by [`MidiExtractor::interrupt`] (C# `OperationCanceledException`).
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Transcription cancelled.")
    }
}

impl std::error::Error for Cancelled {}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BatchingStrategy {
    /// 0 for no limit.
    pub max_batch_size: usize,
    /// Seconds of padded audio per batch; 0 for no limit.
    pub max_batch_duration: f32,
}

/// Chunks longer than this are likely accompaniment rather than a vocal take.
pub const LONG_CHUNK_THRESHOLD_SECONDS: f64 = 30.0;

pub trait MidiExtractor: Send + Sync {
    type Options: Default;

    fn expected_sample_rate(&self) -> u32;

    fn supports_batch(&self) -> bool {
        false
    }

    /// Mono samples at [`MidiExtractor::expected_sample_rate`].
    fn transcribe_waveform(&self, samples: &[f32], options: &Self::Options) -> anyhow::Result<Vec<TranscribedNote>>;

    fn transcribe_waveform_batch(&self, batch: &[&[f32]], options: &Self::Options) -> anyhow::Result<Vec<Vec<TranscribedNote>>> {
        batch.iter().map(|samples| self.transcribe_waveform(samples, options)).collect()
    }

    /// Stops a transcription running on another thread.
    fn interrupt(&self) {}

    /// The notes of `wave_part` as a voice part at the same position, or `None` when cancelled or
    /// when `confirm` declines a chunk longer than [`LONG_CHUNK_THRESHOLD_SECONDS`].
    /// `progress` gets processed and total seconds.
    fn transcribe(
        &self,
        project: &UProject,
        wave_part: &UWavePart,
        options: Option<Self::Options>,
        batching: Option<BatchingStrategy>,
        confirm: Option<&dyn Fn() -> bool>,
        progress: &dyn Fn(i32, i32),
    ) -> anyhow::Result<Option<UVoicePart>> {
        match transcribe(self, project, wave_part, options.unwrap_or_default(), batching, confirm, progress) {
            Err(e) if e.is::<Cancelled>() => Ok(None),
            other => other,
        }
    }
}

fn transcribe<E: MidiExtractor + ?Sized>(
    extractor: &E,
    project: &UProject,
    wave_part: &UWavePart,
    options: E::Options,
    batching: Option<BatchingStrategy>,
    confirm: Option<&dyn Fn() -> bool>,
    progress: &dyn Fn(i32, i32),
) -> anyhow::Result<Option<UVoicePart>> {
    let expected_rate = extractor.expected_sample_rate();
    let samples = wave_part.samples.as_deref().map(Vec::as_slice).unwrap_or_default();
    let channels = wave_part.channels.max(1) as usize;
    let mono = to_mono_range(samples, 0, samples.len() / channels, channels);
    let mut chunks = audio_slicer::slice(&resample(&mono, wave_part.sample_rate as u32, audio_slicer::SAMPLE_RATE));
    if audio_slicer::SAMPLE_RATE != expected_rate {
        for chunk in &mut chunks {
            chunk.samples = resample(&chunk.samples, audio_slicer::SAMPLE_RATE, expected_rate);
        }
    }
    let seconds = |chunk: &Chunk| chunk.samples.len() as f64 / expected_rate as f64;

    if let Some(confirm) = confirm {
        if chunks.iter().any(|c| seconds(c) > LONG_CHUNK_THRESHOLD_SECONDS) && !confirm() {
            return Ok(None);
        }
    }

    let total_seconds = chunks.iter().map(seconds).sum::<f64>() as i32;
    let mut processed_seconds = 0.0;
    let mut notes_by_chunk: Vec<Vec<TranscribedNote>> = vec![Vec::new(); chunks.len()];
    match batching.filter(|_| extractor.supports_batch()) {
        Some(strategy) => {
            let lengths: Vec<usize> = chunks.iter().map(|c| c.samples.len()).collect();
            for batch in form_batches(&lengths, expected_rate, strategy) {
                let batch_samples: Vec<&[f32]> = batch.iter().map(|&i| chunks[i].samples.as_slice()).collect();
                let batch_notes = extractor.transcribe_waveform_batch(&batch_samples, &options)?;
                for (&i, notes) in batch.iter().zip(batch_notes) {
                    notes_by_chunk[i] = notes;
                }
                processed_seconds += batch.iter().map(|&i| seconds(&chunks[i])).sum::<f64>();
                progress(processed_seconds as i32, total_seconds);
            }
        }
        None => {
            for (i, chunk) in chunks.iter().enumerate() {
                notes_by_chunk[i] = extractor.transcribe_waveform(&chunk.samples, &options)?;
                processed_seconds += seconds(chunk);
                progress(processed_seconds as i32, total_seconds);
            }
        }
    }

    let time_axis = &project.time_axis;
    let part_offset_ms = time_axis.tick_pos_to_ms_pos(wave_part.position as f64);
    let mut part = UVoicePart { position: wave_part.position, duration: wave_part.duration, ..Default::default() };
    let mut curr_ms = part_offset_ms;
    for (chunk, notes) in chunks.iter().zip(&notes_by_chunk) {
        curr_ms = chunk.offset_ms + part_offset_ms;
        for note in notes {
            let note_ms = note.duration_seconds as f64 * 1000.0;
            if note.voiced {
                let position = time_axis.ms_pos_to_tick_pos(curr_ms);
                let duration = time_axis.ms_pos_to_tick_pos(curr_ms + note_ms) - position;
                if duration > 0 {
                    let tone = (note.score as f64).round_ties_even() as i32;
                    part.notes.push(project.create_note_at(tone, position - wave_part.position, duration));
                }
            }
            curr_ms += note_ms;
        }
    }
    let end_tick = time_axis.ms_pos_to_tick_pos(curr_ms);
    if end_tick > part.end() {
        part.duration = end_tick - part.position;
    }
    Ok(Some(part))
}

/// Chunk indices grouped shortest first. Every item in a batch is padded to the batch's longest,
/// so a batch's cost is its size times its longest chunk; a lone chunk over the limit still runs.
fn form_batches(lengths: &[usize], sample_rate: u32, strategy: BatchingStrategy) -> Vec<Vec<usize>> {
    let mut sorted: Vec<usize> = (0..lengths.len()).collect();
    sorted.sort_by_key(|&i| lengths[i]);
    let mut batches = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut longest = 0.0f32;
    for i in sorted {
        let duration = lengths[i] as f32 / sample_rate as f32;
        let is_full = strategy.max_batch_size > 0 && current.len() >= strategy.max_batch_size;
        let padded = (current.len() + 1) as f32 * longest.max(duration);
        let would_exceed = strategy.max_batch_duration > 0.0 && padded > strategy.max_batch_duration;
        if !current.is_empty() && (is_full || would_exceed) {
            batches.push(std::mem::take(&mut current));
            longest = 0.0;
        }
        current.push(i);
        longest = longest.max(duration);
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn batches_hold_at_most_max_batch_size_chunks_shortest_first() {
        let batches = form_batches(&[3, 1, 2, 4, 5], 1, BatchingStrategy { max_batch_size: 2, max_batch_duration: 0.0 });

        assert_eq!(batches, vec![vec![1, 2], vec![0, 3], vec![4]]);
    }

    #[test]
    fn batches_stay_under_their_padded_duration_except_a_lone_long_chunk() {
        let batches = form_batches(&[1, 1, 3, 10], 1, BatchingStrategy { max_batch_size: 0, max_batch_duration: 4.0 });

        assert_eq!(batches, vec![vec![0, 1], vec![2], vec![3]]);
    }

    struct OneNotePerChunk;

    impl MidiExtractor for OneNotePerChunk {
        type Options = ();

        fn expected_sample_rate(&self) -> u32 {
            44100
        }

        fn transcribe_waveform(&self, samples: &[f32], _: &()) -> anyhow::Result<Vec<TranscribedNote>> {
            Ok(vec![TranscribedNote::new(samples.len() as f32 / 44100.0, 60.4, true)])
        }
    }

    struct Interrupted;

    impl MidiExtractor for Interrupted {
        type Options = ();

        fn expected_sample_rate(&self) -> u32 {
            44100
        }

        fn transcribe_waveform(&self, _: &[f32], _: &()) -> anyhow::Result<Vec<TranscribedNote>> {
            Err(Cancelled.into())
        }
    }

    fn wave_part(seconds: f64) -> UWavePart {
        let samples: Vec<f32> = (0..(seconds * 44100.0) as usize).map(|i| (i as f64 * 0.05).sin() as f32 * 0.5).collect();
        UWavePart { samples: Some(Arc::new(samples)), channels: 1, sample_rate: 44100, ..Default::default() }
    }

    #[test]
    fn a_steady_tone_becomes_one_rounded_note_spanning_it() {
        let project = UProject::default();

        let part = OneNotePerChunk.transcribe(&project, &wave_part(2.0), None, None, None, &|_, _| {}).unwrap().unwrap();

        assert_eq!(part.notes.len(), 1);
        assert_eq!(part.notes[0].tone, 60);
        assert_eq!(part.notes[0].position, 0);
        assert_eq!(part.notes[0].duration, 1920);
    }

    #[test]
    fn a_cancelled_transcription_returns_no_part() {
        let project = UProject::default();

        let part = Interrupted.transcribe(&project, &wave_part(1.0), None, None, None, &|_, _| {}).unwrap();

        assert!(part.is_none());
    }

    #[test]
    fn a_declined_long_chunk_returns_no_part() {
        let project = UProject::default();

        let part = OneNotePerChunk.transcribe(&project, &wave_part(31.0), None, None, Some(&|| false), &|_, _| {}).unwrap();

        assert!(part.is_none());
    }
}

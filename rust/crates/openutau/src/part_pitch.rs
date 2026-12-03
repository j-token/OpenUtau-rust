//! `MainWindow.ApplyPitchFrom`: the window of a wave part's audio that RMVPE reads for a voice
//! part, and the detected pitch resampled onto the voice part's timeline.

use openutau_core::ustx::{UProject, UVoicePart, UWavePart};

/// Audio read on each side of the voice part, so pitch at its edges has context.
const CONTEXT_MS: f64 = 1000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PitchWindow {
    pub source_start_ms: f64,
    pub source_skip_ms: f64,
    pub target_start_ms: f64,
    pub target_duration_ms: f64,
    /// The range of the source file to transcribe.
    pub file_start_ms: f64,
    pub file_end_ms: f64,
}

/// `None` when the voice part lies outside the audio (`context.part.nopitchregion`).
pub fn pitch_window(project: &UProject, target: &UVoicePart, source: &UWavePart) -> Option<PitchWindow> {
    let time_axis = &project.time_axis;
    let source_start_ms = time_axis.tick_pos_to_ms_pos(source.position as f64);
    let source_skip_ms = source.skip_ms(time_axis);
    let target_start_ms = time_axis.tick_pos_to_ms_pos(target.position as f64);
    let target_end_ms = time_axis.tick_pos_to_ms_pos(target.end() as f64);
    let file_start_ms = (target_start_ms - source_start_ms + source_skip_ms - CONTEXT_MS).max(0.0);
    let file_end_ms = source.file_duration_ms.min(target_end_ms - source_start_ms + source_skip_ms + CONTEXT_MS);
    if file_end_ms <= file_start_ms {
        return None;
    }
    Some(PitchWindow {
        source_start_ms,
        source_skip_ms,
        target_start_ms,
        target_duration_ms: target_end_ms - target_start_ms,
        file_start_ms,
        file_end_ms: file_end_ms.max(0.0),
    })
}

/// The detected MIDI pitch at each frame of the voice part, NaN outside the transcribed range.
pub fn target_pitch(window: &PitchWindow, frame_ms: f64, source_pitch: &[f32]) -> Vec<f32> {
    let frames = (window.target_duration_ms / frame_ms).ceil() as usize + 1;
    (0..frames)
        .map(|i| {
            let absolute_ms = window.target_start_ms + i as f64 * frame_ms;
            let file_ms = absolute_ms - window.source_start_ms + window.source_skip_ms;
            let index = ((file_ms - window.file_start_ms) / frame_ms).round_ties_even();
            if index >= 0.0 && (index as usize) < source_pitch.len() {
                source_pitch[index as usize]
            } else {
                f32::NAN
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(target_start_ms: f64, file_start_ms: f64) -> PitchWindow {
        PitchWindow {
            source_start_ms: 0.0,
            source_skip_ms: 0.0,
            target_start_ms,
            target_duration_ms: 20.0,
            file_start_ms,
            file_end_ms: 5000.0,
        }
    }

    #[test]
    fn a_target_starting_after_the_window_start_reads_the_later_frames() {
        let pitch = target_pitch(&window(1020.0, 20.0), 10.0, &(0..200).map(|i| i as f32).collect::<Vec<_>>());

        assert_eq!(pitch, vec![100.0, 101.0, 102.0]);
    }

    #[test]
    fn frames_past_the_transcribed_pitch_are_nan() {
        let pitch = target_pitch(&window(0.0, 0.0), 10.0, &[60.0, 61.0]);

        assert_eq!(pitch[..2], [60.0, 61.0]);
        assert!(pitch[2].is_nan());
    }
}

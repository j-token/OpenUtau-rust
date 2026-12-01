//! RMVPE pitch transcription (C# `Analysis/Rmvpe.cs`): f0 of a wave part, and a PITD curve that
//! fits a voice part's notes to it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::bail;
use parking_lot::Mutex;

use openutau_core::ustx::{abbr, UCurve, UProject, UVoicePart, UWavePart, CURVE_INTERVAL};
use openutau_core::util::path_manager::PathManager;
use ort::session::{RunOptions, Session};

use crate::onnx::{self, OnnxRunnerChoice};
use crate::package::{self, RMVPE_PACKAGE_ID};

use super::{resample, to_mono_range};

const MEDIAN_WINDOW_RADIUS: usize = 2;
const ADAPTIVE_SPIKE_THRESHOLD_CENTS: f64 = 75.0;
const ADAPTIVE_SPIKE_BLEND: f64 = 0.7;
const MAX_FILLED_GAP_STEPS: i32 = 12;
const MAX_EDGE_TRIM_MS: f64 = 25.0;
const MAX_EDGE_TRIM_RATIO: f64 = 0.15;

#[derive(Clone, Debug, PartialEq)]
pub struct RmvpeResult {
    pub time_step_seconds: f64,
    /// NaN where unvoiced; [`RmvpeTranscriber::infer`] interpolates over those.
    pub midi_pitch: Vec<f32>,
}

/// The PITD curve before and after [`RmvpeResult::apply_to_part`], for the caller's undoable
/// command (C# `MergedSetCurveCommand`). `None` old values mean the part had no PITD curve.
#[derive(Clone, Debug, PartialEq)]
pub struct PitchCurveEdit {
    pub old_xs: Option<Vec<i32>>,
    pub old_ys: Option<Vec<i32>>,
    pub new_xs: Vec<i32>,
    pub new_ys: Vec<i32>,
}

#[derive(Clone, Copy)]
struct PitchPoint {
    x: i32,
    y: i32,
}

struct NoteSegment {
    onset_ms: f64,
    duration_ms: f64,
    midi: i32,
}

fn median_filter(values: &[i32]) -> Vec<i32> {
    (0..values.len())
        .map(|i| {
            let mut window = values[i.saturating_sub(MEDIAN_WINDOW_RADIUS)..=(i + MEDIAN_WINDOW_RADIUS).min(values.len() - 1)].to_vec();
            window.sort_unstable();
            window[window.len() / 2]
        })
        .collect()
}

fn adaptive_smooth(values: Vec<i32>) -> Vec<i32> {
    let mut result = values;
    for i in 1..result.len().saturating_sub(1) {
        let neighbor_average = (result[i - 1] + result[i + 1]) as f64 / 2.0;
        let delta = result[i] as f64 - neighbor_average;
        if delta.abs() <= ADAPTIVE_SPIKE_THRESHOLD_CENTS {
            continue;
        }
        result[i] = (result[i] as f64 - delta * ADAPTIVE_SPIKE_BLEND).round_ties_even() as i32;
    }
    result
}

fn fill_short_gaps(points: &[PitchPoint]) -> Vec<PitchPoint> {
    let Some(&first) = points.first() else {
        return Vec::new();
    };
    let mut expanded = vec![first];
    for &current in &points[1..] {
        let prev = *expanded.last().unwrap();
        let gap_steps = ((current.x - prev.x) / CURVE_INTERVAL - 1).max(0);
        if gap_steps > 0 && gap_steps <= MAX_FILLED_GAP_STEPS {
            for step in 1..=gap_steps {
                let ratio = step as f64 / (gap_steps + 1) as f64;
                expanded.push(PitchPoint {
                    x: prev.x + step * CURVE_INTERVAL,
                    y: (prev.y as f64 + (current.y - prev.y) as f64 * ratio).round_ties_even() as i32,
                });
            }
        }
        expanded.push(current);
    }
    expanded
}

fn flush_pending_points(curve: &mut UCurve, points: &[PitchPoint], default_value: i32) -> usize {
    if points.is_empty() {
        return 0;
    }
    let processed = fill_short_gaps(points);
    let raw_ys: Vec<i32> = processed.iter().map(|p| p.y).collect();
    let smoothed_ys = adaptive_smooth(median_filter(&raw_ys));
    let mut last: Option<(i32, i32)> = None;
    for (point, &y) in processed.iter().zip(&smoothed_ys) {
        let (last_x, last_y) = last.unwrap_or((point.x, y));
        curve.set(point.x, y, last_x, last_y, default_value);
        last = Some((point.x, y));
    }
    processed.len()
}

impl RmvpeResult {
    /// The part's PITD curve with the transcribed pitch written over its notes, or `None` when
    /// nothing was written.
    pub fn apply_to_part(&self, project: &UProject, part: &UVoicePart, offset_ms: f64) -> Option<PitchCurveEdit> {
        let mut notes: Vec<_> = part.notes.iter().collect();
        notes.sort_by_key(|n| n.position);
        let notes: Vec<NoteSegment> = notes
            .iter()
            .map(|note| {
                let onset_ms = project.time_axis.tick_pos_to_ms_pos((part.position + note.position) as f64);
                let end_ms = project.time_axis.tick_pos_to_ms_pos((part.position + note.end()) as f64);
                NoteSegment { onset_ms, duration_ms: end_ms - onset_ms, midi: note.tone }
            })
            .collect();
        let descriptor = project.expressions.get(abbr::PITD);
        let Some(descriptor) = descriptor.filter(|_| !self.midi_pitch.is_empty() && !notes.is_empty()) else {
            log::info!(
                "RMVPE apply skipped. pitch={} notes={} hasPITD={}",
                self.midi_pitch.len(),
                notes.len(),
                project.expressions.contains_key(abbr::PITD)
            );
            return None;
        };
        let default_value = descriptor.default_value as i32;
        let frame_ms = self.time_step_seconds * 1000.0;
        let part_start_ms = project.time_axis.tick_pos_to_ms_pos(part.position as f64);
        let existing = part.curves.iter().find(|c| c.abbr == abbr::PITD);
        let mut curve = existing.cloned().unwrap_or_else(|| UCurve::new(abbr::PITD));
        let mut pending: Vec<PitchPoint> = Vec::new();
        let mut pending_note: Option<usize> = None;
        let mut note_index = 0;
        let mut total_points = 0;
        for (i, &midi_pitch) in self.midi_pitch.iter().enumerate() {
            let absolute_ms = part_start_ms + i as f64 * frame_ms + offset_ms;
            while note_index + 1 < notes.len() && notes[note_index].onset_ms + notes[note_index].duration_ms <= absolute_ms {
                note_index += 1;
            }
            let note = &notes[note_index];
            if !pending.is_empty() && pending_note != Some(note_index) {
                total_points += flush_pending_points(&mut curve, &pending, default_value);
                pending.clear();
                pending_note = None;
            }
            let is_in_note = note.onset_ms <= absolute_ms && absolute_ms < note.onset_ms + note.duration_ms;
            if !is_in_note || midi_pitch.is_nan() {
                continue;
            }
            let note_offset_ms = absolute_ms - note.onset_ms;
            let edge_trim_ms = MAX_EDGE_TRIM_MS.min(note.duration_ms * MAX_EDGE_TRIM_RATIO);
            let near_an_edge = note_offset_ms < edge_trim_ms || note.duration_ms - note_offset_ms <= edge_trim_ms;
            if note.duration_ms > edge_trim_ms * 2.0 && near_an_edge {
                continue;
            }
            let x = project.time_axis.ms_pos_to_tick_pos(absolute_ms) - part.position;
            let cents = ((midi_pitch as f64 - note.midi as f64) * 100.0).clamp(descriptor.min as f64, descriptor.max as f64);
            let point = PitchPoint {
                x: (x as f64 / CURVE_INTERVAL as f64).round_ties_even() as i32 * CURVE_INTERVAL,
                y: cents.round_ties_even() as i32,
            };
            pending_note = Some(note_index);
            match pending.last_mut() {
                Some(last) if last.x == point.x => *last = point,
                _ => pending.push(point),
            }
        }
        total_points += flush_pending_points(&mut curve, &pending, default_value);
        curve.simplify(descriptor);
        log::info!("RMVPE applied pitch curve. points={total_points}");
        (total_points > 0).then(|| PitchCurveEdit {
            old_xs: existing.map(|c| c.xs.clone()),
            old_ys: existing.map(|c| c.ys.clone()),
            new_xs: curve.xs,
            new_ys: curve.ys,
        })
    }
}

pub struct RmvpeTranscriber {
    session: Mutex<Session>,
    waveform_input: String,
    threshold_input: String,
    f0_output: String,
    uv_output: String,
    run_options: RunOptions,
    interrupted: AtomicBool,
}

impl RmvpeTranscriber {
    const SAMPLE_RATE: u32 = 16000;
    const HOP_LENGTH: u32 = 160;
    const THRESHOLD: f32 = 0.03;

    pub fn new() -> anyhow::Result<Self> {
        let model_path = Self::model_path();
        if !model_path.is_file() {
            return Err(package::missing_package(&[RMVPE_PACKAGE_ID]));
        }
        log::info!("RMVPE loading model from {}", model_path.display());
        let session = onnx::session_from_file(&model_path, OnnxRunnerChoice::Cpu)?;
        let inputs: Vec<String> = session.inputs().iter().map(|i| i.name().to_string()).collect();
        let outputs: Vec<String> = session.outputs().iter().map(|o| o.name().to_string()).collect();
        let named = |names: &[String], name: &str, fallback: usize| -> Option<String> {
            names.iter().find(|n| n.eq_ignore_ascii_case(name)).or_else(|| names.get(fallback)).cloned()
        };
        let (Some(waveform_input), Some(f0_output)) = (named(&inputs, "waveform", 0), named(&outputs, "f0", 0)) else {
            bail!("RMVPE model must expose a waveform input and an f0 output.");
        };
        let Some(threshold_input) = named(&inputs, "threshold", 1) else {
            bail!("RMVPE model must expose a threshold input.");
        };
        let Some(uv_output) = named(&outputs, "uv", 1) else {
            bail!("RMVPE model must expose a uv output.");
        };
        log::info!(
            "RMVPE session ready. inputWaveform={waveform_input} inputThreshold={threshold_input} outputF0={f0_output} outputUv={uv_output}"
        );
        Ok(Self { session: Mutex::new(session), waveform_input, threshold_input, f0_output, uv_output, run_options: RunOptions::new()?, interrupted: AtomicBool::new(false) })
    }

    pub fn is_installed() -> bool {
        Self::model_path().is_file()
    }

    pub fn model_path() -> PathBuf {
        let dependencies = PathManager::inst().dependency_path();
        let candidates = [dependencies.join("rmvpe").join("rmvpe.onnx"), dependencies.join("RMVPE").join("rmvpe.onnx")];
        candidates.iter().find(|p| p.is_file()).cloned().unwrap_or_else(|| candidates[0].clone())
    }

    /// The part's pitch between `start_ms` and `end_ms` (0 for the part's start and end), or `None`
    /// for an empty range or after [`RmvpeTranscriber::interrupt`].
    pub fn infer(&self, wave_part: &UWavePart, start_ms: f64, end_ms: f64) -> anyhow::Result<Option<RmvpeResult>> {
        let Some(samples) = wave_part.samples.as_ref() else {
            return Ok(None);
        };
        let channels = wave_part.channels.max(1) as usize;
        let total_samples = samples.len() / channels;
        let sample_at = |ms: f64| ((ms * wave_part.sample_rate as f64 / 1000.0) as i64).clamp(0, total_samples as i64) as usize;
        let start = if start_ms > 0.0 { sample_at(start_ms) } else { 0 };
        let end = if end_ms > 0.0 { sample_at(end_ms).max(start) } else { total_samples };
        if end <= start {
            return Ok(None);
        }
        let mono = to_mono_range(samples, start, end, channels);
        let waveform: Vec<f32> = resample(&mono, wave_part.sample_rate as u32, Self::SAMPLE_RATE).into_iter().map(|v| v.clamp(-1.0, 1.0)).collect();
        let waveform_len = waveform.len();

        let mut session = self.session.lock();
        let outputs = session.run_with_options(
            vec![
                (self.waveform_input.as_str(), onnx::tensor(&[1, waveform_len], waveform)?),
                (self.threshold_input.as_str(), onnx::scalar_tensor(Self::THRESHOLD)?),
            ],
            &self.run_options,
        );
        let outputs = match outputs {
            Ok(outputs) => outputs,
            Err(_) if self.is_interrupted() => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let f0 = onnx::extract::<f32>(onnx::output(&outputs, &self.f0_output)?)?;
        let uv = onnx::extract::<bool>(onnx::output(&outputs, &self.uv_output)?)?;
        if f0.len() != uv.len() {
            bail!("Unexpected RMVPE output sizes: f0={}, uv={}", f0.len(), uv.len());
        }
        Ok(Some(RmvpeResult {
            time_step_seconds: Self::HOP_LENGTH as f64 / Self::SAMPLE_RATE as f64,
            midi_pitch: interpolated_midi_pitch(&f0, &uv),
        }))
    }

    pub fn interrupt(&self) {
        self.interrupted.store(true, Ordering::SeqCst);
        if let Err(e) = self.run_options.terminate() {
            log::warn!("Failed to interrupt RMVPE: {e}");
        }
    }

    fn is_interrupted(&self) -> bool {
        self.interrupted.load(Ordering::SeqCst)
    }
}

fn interpolated_midi_pitch(f0: &[f32], uv: &[bool]) -> Vec<f32> {
    let mut midi: Vec<f32> = f0
        .iter()
        .zip(uv)
        .map(|(&f, &unvoiced)| if !unvoiced && f > 0.0 { (69.0 + 12.0 * (f as f64 / 440.0).log2()) as f32 } else { f32::NAN })
        .collect();
    interpolate_midi_pitch(&mut midi);
    midi
}

/// Holds the first voiced value before it and the last after it, and joins voiced values across
/// unvoiced gaps linearly.
fn interpolate_midi_pitch(midi: &mut [f32]) {
    let Some(first_voiced) = midi.iter().position(|v| !v.is_nan()) else {
        return;
    };
    let first = midi[first_voiced];
    midi[..first_voiced].fill(first);
    let mut previous_voiced = first_voiced;
    let mut index = first_voiced + 1;
    while index < midi.len() {
        if !midi[index].is_nan() {
            previous_voiced = index;
            index += 1;
            continue;
        }
        let gap_start = index;
        while index < midi.len() && midi[index].is_nan() {
            index += 1;
        }
        if index < midi.len() {
            let (left, right) = (midi[previous_voiced], midi[index]);
            let gap_length = index - previous_voiced;
            for i in 1..gap_length {
                midi[previous_voiced + i] = left + (right - left) * (i as f32 / gap_length as f32);
            }
            previous_voiced = index;
        } else {
            let last = midi[previous_voiced];
            midi[gap_start..].fill(last);
        }
    }
}

#[cfg(test)]
mod tests {
    use openutau_core::ustx::{UExpressionDescriptor, UExpressionType};

    use super::*;

    #[test]
    fn unvoiced_frames_are_held_at_the_ends_and_interpolated_between() {
        let mut midi = vec![f32::NAN, 60.0, f32::NAN, f32::NAN, 63.0, f32::NAN];

        interpolate_midi_pitch(&mut midi);

        assert_eq!(midi, vec![60.0, 60.0, 61.0, 62.0, 63.0, 63.0]);
    }

    #[test]
    fn a_silent_track_stays_unvoiced() {
        let midi = interpolated_midi_pitch(&[0.0, 0.0], &[true, true]);

        assert!(midi.iter().all(|v| v.is_nan()));
    }

    #[test]
    fn f0_converts_to_midi_where_voiced() {
        let midi = interpolated_midi_pitch(&[440.0, 880.0, 1.0], &[false, false, true]);

        assert_eq!(midi, vec![69.0, 81.0, 81.0]);
    }

    #[test]
    fn a_lone_spike_is_pulled_toward_its_neighbors() {
        assert_eq!(adaptive_smooth(vec![0, 200, 0]), vec![0, 60, 0]);
        assert_eq!(adaptive_smooth(vec![0, 50, 0]), vec![0, 50, 0]);
    }

    #[test]
    fn short_gaps_are_filled_on_the_curve_interval() {
        let filled = fill_short_gaps(&[PitchPoint { x: 0, y: 0 }, PitchPoint { x: 20, y: 30 }]);

        assert_eq!(filled.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>(), vec![(0, 0), (5, 8), (10, 15), (15, 22), (20, 30)]);
    }

    fn project_with_pitd() -> UProject {
        let mut project = UProject::default();
        project.register_expression(UExpressionDescriptor {
            name: "pitch deviation".into(),
            abbr: abbr::PITD.into(),
            kind: UExpressionType::Curve,
            min: -1200.0,
            max: 1200.0,
            ..Default::default()
        });
        project
    }

    #[test]
    fn a_steady_pitch_a_semitone_up_writes_100_cents_inside_the_note() {
        let project = project_with_pitd();
        let mut part = UVoicePart::default();
        part.notes.push(project.create_note_at(60, 0, 960));
        let result = RmvpeResult { time_step_seconds: 0.01, midi_pitch: vec![61.0; 100] };

        let edit = result.apply_to_part(&project, &part, 0.0).unwrap();

        assert_eq!(edit.old_xs, None);
        assert!(edit.new_ys.iter().any(|&y| y == 100));
        assert!(edit.new_ys.iter().all(|&y| y == 0 || y == 100));
    }

    #[test]
    #[ignore = "needs the rmvpe package installed"]
    fn the_installed_model_tracks_a_440_hz_tone_as_midi_69() {
        let transcriber = RmvpeTranscriber::new().unwrap();
        let samples: Vec<f32> = (0..44100).map(|i| (0.3 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44100.0).sin()) as f32).collect();
        let part = UWavePart { samples: Some(std::sync::Arc::new(samples)), channels: 1, sample_rate: 44100, ..Default::default() };

        let result = transcriber.infer(&part, 0.0, 0.0).unwrap().unwrap();

        let middle = result.midi_pitch[result.midi_pitch.len() / 2];
        assert!((middle - 69.0).abs() < 0.5, "{middle}");
    }

    #[test]
    fn without_notes_nothing_is_written() {
        let project = project_with_pitd();
        let part = UVoicePart::default();
        let result = RmvpeResult { time_step_seconds: 0.01, midi_pitch: vec![61.0; 100] };

        assert_eq!(result.apply_to_part(&project, &part, 0.0), None);
    }
}

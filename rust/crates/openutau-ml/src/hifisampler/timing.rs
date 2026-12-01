// Ported from hifisampler's backend/resampler.py (https://github.com/openhachimi/hifisampler),
// licensed under the Apache License 2.0; see LICENSE in OpenUtau.Core/Classic/Hifisampler.
// Modified for OpenUtau: translated to Rust, reading OpenUtau's resampler arguments.

use std::collections::HashMap;

use openutau_worldline::synth::SynthRequestError;

use super::config::HifiSamplerConfig;
use super::dsp::{interp_akima, interp_linear, interval, reflect_index};
use super::features::SourceCurves;

/// The consonant reaches the cutoff, so there is nothing to stretch or loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsonantExceedsCutoff;

impl std::fmt::Display for ConsonantExceedsCutoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Oto error: consonant exceeds cutoff")
    }
}

impl std::error::Error for ConsonantExceedsCutoff {}

/// A note's flags, the first occurrence of each, as hifisampler parses them.
#[derive(Clone, Debug, Default)]
pub struct Flags {
    values: HashMap<String, Option<i32>>,
}

impl Flags {
    pub fn new(flags: &[(String, Option<i32>, String)]) -> Self {
        let mut values = HashMap::new();
        for (name, value, _) in flags {
            values.entry(name.clone()).or_insert(*value);
        }
        Self { values }
    }

    pub fn has(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<i32> {
        self.values.get(name).copied().flatten()
    }
}

/// The time map of Resampler.resample (C# `HifiNoteTiming`): velocity-scaled consonant,
/// stretched (or looped) vowel, mel frames cut to the note plus `fill` on each side. Times in
/// seconds; the "//" floor divisions of the Python are `floor`.
#[derive(Clone, Debug)]
pub struct NoteTiming {
    pub thop_origin: f64,
    pub thop: f64,
    pub vel: f64,
    pub start: f64,
    pub end: f64,
    pub con: f64,
    pub length_req: f64,
    pub is_loop: bool,
    pub con_frame: usize,
    pub end_frame: usize,
    pub pad_loop_size: f64,
    /// The source frames from the consonant end to the cutoff that the loop reflects.
    pub loop_frames: usize,
    /// The source's analysis frames (before any loop).
    pub source_frame_count: usize,
    pub stretch_length: f64,
    pub total_time: f64,
    pub scaling_ratio: f64,
    pub stretched_n_frames: f64,
    pub cut_left_mel_frames: f64,
    pub cut_right_mel_frames: f64,
    pub new_start: f64,
    pub new_end: f64,
    t_area_origin: Vec<f64>,
}

fn frame_times(frames: usize, thop_origin: f64) -> Vec<f64> {
    (0..frames).map(|i| i as f64 * thop_origin + thop_origin / 2.0).collect()
}

impl NoteTiming {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: &HifiSamplerConfig,
        mel_frames: usize,
        velocity: i32,
        offset: f64,
        consonant: f64,
        cutoff: f64,
        length: f64,
        is_loop: bool,
    ) -> anyhow::Result<Self> {
        let thop_origin = config.origin_hop_size as f64 / config.sample_rate as f64;
        let thop = config.hop_size as f64 / config.sample_rate as f64;
        let fill = config.fill as f64;
        let mut t_area_origin = frame_times(mel_frames, thop_origin);
        let mut total_time = t_area_origin.last().copied().unwrap_or(0.0) + thop_origin / 2.0;

        let vel = 2f64.powf(1.0 - velocity as f64 / 100.0);
        let start = offset / 1000.0;
        let end = if cutoff < 0.0 { start - cutoff / 1000.0 } else { total_time - cutoff / 1000.0 };
        let con = start + consonant / 1000.0;
        if end <= start {
            return Err(SynthRequestError::CutOffBeforeOffset.into());
        }
        if end <= con {
            return Err(ConsonantExceedsCutoff.into());
        }
        // hifisampler reads the length argument as an int.
        let length_req = (length as i32) as f64 / 1000.0;
        let mut stretch_length = end - con;

        let (mut con_frame, mut end_frame, mut pad_loop_size, mut loop_frames) = (0, 0, 0.0, 0);
        if is_loop {
            con_frame = ((con + thop_origin / 2.0) / thop_origin).floor() as usize;
            end_frame = ((end + thop_origin / 2.0) / thop_origin).floor() as usize;
            pad_loop_size = (length_req / thop_origin).floor() + 1.0;
            let looped = end_frame.min(mel_frames) as i64 - con_frame as i64;
            if looped <= 0 {
                return Err(ConsonantExceedsCutoff.into());
            }
            loop_frames = looped as usize;
            stretch_length = pad_loop_size * thop_origin;
            t_area_origin = frame_times(con_frame + loop_frames + pad_loop_size as usize, thop_origin);
            total_time = t_area_origin.last().copied().unwrap_or(0.0) + thop_origin / 2.0;
        }

        let scaling_ratio = if stretch_length < length_req { length_req / stretch_length } else { 1.0 };
        let stretched_n_frames = ((con * vel + (total_time - con) * scaling_ratio) / thop).floor() + 1.0;

        let start_left_mel_frames = ((start * vel + thop / 2.0) / thop).floor();
        let cut_left_mel_frames = if start_left_mel_frames > fill { start_left_mel_frames - fill } else { 0.0 };
        let end_right_mel_frames = stretched_n_frames - ((length_req + con * vel + thop / 2.0) / thop).floor();
        let cut_right_mel_frames = if end_right_mel_frames > fill { end_right_mel_frames - fill } else { 0.0 };

        Ok(Self {
            thop_origin,
            thop,
            vel,
            start,
            end,
            con,
            length_req,
            is_loop,
            con_frame,
            end_frame,
            pad_loop_size,
            loop_frames,
            source_frame_count: mel_frames,
            stretch_length,
            total_time,
            scaling_ratio,
            stretched_n_frames,
            cut_left_mel_frames,
            cut_right_mel_frames,
            new_start: start * vel - cut_left_mel_frames * thop,
            new_end: (length_req + con * vel) - cut_left_mel_frames * thop,
            t_area_origin,
        })
    }

    fn last_source_time(&self) -> f64 {
        self.t_area_origin.last().copied().unwrap_or(0.0)
    }

    /// The analysis times (seconds) of the vocoder frames: stretch(), clipped to the source.
    pub fn source_times(&self) -> Vec<f64> {
        let first = self.cut_left_mel_frames as i64;
        let last = (self.stretched_n_frames - self.cut_right_mel_frames) as i64;
        (first..last.max(first))
            .map(|frame| {
                let t = frame as f64 * self.thop + self.thop / 2.0;
                let s = if t < self.vel * self.con { t / self.vel } else { self.con + (t - self.vel * self.con) / self.scaling_ratio };
                s.clamp(0.0, self.last_source_time())
            })
            .collect()
    }

    /// The source mel (looped when `is_loop`), interpolated at [`NoteTiming::source_times`].
    pub fn render_mel(&self, mel: &[Vec<f32>]) -> Vec<Vec<f32>> {
        let looped;
        let mel = if self.is_loop {
            looped = self.loop_mel(mel);
            &looped
        } else {
            mel
        };
        let xp = &self.t_area_origin;
        self.source_times()
            .into_iter()
            .map(|v| {
                let i = interval(xp, v);
                let (x0, x1) = (xp[i], xp[i + 1]);
                mel[i]
                    .iter()
                    .zip(&mel[i + 1])
                    .map(|(&lo, &hi)| {
                        let slope = (hi as f64 - lo as f64) / (x1 - x0);
                        (slope * (v - x0) + lo as f64) as f32
                    })
                    .collect()
            })
            .collect()
    }

    /// Frames before the consonant end, then the consonant-to-cutoff frames reflect-padded by
    /// `pad_loop_size`.
    fn loop_mel(&self, mel: &[Vec<f32>]) -> Vec<Vec<f32>> {
        let total = self.con_frame + self.loop_frames + self.pad_loop_size as usize;
        (0..total).map(|i| mel[self.source_frame(i)].clone()).collect()
    }

    /// The source frame of a frame of the (looped, when `is_loop`) analysis timeline.
    pub fn source_frame(&self, frame: usize) -> usize {
        if !self.is_loop || frame < self.con_frame {
            return frame;
        }
        self.con_frame + reflect_index((frame - self.con_frame) as i64, self.loop_frames)
    }

    /// The fraction of the vocoder frames in the requested length (the output's first
    /// `length_req`, the part the wavtool keeps) whose source frame is voiced, as Worldline's
    /// resampler counts its output frames for the auto gain. `source_f0` is in Hz, 0 unvoiced,
    /// every `f0_frame_seconds`.
    pub fn voiced_ratio(&self, source_f0: &[f64], f0_frame_seconds: f64, voiced_f0: f64) -> f64 {
        if source_f0.is_empty() {
            return 0.0;
        }
        let last = self.t_area_origin.len() as i64 - 1;
        let (mut count, mut voiced) = (0, 0);
        for (k, &time) in self.source_times().iter().enumerate() {
            // Vocoder frame k is at k * thop; the output starts at new_start.
            let t = k as f64 * self.thop;
            if t < self.new_start || t >= self.new_start + self.length_req {
                continue;
            }
            let frame = ((time / self.thop_origin - 0.5).round_ties_even() as i64).clamp(0, last.max(0)) as usize;
            let source_seconds = (self.source_frame(frame) as f64 + 0.5) * self.thop_origin;
            let i = ((source_seconds / f0_frame_seconds) as i64).clamp(0, source_f0.len() as i64 - 1) as usize;
            count += 1;
            if source_f0[i] > voiced_f0 {
                voiced += 1;
            }
        }
        if count == 0 { 0.0 } else { voiced as f64 / count as f64 }
    }

    /// The note's curves (on the pitch bend grid, from `new_start`) carried back to the source
    /// frames through the time map. A source frame the loop uses more than once takes the average
    /// of its uses; frames the note doesn't use take the nearest values.
    #[allow(clippy::too_many_arguments)]
    pub fn source_curves(
        &self,
        tension: Option<&[f32]>,
        breathiness: Option<&[f32]>,
        voicing: Option<&[f32]>,
        gender: Option<&[f32]>,
        tone: i32,
        pitches: &[i32],
        tempo: f64,
        hop: usize,
    ) -> SourceCurves {
        let step = 60.0 / (tempo * 96.0);
        let times = self.source_times();
        let frames = self.source_frame_count;
        let map = |curve: Option<&[f32]>, default_value: f64| -> Vec<f64> {
            let curve = match curve {
                Some(curve) if !curve.is_empty() && !curve.iter().all(|&v| v as f64 == default_value) => curve,
                _ => return vec![default_value; frames],
            };
            let mut sum = vec![0.0; frames];
            let mut weight = vec![0.0; frames];
            let last = self.t_area_origin.len() as f64 - 1.0;
            for (k, &time) in times.iter().enumerate() {
                // Vocoder frame k is at k * thop; the curve starts at new_start.
                let position = ((k as f64 * self.thop - self.new_start) / step).clamp(0.0, (curve.len() - 1) as f64);
                let ci = position as usize;
                let value = if ci + 1 < curve.len() {
                    curve[ci] as f64 + (curve[ci + 1] - curve[ci]) as f64 * (position - ci as f64)
                } else {
                    curve[ci] as f64
                };
                // The two analysis frames render_mel interpolates for this vocoder frame.
                let p = (time / self.thop_origin - 0.5).clamp(0.0, last.max(0.0));
                let f0 = (p as usize).min(last.max(0.0) as usize);
                let f1 = (f0 + 1).min(last.max(0.0) as usize);
                let a = p - f0 as f64;
                for (f, w) in [(f0, 1.0 - a), (f1, a)] {
                    let m = self.source_frame(f);
                    if m < frames {
                        sum[m] += w * value;
                        weight[m] += w;
                    }
                }
            }
            let known: Vec<usize> = (0..frames).filter(|&m| weight[m] > 1e-9).collect();
            if known.is_empty() {
                return vec![default_value; frames];
            }
            interp_linear(
                &(0..frames).map(|m| m as f64).collect::<Vec<_>>(),
                &known.iter().map(|&m| m as f64).collect::<Vec<_>>(),
                &known.iter().map(|&m| sum[m] / weight[m]).collect::<Vec<_>>(),
            )
        };
        let pitch: Vec<f32> = pitches.iter().map(|&p| tone as f32 + p as f32 / 100.0).collect();
        SourceCurves {
            breathiness: map(breathiness, 0.0),
            voicing: map(voicing, 100.0),
            tension: map(tension, 0.0),
            gender: map(gender, 0.0),
            target_pitch: map(Some(&pitch), tone as f64),
            hop,
        }
    }
}

/// The note's pitch curve (C# `HifiNotePitch`): the pitchbend (cents per 5 ticks, from the note
/// start minus the stretched preutterance) with the zero point hifisampler's decoder appends,
/// plus the tone, Akima-interpolated at the vocoder frames.
pub fn render_pitch(pitches: &[i32], tone: i32, tempo: f64, new_start: f64, t: &[f64]) -> Vec<f64> {
    let pitch: Vec<f64> = pitches.iter().map(|&p| p as f64 / 100.0 + tone as f64).chain([tone as f64]).collect();
    let t_pitch: Vec<f64> = (0..pitch.len()).map(|i| 60.0 * i as f64 / (tempo * 96.0) + new_start).collect();
    let last = *t_pitch.last().unwrap();
    let x: Vec<f64> = t.iter().map(|&v| v.clamp(new_start, new_start.max(last))).collect();
    interp_akima(&t_pitch, &pitch, &x)
}

#[cfg(test)]
mod tests {
    use super::*;

    const THOP: f64 = 512.0 / 44100.0;

    /// Offset 100 ms, consonant 50 ms, cutoff -300 ms (end at 400 ms), length 500 ms, on a
    /// 1000-frame (2.902 s) source. Expected values worked out by hand from resampler.py.
    fn timing(is_loop: bool, velocity: i32) -> NoteTiming {
        NoteTiming::new(&HifiSamplerConfig::default(), 1000, velocity, 100.0, 50.0, -300.0, 500.0, is_loop).unwrap()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_stretched_vowel_cuts_the_mel_to_the_note() {
        let t = timing(false, 100);

        assert_eq!(t.vel, 1.0);
        assert!(close(t.end, 0.4));
        assert!(close(t.scaling_ratio, 2.0));
        assert_eq!(t.stretched_n_frames, 488.0);
        assert_eq!(t.cut_left_mel_frames, 3.0);
        assert_eq!(t.cut_right_mel_frames, 426.0);
        assert!(close(t.new_start, 0.1 - 3.0 * THOP));
        assert!(close(t.new_end, 0.65 - 3.0 * THOP));
        assert_eq!(t.source_times().len(), 59);
    }

    #[test]
    fn a_looped_vowel_covers_the_length_without_stretching() {
        let t = timing(true, 100);

        assert_eq!(t.con_frame, 52);
        assert_eq!(t.end_frame, 138);
        assert_eq!(t.pad_loop_size, 173.0);
        assert_eq!(t.scaling_ratio, 1.0);
        assert!(close(t.total_time, 311.0 * 128.0 / 44100.0));
        assert_eq!(t.stretched_n_frames, 78.0);
        assert_eq!(t.cut_right_mel_frames, 16.0);
        assert!(close(t.new_start, 0.1 - 3.0 * THOP));
        assert!(close(t.new_end, 0.65 - 3.0 * THOP));
    }

    #[test]
    fn the_voiced_ratio_counts_the_kept_frames() {
        let t = timing(false, 100);
        let vowel_only: Vec<f64> = (0..300).map(|i| if i >= 15 { 200.0 } else { 0.0 }).collect();

        assert_eq!(t.voiced_ratio(&[200.0; 300], 0.01, 40.0), 1.0);
        assert_eq!(t.voiced_ratio(&[0.0; 300], 0.01, 40.0), 0.0);
        let ratio = t.voiced_ratio(&vowel_only, 0.01, 40.0);
        assert!((0.85..=0.95).contains(&ratio), "{ratio}");
    }

    #[test]
    fn the_output_is_the_length_plus_the_stretched_consonant() {
        let t = timing(false, 0);

        assert_eq!(t.vel, 2.0);
        assert!(close(t.new_end - t.new_start, 0.5 + 0.05 * 2.0));
    }

    #[test]
    fn the_loop_reflects_the_vowel_frames() {
        let t = timing(true, 100);
        let mel: Vec<Vec<f32>> = (0..1000).map(|i| vec![i as f32]).collect();

        let rendered = t.render_mel(&mel);

        let times = t.source_times();
        assert_eq!(rendered.len(), times.len());
        for (time, row) in times.iter().zip(&rendered) {
            if *time > (t.con_frame + 1) as f64 * 128.0 / 44100.0 {
                let frame = row[0] as f64;
                assert!(frame >= t.con_frame as f64 && frame <= (t.end_frame - 1) as f64, "{frame}");
            }
        }
    }

    #[test]
    fn curves_map_back_to_the_source_frames() {
        let t = timing(false, 100);
        let ramp: Vec<f32> = (0..130).map(|i| (i as f32).min(100.0)).collect();

        let curves = t.source_curves(Some(&ramp), None, None, None, 60, &[0; 130], 120.0, 128);
        let flat = t.source_curves(Some(&[0.0; 130]), None, None, None, 60, &[0; 130], 120.0, 128);
        let bent = t.source_curves(None, None, None, None, 60, &[200; 130], 120.0, 128);

        assert_eq!(curves.tension.len(), 1000);
        assert!(curves.breathiness.iter().all(|&v| v == 0.0));
        assert!(curves.voicing.iter().all(|&v| v == 100.0));
        assert!(curves.tension.windows(2).all(|w| w[1] >= w[0] - 1e-9));
        assert!(curves.tension[0].abs() < 1e-6);
        assert!(*curves.tension.last().unwrap() > 50.0);
        assert!(!flat.has_tension());
        assert!(curves.gender.iter().all(|&v| v == 0.0));
        assert!(curves.target_pitch.iter().all(|&v| v == 60.0));
        assert!(bent.target_pitch.iter().all(|&v| (v - 62.0).abs() < 1e-6));
    }

    #[test]
    fn looped_frames_average_their_uses() {
        let t = timing(true, 100);
        let con_points = ((t.con * t.vel - t.start * t.vel) / (60.0 / (120.0 * 96.0))) as usize;
        let curve: Vec<f32> = (0..130).map(|i| if i < con_points { 30.0 } else { 90.0 }).collect();

        let curves = t.source_curves(None, Some(&curve), None, None, 60, &[0; 130], 120.0, 128);

        assert!((curves.breathiness[t.con_frame - 10] - 30.0).abs() < 1e-6);
        for m in t.con_frame + 2..t.end_frame {
            assert!((curves.breathiness[m] - 90.0).abs() < 1e-6, "frame {m}");
        }
    }

    #[test]
    fn oto_errors_are_reported() {
        let config = HifiSamplerConfig::default();

        let before_offset = NoteTiming::new(&config, 1000, 100, 100.0, 50.0, 2900.0, 500.0, false).unwrap_err();
        let consonant = NoteTiming::new(&config, 1000, 100, 100.0, 400.0, -300.0, 500.0, true).unwrap_err();

        assert_eq!(before_offset.downcast_ref::<SynthRequestError>(), Some(&SynthRequestError::CutOffBeforeOffset));
        assert!(consonant.is::<ConsonantExceedsCutoff>());
    }

    #[test]
    fn the_pitch_appends_the_base_tone() {
        let t: Vec<f64> = (0..200).map(|i| i as f64 * THOP).collect();
        let pitches = [100; 8];
        let step = 60.0 / (120.0 * 96.0);

        let pitch = render_pitch(&pitches, 60, 120.0, 0.05, &t);
        let at_end = render_pitch(&pitches, 60, 120.0, 0.05, &[0.05 + 8.0 * step]);

        assert!((pitch[(0.06 / THOP) as usize] - 61.0).abs() < 1e-9);
        assert!((pitch.last().unwrap() - 60.0).abs() < 1e-9);
        assert!((at_end[0] - 60.0).abs() < 1e-9);
    }
}

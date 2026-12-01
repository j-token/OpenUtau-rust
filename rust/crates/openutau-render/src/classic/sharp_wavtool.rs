use std::path::Path;

use openutau_audio::format::{get_mono_samples, open_file};
use openutau_core::util::music_math;

use super::{ResamplerItem, Wavtool};
use crate::phrase::RenderPhrase;
use crate::renderer::CancellationToken;
use crate::renderers::cache_lock;

pub const NAME_CONVERGENCE: &str = "convergence";
pub const NAME_SIMPLE: &str = "simple";

const SAMPLE_RATE: i32 = 44100;
const WINDOW_LENGTH: usize = 880;

/// The built-in wavtool (C# `Classic/SharpWavtool.cs`). With phase compensation ("convergence")
/// each segment is shifted by up to half a period so its head lines up with the previous tail.
pub struct SharpWavtool {
    phase_comp: bool,
}

struct Segment {
    samples: Vec<f32>,
    pos_samples: i64,
    skip_samples: i64,
    correction: i64,
    head_window_f0: f64,
    head_phase: Option<f64>,
    tail_phase: Option<f64>,
}

impl SharpWavtool {
    pub fn new(phase_comp: bool) -> Self {
        Self { phase_comp }
    }

    fn read_segment_samples(item: &ResamplerItem) -> anyhow::Result<Option<Vec<f32>>> {
        if item.phone.direct {
            let samples = get_mono_samples(&open_file(Path::new(&item.input_file))?)?;
            let offset = ((item.offset / 1000.0 * 44100.0) as i64).max(0) as usize;
            let cutoff = (item.cutoff / 1000.0 * 44100.0) as i64;
            let length = if cutoff >= 0 { samples.len() as i64 - offset as i64 - cutoff } else { -cutoff };
            return Ok(Some(samples.into_iter().skip(offset).take(length.max(0) as usize).collect()));
        }
        // Serialized with the resampler writes, which take the same per-path lock.
        let lock = cache_lock(&item.output_file.to_string_lossy());
        let _guard = lock.lock();
        if !item.output_file.is_file() {
            return Ok(None);
        }
        Ok(Some(get_mono_samples(&open_file(&item.output_file)?)?))
    }
}

impl Wavtool for SharpWavtool {
    fn name(&self) -> &str {
        if self.phase_comp {
            NAME_CONVERGENCE
        } else {
            NAME_SIMPLE
        }
    }

    fn is_internal(&self) -> bool {
        true
    }

    fn concatenate(&self, items: &[ResamplerItem], _temp_path: &Path, cancellation: &CancellationToken) -> anyhow::Result<Option<Vec<f32>>> {
        if cancellation.is_cancelled() || items.is_empty() {
            return Ok(None);
        }
        let phrase = &*items[0].phrase;
        let mut segments = Vec::with_capacity(items.len());
        for item in items {
            let Some(mut samples) = Self::read_segment_samples(item)? else {
                continue;
            };
            let pos_ms = item.phone.position_ms - item.phone.leading_ms - (phrase.position_ms - phrase.leading_ms);
            let pos_samples = (pos_ms * 44100.0 / 1000.0).round_ties_even() as i64;
            let skip_samples = (item.skip_over * 44100.0 / 1000.0).round_ties_even() as i64;
            let envelope = item.envelope_ms_to_samples();
            let mut segment =
                Segment { samples: Vec::new(), pos_samples, skip_samples, correction: 0, head_window_f0: 0.0, head_phase: None, tail_phase: None };
            if self.phase_comp && envelope.len() >= 2 {
                let base = pos_samples - skip_samples;
                let head_center = (envelope[0].0 + envelope[1].0) * 0.5;
                let (head_start, head) = window(&samples, head_center);
                segment.head_window_f0 = f0_at_sample(phrase, (base + head_start as i64 + head.len() as i64 / 2) as f32);
                segment.head_phase = calc_phase(head, base + head_start as i64, SAMPLE_RATE, segment.head_window_f0);

                let n = envelope.len();
                let tail_center = (envelope[n - 1].0 + envelope[n - 2].0) * 0.5;
                let (tail_start, tail) = window(&samples, tail_center);
                let tail_f0 = f0_at_sample(phrase, (base + tail_start as i64 + tail.len() as i64 / 2) as f32);
                segment.tail_phase = calc_phase(tail, base + tail_start as i64, SAMPLE_RATE, tail_f0);
            }
            item.apply_envelope(&mut samples);
            segment.samples = samples;
            segments.push(segment);
        }

        if self.phase_comp {
            for i in 1..segments.len() {
                let (Some(tail_phase), Some(head_phase)) = (segments[i - 1].tail_phase, segments[i].head_phase) else {
                    continue;
                };
                let two_pi = 2.0 * std::f64::consts::PI;
                let last_corr_angle = segments[i - 1].correction as f64 * two_pi / 44100.0 * segments[i].head_window_f0;
                let mut diff = head_phase - (tail_phase - last_corr_angle);
                while diff < 0.0 {
                    diff += two_pi;
                }
                while diff >= two_pi {
                    diff -= two_pi;
                }
                if (diff - two_pi).abs() < diff {
                    diff -= two_pi;
                }
                segments[i].correction = (diff / 2.0 / std::f64::consts::PI * 44100.0 / segments[i].head_window_f0) as i64;
            }
        }

        let mut phrase_samples: Vec<f32> = Vec::new();
        for segment in &segments {
            let start = segment.pos_samples + segment.correction;
            let new_len = start + segment.samples.len() as i64 - segment.skip_samples;
            phrase_samples.resize(new_len.max(0) as usize, 0.0);
            for i in (-segment.skip_samples).max(0)..segment.samples.len() as i64 - segment.skip_samples {
                let target = start + i;
                if target >= 0 {
                    phrase_samples[target as usize] += segment.samples[(segment.skip_samples + i) as usize];
                }
            }
        }
        Ok(Some(phrase_samples))
    }
}

/// Up to 880 samples centered on `center`, clamped to the start of the samples.
fn window(samples: &[f32], center: f32) -> (usize, &[f32]) {
    let start = ((center as i64 - 440).max(0) as usize).min(samples.len());
    let length = WINDOW_LENGTH.min(samples.len() - start);
    (start, &samples[start..start + length])
}

fn f0_at_sample(phrase: &RenderPhrase, sample_index: f32) -> f64 {
    let sample_ms = sample_index / 44100.0 * 1000.0;
    let sample_tick = phrase.time_axis.ms_pos_to_tick_pos(phrase.position_ms - phrase.leading_ms + sample_ms as f64);
    let pitch_index = ((sample_tick - phrase.pitch_start_tick()) as f64 / 5.0).round_ties_even() as i64;
    let pitch_index = pitch_index.clamp(0, phrase.pitches.len() as i64 - 1) as usize;
    music_math::tone_to_freq((phrase.pitches[pitch_index] / 100.0) as f64)
}

/// The phase (radians) of the sample grid against the f0 at the window's center, measured
/// between the two peaks of the band-passed window nearest its middle. `None` when the window
/// is too short, the filter blows up, or the peaks do not match the f0 within 25%.
fn calc_phase(samples: &[f32], offset: i64, fs: i32, f: f64) -> Option<f64> {
    if samples.len() < 4 {
        return None;
    }
    let filtered = zero_phase_iir_peak(samples, f / fs as f64, 5.0)?;
    if filtered.iter().cloned().fold(f32::MIN, f32::max) > 10.0 {
        return None;
    }
    let n = filtered.len();
    let is_peak = |i: usize| filtered[i] >= filtered[i - 1] && filtered[i] >= filtered[i + 1];
    let left = (1..n / 2).rev().find(|&i| is_peak(i)).unwrap_or(0) as f64;
    let right = (n / 2..n - 1).find(|&i| is_peak(i)).unwrap_or(0) as f64;
    if left >= right {
        return None;
    }
    let actual_f = fs as f64 / (right - left);
    if (f - actual_f).abs() > f * 0.25 {
        return None;
    }
    let t = (offset as f64 + (left + right) * 0.5) / fs as f64 * f;
    Some(2.0 * std::f64::consts::PI * (t.round_ties_even() - t))
}

/// NWaves `DesignFilter.IirPeak` run through `ZiFilter.ZeroPhase`: a forward-backward pass over
/// the signal extended by odd reflection, each pass starting from the steady state.
fn zero_phase_iir_peak(samples: &[f32], normalized_freq: f64, q: f64) -> Option<Vec<f32>> {
    const PAD: usize = 6;
    if samples.len() <= PAD {
        return None;
    }
    let w0 = 2.0 * std::f64::consts::PI * normalized_freq;
    let beta = (w0 / q / 2.0).tan();
    let gain = 1.0 / (1.0 + beta);
    let b = [1.0 - gain, 0.0, -(1.0 - gain)];
    let a = [1.0, -2.0 * gain * w0.cos(), 2.0 * gain - 1.0];
    let b0_ = b[1] - a[1] * b[0];
    let b1_ = b[2] - a[2] * b[0];
    let zi0 = (b0_ + b1_) / (1.0 + a[1] + a[2]);
    let zi = [zi0, b1_ - a[2] * zi0];

    let n = samples.len();
    let mut ext = Vec::with_capacity(n + 2 * PAD);
    let first = samples[0] as f64;
    let last = samples[n - 1] as f64;
    ext.extend((0..PAD).map(|i| 2.0 * first - samples[PAD - i] as f64));
    ext.extend(samples.iter().map(|&s| s as f64));
    ext.extend((0..PAD).map(|i| 2.0 * last - samples[n - 2 - i] as f64));

    let filter = |x: &mut [f64]| {
        let mut z = [zi[0] * x[0], zi[1] * x[0]];
        for v in x.iter_mut() {
            let input = *v;
            let y = b[0] * input + z[0];
            z[0] = b[1] * input - a[1] * y + z[1];
            z[1] = b[2] * input - a[2] * y;
            *v = y;
        }
    };
    filter(&mut ext);
    ext.reverse();
    filter(&mut ext);
    ext.reverse();
    Some(ext[PAD..PAD + n].iter().map(|&v| v as f32).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_phase_peak_filter_keeps_a_sine_at_its_center_frequency() {
        let f = 220.0;
        let samples: Vec<f32> = (0..8820).map(|i| (2.0 * std::f64::consts::PI * f * i as f64 / 44100.0).sin() as f32).collect();

        let filtered = zero_phase_iir_peak(&samples, f / 44100.0, 5.0).unwrap();

        // The edge transients decay over a few hundred samples, so only the middle is compared.
        assert!(filtered[4000..4800].iter().zip(&samples[4000..4800]).all(|(y, x)| (y - x).abs() < 0.01));
    }

    #[test]
    fn calc_phase_rejects_windows_shorter_than_four_samples() {
        assert_eq!(calc_phase(&[0.0, 1.0, 0.0], 0, 44100, 220.0), None);
    }
}

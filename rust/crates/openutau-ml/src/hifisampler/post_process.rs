// Ported from hifisampler's backend/resampler.py (https://github.com/openhachimi/hifisampler),
// licensed under the Apache License 2.0; see LICENSE in OpenUtau.Core/Classic/Hifisampler.
// Modified for OpenUtau: translated to Rust, reading OpenUtau's resampler arguments.

//! After the vocoder (C# `HifiPostProcess`): A (pitch-slope amplitude modulation), undo the
//! analysis scale, growl (the growl curve, hifisampler's HG flag), P (Worldline's resampler auto
//! gain, in place of hifisampler's loudness normalization), the peak limit, and volume.

use openutau_worldline::resampler_auto_gain;

use super::config::HifiSamplerConfig;
use super::dsp::{gradient, interp_linear, max_abs_f32};
use super::growl;
use super::timing::Flags;

/// Everything about the note the post-processing reads.
pub struct NoteOutput<'a> {
    pub flags: &'a Flags,
    pub pitch_render: &'a [f64],
    /// The vocoder frame times of `pitch_render`.
    pub t: &'a [f64],
    pub new_start: f64,
    pub new_end: f64,
    /// The requested length (s): the output's part the wavtool keeps.
    pub length_req: f64,
    pub volume: i32,
    pub growl: Option<&'a [f32]>,
    pub tempo: f64,
    /// The whole source file's peak.
    pub wav_max: f64,
}

/// `voiced_ratio` (the voiced ratio of the kept frames) is only called when P is not 0.
pub fn apply(mut render: Vec<f32>, scale: f64, config: &HifiSamplerConfig, note: &NoteOutput, voiced_ratio: impl FnOnce() -> f64) -> Vec<f32> {
    let a_flag = note.flags.get("A").unwrap_or(0);
    if a_flag != 0 && note.pitch_render.len() > 1 && note.t.len() > 1 {
        let a = a_flag.clamp(-100, 100) as f64;
        let gain: Vec<f64> = gradient(note.pitch_render, note.t).iter().map(|d| 5f64.powf(1e-4 * a * d)).collect();
        let n = render.len();
        let audio_time: Vec<f64> = (0..n).map(|i| note.new_start + i as f64 * ((note.new_end - note.new_start) / n as f64)).collect();
        for (v, g) in render.iter_mut().zip(interp_linear(&audio_time, note.t, &gain)) {
            *v = (*v as f64 * g) as f32;
        }
    }

    render.iter_mut().for_each(|v| *v = (*v as f64 / scale) as f32);

    if let Some(curve) = note.growl.filter(|g| !g.is_empty()) {
        // The curve starts at the output start, a point every 5 ticks.
        let points_per_sample = 1.0 / (config.sample_rate as f64 * 60.0 / (note.tempo * 96.0));
        render = growl::apply(
            &render,
            config.sample_rate,
            80.0,
            |i| {
                let position = (i as f64 * points_per_sample).clamp(0.0, (curve.len() - 1) as f64);
                let j = position as usize;
                let value = if j + 1 < curve.len() { curve[j] as f64 + (curve[j + 1] - curve[j]) as f64 * (position - j as f64) } else { curve[j] as f64 };
                value / 100.0
            },
            growl::DEFAULT_FREQ_LOW,
        );
    }

    // P as Worldline's resampler takes it (86 when absent), from the kept part's peak.
    let kept = render.len().min((note.length_req * config.sample_rate as f64) as usize);
    let peak_comp = note.flags.get("P").unwrap_or(86);
    if peak_comp != 0 {
        let gain = resampler_auto_gain(max_abs_f32(&render[..kept]), note.wav_max, voiced_ratio(), peak_comp);
        render.iter_mut().for_each(|v| *v = (*v as f64 * gain) as f32);
    }

    let new_max = max_abs_f32(&render[..kept]);
    if new_max > config.peak_limit {
        render.iter_mut().for_each(|v| *v = (*v as f64 / new_max) as f32);
    }

    let volume_scale = note.volume as f64 / 100.0;
    render.iter_mut().for_each(|v| *v = (*v as f64 * volume_scale) as f32);
    render
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constant(value: f32, seconds: f64) -> Vec<f32> {
        vec![value; (seconds * 44100.0) as usize]
    }

    fn apply_with_p(render: Vec<f32>, p: Option<i32>, wav_max: f64, voiced_ratio: impl FnOnce() -> f64, length_req: f64) -> Vec<f32> {
        let flags = Flags::new(&p.map(|p| vec![("P".to_string(), Some(p), "norm".to_string())]).unwrap_or_default());
        let note = NoteOutput {
            flags: &flags,
            pitch_render: &[60.0, 60.0],
            t: &[0.0, 0.01],
            new_start: 0.0,
            new_end: length_req,
            length_req,
            volume: 100,
            growl: None,
            tempo: 120.0,
            wav_max,
        };
        apply(render, 1.0, &HifiSamplerConfig::default(), &note, voiced_ratio)
    }

    #[test]
    fn the_auto_gain_falls_back_to_the_source_peak_when_unvoiced() {
        let voiced = resampler_auto_gain(0.05, 0.8, 1.0, 86);
        let unvoiced = resampler_auto_gain(0.05, 0.8, 0.0, 86);

        assert!((0.9..=1.0).contains(&(voiced / (0.5f64 / 0.05).powf(0.86))));
        assert!((1.0..=1.01).contains(&(unvoiced / (0.5f64 / 0.8).powf(0.86))));
        assert_eq!(resampler_auto_gain(0.05, 0.8, 1.0, 0), 1.0);
    }

    #[test]
    fn p_is_worldlines_auto_gain_on_the_kept_part() {
        let mut render = constant(0.1, 0.5);
        for v in &mut render[(0.3 * 44100.0) as usize..] {
            *v = 0.9;
        }

        let y = apply_with_p(render, Some(86), 0.4, || 0.7, 0.3);

        assert!((y[0] as f64 - 0.1 * resampler_auto_gain(0.1, 0.4, 0.7, 86)).abs() < 1e-5);
    }

    #[test]
    fn a_missing_p_is_86_and_p0_keeps_the_level_without_analysis() {
        let none = apply_with_p(constant(0.1, 0.3), None, 0.4, || 1.0, 0.3);
        let p86 = apply_with_p(constant(0.1, 0.3), Some(86), 0.4, || 1.0, 0.3);
        let p0 = apply_with_p(constant(0.1, 0.3), Some(0), 0.4, || panic!("not needed"), 0.3);

        assert_eq!(none, p86);
        assert_eq!(p0[0], 0.1);
    }
}

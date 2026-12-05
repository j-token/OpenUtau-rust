//! The C# half of worldline (`Render/Worldline.cs`): source analysis of a note's region
//! (`SynthSegment`), the built-in resampler (`Resample`) and the Worldline-R phrase synthesis
//! (`PhraseSynthV2`). The caller loads the audio, the .frq contour and the hnsep harmonic part.

use crate::analysis_cache::{self, AnalysisKey, RegionAnalysis};
use crate::glottal;
use crate::{
    hn_analysis, resampler_auto_gain, world_analysis, world_synthesize,
    world_synthesize_continuous_noise, AnalysisConfig, Aperiodicity, Controls, F0Method, Spectrum,
};

/// Sources are read (and .frq files are timed) at this rate.
pub const SAMPLE_RATE: i32 = 44100;
/// world::kFloorF0StoneMask, the voiced threshold of the resampler auto gain.
pub const RESAMPLER_VOICED_F0: f64 = 40.0;
const RESAMPLER_PADDING: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SynthRequestError {
    #[error("Empty samples.")]
    EmptySamples,
    #[error("Oto error: cutoff exceeds audio duration")]
    CutOffExceedDuration,
    #[error("Oto error: cutoff before offset")]
    CutOffBeforeOffset,
}

/// A source's .frq contour.
#[derive(Clone, Copy, Debug)]
pub struct FrqContour<'a> {
    pub f0: &'a [f64],
    pub hop_size: i32,
}

/// The whole source file at [`SAMPLE_RATE`], mono.
#[derive(Clone, Copy, Debug)]
pub struct SourceAudio<'a> {
    pub samples: &'a [f32],
    pub frq: Option<FrqContour<'a>>,
    /// Worldline-R1.1: the whole file's harmonic part, as long as `samples`.
    pub harmonic: Option<&'a [f32]>,
}

/// The resampler item values the analysis reads, in ms as in the oto.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoteRegion {
    pub offset: f64,
    pub cutoff: f64,
    pub consonant: f64,
    pub velocity: i32,
    pub dur_required: f64,
}

#[derive(Clone, Copy, Debug)]
enum InputGain {
    /// The resampler gains its output instead, and a cutoff past the end of the file is an error.
    None,
    Phrase {
        volume: i32,
        peak_comp: i32,
    },
}

/// A source's f0 on `config`'s frames: its .frq contour when there is one (averaged onto the
/// frames, voiced frames only), otherwise analyzed with pyin.
pub fn source_f0(samples: &[f32], config: &AnalysisConfig, frq: Option<FrqContour>) -> Vec<f64> {
    let method = if frq.is_some() {
        F0Method::Silence
    } else {
        F0Method::Pyin
    };
    let mut f0 = crate::f0_contour(samples, config.fs, config.frame_ms, method);
    let Some(frq) = frq else {
        return f0;
    };
    let ratio = config.hop_size as f64 / frq.hop_size as f64;
    let last = frq.f0.len() as i64 - 1;
    for (i, value) in f0.iter_mut().enumerate() {
        let index0 = ((i as f64 * ratio).floor() as i64).min(last);
        let index1 = (((i + 1) as f64 * ratio).ceil() as i64).min(last);
        let mut sum = 0.0;
        let mut count = 0;
        for j in index0.max(0)..=index1 {
            let frq_f0 = frq.f0[j as usize];
            if frq_f0 > config.f0_floor as f64 {
                sum += frq_f0;
                count += 1;
            }
        }
        *value = if count > 0 { sum / count as f64 } else { 0.0 };
    }
    f0
}

/// Rd per frame ([`glottal::fit`]) from a harmonic spectral envelope (power, rows of
/// `fft_size / 2 + 1`) sampled at the harmonics of f0, smoothed over 20 ms.
fn rd_track(sp_harmonic: &[f64], f0: &[f64], config: &AnalysisConfig) -> Vec<f64> {
    let sp_size = config.sp_size();
    let frames = f0.len().min(sp_harmonic.len() / sp_size);
    let bin_hz = config.fs as f64 / config.fft_size as f64;
    let mut rd = vec![0.0; frames];
    let mut voiced = vec![false; frames];
    for i in 0..frames {
        if f0[i] <= config.f0_floor as f64 {
            continue;
        }
        let n = (glottal::MAX_FIT_HZ / f0[i]).min((sp_size - 2) as f64 * bin_hz / f0[i]) as i64;
        if n < 2 {
            continue;
        }
        let row = &sp_harmonic[i * sp_size..(i + 1) * sp_size];
        let amplitudes: Vec<f64> = (0..n as usize)
            .map(|k| {
                let bin = (k + 1) as f64 * f0[i] / bin_hz;
                let b = bin as usize;
                let t = bin - b as f64;
                let power = row[b] * (1.0 - t) + row[b + 1] * t;
                power.max(0.0).sqrt()
            })
            .collect();
        rd[i] = glottal::fit(&amplitudes, f0[i]);
        voiced[i] = true;
    }
    let window = ((20.0 / config.frame_ms).round_ties_even() as i64).max(1) as usize;
    glottal::smooth(&rd, &voiced, window)
}

/// A note's region of a source, analyzed and time-stretched to `dur_required` on the config's
/// frames. Spectral rows are `fft_size / 2 + 1` wide.
#[derive(Clone, Debug)]
pub struct Segment {
    pub f0: Vec<f64>,
    pub sp_env: Vec<f64>,
    pub ap: Vec<f64>,
    pub wav_max: f32,
    /// Sub-frame part of the oto offset; frame 0 is at the exact offset.
    pub offset_frac_ms: f64,
    /// Worldline-R1.1 only: the harmonic part's envelope (`ap` then holds the separation's power
    /// ratio).
    pub sp_env_harmonic: Option<Vec<f64>>,
    /// Output ms per source ms for each frame.
    pub stretch: Vec<f64>,
    /// Worldline-R1.1 only: the source's Rd per frame, for tension.
    pub rd: Vec<f64>,
}

impl Segment {
    pub fn len(&self) -> usize {
        self.f0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.f0.is_empty()
    }

    fn analyze(
        config: &AnalysisConfig,
        source: &SourceAudio,
        region: &NoteRegion,
        input_gain: InputGain,
    ) -> Result<Self, SynthRequestError> {
        if source.samples.is_empty() {
            return Err(SynthRequestError::EmptySamples);
        }
        let frame_ms = config.frame_ms;
        let hop_size = config.hop_size as usize;
        let f0_full = source_f0(source.samples, config, source.frq);

        let mut src_start_frame = ((region.offset / frame_ms) as i64).max(0);
        let offset_frac_ms = (region.offset - src_start_frame as f64 * frame_ms).max(0.0);
        let wav_ms = source.samples.len() as f64 / SAMPLE_RATE as f64 * 1000.0;
        let src_end_ms = if region.cutoff < 0.0 {
            -region.cutoff + region.offset
        } else {
            wav_ms - region.cutoff
        };
        if matches!(input_gain, InputGain::None) && src_end_ms > wav_ms + 0.1 {
            return Err(SynthRequestError::CutOffExceedDuration);
        }
        let mut src_end_frame = ((src_end_ms / frame_ms).ceil() as i64).min(f0_full.len() as i64);
        if src_end_frame <= src_start_frame {
            return Err(SynthRequestError::CutOffBeforeOffset);
        }

        let wav_max = max_abs(source.samples);

        let trim_start_frame = (src_start_frame - 2).max(0) as usize;
        let trim_end_frame = (src_end_frame as usize + 2).min(f0_full.len());
        src_start_frame -= trim_start_frame as i64;
        src_end_frame -= trim_start_frame as i64;
        let f0_src = &f0_full[trim_start_frame..trim_end_frame];
        let trim_start_sample = trim_start_frame * hop_size;
        let trim_end_sample = (trim_end_frame * hop_size).min(source.samples.len());
        let trimmed_len = (trim_end_frame - trim_start_frame) * hop_size;
        let trim = |audio: &[f32]| {
            let mut trimmed = vec![0f32; trimmed_len];
            let copied = trim_end_sample.saturating_sub(trim_start_sample);
            trimmed[..copied].copy_from_slice(&audio[trim_start_sample..trim_end_sample]);
            trimmed
        };
        let mut samples = trim(source.samples);
        let mut harmonic = source.harmonic.map(trim);

        if let InputGain::Phrase { volume, peak_comp } = input_gain {
            let gain = volume as f32
                * 0.01f32
                * phrase_auto_gain(config, &samples, f0_src, wav_max, peak_comp);
            samples.iter_mut().for_each(|s| *s *= gain);
            if let Some(harmonic) = harmonic.as_mut() {
                harmonic.iter_mut().for_each(|s| *s *= gain);
            }
        }

        let sp_size = config.sp_size();
        let key = AnalysisKey::new(config, &samples, harmonic.as_deref(), f0_src);
        let analysis = analysis_cache::get_or_analyze(key, || match &harmonic {
            Some(harmonic) => {
                // R1.1: ap from the separation's power ratio, and the harmonic half's own
                // envelope (the input's envelope also carries its noise energy).
                let features = hn_analysis(config, &samples, harmonic, f0_src);
                let rd = rd_track(&features.sp_harmonic, f0_src, config);
                RegionAnalysis {
                    sp_env: features.sp_env,
                    ap: features.ap,
                    sp_env_harmonic: Some(features.sp_harmonic),
                    rd: Some(rd),
                }
            }
            None => {
                let (sp_env, ap) = world_analysis(config, &samples, f0_src);
                RegionAnalysis { sp_env, ap, sp_env_harmonic: None, rd: None }
            }
        });

        let (t_dst, stretch) = stretch_map(
            frame_ms,
            (src_end_frame - src_start_frame) as usize,
            src_start_frame,
            offset_frac_ms,
            region,
        );

        let lerp_rows = |src: &[f64]| {
            let mut dst = vec![0.0; t_dst.len() * sp_size];
            for (row, &t) in dst.chunks_exact_mut(sp_size).zip(&t_dst) {
                let (index, frac) = frame_position(t, f0_src.len());
                let a = &src[index * sp_size..(index + 1) * sp_size];
                if index + 1 < f0_src.len() {
                    let b = &src[(index + 1) * sp_size..(index + 2) * sp_size];
                    for ((v, &a), &b) in row.iter_mut().zip(a).zip(b) {
                        *v = a * (1.0 - frac) + b * frac;
                    }
                } else {
                    row.copy_from_slice(a);
                }
            }
            dst
        };
        let f0 = t_dst
            .iter()
            .map(|&t| {
                let (index, frac) = frame_position(t, f0_src.len());
                if index + 1 < f0_src.len() {
                    f0_src[index] * (1.0 - frac) + f0_src[index + 1] * frac
                } else {
                    f0_src[index]
                }
            })
            .collect();
        let rd = analysis.rd.as_ref().map_or_else(Vec::new, |rd_src| {
            let last = rd_src.len() - 1;
            t_dst
                .iter()
                .map(|&t| {
                    let (index, frac) = frame_position(t, f0_src.len());
                    if index + 1 < f0_src.len() {
                        rd_src[index.min(last)] * (1.0 - frac)
                            + rd_src[(index + 1).min(last)] * frac
                    } else {
                        rd_src[index.min(last)]
                    }
                })
                .collect()
        });

        Ok(Segment {
            f0,
            sp_env: lerp_rows(&analysis.sp_env),
            ap: lerp_rows(&analysis.ap),
            wav_max,
            offset_frac_ms,
            sp_env_harmonic: analysis.sp_env_harmonic.as_deref().map(lerp_rows),
            stretch,
            rd,
        })
    }
}

/// The source frame (fractional, from the trimmed start) of each output frame, and its stretch:
/// the consonant at the velocity's speed, the vowel stretched (never sped up) to fill the rest.
fn stretch_map(
    frame_ms: f64,
    src_frames: usize,
    src_start_frame: i64,
    offset_frac_ms: f64,
    region: &NoteRegion,
) -> (Vec<f64>, Vec<f64>) {
    let dst_frames = (region.dur_required / frame_ms).ceil() as usize;
    let src_length_ms = src_frames as f64 * frame_ms - offset_frac_ms;
    let consonant_speed = 0.5f64.powf(1.0 - region.velocity as f64 / 100.0);
    let src_consonant_ms = region.consonant;
    let src_vowel_ms = src_length_ms - src_consonant_ms;
    let dst_length_ms = dst_frames as f64 * frame_ms;
    let dst_consonant_ms = src_consonant_ms / consonant_speed;
    let dst_vowel_ms = dst_length_ms - dst_consonant_ms;
    let vowel_speed = if dst_vowel_ms > 0.0 {
        (src_vowel_ms / dst_vowel_ms).clamp(0.01, 1.0)
    } else {
        1.0
    };

    let mut t_dst = Vec::with_capacity(dst_frames);
    let mut stretch = Vec::with_capacity(dst_frames);
    for i in 0..dst_frames {
        let dst_ms = i as f64 * frame_ms;
        let (src_ms, speed) = if dst_ms < dst_consonant_ms {
            (dst_ms * consonant_speed, consonant_speed)
        } else {
            (
                src_consonant_ms + (dst_ms - dst_consonant_ms) * vowel_speed,
                vowel_speed,
            )
        };
        t_dst.push((src_ms + offset_frac_ms) / frame_ms + src_start_frame as f64);
        stretch.push(1.0 / speed);
    }
    (t_dst, stretch)
}

fn frame_position(t: f64, frames: usize) -> (usize, f64) {
    let pos = t.min(frames as f64 - 1.0).max(0.0);
    let index = pos.floor() as usize;
    (index, pos - index as f64)
}

fn max_abs(samples: &[f32]) -> f32 {
    samples.iter().fold(f32::MIN, |max, s| max.max(s.abs()))
}

/// The phrase input gain, in `f32` as the C# analysis computes it.
fn phrase_auto_gain(
    config: &AnalysisConfig,
    samples: &[f32],
    f0: &[f64],
    wav_max: f32,
    peak_comp: i32,
) -> f32 {
    let seg_max = max_abs(samples);
    let voiced_ratio =
        f0.iter().filter(|&&f| f > config.f0_floor as f64).count() as f64 / f0.len() as f64;
    let weight = 1.0 / (1.0 + (5.0 - 10.0 * voiced_ratio).exp());
    let max = seg_max * weight as f32 + wav_max * (1.0f32 - weight as f32);
    if max < 1e-3f32 {
        1.0
    } else {
        (0.5 / max as f64).powf(peak_comp as f64 * 0.01) as f32
    }
}

/// `MusicMath.ToneToFreq`.
fn tone_to_freq(tone: f64) -> f64 {
    440.0 * 2f64.powf(1.0 / 12.0).powf(tone - 69.0)
}

/// The resampler flags worldline reads, with their defaults when absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResamplerFlags {
    /// `g`, gender.
    pub gender: i32,
    /// `Mt`, tension.
    pub tension: i32,
    /// `Mb`, breathiness.
    pub breathiness: i32,
    /// `Mv`, voicing.
    pub voicing: i32,
    /// `P`, peak compression.
    pub peak_comp: i32,
}

impl Default for ResamplerFlags {
    fn default() -> Self {
        Self {
            gender: 0,
            tension: 0,
            breathiness: 0,
            voicing: 100,
            peak_comp: 86,
        }
    }
}

/// One note for [`resample`]: the resampler item's values.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResampleRequest<'a> {
    pub region: NoteRegion,
    pub tone: i32,
    pub tempo: f64,
    /// Cents relative to `tone`, one per 5 ticks from the output start.
    pub pitches: &'a [i32],
    /// Curves on the pitch grid, in expression units.
    pub gender: Option<&'a [f32]>,
    pub tension: Option<&'a [f32]>,
    pub breathiness: Option<&'a [f32]>,
    pub voicing: Option<&'a [f32]>,
    pub flags: ResamplerFlags,
    pub volume: i32,
    /// Direct phones are mixed from the source by the wavtool, so the resampler output is silent.
    pub direct: bool,
}

/// The worldline resampler: renders one note to exactly `dur_required` ms, leaving envelopes and
/// overlaps to the wavtool.
pub fn resample(
    source: &SourceAudio,
    request: &ResampleRequest,
) -> Result<Vec<f32>, SynthRequestError> {
    let config = AnalysisConfig::new(SAMPLE_RATE, 441, 2048);
    let segment = Segment::analyze(&config, source, &request.region, InputGain::None)?;
    let sp_size = config.sp_size();
    let frame_ms = config.frame_ms;
    let fs = config.fs;

    // Edge frames are padded so synthesis settles before the audio that is kept.
    let length = segment.len();
    let total = length + 2 * RESAMPLER_PADDING;
    let mut f0 = vec![0.0; total];
    let mut sp = vec![0.0; total * sp_size];
    let mut ap = vec![0.0; total * sp_size];
    for i in 0..total {
        let src = (i as i64 - RESAMPLER_PADDING as i64).clamp(0, length as i64 - 1) as usize;
        f0[i] = segment.f0[src];
        sp[i * sp_size..(i + 1) * sp_size]
            .copy_from_slice(&segment.sp_env[src * sp_size..(src + 1) * sp_size]);
        ap[i * sp_size..(i + 1) * sp_size]
            .copy_from_slice(&segment.ap[src * sp_size..(src + 1) * sp_size]);
    }

    // The sub-frame part of the offset is skipped too, as in the native resampler.
    let start_ms = RESAMPLER_PADDING as f64 * frame_ms + segment.offset_frac_ms;
    let step_ms = 60000.0 / request.tempo / 480.0 * 5.0;
    let grid_position = |i: usize, len: usize| {
        ((i as f64 * frame_ms - start_ms) / step_ms).clamp(0.0, (len - 1) as f64)
    };

    for (i, f) in f0.iter_mut().enumerate() {
        if *f <= config.f0_floor as f64 {
            continue;
        }
        let mut pitch = 0.0;
        if !request.pitches.is_empty() {
            let pos = grid_position(i, request.pitches.len());
            let index = pos.floor() as usize;
            let t = pos - index as f64;
            pitch = match request.pitches.get(index + 1) {
                Some(&next) => request.pitches[index] as f64 * (1.0 - t) + next as f64 * t,
                None => request.pitches[index] as f64,
            };
        }
        *f = tone_to_freq(request.tone as f64 + pitch * 0.01);
    }

    let sample_curve =
        |curve: Option<&[f32]>, default_value: f64, convert: &dyn Fn(f64) -> f64| -> Vec<f64> {
            (0..total)
                .map(|i| {
                    let value = match curve.filter(|c| !c.is_empty()) {
                        Some(curve) => {
                            let pos = grid_position(i, curve.len());
                            let index = pos.floor() as usize;
                            let t = pos - index as f64;
                            match curve.get(index + 1) {
                                Some(&next) => curve[index] as f64 * (1.0 - t) + next as f64 * t,
                                None => curve[index] as f64,
                            }
                        }
                        None => default_value,
                    };
                    convert(value)
                })
                .collect()
        };
    let flags = request.flags;
    let around_half =
        |flag: i32| move |x: f64| 0.5 + 0.005 * (flag as f64 + x).clamp(-100.0, 100.0);
    let gender = sample_curve(request.gender, 0.0, &around_half(flags.gender));
    let tension = sample_curve(request.tension, 0.0, &around_half(flags.tension));
    let breathiness = sample_curve(request.breathiness, 0.0, &around_half(flags.breathiness));
    let voicing = sample_curve(request.voicing, 100.0, &|x| {
        0.01 * (flags.voicing as f64 + x - 100.0).clamp(0.0, 100.0)
    });

    let controls = Controls {
        gender: Some(&gender),
        tension: Some(&tension),
        breathiness: Some(&breathiness),
        voicing: Some(&voicing),
    };
    let samples = world_synthesize(
        &f0,
        Spectrum::Sp(&sp),
        Aperiodicity::Ap(&ap),
        config.fft_size as usize,
        frame_ms,
        fs,
        &controls,
    );

    let start_sample = ((start_ms * fs as f64 / 1000.0) as usize).min(samples.len());
    let length_samples = (samples.len() - start_sample)
        .min((request.region.dur_required * fs as f64 / 1000.0) as usize);
    let mut output: Vec<f32> = samples[start_sample..start_sample + length_samples]
        .iter()
        .map(|&s| s as f32)
        .collect();

    let voiced_ratio =
        f0.iter().filter(|&&f| f > RESAMPLER_VOICED_F0).count() as f64 / f0.len() as f64;
    let out_max = if output.is_empty() {
        0.0
    } else {
        max_abs(&output) as f64
    };
    let gain = (if request.direct {
        0.0
    } else {
        request.volume as f64
    }) * 0.01;
    let auto_gain = resampler_auto_gain(
        out_max,
        segment.wav_max as f64,
        voiced_ratio,
        flags.peak_comp,
    );
    if auto_gain * gain != 1.0 {
        for s in output.iter_mut() {
            *s = (*s as f64 * auto_gain * gain) as f32;
        }
    }
    Ok(output)
}

/// Where a segment goes in a phrase, in ms from the phrase start.
#[derive(Clone, Copy, Debug, Default)]
pub struct Placement {
    pub pos_ms: f64,
    pub skip_ms: f64,
    pub length_ms: f64,
    pub fade_in_ms: f64,
    pub fade_out_ms: f64,
}

struct PlacedSegment {
    segment: Segment,
    skip_frames: i64,
    p0: i64,
    p1: i64,
    p3: i64,
    p4: i64,
}

impl PlacedSegment {
    fn new(config: &AnalysisConfig, segment: Segment, placement: &Placement) -> Self {
        let frames = |ms: f64| (ms / config.frame_ms).round_ties_even() as i64;
        let p0 = frames(placement.pos_ms).max(0);
        let p4 = frames(placement.pos_ms + placement.length_ms);
        Self {
            skip_frames: frames(placement.skip_ms),
            p1: frames(placement.pos_ms + placement.fade_in_ms).max(p0 + 1),
            p3: frames(placement.pos_ms + placement.length_ms - placement.fade_out_ms).min(p4 - 1),
            p0,
            p4,
            segment,
        }
    }

    /// The phrase frames in [p0, p4) the segment has analysis for. A preutterance lengthened past
    /// the oto's skips a negative amount, leaving frames before the analysis; those stay silent,
    /// as the wavtool leaves them.
    fn frames(&self) -> std::ops::Range<i64> {
        self.p0.max(self.p0 - self.skip_frames)
            ..self
                .p4
                .min(self.p0 - self.skip_frames + self.segment.len() as i64)
    }

    fn weight(&self, j: i64) -> f64 {
        if j < self.p1 {
            (j - self.p0) as f64 / (self.p1 - self.p0) as f64
        } else if j >= self.p3 {
            (self.p4 - j) as f64 / (self.p4 - self.p3) as f64
        } else {
            1.0
        }
    }

    fn segment_frame(&self, j: i64) -> usize {
        (self.skip_frames + j - self.p0) as usize
    }
}

/// Phrase-level curves on the synthesis frames: f0 in Hz, the rest in [0, 1].
#[derive(Clone, Debug, Default)]
pub struct PhraseCurves {
    pub f0: Vec<f64>,
    pub gender: Vec<f64>,
    pub tension: Vec<f64>,
    pub breathiness: Vec<f64>,
    pub voicing: Vec<f64>,
}

/// Blended WORLD features of a phrase; `sp_env` and `ap` hold `frames` rows of `fft_size / 2 + 1`.
#[derive(Clone, Debug)]
pub struct PhraseFeatures {
    pub frames: usize,
    pub f0: Vec<f64>,
    pub sp_env: Vec<f64>,
    pub ap: Vec<f64>,
}

/// Worldline-R phrase synthesis (`PhraseSynthV2`): segments analyzed with
/// [`PhraseSynth::analyze`], cross-faded over their envelopes and synthesized as one.
pub struct PhraseSynth {
    config: AnalysisConfig,
    segments: Vec<PlacedSegment>,
    curves: Option<PhraseCurves>,
}

impl PhraseSynth {
    pub fn new(fs: i32, hop_size: i32, fft_size: i32) -> Self {
        Self {
            config: AnalysisConfig::new(fs, hop_size, fft_size),
            segments: Vec::new(),
            curves: None,
        }
    }

    pub fn config(&self) -> &AnalysisConfig {
        &self.config
    }

    /// A segment of a phrase, with the input gain (volume and the `P` flag's auto gain) applied
    /// before analysis. With `source.harmonic` it carries the Worldline-R1.1 features. Thread safe,
    /// so requests can be analyzed in parallel.
    pub fn analyze(
        &self,
        source: &SourceAudio,
        region: &NoteRegion,
        volume: i32,
        peak_comp: i32,
    ) -> Result<Segment, SynthRequestError> {
        Segment::analyze(
            &self.config,
            source,
            region,
            InputGain::Phrase { volume, peak_comp },
        )
    }

    pub fn add_segment(&mut self, segment: Segment, placement: &Placement) {
        self.segments
            .push(PlacedSegment::new(&self.config, segment, placement));
    }

    pub fn set_curves(&mut self, curves: PhraseCurves) {
        self.curves = Some(curves);
    }

    fn total_frames(&self) -> usize {
        self.segments
            .iter()
            .map(|s| s.p4)
            .max()
            .map_or(0, |p4| p4.max(0) as usize)
            + 1
    }

    /// Voiced frames take the f0 curve.
    fn apply_f0_curve(&self, f0: &mut [f64]) {
        let Some(curves) = &self.curves else {
            return;
        };
        let fit = fit_curve(Some(&curves.f0), f0.len(), 0.0);
        for (f, fit) in f0.iter_mut().zip(fit) {
            if *f > self.config.f0_floor as f64 {
                *f = fit;
            }
        }
    }

    fn curve(
        &self,
        select: fn(&PhraseCurves) -> &Vec<f64>,
        length: usize,
        default_value: f64,
    ) -> Vec<f64> {
        fit_curve(
            self.curves.as_ref().map(|c| select(c).as_slice()),
            length,
            default_value,
        )
    }

    pub fn synth_features(&self) -> PhraseFeatures {
        let sp_size = self.config.sp_size();
        let total = self.total_frames();
        let mut f0 = vec![0.0; total];
        let mut sp_env = vec![1e-12; total * sp_size];
        let mut ap = vec![1.0; total * sp_size];
        let mut dirty = vec![false; total];

        for placed in &self.segments {
            let segment = &placed.segment;
            for j in placed.frames() {
                let weight = placed.weight(j);
                let seg_idx = placed.segment_frame(j);
                let j = j as usize;
                if !dirty[j] || weight > 0.5 {
                    f0[j] = segment.f0[seg_idx];
                }
                let (wa, wb) = if dirty[j] {
                    (1.0 - weight, weight)
                } else {
                    (0.0, 1.0)
                };
                let seg_rows = seg_idx * sp_size..(seg_idx + 1) * sp_size;
                let rows = j * sp_size..(j + 1) * sp_size;
                for ((sp, ap), (&seg_sp, &seg_ap)) in
                    sp_env[rows.clone()].iter_mut().zip(&mut ap[rows]).zip(
                        segment.sp_env[seg_rows.clone()]
                            .iter()
                            .zip(&segment.ap[seg_rows]),
                    )
                {
                    *sp += seg_sp * weight;
                    *ap = *ap * wa + seg_ap * wb;
                }
                dirty[j] = true;
            }
        }

        // The last frame repeats the one before; the wavtool fades the phrase out.
        if total >= 2 {
            let last = total - 1;
            f0[last] = f0[last - 1];
            sp_env.copy_within((last - 1) * sp_size..last * sp_size, last * sp_size);
            ap.copy_within((last - 1) * sp_size..last * sp_size, last * sp_size);
        }
        self.apply_f0_curve(&mut f0);
        PhraseFeatures {
            frames: total,
            f0,
            sp_env,
            ap,
        }
    }

    /// Worldline-R: WORLD synthesis of [`PhraseSynth::synth_features`] with the curves.
    pub fn synth(&self) -> Vec<f32> {
        if self.segments.is_empty() {
            return Vec::new();
        }
        let features = self.synth_features();
        let frames = features.frames;
        let gender = self.curve(|c| &c.gender, frames, 0.5);
        let tension = self.curve(|c| &c.tension, frames, 0.5);
        let breathiness = self.curve(|c| &c.breathiness, frames, 0.5);
        let voicing = self.curve(|c| &c.voicing, frames, 1.0);
        let controls = Controls {
            gender: Some(&gender),
            tension: Some(&tension),
            breathiness: Some(&breathiness),
            voicing: Some(&voicing),
        };
        let samples = world_synthesize(
            &features.f0,
            Spectrum::Sp(&features.sp_env),
            Aperiodicity::Ap(&features.ap),
            self.config.fft_size as usize,
            self.config.frame_ms,
            self.config.fs,
            &controls,
        );
        samples.into_iter().map(|s| s as f32).collect()
    }

    /// Worldline-R1.1: WORLD's periodic half plus continuous noise
    /// ([`world_synthesis_continuous_noise`]). Segments blend as in
    /// [`PhraseSynth::synth_features`], with each frame's stretch and Rd blended like ap and the
    /// harmonic envelope like sp.
    ///
    /// # Panics
    /// When a segment was analyzed without the harmonic part.
    pub fn synth_continuous_noise(&self, seed: u64) -> Vec<f32> {
        if self.segments.is_empty() {
            return Vec::new();
        }
        let sp_size = self.config.sp_size();
        let total = self.total_frames();
        let mut f0 = vec![0.0; total];
        let mut sp = vec![1e-12; total * sp_size];
        let mut sp_harmonic = vec![1e-12; total * sp_size];
        let mut ap = vec![1.0; total * sp_size];
        let mut stretch = vec![1.0; total];
        let mut rd = vec![1.0; total];
        let mut dirty = vec![false; total];

        for placed in &self.segments {
            let segment = &placed.segment;
            let seg_sp_harmonic = segment
                .sp_env_harmonic
                .as_ref()
                .expect("Worldline-R1.1 synthesis needs the hnsep analysis.");
            for j in placed.frames() {
                let weight = placed.weight(j);
                let seg_idx = placed.segment_frame(j);
                let j = j as usize;
                if !dirty[j] || weight > 0.5 {
                    f0[j] = segment.f0[seg_idx];
                }
                let (wa, wb) = if dirty[j] {
                    (1.0 - weight, weight)
                } else {
                    (0.0, 1.0)
                };
                for k in 0..sp_size {
                    let (dst, src) = (j * sp_size + k, seg_idx * sp_size + k);
                    sp[dst] += segment.sp_env[src] * weight;
                    sp_harmonic[dst] += seg_sp_harmonic[src] * weight;
                    ap[dst] = ap[dst] * wa + segment.ap[src] * wb;
                }
                stretch[j] = stretch[j] * wa + segment.stretch[seg_idx] * wb;
                rd[j] = rd[j] * wa + segment.rd[seg_idx] * wb;
                dirty[j] = true;
            }
        }
        if total >= 2 {
            let last = total - 1;
            f0[last] = f0[last - 1];
            stretch[last] = stretch[last - 1];
            rd[last] = rd[last - 1];
            for rows in [&mut sp, &mut sp_harmonic, &mut ap] {
                rows.copy_within((last - 1) * sp_size..last * sp_size, last * sp_size);
            }
        }
        self.apply_f0_curve(&mut f0);

        let gender = self.curve(|c| &c.gender, total, 0.5);
        let tension = self.curve(|c| &c.tension, total, 0.5);
        apply_rd_tension(&self.config, &f0, &mut sp_harmonic, &rd, &tension, &gender);
        let untouched_tension = vec![0.5; total];
        let breathiness = self.curve(|c| &c.breathiness, total, 0.5);
        let voicing = self.curve(|c| &c.voicing, total, 1.0);
        let samples = world_synthesize_continuous_noise(
            &f0,
            &sp,
            &sp_harmonic,
            &ap,
            &stretch,
            self.config.fft_size as usize,
            self.config.hop_size as usize,
            self.config.fs,
            seed,
            &gender,
            &untouched_tension,
            &breathiness,
            &voicing,
        );
        samples.into_iter().map(|s| s as f32).collect()
    }
}

/// Tension (0.5 + 0.005 x, x in -100..100) as Rd: each voiced frame's harmonic envelope gets the
/// gains of moving the source's Rd to [`glottal::tense_rd`], on the harmonics of the synthesized
/// f0. The synthesis then shifts the envelope for gender, so the gains are placed where that
/// shift brings them home.
pub fn apply_rd_tension(
    config: &AnalysisConfig,
    f0: &[f64],
    sp_harmonic: &mut [f64],
    rd: &[f64],
    tension: &[f64],
    gender: &[f64],
) {
    let sp_size = config.sp_size();
    let bin_hz = config.fs as f64 / config.fft_size as f64;
    for j in 0..f0.len() {
        let t = (tension[j] - 0.5) * 200.0;
        if f0[j] <= config.f0_floor as f64 || t.abs() < 1e-9 {
            continue;
        }
        let rd2 = glottal::tense_rd(rd[j], t);
        let gains = glottal::gains(rd[j], rd2, f0[j], (config.fs as f64 / 2.0 / f0[j]) as usize);
        // As the gender shift: bin b moves to b / ratio.
        let ratio = 2f64.powf(((gender[j] - 0.5) * 200.0).round() * 0.01);
        for (b, power) in sp_harmonic[j * sp_size..(j + 1) * sp_size]
            .iter_mut()
            .enumerate()
        {
            let g = glottal::gain_at(&gains, f0[j], b as f64 * bin_hz / ratio);
            *power *= g * g;
        }
    }
}

/// Resizes a curve to `length` frames, padding with its last value.
fn fit_curve(curve: Option<&[f64]>, length: usize, default_value: f64) -> Vec<f64> {
    let Some(curve) = curve.filter(|c| !c.is_empty()) else {
        return vec![default_value; length];
    };
    let copy = length.min(curve.len());
    let mut result = curve[..copy].to_vec();
    result.resize(length, curve[curve.len() - 1]);
    result
}

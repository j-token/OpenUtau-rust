//! Pure Rust port of worldline: the WORLD vocoder based resampler and its analysis tools.
//!
//! Ported from OpenUtau's `cpp/worldline` together with its pinned dependencies: WORLD
//! (`world.patch` applied), ttk592/spline (`spline.patch`), libpyin and libgvps. Floating point
//! types, operation order and the random generators are kept, so results match the C++ build to
//! rounding. WORLD's FFT plans run on realfft/rustfft instead of Ooura's routines, which agree to
//! rounding (tested against them).
//!
//! Spectral data is row-major: frame i of a spectrogram or aperiodicity is
//! `data[i * (fft_size / 2 + 1)..(i + 1) * (fft_size / 2 + 1)]`, as in the flat buffers the
//! C# side passes.
//!
//! | `worldline.h` / `Worldline.cs`  | Rust                                    |
//! |---------------------------------|-----------------------------------------|
//! | `F0FrameCount`                  | [`f0_frame_count`]                      |
//! | `F0`                            | [`f0`] (`method` as [`F0Method`])       |
//! | `DecodeMgc`                     | [`decode_mgc`]                          |
//! | `DecodeBap`                     | [`decode_bap`]                          |
//! | `AnalysisConfig`, `InitAnalysisConfig` | [`AnalysisConfig`], [`AnalysisConfig::new`] |
//! | `WorldAnalysisF0In`             | [`world_analysis_f0_in`]                |
//! | `WorldSynthesisSampleCount`     | [`world_synthesis_sample_count`]        |
//! | `WorldSynthesis`                | [`world_synthesis`] (`mgc_or_sp`/`is_mgc` as [`Spectrum`], `bap_or_ap`/`is_bap` as [`Aperiodicity`], null controls as `None`) |
//! | `HnAnalysisF0In`                | [`hn_analysis_f0_in`]                   |
//! | `WorldSynthesisContinuousNoise` | [`world_synthesis_continuous_noise`]    |
//! | `ResamplerAutoGain` (C#)        | [`resampler_auto_gain`]                 |
//!
//! Lengths that the C API takes next to a pointer come from the slices. Output slices must
//! hold at least what the C buffers must hold. Unlike the C export, [`world_synthesis`] never
//! writes the gender shift back into a caller's spectrogram.
//!
//! The C# wrappers of `Worldline.cs` that allocate their outputs are [`f0_contour`],
//! [`decode_mgc_to_sp`], [`decode_bap_to_ap`], [`world_analysis`], [`hn_analysis`],
//! [`world_synthesize`] and [`world_synthesize_continuous_noise`]. Its `SourceF0`, `Resample`
//! and `PhraseSynthV2` are in [`synth`], on audio the caller loads; `Analysis/GlottalRd.cs` and
//! `Analysis/LfModel.cs` are in [`glottal`].

mod analysis_cache;
pub mod continuous_noise;
pub mod effects;
pub mod f0;
pub mod glottal;
pub mod pyin;
pub mod spline;
pub mod synth;
pub mod world;

use continuous_noise::{continuous_noise, smooth_freq, stft_power, window_power};
use effects::{get_tension_coefficients, GenderShifter};
use world::cheaptrick::{cheaptrick, get_f0_floor_for_cheaptrick, CheapTrickOption};
use world::codec::{decode_aperiodicity, decode_spectral_envelope, get_number_of_aperiodicities};
use world::d4c::{d4c, D4COption};
use world::dio::get_samples_for_dio;
use world::synthesis::{synthesis, SynthesisInput};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum F0Method {
    /// Only the frame count: the caller fills in the contour (from a .frq file).
    Silence,
    Dio,
    Harvest,
    Pyin,
}

impl F0Method {
    /// The C API's `method`: -1 silence, 1 harvest, 2 pyin, anything else dio.
    pub fn from_code(method: i32) -> Self {
        match method {
            -1 => Self::Silence,
            1 => Self::Harvest,
            2 => Self::Pyin,
            _ => Self::Dio,
        }
    }
}

/// Upper bound on the frames [`f0`] writes.
pub fn f0_frame_count(length: usize, fs: i32, frame_period: f64, method: F0Method) -> usize {
    if length == 0 {
        return 0;
    }
    let count = get_samples_for_dio(fs, length, frame_period);
    if method != F0Method::Pyin {
        return count;
    }
    // pyin steps by round(fs * frame_period / 1000) samples, which the rounding can make
    // slightly shorter than frame_period.
    let nhop = ((fs as f64 * frame_period / 1000.0).round() as i32).max(1) as usize;
    count.max(length / nhop)
}

/// Writes the f0 contour into `f0_out`, which must hold [`f0_frame_count`] values; frames past
/// the estimate are zeroed. Returns the number of frames estimated.
pub fn f0(
    samples: &[f32],
    fs: i32,
    frame_period: f64,
    method: F0Method,
    f0_out: &mut [f64],
) -> usize {
    if samples.is_empty() {
        return 0;
    }
    let capacity = f0_frame_count(samples.len(), fs, frame_period, method);
    let f0_out = &mut f0_out[..capacity];
    let samples: Vec<f64> = samples.iter().map(|&s| s as f64).collect();
    let estimate = match method {
        F0Method::Silence => {
            f0_out.fill(0.0);
            return capacity;
        }
        F0Method::Dio => f0::estimate_dio(&samples, fs, frame_period).0,
        F0Method::Harvest => f0::estimate_harvest(&samples, fs, frame_period).0,
        F0Method::Pyin => f0::estimate_pyin(&samples, fs, frame_period).0,
    };
    let f0_length = capacity.min(estimate.len());
    f0_out[..f0_length].copy_from_slice(&estimate[..f0_length]);
    f0_out[f0_length..].fill(0.0);
    f0_length
}

/// `Worldline.F0`: the estimated contour, as many frames as [`f0`] writes.
pub fn f0_contour(samples: &[f32], fs: i32, frame_period: f64, method: F0Method) -> Vec<f64> {
    let mut contour = vec![0.0; f0_frame_count(samples.len(), fs, frame_period, method)];
    let length = f0(samples, fs, frame_period, method, &mut contour);
    contour.truncate(length);
    contour
}

/// `mgc` holds `f0_length` rows of `mgc_size`; `spectrogram` must hold `f0_length` rows of
/// `fft_size / 2 + 1`.
pub fn decode_mgc(
    f0_length: usize,
    mgc: &[f64],
    mgc_size: usize,
    fft_size: usize,
    fs: i32,
    spectrogram: &mut [f64],
) {
    decode_spectral_envelope(mgc, f0_length, fs, fft_size, mgc_size, spectrogram);
}

/// `bap` holds `f0_length` rows of [`number_of_aperiodicities`]; `aperiodicity` must hold
/// `f0_length` rows of `fft_size / 2 + 1`.
pub fn decode_bap(
    f0_length: usize,
    bap: &[f64],
    fft_size: usize,
    fs: i32,
    aperiodicity: &mut [f64],
) {
    decode_aperiodicity(bap, f0_length, fs, fft_size, aperiodicity);
}

/// `Worldline.DecodeMgc`: `f0_length` rows of `fft_size / 2 + 1`, the mgc row width taken from
/// `mgc.len()`.
pub fn decode_mgc_to_sp(f0_length: usize, mgc: &[f64], fft_size: usize, fs: i32) -> Vec<f64> {
    let mut sp = vec![0.0; f0_length * (fft_size / 2 + 1)];
    if f0_length > 0 {
        decode_mgc(f0_length, mgc, mgc.len() / f0_length, fft_size, fs, &mut sp);
    }
    sp
}

/// `Worldline.DecodeBap`: `f0_length` rows of `fft_size / 2 + 1`.
pub fn decode_bap_to_ap(f0_length: usize, bap: &[f64], fft_size: usize, fs: i32) -> Vec<f64> {
    let mut ap = vec![0.0; f0_length * (fft_size / 2 + 1)];
    decode_bap(f0_length, bap, fft_size, fs, &mut ap);
    ap
}

/// Width of a coded aperiodicity (BAP) row at `fs`.
pub fn number_of_aperiodicities(fs: i32) -> usize {
    get_number_of_aperiodicities(fs)
}

/// `#[repr(C)]` so it keeps the layout of the C struct the C# side marshals.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnalysisConfig {
    pub fs: i32,
    pub hop_size: i32,
    pub fft_size: i32,
    pub f0_floor: f32,
    pub frame_ms: f64,
}

impl AnalysisConfig {
    /// `InitAnalysisConfig`: the lowest f0 CheapTrick resolves at `fft_size`, and the hop in ms.
    pub fn new(fs: i32, hop_size: i32, fft_size: i32) -> Self {
        Self {
            fs,
            hop_size,
            fft_size,
            f0_floor: get_f0_floor_for_cheaptrick(fs, fft_size as usize) as f32,
            frame_ms: hop_size as f64 * 1000.0 / fs as f64,
        }
    }

    fn sp_size(&self) -> usize {
        self.fft_size as usize / 2 + 1
    }

    fn time_axis(&self, num_frames: usize) -> Vec<f64> {
        (0..num_frames)
            .map(|i| i as f64 * self.frame_ms / 1000.0)
            .collect()
    }

    fn cheaptrick(&self, x: &[f64], time_axis: &[f64], f0: &[f64], sp_out: &mut [f64]) {
        let option = CheapTrickOption {
            f0_floor: self.f0_floor as f64,
            fft_size: self.fft_size as usize,
            ..CheapTrickOption::new(self.fs)
        };
        cheaptrick(
            x,
            self.fs,
            time_axis,
            f0,
            &option,
            &mut sp_out[..f0.len() * self.sp_size()],
        );
    }
}

/// CheapTrick and D4C (threshold 0) at the frames of `f0_in`. Each output must hold
/// `f0_in.len()` rows of `fft_size / 2 + 1`.
pub fn world_analysis_f0_in(
    config: &AnalysisConfig,
    samples: &[f32],
    f0_in: &[f64],
    sp_env_out: &mut [f64],
    ap_out: &mut [f64],
) {
    let x: Vec<f64> = samples.iter().map(|&s| s as f64).collect();
    let time_axis = config.time_axis(f0_in.len());
    config.cheaptrick(&x, &time_axis, f0_in, sp_env_out);
    let option = D4COption { threshold: 0.0 };
    let ap_len = f0_in.len() * config.sp_size();
    d4c(
        &x,
        config.fs,
        &time_axis,
        f0_in,
        config.fft_size as usize,
        &option,
        &mut ap_out[..ap_len],
    );
}

/// `Worldline.WorldAnalysisF0In`: the spectral envelope and aperiodicity, `f0_in.len()` rows of
/// `fft_size / 2 + 1` each.
pub fn world_analysis(
    config: &AnalysisConfig,
    samples: &[f32],
    f0_in: &[f64],
) -> (Vec<f64>, Vec<f64>) {
    let mut sp_env = vec![0.0; f0_in.len() * config.sp_size()];
    let mut ap = vec![0.0; sp_env.len()];
    world_analysis_f0_in(config, samples, f0_in, &mut sp_env, &mut ap);
    (sp_env, ap)
}

/// Number of samples [`world_synthesis`] writes.
pub fn world_synthesis_sample_count(f0_length: usize, frame_period: f64, fs: i32) -> usize {
    if f0_length == 0 {
        return 0;
    }
    1 + ((f0_length - 1) as f64 * frame_period / 1000.0 * fs as f64) as usize
}

#[derive(Clone, Copy, Debug)]
pub enum Spectrum<'a> {
    /// Mel-generalized cepstrum, rows of `size`.
    Mgc { data: &'a [f64], size: usize },
    /// Spectral envelope, rows of `fft_size / 2 + 1`.
    Sp(&'a [f64]),
}

#[derive(Clone, Copy, Debug)]
pub enum Aperiodicity<'a> {
    /// Band aperiodicity, rows of [`number_of_aperiodicities`].
    Bap(&'a [f64]),
    /// Rows of `fft_size / 2 + 1`.
    Ap(&'a [f64]),
}

/// Per-frame voice controls, each in [0, 1]. `None` leaves the voice unmodified, the same
/// as gender, tension and breathiness 0.5 and voicing 1.
#[derive(Clone, Copy, Debug, Default)]
pub struct Controls<'a> {
    pub gender: Option<&'a [f64]>,
    pub tension: Option<&'a [f64]>,
    pub breathiness: Option<&'a [f64]>,
    pub voicing: Option<&'a [f64]>,
}

fn control_value(control: f64) -> i64 {
    ((control - 0.5) * 200.0).round() as i64
}

/// Linear gain on the aperiodic part, continuous at 0.5 (= 1, unmodified):
/// [0, 0.5] -> [0, 1], (0.5, 1] -> (1, 3].
fn breathiness_gain(breathiness: f64) -> f64 {
    if breathiness > 0.5 {
        breathiness * 4.0 - 1.0
    } else {
        breathiness * 2.0
    }
}

/// WORLD synthesis with worldline's controls. `y` must hold
/// [`world_synthesis_sample_count`] samples. Returns that count.
#[allow(clippy::too_many_arguments)]
pub fn world_synthesis(
    f0: &[f64],
    spectrum: Spectrum,
    aperiodicity: Aperiodicity,
    fft_size: usize,
    frame_period: f64,
    fs: i32,
    controls: &Controls,
    y: &mut [f64],
) -> usize {
    let f0_length = f0.len();
    let sp_size = fft_size / 2 + 1;
    let count = f0_length * sp_size;

    let mut sp = vec![0.0; count];
    match spectrum {
        Spectrum::Mgc { data, size } => {
            decode_spectral_envelope(data, f0_length, fs, fft_size, size, &mut sp)
        }
        Spectrum::Sp(data) => sp.copy_from_slice(&data[..count]),
    }
    let ap = match aperiodicity {
        Aperiodicity::Bap(data) => {
            let mut ap = vec![0.0; count];
            decode_aperiodicity(data, f0_length, fs, fft_size, &mut ap);
            std::borrow::Cow::Owned(ap)
        }
        Aperiodicity::Ap(data) => std::borrow::Cow::Borrowed(&data[..count]),
    };

    let y_length = world_synthesis_sample_count(f0_length, frame_period, fs);

    if let Some(gender) = controls.gender {
        let mut shifter = GenderShifter::default();
        for (row, &g) in sp.chunks_exact_mut(sp_size).zip(gender) {
            shifter.shift(row, control_value(g));
        }
    }

    let mut tension = vec![1.0; count];
    if let Some(values) = controls.tension {
        for (i, row) in tension.chunks_exact_mut(sp_size).enumerate() {
            get_tension_coefficients(f0[i], fs, control_value(values[i]), sp_size, row);
        }
    }

    let breathiness: Vec<f64> = match controls.breathiness {
        Some(values) => values[..f0_length]
            .iter()
            .map(|&b| breathiness_gain(b))
            .collect(),
        None => vec![1.0; f0_length],
    };
    let voicing: Vec<f64> = match controls.voicing {
        Some(values) => values[..f0_length].to_vec(),
        None => vec![1.0; f0_length],
    };

    let input = SynthesisInput {
        f0,
        spectrogram: &sp,
        aperiodicity: &ap,
        fft_size,
        frame_period,
        fs,
        tension: &tension,
        breathiness: &breathiness,
        voicing: &voicing,
    };
    synthesis(&input, &mut y[..y_length]);
    y_length
}

/// `Worldline.WorldSynthesis`: [`world_synthesis`] into a new buffer.
pub fn world_synthesize(
    f0: &[f64],
    spectrum: Spectrum,
    aperiodicity: Aperiodicity,
    fft_size: usize,
    frame_period: f64,
    fs: i32,
    controls: &Controls,
) -> Vec<f64> {
    let mut y = vec![0.0; world_synthesis_sample_count(f0.len(), frame_period, fs)];
    world_synthesis(
        f0,
        spectrum,
        aperiodicity,
        fft_size,
        frame_period,
        fs,
        controls,
        &mut y,
    );
    y
}

/// [`hn_analysis_f0_in`]'s outputs, `f0_in.len()` rows of `fft_size / 2 + 1` each.
#[derive(Clone, Debug)]
pub struct HnFeatures {
    pub sp_env: Vec<f64>,
    pub sp_harmonic: Vec<f64>,
    pub ap: Vec<f64>,
}

/// `Worldline.HnAnalysisF0In`.
///
/// # Panics
/// When `harmonic` and `samples` differ in length.
pub fn hn_analysis(
    config: &AnalysisConfig,
    samples: &[f32],
    harmonic: &[f32],
    f0_in: &[f64],
) -> HnFeatures {
    assert_eq!(
        harmonic.len(),
        samples.len(),
        "harmonic and samples differ in length"
    );
    let count = f0_in.len() * config.sp_size();
    let mut features = HnFeatures {
        sp_env: vec![0.0; count],
        sp_harmonic: vec![0.0; count],
        ap: vec![0.0; count],
    };
    hn_analysis_f0_in(
        config,
        samples,
        harmonic,
        f0_in,
        &mut features.sp_env,
        &mut features.sp_harmonic,
        &mut features.ap,
    );
    features
}

/// Worldline-R1.1 analysis from a harmonic/noise separation of `samples`, whose harmonic part
/// is `harmonic` (the noise part is the difference). Each output must hold `f0_in.len()` rows
/// of `fft_size / 2 + 1`: CheapTrick of samples, CheapTrick of harmonic, and noise power over
/// total per frame (Hann of `2 * hop_size`) and bin, smoothed over 400 Hz, clipped to
/// [1e-3, 1 - 1e-3] and fully aperiodic where `f0_in` is unvoiced.
pub fn hn_analysis_f0_in(
    config: &AnalysisConfig,
    samples: &[f32],
    harmonic: &[f32],
    f0_in: &[f64],
    sp_env_out: &mut [f64],
    sp_harmonic_out: &mut [f64],
    ap_out: &mut [f64],
) {
    let num_frames = f0_in.len();
    let x: Vec<f64> = samples.iter().map(|&s| s as f64).collect();
    let h: Vec<f64> = harmonic[..x.len()].iter().map(|&s| s as f64).collect();
    let n: Vec<f64> = x.iter().zip(&h).map(|(x, h)| x - h).collect();
    let time_axis = config.time_axis(num_frames);
    config.cheaptrick(&x, &time_axis, f0_in, sp_env_out);
    config.cheaptrick(&h, &time_axis, f0_in, sp_harmonic_out);

    let fft_size = config.fft_size as usize;
    let hop_size = config.hop_size as usize;
    let bins = config.sp_size();
    let width = (400.0 / (config.fs as f64 / fft_size as f64)).round() as usize;
    let mut ph = stft_power(&h, hop_size, num_frames, fft_size);
    let mut pn = stft_power(&n, hop_size, num_frames, fft_size);
    smooth_freq(&mut ph, bins, width);
    smooth_freq(&mut pn, bins, width);
    for (i, &f0) in f0_in.iter().enumerate() {
        let is_unvoiced = f0 <= config.f0_floor as f64;
        for j in i * bins..(i + 1) * bins {
            let v = if is_unvoiced {
                1.0
            } else {
                pn[j] / (ph[j] + pn[j] + 1e-20)
            };
            ap_out[j] = v.clamp(1e-3, 1.0 - 1e-3);
        }
    }
}

/// Worldline-R1.1 synthesis from [`hn_analysis_f0_in`] features: WORLD's periodic half from
/// `harmonic_sp`, fully periodic, plus continuous noise. Bins of `ap` below f0 count as
/// periodic. The noise is shaped to WORLD's own noise spectrum (gender-shifted `sp * ap`
/// scaled by the breathiness gain); `stretch` (output ms per source ms) flattens it onto that
/// spectrum at 1 and keeps its natural fluctuation from 2 on. The same seed gives the same
/// noise. All controls are required. `y` must hold [`world_synthesis_sample_count`] samples
/// at a frame period of `hop_size` samples. Returns that count.
#[allow(clippy::too_many_arguments)]
pub fn world_synthesis_continuous_noise(
    f0: &[f64],
    sp: &[f64],
    harmonic_sp: &[f64],
    ap: &[f64],
    stretch: &[f64],
    fft_size: usize,
    hop_size: usize,
    fs: i32,
    seed: u64,
    y: &mut [f64],
    gender: &[f64],
    tension: &[f64],
    breathiness: &[f64],
    voicing: &[f64],
) -> usize {
    let f0_length = f0.len();
    if f0_length == 0 {
        return 0;
    }
    let sp_size = fft_size / 2 + 1;
    let count = f0_length * sp_size;
    let frame_period = hop_size as f64 * 1000.0 / fs as f64;
    let y_length = world_synthesis_sample_count(f0_length, frame_period, fs);

    // Below f0 CheapTrick's sp is flat at the first harmonic's level, not a real spectrum; the
    // separation's ratio there would render a hum under the voice. D4C's aperiodicity starts
    // at -60 dB at 0 Hz for the same reason.
    let mut ap_used = ap[..count].to_vec();
    let f0_floor = get_f0_floor_for_cheaptrick(fs, fft_size);
    for (row, &f) in ap_used.chunks_exact_mut(sp_size).zip(f0) {
        if f <= f0_floor {
            continue;
        }
        let below = sp_size.min((f * fft_size as f64 / fs as f64).ceil() as usize);
        row[..below].fill(1e-3);
    }

    // Breathiness 0 mutes WORLD's own aperiodic part.
    let mut periodic = vec![0.0; y_length];
    let no_aperiodicity = vec![0.0; count];
    let no_breath = vec![0.0; f0_length];
    let periodic_controls = Controls {
        gender: Some(gender),
        tension: Some(tension),
        breathiness: Some(&no_breath),
        voicing: Some(voicing),
    };
    world_synthesis(
        f0,
        Spectrum::Sp(harmonic_sp),
        Aperiodicity::Ap(&no_aperiodicity),
        fft_size,
        frame_period,
        fs,
        &periodic_controls,
        &mut periodic,
    );

    let window_power = window_power(hop_size);
    let mut target = sp[..count].to_vec();
    let mut alpha = vec![0.0; f0_length];
    let mut shifter = GenderShifter::default();
    for (i, row) in target.chunks_exact_mut(sp_size).enumerate() {
        shifter.shift(row, control_value(gender[i]));
        let gain = breathiness_gain(breathiness[i]);
        let a = &ap_used[i * sp_size..(i + 1) * sp_size];
        for (t, &a) in row.iter_mut().zip(a) {
            *t *= a * window_power * gain * gain;
        }
        alpha[i] = (2.0 - stretch[i]).clamp(0.0, 1.0);
    }
    let noise = continuous_noise(
        &target, f0_length, hop_size, y_length, &alpha, seed, fft_size,
    );
    for ((y, p), n) in y[..y_length].iter_mut().zip(&periodic).zip(&noise) {
        *y = p + n;
    }
    y_length
}

/// `Worldline.WorldSynthesisContinuousNoise`: [`world_synthesis_continuous_noise`] into a new
/// buffer.
#[allow(clippy::too_many_arguments)]
pub fn world_synthesize_continuous_noise(
    f0: &[f64],
    sp: &[f64],
    harmonic_sp: &[f64],
    ap: &[f64],
    stretch: &[f64],
    fft_size: usize,
    hop_size: usize,
    fs: i32,
    seed: u64,
    gender: &[f64],
    tension: &[f64],
    breathiness: &[f64],
    voicing: &[f64],
) -> Vec<f64> {
    let frame_period = hop_size as f64 * 1000.0 / fs as f64;
    let mut y = vec![0.0; world_synthesis_sample_count(f0.len(), frame_period, fs)];
    world_synthesis_continuous_noise(
        f0,
        sp,
        harmonic_sp,
        ap,
        stretch,
        fft_size,
        hop_size,
        fs,
        seed,
        &mut y,
        gender,
        tension,
        breathiness,
        voicing,
    );
    y
}

/// `Worldline.ResamplerAutoGain`: the auto gain factor of [`effects::auto_gain`], without the
/// volume.
pub fn resampler_auto_gain(out_max: f64, wav_max: f64, voiced_ratio: f64, peak_comp: i32) -> f64 {
    let weight = 1.0 / (1.0 + (5.0 - 10.0 * voiced_ratio).exp());
    let max = out_max * weight + wav_max * (1.0 - weight);
    if max == 0.0 {
        1.0
    } else {
        (0.5 / max).powf(peak_comp as f64 * 0.01)
    }
}

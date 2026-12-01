//! Compares against outputs of the original C++ worldline (WORLD f8dd5fb2 + world.patch,
//! spline + spline.patch, libpyin + libgvps with FP_TYPE=double), built with MinGW g++ 16.1
//! `-O2 -ffp-contract=off` on the inputs stored next to them. See tests/golden/README.md.

use std::path::PathBuf;

use openutau_worldline::*;

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name)
}

fn read_f64(name: &str) -> Vec<f64> {
    let bytes = std::fs::read(golden_path(name)).unwrap();
    bytes
        .chunks_exact(8)
        .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
        .collect()
}

fn read_f32(name: &str) -> Vec<f32> {
    let bytes = std::fs::read(golden_path(name)).unwrap();
    bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect()
}

/// Largest difference relative to the largest reference magnitude, so that values near zero
/// do not dominate.
fn assert_close(name: &str, actual: &[f64], expected: &[f64], tolerance: f64) {
    assert_eq!(actual.len(), expected.len(), "{name}: length");
    let scale = expected
        .iter()
        .fold(0.0f64, |m, v| m.max(v.abs()))
        .max(f64::MIN_POSITIVE);
    let max_error = actual
        .iter()
        .zip(expected)
        .fold(0.0f64, |m, (a, e)| m.max((a - e).abs()));
    let relative = max_error / scale;
    eprintln!("{name}: max |diff| / max |expected| = {relative:e}");
    assert!(
        relative <= tolerance,
        "{name}: {relative:e} > {tolerance:e}"
    );
}

const TOLERANCE: f64 = 1e-9;

struct Analysis {
    config: AnalysisConfig,
    x: Vec<f32>,
    f0: Vec<f64>,
    sp: Vec<f64>,
    ap: Vec<f64>,
}

impl Analysis {
    fn load() -> Self {
        let config = AnalysisConfig::new(22050, 220, 1024);
        let x = read_f32("ana_input.f32");
        let f0 = read_f64("ana_f0.f64");
        let sp = read_f64("ana_sp.f64");
        let ap = read_f64("ana_ap.f64");
        Self {
            config,
            x,
            f0,
            sp,
            ap,
        }
    }

    fn sp_len(&self) -> usize {
        self.f0.len() * (self.config.fft_size as usize / 2 + 1)
    }

    /// Gender, tension, breathiness and voicing, as the C++ generator made them.
    fn ramps(&self) -> [Vec<f64>; 4] {
        let n = self.f0.len();
        [
            ramp(n, 0.3, 0.7),
            ramp(n, 0.0, 1.0),
            ramp(n, 0.2, 0.9),
            ramp(n, 1.0, 0.6),
        ]
    }
}

fn ramp(n: usize, from: f64, to: f64) -> Vec<f64> {
    (0..n)
        .map(|i| from + (to - from) * i as f64 / (n.max(2) - 1) as f64)
        .collect()
}

fn check_f0(method: F0Method, golden: &str) {
    let x = read_f32("f0_input.f32");
    let mut f0_out = vec![0.0; f0_frame_count(x.len(), 44100, 5.0, method)];

    let len = f0(&x, 44100, 5.0, method, &mut f0_out);

    assert_close(golden, &f0_out[..len], &read_f64(golden), TOLERANCE);
}

#[test]
fn dio_matches_cpp() {
    check_f0(F0Method::Dio, "f0_method0.f64");
}

#[test]
fn harvest_matches_cpp() {
    check_f0(F0Method::Harvest, "f0_method1.f64");
}

#[test]
fn pyin_matches_cpp() {
    check_f0(F0Method::Pyin, "f0_method2.f64");
}

#[test]
fn dio_ss_matches_cpp() {
    let x: Vec<f64> = read_f32("f0_input.f32").iter().map(|&s| s as f64).collect();

    let (f0, _) = f0::estimate_dio_ss(&x, 44100, 5.0);

    assert_close("f0_dio_ss", &f0, &read_f64("f0_dio_ss.f64"), TOLERANCE);
}

#[test]
fn analysis_f0_matches_cpp() {
    let a = Analysis::load();
    let mut f0_out = vec![0.0; f0_frame_count(a.x.len(), 22050, a.config.frame_ms, F0Method::Dio)];

    let len = f0(&a.x, 22050, a.config.frame_ms, F0Method::Dio, &mut f0_out);

    assert_close("ana_f0", &f0_out[..len], &a.f0, TOLERANCE);
}

#[test]
fn world_analysis_matches_cpp() {
    let a = Analysis::load();
    let mut sp = vec![0.0; a.sp_len()];
    let mut ap = vec![0.0; a.sp_len()];

    world_analysis_f0_in(&a.config, &a.x, &a.f0, &mut sp, &mut ap);

    assert_close("ana_sp", &sp, &a.sp, TOLERANCE);
    assert_close("ana_ap", &ap, &a.ap, TOLERANCE);
}

#[test]
fn hn_analysis_matches_cpp() {
    let a = Analysis::load();
    let harmonic = read_f32("ana_harmonic.f32");
    let mut sp = vec![0.0; a.sp_len()];
    let mut sp_harmonic = vec![0.0; a.sp_len()];
    let mut ap = vec![0.0; a.sp_len()];

    hn_analysis_f0_in(
        &a.config,
        &a.x,
        &harmonic,
        &a.f0,
        &mut sp,
        &mut sp_harmonic,
        &mut ap,
    );

    assert_close("hn_sp", &sp, &read_f64("hn_sp.f64"), TOLERANCE);
    assert_close(
        "hn_sp_harmonic",
        &sp_harmonic,
        &read_f64("hn_sp_harmonic.f64"),
        TOLERANCE,
    );
    assert_close("hn_ap", &ap, &read_f64("hn_ap.f64"), TOLERANCE);
}

#[test]
fn decoders_match_cpp() {
    let a = Analysis::load();
    let frames = a.f0.len();
    let mut sp = vec![0.0; a.sp_len()];
    let mut ap = vec![0.0; a.sp_len()];

    decode_mgc(frames, &read_f64("mgc.f64"), 60, 1024, 22050, &mut sp);
    decode_bap(frames, &read_f64("bap.f64"), 1024, 22050, &mut ap);

    assert_close("decoded_sp", &sp, &read_f64("decoded_sp.f64"), TOLERANCE);
    assert_close("decoded_ap", &ap, &read_f64("decoded_ap.f64"), TOLERANCE);
}

fn synthesize(
    a: &Analysis,
    spectrum: Spectrum,
    aperiodicity: Aperiodicity,
    controls: &Controls,
) -> Vec<f64> {
    let mut y = vec![0.0; world_synthesis_sample_count(a.f0.len(), a.config.frame_ms, 22050)];
    let len = world_synthesis(
        &a.f0,
        spectrum,
        aperiodicity,
        1024,
        a.config.frame_ms,
        22050,
        controls,
        &mut y,
    );
    assert_eq!(len, y.len());
    y
}

#[test]
fn synthesis_matches_cpp() {
    let a = Analysis::load();
    let y = synthesize(
        &a,
        Spectrum::Sp(&a.sp),
        Aperiodicity::Ap(&a.ap),
        &Controls::default(),
    );
    assert_close("synth_plain", &y, &read_f64("synth_plain.f64"), TOLERANCE);
}

#[test]
fn synthesis_with_controls_matches_cpp() {
    let a = Analysis::load();
    let [gender, tension, breathiness, voicing] = a.ramps();
    let controls = Controls {
        gender: Some(&gender),
        tension: Some(&tension),
        breathiness: Some(&breathiness),
        voicing: Some(&voicing),
    };

    let y = synthesize(&a, Spectrum::Sp(&a.sp), Aperiodicity::Ap(&a.ap), &controls);

    assert_close(
        "synth_controls",
        &y,
        &read_f64("synth_controls.f64"),
        TOLERANCE,
    );
}

#[test]
fn synthesis_from_mgc_and_bap_matches_cpp() {
    let a = Analysis::load();
    let mgc = read_f64("mgc.f64");
    let bap = read_f64("bap.f64");

    let y = synthesize(
        &a,
        Spectrum::Mgc {
            data: &mgc,
            size: 60,
        },
        Aperiodicity::Bap(&bap),
        &Controls::default(),
    );

    assert_close("synth_mgc", &y, &read_f64("synth_mgc.f64"), TOLERANCE);
}

#[test]
fn continuous_noise_synthesis_matches_cpp() {
    let a = Analysis::load();
    let [gender, tension, breathiness, voicing] = a.ramps();
    let n = a.f0.len();
    let stretch = ramp(n, 0.8, 2.5);
    let mut y = vec![0.0; world_synthesis_sample_count(n, a.config.frame_ms, 22050)];

    world_synthesis_continuous_noise(
        &a.f0,
        &read_f64("hn_sp.f64"),
        &read_f64("hn_sp_harmonic.f64"),
        &read_f64("hn_ap.f64"),
        &stretch,
        1024,
        220,
        22050,
        7,
        &mut y,
        &gender,
        &tension,
        &breathiness,
        &voicing,
    );

    assert_close(
        "synth_continuous_noise",
        &y,
        &read_f64("synth_continuous_noise.f64"),
        TOLERANCE,
    );
}

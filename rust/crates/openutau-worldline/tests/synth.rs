//! The C# half of worldline: `Worldline.Resample`, `PhraseSynthV2`, `SourceF0` and `GlottalRd`,
//! with WorldlineR11Test.TensionReshapesTheHarmonicEnvelopeByRd.

use openutau_worldline::glottal;
use openutau_worldline::synth::{
    self, apply_rd_tension, FrqContour, NoteRegion, PhraseCurves, PhraseSynth, Placement,
    ResampleRequest, SourceAudio, SynthRequestError,
};
use openutau_worldline::{f0_contour, world_synthesis_sample_count, AnalysisConfig, F0Method};

const FS: i32 = 44100;

/// Ten harmonics of `hz` falling off as 1/k, so the spectral envelope covers the shifted pitches.
fn tone(hz: f64, seconds: f64) -> Vec<f32> {
    (0..(seconds * FS as f64) as usize)
        .map(|i| {
            let phase = 2.0 * std::f64::consts::PI * hz * i as f64 / FS as f64;
            (1..=10)
                .map(|k| 0.25 * (k as f64 * phase).sin() / k as f64)
                .sum::<f64>() as f32
        })
        .collect()
}

/// A .frq contour of 256-sample frames at `hz` over `samples`.
fn frq_of(samples: &[f32], hz: f64) -> Vec<f64> {
    vec![hz; samples.len() / 256 + 1]
}

fn source<'a>(samples: &'a [f32], frq: &'a [f64]) -> SourceAudio<'a> {
    SourceAudio {
        samples,
        frq: Some(FrqContour {
            f0: frq,
            hop_size: 256,
        }),
        harmonic: None,
    }
}

fn median_pitch(samples: &[f32]) -> f64 {
    let mut voiced: Vec<f64> = f0_contour(samples, FS, 5.0, F0Method::Dio)
        .into_iter()
        .filter(|&f| f > 0.0)
        .collect();
    assert!(voiced.len() > 10, "too few voiced frames: {}", voiced.len());
    voiced.sort_by(f64::total_cmp);
    voiced[voiced.len() / 2]
}

fn assert_pitch(samples: &[f32], expected_hz: f64) {
    let pitch = median_pitch(samples);
    assert!(
        (pitch / expected_hz - 1.0).abs() < 0.01,
        "pitch {pitch} Hz, expected {expected_hz} Hz"
    );
}

fn assert_finite(samples: &[f32]) {
    assert!(samples.iter().all(|s| s.is_finite()), "non-finite samples");
}

fn note_region() -> NoteRegion {
    NoteRegion {
        offset: 100.0,
        cutoff: 0.0,
        consonant: 50.0,
        velocity: 100,
        dur_required: 600.0,
    }
}

fn request(pitches: &[i32]) -> ResampleRequest<'_> {
    ResampleRequest {
        region: note_region(),
        tone: 64,
        tempo: 120.0,
        pitches,
        volume: 100,
        ..Default::default()
    }
}

#[test]
fn resample_renders_exactly_dur_required_at_the_note_pitch() {
    let samples = tone(220.0, 1.0);
    let frq = frq_of(&samples, 220.0);

    let output = synth::resample(&source(&samples, &frq), &request(&[])).unwrap();

    assert_eq!(output.len(), 26460);
    assert_finite(&output);
    assert_pitch(&output[2205..], 329.6275569128699);
}

#[test]
fn resample_analyzes_f0_with_pyin_without_a_frq_file() {
    let samples = tone(220.0, 0.8);
    let source = SourceAudio {
        samples: &samples,
        frq: None,
        harmonic: None,
    };

    let output = synth::resample(&source, &request(&[])).unwrap();

    assert_eq!(output.len(), 26460);
    assert_finite(&output);
    assert_pitch(&output[2205..], 329.6275569128699);
}

#[test]
fn resample_bends_the_pitch_by_the_cents_curve() {
    let samples = tone(220.0, 1.0);
    let frq = frq_of(&samples, 220.0);
    let pitches = vec![1200; 200];

    let output = synth::resample(&source(&samples, &frq), &request(&pitches)).unwrap();

    assert_pitch(&output[2205..], 659.2551138257398);
}

#[test]
fn resample_auto_gain_brings_the_peak_toward_half_scale() {
    let samples: Vec<f32> = tone(220.0, 1.0).iter().map(|s| s * 0.2).collect();
    let frq = frq_of(&samples, 220.0);

    let output = synth::resample(&source(&samples, &frq), &request(&[])).unwrap();

    let peak = output.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!(peak > 0.2 && peak < 1.0, "peak {peak}");
}

#[test]
fn resample_of_a_direct_phone_is_silent() {
    let samples = tone(220.0, 1.0);
    let frq = frq_of(&samples, 220.0);

    let output = synth::resample(
        &source(&samples, &frq),
        &ResampleRequest {
            direct: true,
            ..request(&[])
        },
    )
    .unwrap();

    assert_eq!(output.len(), 26460);
    assert!(output.iter().all(|&s| s == 0.0));
}

#[test]
fn resample_rejects_a_cutoff_past_the_end_of_the_file() {
    let samples = tone(220.0, 1.0);
    let frq = frq_of(&samples, 220.0);
    let request = ResampleRequest {
        region: NoteRegion {
            cutoff: -2000.0,
            ..note_region()
        },
        ..request(&[])
    };

    let error = synth::resample(&source(&samples, &frq), &request).unwrap_err();

    assert_eq!(error, SynthRequestError::CutOffExceedDuration);
}

#[test]
fn resample_rejects_a_cutoff_before_the_offset() {
    let samples = tone(220.0, 1.0);
    let frq = frq_of(&samples, 220.0);
    let request = ResampleRequest {
        region: NoteRegion {
            offset: 900.0,
            cutoff: 200.0,
            ..note_region()
        },
        ..request(&[])
    };

    let error = synth::resample(&source(&samples, &frq), &request).unwrap_err();

    assert_eq!(error, SynthRequestError::CutOffBeforeOffset);
}

#[test]
fn resample_rejects_empty_samples() {
    let error = synth::resample(&source(&[], &[]), &request(&[])).unwrap_err();

    assert_eq!(error, SynthRequestError::EmptySamples);
}

#[test]
fn source_f0_averages_the_voiced_frq_frames_onto_the_analysis_frames() {
    let config = AnalysisConfig::new(FS, 441, 2048);
    let samples = vec![0.0f32; 4410];
    let mut frq = vec![300.0; 18];
    frq[..4].fill(0.0);
    frq[4] = 200.0;

    let f0 = synth::source_f0(
        &samples,
        &config,
        Some(FrqContour {
            f0: &frq,
            hop_size: 256,
        }),
    );

    assert_eq!(f0[..4], [0.0, 200.0, 800.0 / 3.0, 300.0]);
    assert!(f0[4..].iter().all(|&f| f == 300.0));
}

fn phrase_segments(
    synth: &mut PhraseSynth,
    samples: &[f32],
    frq: &[f64],
    harmonic: Option<&[f32]>,
) {
    let source = SourceAudio {
        samples,
        frq: Some(FrqContour {
            f0: frq,
            hop_size: 256,
        }),
        harmonic,
    };
    let region = NoteRegion {
        dur_required: 400.0,
        ..note_region()
    };
    for pos_ms in [0.0, 270.0] {
        let segment = synth.analyze(&source, &region, 100, 86).unwrap();
        synth.add_segment(
            segment,
            &Placement {
                pos_ms,
                skip_ms: 0.0,
                length_ms: 300.0,
                fade_in_ms: 30.0,
                fade_out_ms: 30.0,
            },
        );
    }
}

fn curves(frames: usize, hz: f64) -> PhraseCurves {
    PhraseCurves {
        f0: vec![hz; frames],
        gender: vec![0.5; frames],
        tension: vec![0.5; frames],
        breathiness: vec![0.5; frames],
        voicing: vec![1.0; frames],
    }
}

#[test]
fn phrase_synth_crossfades_segments_at_the_f0_curve() {
    let samples = tone(220.0, 1.0);
    let frq = frq_of(&samples, 220.0);
    let mut synth = PhraseSynth::new(FS, 441, 2048);
    phrase_segments(&mut synth, &samples, &frq, None);
    synth.set_curves(curves(57, 261.6255653005986));

    let features = synth.synth_features();
    let output = synth.synth();

    assert_eq!(features.frames, 58);
    assert_eq!(output.len(), world_synthesis_sample_count(58, 10.0, FS));
    assert_finite(&output);
    assert_pitch(&output[441..output.len() - 2205], 261.6255653005986);
}

#[test]
fn phrase_synth_of_nothing_is_empty() {
    assert!(PhraseSynth::new(FS, 441, 2048).synth().is_empty());
}

#[test]
fn continuous_noise_phrase_synth_renders_the_harmonic_part_at_the_f0_curve() {
    let samples = tone(220.0, 1.0);
    let harmonic: Vec<f32> = samples.iter().map(|s| s * 0.9).collect();
    let frq = frq_of(&samples, 220.0);
    let mut synth = PhraseSynth::new(FS, 220, 2048);
    phrase_segments(&mut synth, &samples, &frq, Some(&harmonic));
    synth.set_curves(curves(114, 261.6255653005986));

    let output = synth.synth_continuous_noise(7);

    assert_eq!(
        output.len(),
        world_synthesis_sample_count(115, 220.0 * 1000.0 / 44100.0, FS)
    );
    assert_finite(&output);
    assert_pitch(&output[441..output.len() - 2205], 261.6255653005986);
    assert_eq!(output, synth.synth_continuous_noise(7));
}

/// WorldlineR11Test.TensionReshapesTheHarmonicEnvelopeByRd.
#[test]
fn tension_reshapes_the_harmonic_envelope_by_rd() {
    let config = AnalysisConfig::new(FS, 220, 2048);
    let sp_size = 1025;
    let bin_hz: f64 = 44100.0 / 2048.0;
    let gain = |tension: f64, gender: f64| {
        let mut sp = vec![1.0; sp_size];
        apply_rd_tension(
            &config,
            &[200.0],
            &mut sp,
            &[1.0],
            &[0.5 + 0.005 * tension],
            &[gender],
        );
        sp
    };

    assert!(gain(0.0, 0.5).iter().all(|&v| v == 1.0));

    let gains = glottal::gains(1.0, 0.5, 200.0, 110);
    let power = gain(100.0, 0.5);
    for k in [1.0, 4.0, 20.0] {
        let bin = (k * 200.0 / bin_hz).round_ties_even() as usize;
        let expected = glottal::gain_at(&gains, 200.0, bin as f64 * bin_hz);
        assert!(
            (expected * expected - power[bin]).abs() < 1e-9,
            "harmonic {k}"
        );
    }

    let ratio = 2f64.powf(50.0 * 0.01);
    let shifted = gain(100.0, 0.75);
    for k in [4.0, 20.0] {
        let bin = (k * 200.0 * ratio / bin_hz).round_ties_even() as usize;
        let expected = glottal::gain_at(&gains, 200.0, bin as f64 * bin_hz / ratio);
        assert!(
            (expected * expected - shifted[bin]).abs() < 1e-9,
            "shifted harmonic {k}"
        );
    }
}

#[test]
fn rd_fit_recovers_the_rd_of_a_glottal_flow_spectrum() {
    let f0 = 200.0;
    let shape = glottal::flow_shape(0.8, f0, 40);
    let amplitudes: Vec<f64> = shape
        .iter()
        .enumerate()
        .map(|(k, a)| a * glottal::lip_gain((k + 1) as f64 * f0))
        .collect();

    let rd = glottal::fit(&amplitudes, f0);

    assert!((rd - 0.8).abs() < 0.05, "rd {rd}");
}

#[test]
fn rd_fit_of_fewer_than_two_harmonics_is_neutral() {
    assert_eq!(glottal::fit(&[1.0], 200.0), 1.0);
}

#[test]
fn rd_smoothing_fills_unvoiced_frames_from_their_voiced_neighbours() {
    assert_eq!(
        glottal::smooth(
            &[0.0, 2.0, 0.0, 4.0, 0.0],
            &[false, true, false, true, false],
            1
        ),
        vec![2.0, 2.0, 3.0, 4.0, 4.0]
    );
    assert_eq!(
        glottal::smooth(&[0.0, 0.0], &[false, false], 3),
        vec![1.0, 1.0]
    );
    assert_eq!(
        glottal::smooth(&[1.0, 2.0, 3.0], &[true, true, true], 3),
        vec![4.0 / 3.0, 2.0, 8.0 / 3.0]
    );
}

#[test]
fn tense_rd_halves_at_plus_100_and_doubles_at_minus_100() {
    assert_eq!(glottal::tense_rd(1.0, 100.0), 0.5);
    assert_eq!(glottal::tense_rd(1.0, -100.0), 2.0);
    assert_eq!(glottal::tense_rd(2.0, -100.0), glottal::MAX_RD);
}

fn read_golden_f32(name: &str) -> Vec<f32> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    std::fs::read(path)
        .unwrap()
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect()
}

/// Largest difference relative to the largest reference magnitude.
fn assert_matches_csharp(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len(), "length");
    let scale = expected.iter().fold(0f32, |m, v| m.max(v.abs())) as f64;
    let max_error = actual
        .iter()
        .zip(expected)
        .fold(0f64, |m, (a, e)| m.max((a - e).abs() as f64));
    let relative = max_error / scale;
    eprintln!("max |diff| / max |expected| = {relative:e}");
    assert!(relative <= 1e-5, "{relative:e}");
}

/// The C# harness's note (tests/golden/README.md): a .frq-less source, so pyin, with a pitch
/// bend, flags and curves.
fn csharp_request(region: NoteRegion, volume: i32, pitches: &[i32]) -> ResampleRequest<'_> {
    ResampleRequest {
        region,
        tone: 64,
        tempo: 120.0,
        pitches,
        volume,
        ..Default::default()
    }
}

fn csharp_pitches() -> Vec<i32> {
    (0..100).map(|i| (i * 7) % 61 - 30).collect()
}

#[test]
fn resample_matches_the_csharp_worldline_resampler() {
    let samples = read_golden_f32("cs_resample_input.f32");
    let pitches = csharp_pitches();
    let tension: Vec<f32> = (0..100).map(|i| (i % 40 - 20) as f32).collect();
    let breathiness = vec![30f32; 100];
    let request = ResampleRequest {
        tension: Some(&tension),
        breathiness: Some(&breathiness),
        flags: synth::ResamplerFlags {
            gender: -20,
            tension: 30,
            peak_comp: 70,
            ..Default::default()
        },
        ..csharp_request(
            NoteRegion {
                offset: 100.0,
                consonant: 50.0,
                cutoff: 0.0,
                velocity: 100,
                dur_required: 300.0,
            },
            100,
            &pitches,
        )
    };

    let output = synth::resample(
        &SourceAudio {
            samples: &samples,
            frq: None,
            harmonic: None,
        },
        &request,
    )
    .unwrap();

    assert_matches_csharp(&output, &read_golden_f32("cs_resample_output.f32"));
}

#[test]
fn phrase_synth_matches_the_csharp_phrase_synth() {
    let samples = read_golden_f32("cs_resample_input.f32");
    let source = SourceAudio {
        samples: &samples,
        frq: None,
        harmonic: None,
    };
    let mut synth = PhraseSynth::new(FS, 441, 2048);
    let requests = [
        (
            NoteRegion {
                offset: 100.0,
                consonant: 50.0,
                cutoff: 0.0,
                velocity: 100,
                dur_required: 300.0,
            },
            100,
            Placement {
                pos_ms: 0.0,
                skip_ms: 0.0,
                length_ms: 250.0,
                fade_in_ms: 30.0,
                fade_out_ms: 30.0,
            },
        ),
        (
            NoteRegion {
                offset: 150.0,
                consonant: 60.0,
                cutoff: -300.0,
                velocity: 80,
                dur_required: 250.0,
            },
            80,
            Placement {
                pos_ms: 220.0,
                skip_ms: 10.0,
                length_ms: 230.0,
                fade_in_ms: 30.0,
                fade_out_ms: 40.0,
            },
        ),
    ];
    for (region, volume, placement) in &requests {
        let segment = synth.analyze(&source, region, *volume, 86).unwrap();
        synth.add_segment(segment, placement);
    }
    let frames = 48;
    synth.set_curves(PhraseCurves {
        f0: (0..frames).map(|i| 261.5 + i as f64).collect(),
        gender: (0..frames).map(|i| 0.5 + 0.002 * (i % 10) as f64).collect(),
        tension: vec![0.6; frames],
        breathiness: vec![0.4; frames],
        voicing: (0..frames).map(|i| 1.0 - 0.005 * i as f64).collect(),
    });

    let output = synth.synth();

    assert_matches_csharp(&output, &read_golden_f32("cs_phrase_output.f32"));
}

#[test]
fn gain_at_is_one_below_the_first_harmonic_and_the_last_gain_above_the_last() {
    let gains = [1.0, 0.5, 0.25];

    assert_eq!(glottal::gain_at(&gains, 100.0, 50.0), 1.0);
    assert_eq!(glottal::gain_at(&gains, 100.0, 1000.0), 0.25);
    assert!((glottal::gain_at(&gains, 100.0, 150.0) - 0.5f64.sqrt()).abs() < 1e-12);
}

use std::sync::Arc;

use openutau_audio::signal_chain::{metronome_gain, Fader, MetronomeEngine, SignalSource, ToneGenerator, WaveMix};
use openutau_core::ustx::{UTempo, UTimeSignature};
use openutau_core::util::TimeAxis;

fn time_axis_120bpm() -> Arc<TimeAxis> {
    let mut time_axis = TimeAxis::default();
    time_axis.build_segments(
        480,
        &[UTimeSignature { bar_position: 0, beat_per_bar: 4, beat_unit: 4 }],
        &[UTempo { position: 0, bpm: 120.0 }],
    );
    Arc::new(time_axis)
}

#[test]
fn ended_tone_releases_to_silence() {
    let mut tones = ToneGenerator::new(1.0);
    tones.start_tone(440.0);
    let mut buffer = vec![0f32; 4410];
    tones.mix(0, &mut buffer);
    assert!(buffer.iter().any(|&s| s != 0.0));

    tones.end_tone(440.0);
    let mut release = vec![0f32; 8820];
    tones.mix(4410, &mut release);
    let mut after = vec![0f32; 4410];
    tones.mix(13230, &mut after);

    assert!(after.iter().all(|&s| s == 0.0));
}

#[test]
fn metronome_clicks_on_beats_only_when_enabled() {
    let mut metronome = MetronomeEngine::new(metronome_gain(60), 2200.0, 1320.0);
    let time_axis = time_axis_120bpm();
    metronome.start_playback(time_axis.clone(), 0);
    let mut buffer = vec![0f32; 44100];
    metronome.mix(0, &mut buffer);
    assert!(buffer.iter().all(|&s| s == 0.0));

    metronome.set_enabled(true, Some(time_axis), 0);
    let mut beat = vec![0f32; 2000];
    metronome.mix(0, &mut beat);
    let mut between = vec![0f32; 2000];
    metronome.mix(20000, &mut between);

    assert!(beat.iter().any(|&s| s != 0.0));
    assert!(between.iter().all(|&s| s == 0.0));
}

#[test]
fn fader_pans_hard_left() {
    let mut tones = ToneGenerator::new(1.0);
    tones.start_tone(1000.0);
    let mut fader = Fader::new(Box::new(WaveMix::new(vec![Box::new(tones)])));
    fader.control().set_pan(-100.0);
    let mut buffer = vec![0f32; 2000];

    fader.mix(0, &mut buffer);

    assert!(buffer.iter().step_by(2).any(|&s| s != 0.0));
    assert!(buffer.iter().skip(1).step_by(2).all(|&s| s.abs() < 1e-6));
}

use std::f32::consts::PI;

use openutau_audio::signal_chain::{LiveMixFx, MixFxSource, SignalSource};
use openutau_core::ustx::UMixFx;

const BLOCK: usize = 512;

/// Stereo sine at 8 kHz, the EQ high-shelf corner (half the shelf gain applies).
struct SineSource;

impl SignalSource for SineSource {
    fn is_ready(&self, _position: i32, _count: i32) -> bool {
        true
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        for (i, sample) in buffer.iter_mut().enumerate() {
            let frame = (position + i as i32) / 2;
            *sample += 0.2 * (2.0 * PI * 8000.0 * frame as f32 / 44100.0).sin();
        }
        position + buffer.len() as i32
    }
}

fn bright_eq(enabled: bool) -> UMixFx {
    UMixFx {
        enabled,
        eq_high_db: 12.0,
        eq_mid_db: 0.0,
        eq_low_db: 0.0,
        comp_preset: "off".into(),
        comp_ratio: 1.0,
        comp_makeup_db: 0.0,
        reverb_preset: "off".into(),
        reverb_wet: 0.0,
        ..UMixFx::default()
    }
}

fn render(source: &mut dyn SignalSource, position: &mut i32, blocks: usize) -> Vec<f32> {
    let mut output = vec![0f32; blocks * BLOCK];
    for block in output.chunks_mut(BLOCK) {
        *position = source.mix(*position, block);
    }
    output
}

fn peak(samples: &[f32], from: usize) -> f32 {
    samples[from..].iter().fold(0f32, |peak, s| peak.max(s.abs()))
}

#[test]
fn follows_track_edits_while_playing() {
    let live = LiveMixFx::new(Some(bright_eq(false)));
    let mut source = MixFxSource::wrap_live(Box::new(SineSource), live.clone());
    let mut position = 0;

    let dry = render(&mut source, &mut position, 8);
    assert!((0.19..=0.21).contains(&peak(&dry, 0)));

    live.set(Some(bright_eq(true)));
    let wet = render(&mut source, &mut position, 16);
    assert!((0.35..=0.45).contains(&peak(&wet, wet.len() / 2)));

    live.update(|fx| fx.as_mut().unwrap().eq_high_db = 0.0);
    let flat = render(&mut source, &mut position, 16);
    assert!((0.19..=0.21).contains(&peak(&flat, flat.len() / 2)));
}

#[test]
fn master_and_module_switches_return_to_exactly_dry() {
    let live = LiveMixFx::new(Some(bright_eq(true)));
    let mut source = MixFxSource::wrap_live(Box::new(SineSource), live.clone());
    let mut inner = SineSource;
    let mut position = 0;
    render(&mut source, &mut position, 8);

    let switches: [fn(&mut UMixFx); 2] = [|fx| fx.enabled = false, |fx| fx.eq_enabled = false];
    for switch_off in switches {
        live.set(Some(bright_eq(true)));
        render(&mut source, &mut position, 8);
        live.update(|fx| switch_off(fx.as_mut().unwrap()));
        render(&mut source, &mut position, 4);
        let start = position;
        let output = render(&mut source, &mut position, 4);
        let mut reference = start;
        let expected = render(&mut inner, &mut reference, 4);
        assert_eq!(expected, output);
    }
}

#[test]
fn switching_crossfades_instead_of_jumping() {
    let live = LiveMixFx::new(Some(bright_eq(false)));
    let mut source = MixFxSource::wrap_live(Box::new(SineSource), live.clone());
    let mut position = 0;
    render(&mut source, &mut position, 4);

    live.update(|fx| fx.as_mut().unwrap().enabled = true);
    let fade_in = render(&mut source, &mut position, 4);

    let dry_first = 0.2 * (2.0 * PI * 8000.0 * (4 * BLOCK / 2) as f32 / 44100.0).sin();
    assert!((fade_in[0] - dry_first).abs() < 0.05);
}

fn data_ptr(source: &dyn SignalSource) -> *const () {
    source as *const dyn SignalSource as *const ()
}

#[test]
fn export_skips_wrapping_when_nothing_would_change() {
    let inner: Box<dyn SignalSource> = Box::new(SineSource);
    let ptr = data_ptr(&*inner);
    let inner = MixFxSource::wrap_with(inner, None);
    assert_eq!(ptr, data_ptr(&*inner));
    let inner = MixFxSource::wrap_with(inner, Some(&bright_eq(false)));
    assert_eq!(ptr, data_ptr(&*inner));
    let mut all_off = bright_eq(true);
    all_off.eq_enabled = false;
    let inner = MixFxSource::wrap_with(inner, Some(&all_off));
    assert_eq!(ptr, data_ptr(&*inner));

    let wrapped = MixFxSource::wrap_with(inner, Some(&bright_eq(true)));

    assert_ne!(ptr, data_ptr(&*wrapped));
}

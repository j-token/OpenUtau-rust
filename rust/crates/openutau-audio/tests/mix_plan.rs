use openutau_audio::sample_provider::SampleProvider;
use openutau_audio::signal_chain::{MasterAdapter, MixPlanner, SampleSlot, SignalSource, SlotMixSource, SlotSpec, SlotState};

struct Phrase {
    offset_ms: f64,
    dur_ms: f64,
    samples: Vec<f32>,
}

struct TrackScenario {
    track_no: i32,
    parts: Vec<Vec<Phrase>>,
    wave: Option<Phrase>,
}

/// Deterministic stand-in for `System.Random`; the tests only need varied values.
struct Lcg(u64);

impl Lcg {
    fn next_f64(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn make_scenario() -> Vec<TrackScenario> {
    let mut rnd = Lcg(42);
    let mut tracks = Vec::new();
    let mut t = 0.0;
    for tr in 0..2 {
        let mut ts = TrackScenario { track_no: tr, parts: Vec::new(), wave: None };
        for _ in 0..2 {
            let mut part = Vec::new();
            for _ in 0..2 {
                let dur_ms = 200.0 + (rnd.next_f64() * 300.0).floor();
                let n = (dur_ms * 44100.0 / 1000.0) as usize;
                let samples = (0..n).map(|_| (rnd.next_f64() - 0.5) as f32 * 0.5).collect();
                part.push(Phrase { offset_ms: t, dur_ms, samples });
                t += dur_ms * if tr == 0 { 1.0 } else { 0.4 };
            }
            ts.parts.push(part);
        }
        if tr == 0 {
            let dur_ms = 800.0;
            let n = (dur_ms * 44100.0 / 1000.0) as usize * 2;
            let samples = (0..n).map(|i| (i as f64 / 1000.0).sin() as f32 * 0.25).collect();
            ts.wave = Some(Phrase { offset_ms: 300.0, dur_ms, samples });
        }
        tracks.push(ts);
    }
    tracks
}

#[test]
fn failed_slot_never_blocks_and_reads_silence() {
    let failed = SampleSlot::new(50.0, 50.0, 1, None, SlotState::Failed);
    assert!(failed.is_ready(4410, 100));
    let mut buffer = vec![0f32; 100];

    assert_eq!(100, failed.mix(0, &mut buffer));
    assert_eq!(4510, failed.mix(4410, &mut buffer));
    assert_eq!(10000, failed.mix(10000, &mut buffer));
    assert!(buffer.iter().all(|&x| x == 0.0));
}

#[test]
fn pending_slot_in_passthrough_reads_silence_through_estimated_end() {
    let pending = SampleSlot::new(0.0, 50.0, 1, None, SlotState::Pending);
    let mut buffer = vec![0f32; 4410];

    assert_eq!(4410, pending.mix(0, &mut buffer));
    assert!(buffer.iter().all(|&x| x == 0.0));
    assert_eq!(5000, pending.mix(5000, &mut buffer));
}

fn pending_source() -> SlotMixSource {
    let source = SlotMixSource::default();
    source.set_slots(vec![SampleSlot::new(0.0, 100.0, 1, None, SlotState::Pending)]);
    source
}

#[test]
fn adapter_holds_when_unready_in_hold_mode() {
    let mut adapter = MasterAdapter::new(Box::new(pending_source()), f64::INFINITY);
    let status = adapter.status();
    assert!(adapter.hold_when_unready);
    let mut buffer = vec![0f32; 4410];

    assert_eq!(4410, adapter.read(&mut buffer));
    assert_eq!(4410, status.waited());
    assert!(status.is_waiting());
    assert!(buffer.iter().all(|&x| x == 0.0));
    assert_eq!(4410, adapter.read(&mut buffer));
    assert_eq!(8820, status.waited());
}

#[test]
fn adapter_passes_through_in_loop_mode() {
    let mut adapter = MasterAdapter::new(Box::new(pending_source()), f64::INFINITY);
    adapter.hold_when_unready = false;
    let status = adapter.status();
    let mut buffer = vec![0f32; 4410];

    assert_eq!(4410, adapter.read(&mut buffer));
    assert_eq!(0, status.waited());
    assert!(!status.is_waiting());
    assert!(buffer.iter().all(|&x| x == 0.0));
    assert_eq!(4410, adapter.read(&mut buffer));
    assert_eq!(0, adapter.read(&mut buffer));
}

#[test]
fn planner_session_publishes_slots() {
    let scenario = make_scenario();
    let planner = MixPlanner::new();
    let mut specs = Vec::new();
    let mut pcm = Vec::new();
    let mut next_part = 1u64;
    for tr in &scenario {
        for part in &tr.parts {
            let up = next_part;
            next_part += 1;
            for (i, ph) in part.iter().enumerate() {
                let hash = i as u64 + 1;
                specs.push(SlotSpec::new(up, tr.track_no, hash, ph.offset_ms, ph.dur_ms, 1));
                pcm.push((up, hash, ph.samples.clone()));
            }
        }
        if let Some(wave) = &tr.wave {
            let wave_part = next_part;
            next_part += 1;
            specs.push(SlotSpec::new(wave_part, tr.track_no, 0, wave.offset_ms, wave.dur_ms, 2));
            pcm.push((wave_part, 0, wave.samples.clone()));
        }
    }
    planner.begin_session(&specs);
    assert!(!planner.get_track_source(0).is_ready(0, 4410));

    for (part, hash, samples) in pcm {
        planner.register_pcm(part, hash, 0.0, 0.0, 1, samples);
    }
    assert!(planner.get_track_source(0).is_ready(0, 4410));
    assert!(planner.get_track_source(1).is_ready(0, 4410));

    let first_phrase = &scenario[0].parts[0][0];
    let mut buffer = vec![0f32; 4410];
    planner.get_track_source(0).mix(0, &mut buffer);
    for j in 0..4410 / 2 {
        assert_eq!(first_phrase.samples[j], buffer[2 * j]);
        assert_eq!(first_phrase.samples[j], buffer[2 * j + 1]);
    }
}

#[test]
fn planner_failed_evict_and_re_register() {
    let planner = MixPlanner::new();
    let part = 1;
    planner.begin_session(&[SlotSpec::new(part, 0, 1, 0.0, 100.0, 1), SlotSpec::new(part, 0, 2, 500.0, 100.0, 1)]);
    let mut src = planner.get_track_source(0);
    assert!(!src.is_ready(0, 4410));

    planner.mark_failed(part, 1);
    assert!(src.is_ready(0, 4410));
    let mut buffer = vec![0f32; 4410];
    src.mix(0, &mut buffer);
    assert!(buffer.iter().all(|&x| x == 0.0));

    planner.evict_part(part);
    assert!(!src.is_ready(0, 4410));

    planner.register_pcm(part, 1, 0.0, 100.0, 1, vec![0.25; 4410]);
    assert!(src.is_ready(0, 4410));
    src.mix(0, &mut buffer);
    assert!(buffer.iter().all(|&x| x == 0.25));
}

#[test]
fn planner_seeds_session_from_cache() {
    let planner = MixPlanner::new();
    let part = 1;
    planner.register_pcm(part, 42, 0.0, 100.0, 1, vec![0.5; 4410]);

    planner.begin_session(&[SlotSpec::new(part, 0, 42, 0.0, 100.0, 1)]);
    let mut src = planner.get_track_source(0);
    assert!(src.is_ready(0, 4410));
    let mut buffer = vec![0f32; 4410];
    src.mix(0, &mut buffer);
    assert!(buffer.iter().all(|&x| x == 0.5));

    planner.begin_session(&[SlotSpec::new(part, 0, 42, 200.0, 100.0, 1)]);
    let mut src = planner.get_track_source(0);
    assert!(src.is_ready(0, 4410));
    let mut before = vec![0f32; 17640];
    src.mix(0, &mut before);
    assert!(before.iter().all(|&x| x == 0.0));
    let mut at = vec![0f32; 4410];
    src.mix(17640, &mut at);
    assert!(at.iter().all(|&x| x == 0.5));
}

#[test]
fn phrase_pcm_store_is_content_addressed() {
    let planner = MixPlanner::new();
    let part = 1;
    assert!(planner.try_get_phrase_pcm(part, 7).is_none());

    planner.register_pcm(part, 7, 100.0, 200.0, 1, vec![0.1, 0.2]);
    let p = planner.try_get_phrase_pcm(part, 7).unwrap();
    assert_eq!(100.0, p.pos_ms);
    assert_eq!(200.0, p.dur_ms);
    assert_eq!(1, p.channels);
    assert_eq!(vec![0.1f32, 0.2], *p.pcm);

    planner.clear();
    assert!(planner.try_get_phrase_pcm(part, 7).is_none());
}

#[test]
fn placements_follow_current_phrases_only() {
    let planner = MixPlanner::new();
    let part = 1;
    planner.register_pcm(part, 1, 0.0, 100.0, 1, vec![0.5]);
    planner.register_pcm(part, 2, 500.0, 100.0, 1, vec![0.25]);
    planner.register_pcm(part, 4, 1500.0, 100.0, 1, vec![0.5]);
    let phrases = [(1u64, 10.0, 110.0), (3u64, 900.0, 1000.0)];

    let list = planner.try_get_part_placements(part, false, &phrases).unwrap();
    assert_eq!(1, list.len());
    assert_eq!(10.0, list[0].pos_ms);
    assert_eq!(100.0, list[0].dur_ms);
    assert_eq!(1, list[0].channels);
    assert_eq!(vec![0.5f32], *list[0].pcm);

    planner.begin_session(&[SlotSpec::new(part, 0, 1, 0.0, 100.0, 1)]);
    let list = planner.try_get_part_placements(part, false, &phrases).unwrap();
    assert_eq!(1, list.len());
    assert_eq!(10.0, list[0].pos_ms);

    assert!(planner.try_get_part_placements(2, false, &[]).is_none());
}

#[test]
fn placements_serve_wave_parts_from_hash_zero() {
    let planner = MixPlanner::new();
    let wave = 1;
    planner.register_wave_pcm(wave, 300.0, 800.0, 2, vec![0.1, 0.2, 0.3, 0.4]);

    let list = planner.try_get_part_placements(wave, true, &[]).unwrap();

    assert_eq!(1, list.len());
    assert_eq!(300.0, list[0].pos_ms);
    assert_eq!(800.0, list[0].dur_ms);
    assert_eq!(2, list[0].channels);
}

#[test]
fn part_is_ready_only_when_completion_covers_current_hashes() {
    let planner = MixPlanner::new();
    planner.mark_part_complete(1, [10, 11]);

    assert!(planner.is_part_ready(1, Some(&[10, 11])));
    assert!(!planner.is_part_ready(1, Some(&[10, 12])));
    assert!(!planner.is_part_ready(1, Some(&[])));
    assert!(!planner.is_part_ready(1, None));
}

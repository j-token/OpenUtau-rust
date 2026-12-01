//! A fake device thread mixes while a second thread churns the plan (re-registering pcm,
//! evicting, rebuilding sessions). Each phrase's pcm is a flat tag that changes every cycle, so a
//! torn read (one mix call seeing two pcm arrays of the same phrase) shows up as two tags inside
//! one phrase region. Read latency is checked against the 2 ms p99 budget.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use openutau_audio::signal_chain::{MixPlanner, SignalSource, SlotMixSource, SlotSpec};

const CHANNELS: i32 = 2;
const SAMPLE_COUNT: i32 = 512 * CHANNELS;
const PHRASE_MS: i32 = 500;
const PHRASE_SAMPLES: usize = (PHRASE_MS * 44100 / 1000) as usize;
const PHRASE_REGION: i32 = PHRASE_SAMPLES as i32 * CHANNELS;
const PHRASES: usize = 4;
const SESSION_SAMPLES: i32 = PHRASE_MS * PHRASES as i32 * 44100 / 1000 * CHANNELS;
const RUN_TIME: Duration = Duration::from_secs(2);

#[test]
fn mix_under_churn_stays_consistent_and_within_budget() {
    let planner = Arc::new(MixPlanner::new());
    let part = 1;
    let specs: Vec<SlotSpec> =
        (0..PHRASES).map(|i| SlotSpec::new(part, 0, i as u64 + 1, (i as i32 * PHRASE_MS) as f64, PHRASE_MS as f64, 1)).collect();
    planner.begin_session(&specs);

    let current: Arc<Mutex<SlotMixSource>> = Arc::new(Mutex::new(planner.get_track_source(0)));
    let stop = Arc::new(AtomicBool::new(false));
    let violations = Arc::new(AtomicUsize::new(0));

    let reader = {
        let (current, stop, violations) = (current.clone(), stop.clone(), violations.clone());
        thread::spawn(move || {
            let mut durations = Vec::new();
            let mut buffer = vec![0f32; SAMPLE_COUNT as usize];
            let mut position = 0;
            while !stop.load(Ordering::Relaxed) {
                buffer.fill(0.0);
                let mut source = current.lock().clone();
                let watch = Instant::now();
                source.mix(position, &mut buffer);
                durations.push(watch.elapsed().as_secs_f64() * 1000.0);

                let mut tag = 0f32;
                let mut region = -1;
                for b in (0..SAMPLE_COUNT).step_by(CHANNELS as usize) {
                    let p = (position + b) / PHRASE_REGION;
                    if p != region {
                        region = p;
                        tag = 0.0;
                    }
                    let value = buffer[b as usize];
                    if value == 0.0 {
                        continue;
                    }
                    if tag == 0.0 {
                        tag = value;
                    } else if value != tag {
                        violations.fetch_add(1, Ordering::Relaxed);
                        return durations;
                    }
                }
                position = (position + SAMPLE_COUNT) % SESSION_SAMPLES;
            }
            durations
        })
    };

    thread::sleep(Duration::from_millis(50));
    let writer = {
        let (planner, current, stop) = (planner.clone(), current.clone(), stop.clone());
        thread::spawn(move || {
            let mut versions = [0u32; PHRASES];
            let mut cycle = 0;
            while !stop.load(Ordering::Relaxed) {
                for (i, version) in versions.iter_mut().enumerate() {
                    *version += 1;
                    let tag = 1.0 + *version as f32 * 0.00001;
                    planner.register_pcm(part, i as u64 + 1, (i as i32 * PHRASE_MS) as f64, PHRASE_MS as f64, 1, vec![tag; PHRASE_SAMPLES]);
                }
                if cycle % 37 == 0 {
                    planner.evict_part(part);
                } else if cycle % 73 == 0 {
                    planner.clear();
                    planner.begin_session(&specs);
                    *current.lock() = planner.get_track_source(0);
                }
                cycle += 1;
            }
        })
    };
    thread::sleep(RUN_TIME);
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    let mut durations = reader.join().unwrap();

    assert_eq!(0, violations.load(Ordering::Relaxed));
    assert!(durations.len() > 1000, "too few reads: {}", durations.len());
    durations.sort_by(f64::total_cmp);
    let p99 = durations[(durations.len() as f64 * 0.99) as usize];
    assert!(p99 < 2.0, "p99 read {p99:.3} ms exceeds the 2 ms budget");
}

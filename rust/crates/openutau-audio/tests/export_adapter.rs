use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

use openutau_audio::sample_provider::SampleProvider;
use openutau_audio::signal_chain::{ExportAdapter, SignalSource};

struct ConstantSource {
    length: i32,
}

impl SignalSource for ConstantSource {
    fn is_ready(&self, _position: i32, _count: i32) -> bool {
        true
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        let n = (self.length - position).clamp(0, buffer.len() as i32);
        for sample in &mut buffer[..n as usize] {
            *sample += 1.0;
        }
        position + n
    }
}

struct PositionRecorder {
    first_position: Arc<AtomicI32>,
}

impl SignalSource for PositionRecorder {
    fn is_ready(&self, _position: i32, _count: i32) -> bool {
        true
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        let _ = self.first_position.compare_exchange(-1, position, Ordering::Relaxed, Ordering::Relaxed);
        position + buffer.len() as i32
    }
}

fn read_all(mut adapter: ExportAdapter) -> Vec<f32> {
    let mut result = Vec::new();
    let mut buffer = vec![0f32; 1024];
    loop {
        let n = adapter.read(&mut buffer);
        if n == 0 {
            break;
        }
        result.extend_from_slice(&buffer[..n]);
    }
    result
}

#[test]
fn full_export_is_untouched() {
    let samples = read_all(ExportAdapter::new(Box::new(ConstantSource { length: 4000 }), 0.0, f64::INFINITY));

    assert_eq!(4000, samples.len());
    assert!(samples.iter().all(|&s| s == 1.0));
}

#[test]
fn range_export_returns_only_the_range() {
    let samples = read_all(ExportAdapter::new(Box::new(ConstantSource { length: 200000 }), 100.0, 300.0));

    assert_eq!(17640, samples.len());
}

#[test]
fn range_export_fades_both_edges_and_keeps_the_middle() {
    let samples = read_all(ExportAdapter::new(Box::new(ConstantSource { length: 200000 }), 100.0, 300.0));

    assert_eq!(0.0, samples[0]);
    assert_eq!(0.0, samples[samples.len() - 1]);
    assert_eq!(1.0, samples[samples.len() / 2]);
    assert!(samples[200] > 0.0 && samples[200] < 1.0);
}

#[test]
fn range_beyond_the_source_is_padded_with_silence() {
    let samples = read_all(ExportAdapter::new(Box::new(ConstantSource { length: 1000 }), 100.0, 300.0));

    assert_eq!(17640, samples.len());
    assert!(samples.iter().all(|&s| s == 0.0));
}

#[test]
fn range_starts_at_the_requested_position() {
    let first_position = Arc::new(AtomicI32::new(-1));

    read_all(ExportAdapter::new(Box::new(PositionRecorder { first_position: first_position.clone() }), 100.0, 110.0));

    assert_eq!(8820, first_position.load(Ordering::Relaxed));
}

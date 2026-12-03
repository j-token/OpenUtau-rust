use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use openutau_core::util::music_math::pan_to_channel_volumes;

use super::{ensure_len, SignalSource, SCRATCH_SAMPLES};

/// Volume and pan of a [`Fader`], changed from the UI while the fader plays.
pub struct FaderControl {
    scale_target: AtomicU32,
    pan: AtomicU32,
}

impl FaderControl {
    pub fn scale(&self) -> f32 {
        f32::from_bits(self.scale_target.load(Ordering::Relaxed))
    }

    pub fn set_scale(&self, scale: f32) {
        self.scale_target.store(scale.to_bits(), Ordering::Relaxed);
    }

    pub fn pan(&self) -> f32 {
        f32::from_bits(self.pan.load(Ordering::Relaxed))
    }

    pub fn set_pan(&self, pan: f32) {
        self.pan.store(pan.to_bits(), Ordering::Relaxed);
    }
}

pub struct Fader {
    source: Box<dyn SignalSource>,
    control: Arc<FaderControl>,
    scale: f32,
    scale_buffer: Vec<f32>,
}

impl Fader {
    pub fn new(source: Box<dyn SignalSource>) -> Self {
        let control = Arc::new(FaderControl { scale_target: AtomicU32::new(1f32.to_bits()), pan: AtomicU32::new(0f32.to_bits()) });
        Fader { source, control, scale: 1.0, scale_buffer: vec![0.0; SCRATCH_SAMPLES] }
    }

    pub fn control(&self) -> Arc<FaderControl> {
        self.control.clone()
    }

    pub fn set_scale_to_target(&mut self) {
        self.scale = self.control.scale();
    }
}

impl SignalSource for Fader {
    fn is_ready(&self, position: i32, count: i32) -> bool {
        self.source.is_ready(position, count)
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        let count = buffer.len();
        ensure_len(&mut self.scale_buffer, count);
        let scale_buffer = &mut self.scale_buffer[..count];
        scale_buffer.fill(0.0);
        let (volume_left, volume_right) = pan_to_channel_volumes(self.control.pan());
        let scale_target = self.control.scale();
        let ret = self.source.mix(position, scale_buffer);
        for (i, (out, &sample)) in buffer.iter_mut().zip(scale_buffer.iter()).enumerate() {
            if scale_target > self.scale {
                self.scale = scale_target.min(self.scale + 0.0005);
            } else if scale_target < self.scale {
                self.scale = scale_target.max(self.scale - 0.0005);
            }
            *out += sample * self.scale * if i % 2 == 0 { volume_left } else { volume_right };
        }
        ret
    }
}

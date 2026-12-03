use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::SignalSource;

/// Project mix plus an always-on overlay (the metronome).
pub struct PlaybackMix {
    master: Box<dyn SignalSource>,
    overlay: Box<dyn SignalSource>,
    master_exhausted: Arc<AtomicBool>,
}

impl PlaybackMix {
    pub fn new(master: Box<dyn SignalSource>, overlay: Box<dyn SignalSource>) -> Self {
        PlaybackMix { master, overlay, master_exhausted: Arc::new(AtomicBool::new(false)) }
    }

    /// True once the master stops producing audio, release tails included. The overlay can
    /// always produce sound, so the mix never ends by itself and playback has to stop by position.
    pub fn master_exhausted(&self) -> Arc<AtomicBool> {
        self.master_exhausted.clone()
    }
}

impl SignalSource for PlaybackMix {
    fn is_ready(&self, position: i32, count: i32) -> bool {
        self.master.is_ready(position, count) && self.overlay.is_ready(position, count)
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        let master_pos = self.master.mix(position, buffer);
        let overlay_pos = self.overlay.mix(position, buffer);
        self.master_exhausted.store(master_pos <= position, Ordering::Relaxed);
        master_pos.max(overlay_pos)
    }
}

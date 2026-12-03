use super::SignalSource;

pub struct WaveMix {
    sources: Vec<Box<dyn SignalSource>>,
}

impl WaveMix {
    pub fn new(sources: Vec<Box<dyn SignalSource>>) -> Self {
        WaveMix { sources }
    }
}

impl SignalSource for WaveMix {
    fn is_ready(&self, position: i32, count: i32) -> bool {
        self.sources.iter().all(|source| source.is_ready(position, count))
    }

    fn mix(&mut self, position: i32, buffer: &mut [f32]) -> i32 {
        self.sources.iter_mut().map(|source| source.mix(position, buffer)).max().unwrap_or(0)
    }
}

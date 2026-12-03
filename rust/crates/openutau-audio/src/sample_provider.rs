use std::sync::Arc;

use crate::format::WdlResampler;

/// Pull source of interleaved f32 samples (NAudio `ISampleProvider`).
pub trait SampleProvider: Send {
    fn sample_rate(&self) -> u32;
    fn channels(&self) -> usize;
    /// Fills the start of `buffer` and returns the number of samples written; 0 means the end.
    fn read(&mut self, buffer: &mut [f32]) -> usize;
}

impl<P: SampleProvider + ?Sized> SampleProvider for Box<P> {
    fn sample_rate(&self) -> u32 {
        (**self).sample_rate()
    }

    fn channels(&self) -> usize {
        (**self).channels()
    }

    fn read(&mut self, buffer: &mut [f32]) -> usize {
        (**self).read(buffer)
    }
}

/// In-memory samples.
pub struct VecSampleProvider {
    samples: Arc<Vec<f32>>,
    position: usize,
    sample_rate: u32,
    channels: usize,
}

impl VecSampleProvider {
    pub fn new(samples: Arc<Vec<f32>>, sample_rate: u32, channels: usize) -> Self {
        VecSampleProvider { samples, position: 0, sample_rate, channels }
    }
}

impl SampleProvider for VecSampleProvider {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn read(&mut self, buffer: &mut [f32]) -> usize {
        let n = buffer.len().min(self.samples.len() - self.position);
        buffer[..n].copy_from_slice(&self.samples[self.position..self.position + n]);
        self.position += n;
        n
    }
}

/// NAudio `MonoToStereoSampleProvider`.
pub struct MonoToStereo<P> {
    source: P,
    source_buffer: Vec<f32>,
    pub left_volume: f32,
    pub right_volume: f32,
}

impl<P: SampleProvider> MonoToStereo<P> {
    pub fn new(source: P) -> Self {
        assert_eq!(source.channels(), 1, "Source must be mono");
        MonoToStereo { source, source_buffer: vec![0.0; 8192], left_volume: 1.0, right_volume: 1.0 }
    }
}

impl<P: SampleProvider> SampleProvider for MonoToStereo<P> {
    fn sample_rate(&self) -> u32 {
        self.source.sample_rate()
    }

    fn channels(&self) -> usize {
        2
    }

    fn read(&mut self, buffer: &mut [f32]) -> usize {
        let source_samples_required = buffer.len() / 2;
        if self.source_buffer.len() < source_samples_required {
            self.source_buffer.resize(source_samples_required, 0.0);
        }
        let source_samples_read = self.source.read(&mut self.source_buffer[..source_samples_required]);
        for (frame, &sample) in buffer.chunks_exact_mut(2).zip(&self.source_buffer[..source_samples_read]) {
            frame[0] = sample * self.left_volume;
            frame[1] = sample * self.right_volume;
        }
        source_samples_read * 2
    }
}

/// NAudio `WdlResamplingSampleProvider`: output-driven linear interpolation with two cascaded
/// IIR low-pass sections.
pub struct WdlResamplingProvider<P> {
    source: P,
    resampler: WdlResampler,
    sample_rate: u32,
    channels: usize,
}

impl<P: SampleProvider> WdlResamplingProvider<P> {
    pub fn new(source: P, new_sample_rate: u32) -> Self {
        let channels = source.channels();
        let mut resampler = WdlResampler::new();
        resampler.set_mode(true, 2);
        resampler.set_filter_parms(0.693, 0.707);
        resampler.set_feed_mode(false);
        resampler.set_rates(source.sample_rate() as f64, new_sample_rate as f64);
        WdlResamplingProvider { source, resampler, sample_rate: new_sample_rate, channels }
    }
}

impl<P: SampleProvider> SampleProvider for WdlResamplingProvider<P> {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn read(&mut self, buffer: &mut [f32]) -> usize {
        let channels = self.channels as i32;
        let frames_requested = buffer.len() as i32 / channels;
        let in_needed = self.resampler.resample_prepare(frames_requested, channels);
        let in_buffer = self.resampler.prepared_input(channels);
        let in_available = self.source.read(&mut in_buffer[..(in_needed * channels) as usize]) as i32 / channels;
        let out_available = self.resampler.resample_out(buffer, in_available, frames_requested, channels);
        (out_available * channels) as usize
    }
}

/// NAudio `StereoToMonoSampleProvider` (`ToMono(left, right)`); mono input is returned as is.
pub fn to_mono(samples: &[f32], channels: usize, left_volume: f32, right_volume: f32) -> Vec<f32> {
    if channels == 1 {
        return samples.to_vec();
    }
    samples.chunks_exact(2).map(|frame| frame[0] * left_volume + frame[1] * right_volume).collect()
}

/// Reads a provider to the end in blocks of `block_len` samples. The block size matters for
/// bit-exactness: the resampler's output depends on how requests are split.
pub fn read_all(provider: &mut dyn SampleProvider, block_len: usize) -> Vec<f32> {
    let mut samples = Vec::new();
    let mut buffer = vec![0f32; block_len];
    loop {
        let n = provider.read(&mut buffer);
        if n == 0 {
            break;
        }
        samples.extend_from_slice(&buffer[..n]);
    }
    samples
}

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Result};

use crate::sample_provider::{read_all, to_mono, SampleProvider, VecSampleProvider, WdlResamplingProvider};

use super::{opus_ogg, symphonia_reader, wav};

const TARGET_SAMPLE_RATE: u32 = 44100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveEncoding {
    Pcm,
    IeeeFloat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaveFormat {
    pub encoding: WaveEncoding,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub block_align: u16,
    pub average_bytes_per_second: u32,
}

impl WaveFormat {
    pub fn pcm(sample_rate: u32, bits_per_sample: u16, channels: u16) -> Self {
        let block_align = channels * (bits_per_sample / 8);
        WaveFormat {
            encoding: WaveEncoding::Pcm,
            sample_rate,
            channels,
            bits_per_sample,
            block_align,
            average_bytes_per_second: sample_rate * block_align as u32,
        }
    }

    pub fn ieee_float(sample_rate: u32, channels: u16) -> Self {
        WaveFormat { encoding: WaveEncoding::IeeeFloat, ..Self::pcm(sample_rate, 32, channels) }
    }
}

enum Source {
    Wav { data_offset: u64, data_len: u64 },
    Symphonia { extension: &'static str },
    Decoded(Vec<f32>),
}

/// An opened audio file (C# `WaveStream`). Format and duration are known after `open_file`;
/// samples are decoded by [`WaveFile::read_samples`].
///
/// Decoders other than WAV and Opus are symphonia instead of NAudio/NLayer/NVorbis/NAudio.Flac/
/// MediaFoundation, so lossy formats (mp3, vorbis, aac) may differ slightly in decoder delay and
/// rounding from the C# build. Their `format()` reports 32-bit float, the decoded sample type.
pub struct WaveFile {
    path: PathBuf,
    format: WaveFormat,
    total_time_ms: f64,
    source: Source,
}

impl WaveFile {
    pub fn format(&self) -> &WaveFormat {
        &self.format
    }

    pub fn sample_rate(&self) -> u32 {
        self.format.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.format.channels as usize
    }

    /// `WaveStream.TotalTime.TotalMilliseconds`.
    pub fn total_time_ms(&self) -> f64 {
        self.total_time_ms
    }

    /// All samples, interleaved, at the file's own rate and channel count, converted to f32 the
    /// way NAudio's `ToSampleProvider` does.
    pub fn read_samples(&self) -> Result<Vec<f32>> {
        match &self.source {
            Source::Wav { data_offset, data_len } => {
                let mut file = File::open(&self.path)?;
                file.seek(SeekFrom::Start(*data_offset))?;
                let mut bytes = vec![0u8; *data_len as usize];
                file.read_exact(&mut bytes)?;
                wav::decode_samples(&bytes, &self.format)
            }
            Source::Symphonia { extension } => symphonia_reader::decode(&self.path, extension),
            Source::Decoded(samples) => Ok(samples.clone()),
        }
    }

    pub fn into_provider(self) -> Result<VecSampleProvider> {
        let samples = match self.source {
            Source::Decoded(samples) => samples,
            _ => self.read_samples()?,
        };
        Ok(VecSampleProvider::new(Arc::new(samples), self.format.sample_rate, self.format.channels as usize))
    }
}

/// `TimeSpan.FromSeconds(seconds).TotalMilliseconds`: .NET truncates to 100 ns ticks.
fn timespan_ms(seconds: f64) -> f64 {
    (seconds * 1e7) as i64 as f64 / 10000.0
}

enum Container {
    Wav,
    Opus,
    Symphonia(&'static str),
}

/// Detects the format from the first bytes and the extension like `Wave.OpenFile`. Extension
/// checks are case-sensitive, as in C#.
fn detect(path: &Path) -> Result<Container> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut head = [0u8; 128];
    {
        let mut file = File::open(path)?;
        let mut filled = 0;
        while filled < head.len() {
            let n = file.read(&mut head[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
    }
    let tag = &head[0..4];

    if tag == b"RIFF" {
        return Ok(Container::Wav);
    }
    if ext == "mp3" {
        return Ok(Container::Symphonia("mp3"));
    }
    if tag == b"OggS" {
        let text = String::from_utf8_lossy(&head);
        if text.contains("vorbis") {
            return Ok(Container::Symphonia("ogg"));
        }
        if text.contains("OpusHead") {
            return Ok(Container::Opus);
        }
    }
    if tag == b"fLaC" {
        return Ok(Container::Symphonia("flac"));
    }
    if ext == "aiff" || ext == "aif" || ext == "aifc" {
        return Ok(Container::Symphonia("aiff"));
    }
    // M4A/AAC: an MP4 container has a "ftyp" box at bytes 4-7.
    if &head[4..8] == b"ftyp" || ext == "m4a" || ext == "mp4" {
        return Ok(Container::Symphonia("m4a"));
    }
    bail!("Unsupported audio file format.")
}

pub fn open_file(path: &Path) -> Result<WaveFile> {
    match detect(path)? {
        Container::Wav => {
            let mut file = File::open(path)?;
            let header = wav::read_header(&mut file)?;
            let total_time_ms = timespan_ms(header.data_len as f64 / header.format.average_bytes_per_second as f64);
            Ok(WaveFile {
                path: path.to_path_buf(),
                format: header.format,
                total_time_ms,
                source: Source::Wav { data_offset: header.data_offset, data_len: header.data_len },
            })
        }
        Container::Opus => {
            let decoded = opus_ogg::decode(std::fs::read(path)?)?;
            Ok(WaveFile {
                path: path.to_path_buf(),
                format: WaveFormat::pcm(opus_ogg::OPUS_SAMPLE_RATE, 16, opus_ogg::OPUS_CHANNELS),
                total_time_ms: timespan_ms(decoded.total_time_ms / 1000.0),
                source: Source::Decoded(decoded.samples),
            })
        }
        Container::Symphonia(extension) => open_with_symphonia(path, extension),
    }
}

/// What `open_file` reports about a file's size, without its samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioInfo {
    pub channels: usize,
    pub total_time_ms: f64,
}

/// The channel count and length `open_file` gives, read from headers and packet framing so no
/// format is decoded.
pub fn read_info(path: &Path) -> Result<AudioInfo> {
    match detect(path)? {
        Container::Wav => {
            let file = open_file(path)?;
            Ok(AudioInfo { channels: file.channels(), total_time_ms: file.total_time_ms() })
        }
        Container::Opus => {
            let total_time_ms = opus_ogg::total_time_ms(std::io::BufReader::new(File::open(path)?))?;
            Ok(AudioInfo { channels: opus_ogg::OPUS_CHANNELS as usize, total_time_ms: timespan_ms(total_time_ms / 1000.0) })
        }
        Container::Symphonia(extension) => {
            let info = symphonia_reader::probe(path, extension)?;
            let frames = match info.frames {
                Some(frames) => frames,
                None => symphonia_reader::count_frames(path, extension)?,
            };
            Ok(AudioInfo { channels: info.channels as usize, total_time_ms: timespan_ms(frames as f64 / info.sample_rate as f64) })
        }
    }
}

fn open_with_symphonia(path: &Path, extension: &'static str) -> Result<WaveFile> {
    let info = symphonia_reader::probe(path, extension)?;
    let format = WaveFormat::ieee_float(info.sample_rate, info.channels);
    let (total_time_ms, source) = match info.frames {
        Some(frames) => (timespan_ms(frames as f64 / info.sample_rate as f64), Source::Symphonia { extension }),
        None => {
            let samples = symphonia_reader::decode(path, extension)?;
            let frames = samples.len() / info.channels.max(1) as usize;
            (timespan_ms(frames as f64 / info.sample_rate as f64), Source::Decoded(samples))
        }
    };
    Ok(WaveFile { path: path.to_path_buf(), format, total_time_ms, source })
}

/// `Wave.GetStereoSamples`: resampled to 44.1 kHz with NAudio's WDL resampler. Mono and stereo
/// keep their channel count (NAudio's `ToStereo` passes stereo through and is never reached for
/// mono); more than two channels fail as `MonoToStereoSampleProvider` throws in C#.
pub fn get_stereo_samples(file: &WaveFile) -> Result<Vec<f32>> {
    if file.channels() > 2 {
        bail!("Source must be mono");
    }
    let provider = VecSampleProvider::new(Arc::new(file.read_samples()?), file.sample_rate(), file.channels());
    Ok(get_samples(Box::new(provider)))
}

/// `Wave.GetSamples(waveStream.ToSampleProvider().ToMono(1, 0))`, the renderers' way to read a
/// mono 44.1 kHz buffer: the left channel of a stereo file.
pub fn get_mono_samples(file: &WaveFile) -> Result<Vec<f32>> {
    if file.channels() > 2 {
        bail!("Source must be stereo");
    }
    let mono = to_mono(&file.read_samples()?, file.channels(), 1.0, 0.0);
    Ok(get_samples(Box::new(VecSampleProvider::new(Arc::new(mono), file.sample_rate(), 1))))
}

/// `Wave.GetSamples`: reads a provider to the end at 44.1 kHz, in 44100-sample reads.
pub fn get_samples(provider: Box<dyn SampleProvider>) -> Vec<f32> {
    let mut provider: Box<dyn SampleProvider> = if provider.sample_rate() != TARGET_SAMPLE_RATE {
        Box::new(WdlResamplingProvider::new(provider, TARGET_SAMPLE_RATE))
    } else {
        provider
    };
    read_all(&mut *provider, TARGET_SAMPLE_RATE as usize)
}

/// Writes a 44.1 kHz mono buffer as 16-bit WAV, the renderer cache file format.
pub fn write_mono16_wav(path: &Path, samples: &[f32]) -> Result<()> {
    wav::write_wav16(path, samples, TARGET_SAMPLE_RATE, 1)
}

/// Rescales integer-valued samples (from tools that write raw 16- or 32-bit values as floats)
/// into [-1, 1].
pub fn correct_sample_scale(samples: &mut [f32]) {
    let Some(max) = samples.iter().copied().reduce(f32::max) else {
        return;
    };
    let mut scale = 1f32;
    if max as f64 > 2f64.powi(23) {
        scale = 0.5f64.powi(31) as f32;
    } else if max > 8.0 {
        scale = 0.5f64.powi(15) as f32;
    }
    for sample in samples.iter_mut() {
        *sample *= scale;
    }
}

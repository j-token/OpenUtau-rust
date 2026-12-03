use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};

use crate::sample_provider::SampleProvider;

use super::wave::{WaveEncoding, WaveFormat};

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// Header of a RIFF WAVE file: the format and where its data chunk lies.
pub(crate) struct WavHeader {
    pub format: WaveFormat,
    pub data_offset: u64,
    pub data_len: u64,
}

/// Chunk walk of NAudio's `WaveFileChunkReader`: `fmt ` and `data` are required, other chunks
/// are skipped, and a data chunk running past the end of the file is cut at the end.
pub(crate) fn read_header(file: &mut File) -> Result<WavHeader> {
    let file_len = file.metadata()?.len();
    let mut riff = [0u8; 12];
    file.read_exact(&mut riff).context("Not a WAVE file - no RIFF header")?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        bail!("Not a WAVE file - no RIFF header");
    }
    let mut format = None;
    let mut data = None;
    let mut position = 12u64;
    while position + 8 <= file_len {
        let mut chunk_header = [0u8; 8];
        file.seek(SeekFrom::Start(position))?;
        file.read_exact(&mut chunk_header)?;
        let chunk_len = u32::from_le_bytes(chunk_header[4..8].try_into().unwrap()) as u64;
        let body = position + 8;
        match &chunk_header[0..4] {
            b"fmt " => {
                let mut fmt = vec![0u8; chunk_len.min(file_len - body) as usize];
                file.read_exact(&mut fmt)?;
                format = Some(parse_fmt(&fmt)?);
            }
            b"data" => data = Some((body, chunk_len.min(file_len - body))),
            _ => {}
        }
        position = body + chunk_len + (chunk_len & 1);
    }
    let format = format.context("Invalid WAV file - No fmt chunk found")?;
    let (data_offset, data_len) = data.context("Invalid WAV file - No data chunk found")?;
    Ok(WavHeader { format, data_offset, data_len })
}

fn parse_fmt(fmt: &[u8]) -> Result<WaveFormat> {
    if fmt.len() < 16 {
        bail!("Invalid WaveFormat Structure");
    }
    let u16_at = |i: usize| u16::from_le_bytes([fmt[i], fmt[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes(fmt[i..i + 4].try_into().unwrap());
    let mut tag = u16_at(0);
    if tag == WAVE_FORMAT_EXTENSIBLE && fmt.len() >= 26 {
        // The first two bytes of the sub-format GUID carry the real format tag.
        tag = u16_at(24);
    }
    let encoding = match tag {
        WAVE_FORMAT_PCM => WaveEncoding::Pcm,
        WAVE_FORMAT_IEEE_FLOAT => WaveEncoding::IeeeFloat,
        _ => bail!("Unsupported WAV encoding {tag:#x}"),
    };
    Ok(WaveFormat {
        encoding,
        channels: u16_at(2),
        sample_rate: u32_at(4),
        average_bytes_per_second: u32_at(8),
        block_align: u16_at(12),
        bits_per_sample: u16_at(14),
    })
}

/// NAudio `ToSampleProvider` conversion of the whole data chunk. A trailing partial sample is
/// dropped.
pub(crate) fn decode_samples(bytes: &[u8], format: &WaveFormat) -> Result<Vec<f32>> {
    let samples = match (format.encoding, format.bits_per_sample) {
        (WaveEncoding::Pcm, 8) => bytes.iter().map(|&b| b as f32 / 128.0 - 1.0).collect(),
        (WaveEncoding::Pcm, 16) => bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect(),
        (WaveEncoding::Pcm, 24) => bytes
            .chunks_exact(3)
            .map(|b| (((b[2] as i8 as i32) << 16) | ((b[1] as i32) << 8) | b[0] as i32) as f32 / 8388608.0)
            .collect(),
        (WaveEncoding::Pcm, 32) => {
            bytes.chunks_exact(4).map(|b| i32::from_le_bytes(b.try_into().unwrap()) as f32 / (i32::MAX as f32 + 1.0)).collect()
        }
        (WaveEncoding::IeeeFloat, 32) => bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect(),
        (WaveEncoding::IeeeFloat, 64) => bytes.chunks_exact(8).map(|b| f64::from_le_bytes(b.try_into().unwrap()) as f32).collect(),
        (encoding, bits) => bail!("Unsupported source encoding {encoding:?} {bits} bit"),
    };
    Ok(samples)
}

/// Streaming writer with NAudio `WaveFileWriter` layout: an 18-byte `fmt ` chunk (cbSize = 0), a
/// `fact` chunk for non-PCM formats, and sizes patched on finish.
struct WavWriter {
    out: BufWriter<File>,
    format: WaveFormat,
    fact_sample_count_pos: Option<u64>,
    data_size_pos: u64,
    data_chunk_size: u64,
}

impl WavWriter {
    fn create(path: &Path, format: WaveFormat) -> Result<Self> {
        let mut out = BufWriter::new(File::create(path).with_context(|| format!("Failed to create {}", path.display()))?);
        out.write_all(b"RIFF")?;
        out.write_all(&0u32.to_le_bytes())?;
        out.write_all(b"WAVE")?;
        out.write_all(b"fmt ")?;
        out.write_all(&18u32.to_le_bytes())?;
        let tag = match format.encoding {
            WaveEncoding::Pcm => WAVE_FORMAT_PCM,
            WaveEncoding::IeeeFloat => WAVE_FORMAT_IEEE_FLOAT,
        };
        out.write_all(&tag.to_le_bytes())?;
        out.write_all(&format.channels.to_le_bytes())?;
        out.write_all(&format.sample_rate.to_le_bytes())?;
        out.write_all(&format.average_bytes_per_second.to_le_bytes())?;
        out.write_all(&format.block_align.to_le_bytes())?;
        out.write_all(&format.bits_per_sample.to_le_bytes())?;
        out.write_all(&0u16.to_le_bytes())?;
        let mut position = 38u64;
        let fact_sample_count_pos = if format.encoding != WaveEncoding::Pcm && format.bits_per_sample != 0 {
            out.write_all(b"fact")?;
            out.write_all(&4u32.to_le_bytes())?;
            out.write_all(&0u32.to_le_bytes())?;
            position += 12;
            Some(position - 4)
        } else {
            None
        };
        out.write_all(b"data")?;
        out.write_all(&0u32.to_le_bytes())?;
        Ok(WavWriter { out, format, fact_sample_count_pos, data_size_pos: position + 4, data_chunk_size: 0 })
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if self.data_size_pos + 4 + self.data_chunk_size + bytes.len() as u64 > u32::MAX as u64 {
            bail!("WAV file too large");
        }
        self.out.write_all(bytes)?;
        self.data_chunk_size += bytes.len() as u64;
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        let file_len = self.data_size_pos + 4 + self.data_chunk_size;
        self.out.seek(SeekFrom::Start(4))?;
        self.out.write_all(&((file_len - 8) as u32).to_le_bytes())?;
        if let Some(pos) = self.fact_sample_count_pos {
            let bits = self.format.bits_per_sample as u64 * self.format.channels as u64;
            if bits != 0 {
                self.out.seek(SeekFrom::Start(pos))?;
                self.out.write_all(&((self.data_chunk_size * 8 / bits) as i32).to_le_bytes())?;
            }
        }
        self.out.seek(SeekFrom::Start(self.data_size_pos))?;
        self.out.write_all(&(self.data_chunk_size as u32).to_le_bytes())?;
        self.out.flush()?;
        Ok(())
    }
}

/// NAudio `SampleToWaveProvider16`: clamp to [-1, 1], scale by 32767, truncate.
fn to_pcm16(samples: &[f32], bytes: &mut Vec<u8>) {
    bytes.clear();
    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        bytes.extend_from_slice(&((clamped * 32767.0) as i16).to_le_bytes());
    }
}

fn to_float_bytes(samples: &[f32], bytes: &mut Vec<u8>) {
    bytes.clear();
    for &sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
}

/// 16-bit PCM WAV of interleaved samples (`WaveFileWriter.CreateWaveFile16`).
pub fn write_wav16(path: &Path, samples: &[f32], sample_rate: u32, channels: u16) -> Result<()> {
    let mut writer = WavWriter::create(path, WaveFormat::pcm(sample_rate, 16, channels))?;
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    to_pcm16(samples, &mut bytes);
    writer.write(&bytes)?;
    writer.finish()
}

/// 32-bit IEEE float WAV of interleaved samples (`WaveFileWriter.CreateWaveFile` of a float
/// provider).
pub fn write_wav_float(path: &Path, samples: &[f32], sample_rate: u32, channels: u16) -> Result<()> {
    let mut writer = WavWriter::create(path, WaveFormat::ieee_float(sample_rate, channels))?;
    let mut bytes = Vec::with_capacity(samples.len() * 4);
    to_float_bytes(samples, &mut bytes);
    writer.write(&bytes)?;
    writer.finish()
}

/// Streams a provider to a 16-bit WAV until it returns 0, in reads of the same size as NAudio's
/// `CreateWaveFile` (4 x average bytes per second). A provider that never ends grows the file
/// until the 4 GB limit errors.
pub fn write_wav16_from_provider(path: &Path, provider: &mut dyn SampleProvider) -> Result<()> {
    let format = WaveFormat::pcm(provider.sample_rate(), 16, provider.channels() as u16);
    write_from_provider(path, provider, format, to_pcm16)
}

pub fn write_wav_float_from_provider(path: &Path, provider: &mut dyn SampleProvider) -> Result<()> {
    let format = WaveFormat::ieee_float(provider.sample_rate(), provider.channels() as u16);
    write_from_provider(path, provider, format, to_float_bytes)
}

fn write_from_provider(
    path: &Path,
    provider: &mut dyn SampleProvider,
    format: WaveFormat,
    convert: fn(&[f32], &mut Vec<u8>),
) -> Result<()> {
    let bytes_per_sample = format.bits_per_sample as usize / 8;
    let mut buffer = vec![0f32; format.average_bytes_per_second as usize * 4 / bytes_per_sample];
    let mut writer = WavWriter::create(path, format)?;
    let mut bytes = Vec::new();
    loop {
        let n = provider.read(&mut buffer);
        if n == 0 {
            break;
        }
        convert(&buffer[..n], &mut bytes);
        writer.write(&bytes)?;
    }
    writer.finish()
}

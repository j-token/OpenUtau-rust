use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, ensure, Result};
use openutau_core::ustx::UOto;
use openutau_core::util::music_math;

use crate::voicebank_files;

/// Pitch data of a sample, from a .frq file or moresampler's desc.mrq.
pub trait FrqFile: Send + Sync {
    fn hop_size(&self) -> i32;
    fn average_f0(&self) -> f64;
    fn f0(&self) -> &[f64];
    fn wav_sample_rate(&self) -> i32;
}

/// Loaded pitch files by sample path, shared by the otos of a singer.
pub type FrqCache = HashMap<String, Arc<dyn FrqFile>>;

/// Pitch deviation of an oto's fixed and stretched parts from the sample's average pitch, in semitones.
#[derive(Clone, Debug, Default)]
pub struct OtoFrq {
    pub tone_diff_fix: Vec<f64>,
    pub tone_diff_stretch: Vec<f64>,
    pub hop_size: i32,
    pub loaded: bool,
}

impl OtoFrq {
    /// `on_error` receives load failures, which the C# shows as error notifications.
    pub fn new(oto: &UOto, cache: &mut FrqCache, on_error: &dyn Fn(anyhow::Error)) -> OtoFrq {
        let frq = match cache.get(&oto.file) {
            Some(frq) => Some(frq.clone()),
            None => {
                let loaded = load_frq_file(&oto.file, on_error);
                if let Some(frq) = &loaded {
                    cache.insert(oto.file.clone(), frq.clone());
                }
                loaded
            }
        };
        let Some(frq) = frq else {
            return OtoFrq::default();
        };
        let f0 = frq.f0();
        let offset = ms_to_frq_length(&*frq, oto.offset);
        let consonant = ms_to_frq_length(&*frq, oto.offset + oto.consonant);
        let cutoff = if oto.cutoff < 0.0 {
            ms_to_frq_length(&*frq, oto.offset - oto.cutoff)
        } else {
            f0.len() as i32 - ms_to_frq_length(&*frq, oto.cutoff)
        };
        let completed = completion(f0);
        let average_tone = music_math::freq_to_tone(frq.average_f0());
        let tone_diffs = |start: i32, end: i32| -> Vec<f64> {
            let start = start.max(0) as usize;
            let count = (end - start as i32).max(0) as usize;
            completed.iter().skip(start).take(count).map(|&f| music_math::freq_to_tone(f) - average_tone).collect()
        };
        OtoFrq {
            tone_diff_fix: tone_diffs(offset, consonant),
            tone_diff_stretch: tone_diffs(consonant, cutoff),
            hop_size: frq.hop_size(),
            loaded: true,
        }
    }
}

fn load_frq_file(wav_path: &str, on_error: &dyn Fn(anyhow::Error)) -> Option<Arc<dyn FrqFile>> {
    match Frq::load(wav_path) {
        Ok(Some(frq)) => return Some(Arc::new(frq)),
        Ok(None) => {}
        Err(e) => on_error(e.context("Failed to load frq file")),
    }
    match Mrq::load(wav_path) {
        Ok(Some(mrq)) => Some(Arc::new(mrq)),
        Ok(None) => None,
        Err(e) => {
            on_error(e.context("Failed to load mrq file"));
            None
        }
    }
}

fn ms_to_frq_length(frq: &dyn FrqFile, length_ms: f64) -> i32 {
    (length_ms * frq.wav_sample_rate() as f64 / 1000.0 / frq.hop_size() as f64).floor() as i32
}

/// Fills unvoiced frames (<= 60 Hz) from the nearest voiced frames, interpolating between them.
fn completion(frqs: &[f64]) -> Vec<f64> {
    let mut list = Vec::with_capacity(frqs.len());
    for i in 0..frqs.len() {
        if frqs[i] > 60.0 {
            list.push(frqs[i]);
            continue;
        }
        let mut min = i as i64 - 1;
        let mut min_frq = 0.0;
        while min >= 0 {
            if frqs[min as usize] > 60.0 {
                min_frq = frqs[min as usize];
                break;
            }
            min -= 1;
        }
        let mut max = i + 1;
        let mut max_frq = 0.0;
        while max < frqs.len() {
            if frqs[max] > 60.0 {
                max_frq = frqs[max];
                break;
            }
            max += 1;
        }
        if min_frq <= 60.0 {
            list.push(max_frq);
        } else if max_frq <= 60.0 {
            list.push(min_frq);
        } else {
            list.push(music_math::linear(min as f64, max as f64, min_frq, max_frq, i as f64));
        }
    }
    list
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frq {
    pub hop_size: i32,
    pub average_f0: f64,
    pub f0: Vec<f64>,
    pub amp: Vec<f64>,
}

impl Frq {
    pub const HOP_SIZE: i32 = 256;
    /// The sample rate of .frq files is fixed.
    pub const WAV_SAMPLE_RATE: i32 = 44100;

    /// `Ok(None)` when the sample has no .frq file.
    pub fn load(wav_path: &str) -> Result<Option<Frq>> {
        if wav_path.is_empty() {
            return Ok(None);
        }
        let frq_file = voicebank_files::get_frq_file(wav_path);
        if !Path::new(&frq_file).is_file() {
            return Ok(None);
        }
        let bytes = std::fs::read(&frq_file)?;
        Self::read(&mut bytes.as_slice()).map(Some)
    }

    pub fn read(reader: &mut impl Read) -> Result<Frq> {
        let mut header = [0u8; 8];
        reader.read_exact(&mut header)?;
        ensure!(&header == b"FREQ0003", "FREQ0003 header not found.");
        let hop_size = read_i32(reader)?;
        let average_f0 = read_f64(reader)?;
        let mut blank = [0u8; 16];
        reader.read_exact(&mut blank)?;
        let length = read_i32(reader)?;
        ensure!(length >= 0, "negative frq length");
        let mut f0 = Vec::with_capacity(length as usize);
        let mut amp = Vec::with_capacity(length as usize);
        for _ in 0..length {
            f0.push(read_f64(reader)?);
            amp.push(read_f64(reader)?);
        }
        Ok(Frq { hop_size, average_f0, f0, amp })
    }

    pub fn save(&self, writer: &mut impl Write) -> Result<()> {
        writer.write_all(b"FREQ0003")?;
        writer.write_all(&self.hop_size.to_le_bytes())?;
        writer.write_all(&self.average_f0.to_le_bytes())?;
        writer.write_all(&[0u8; 16])?;
        writer.write_all(&(self.f0.len() as i32).to_le_bytes())?;
        for (f0, amp) in self.f0.iter().zip(&self.amp) {
            writer.write_all(&f0.to_le_bytes())?;
            writer.write_all(&amp.to_le_bytes())?;
        }
        Ok(())
    }

    pub fn build(samples: &[f32], f0: Vec<f64>) -> Frq {
        let voiced: Vec<f64> = f0.iter().copied().filter(|&f| f > 0.0).collect();
        let average_f0 = if voiced.is_empty() { 0.0 } else { voiced.iter().sum::<f64>() / voiced.len() as f64 };
        let hop_size = Self::HOP_SIZE as usize;
        let amp_mult = 2f64.powi(15);
        let amp = (0..f0.len())
            .map(|i| {
                let end = (hop_size * (i + 1)).min(samples.len());
                let start = (hop_size * i).min(end);
                let frame = &samples[start..end];
                if frame.is_empty() {
                    0.0
                } else {
                    frame.iter().map(|s| (*s as f64).abs()).sum::<f64>() * amp_mult / frame.len() as f64
                }
            })
            .collect();
        Frq { hop_size: Self::HOP_SIZE, average_f0, f0, amp }
    }
}

impl FrqFile for Frq {
    fn hop_size(&self) -> i32 {
        self.hop_size
    }
    fn average_f0(&self) -> f64 {
        self.average_f0
    }
    fn f0(&self) -> &[f64] {
        &self.f0
    }
    fn wav_sample_rate(&self) -> i32 {
        Self::WAV_SAMPLE_RATE
    }
}

/// One sample's entry of moresampler's desc.mrq.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mrq {
    pub hop_size: i32,
    pub average_f0: f64,
    pub f0: Vec<f64>,
    pub wav_sample_rate: i32,
}

impl Mrq {
    /// `Ok(None)` when there is no desc.mrq or it has no entry for the sample.
    pub fn load(wav_path: &str) -> Result<Option<Mrq>> {
        if wav_path.is_empty() {
            return Ok(None);
        }
        let mrq_path = voicebank_files::get_mrq_file(wav_path);
        if !Path::new(&mrq_path).is_file() {
            return Ok(None);
        }
        let bytes = std::fs::read(&mrq_path)?;
        let target = Path::new(wav_path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Self::read(&bytes, &target)
    }

    pub fn read(bytes: &[u8], target: &str) -> Result<Option<Mrq>> {
        let mut reader = bytes;
        let mut magic = [0u8; 4];
        reader.read_exact(&mut magic)?;
        ensure!(&magic == b"mrq ", "mrq header not found");
        let version = read_i32(&mut reader)?;
        ensure!(version > 0, "invalid mrq version");
        let entries = read_i32(&mut reader)?;
        for _ in 0..entries {
            let name_len = read_i32(&mut reader)?;
            ensure!(name_len >= 0, "bad name length");
            // moresampler stores file names as UTF-16LE.
            let name_bytes = take(&mut reader, name_len as usize * 2)?;
            let units: Vec<u16> = name_bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let filename = String::from_utf16_lossy(&units);
            let size = read_i32(&mut reader)?;
            ensure!(size >= 0, "negative payload size");
            if filename != target {
                take(&mut reader, size as usize)?;
                continue;
            }
            let nf0 = read_i32(&mut reader)?;
            let wav_sample_rate = read_i32(&mut reader)?;
            let hop_size = read_i32(&mut reader)?;
            if nf0 < 0 || size < 12 || (size as i64) < 12 + nf0 as i64 * 4 {
                bail!("f0 length mismatch");
            }
            let mut f0 = Vec::with_capacity(nf0 as usize);
            for _ in 0..nf0 {
                f0.push(read_f32(&mut reader)? as f64);
            }
            let voiced: Vec<f64> = f0.iter().copied().filter(|&v| v > 0.0).collect();
            let average_f0 = if voiced.is_empty() {
                0.0
            } else {
                let mean_log2 = voiced.iter().map(|v| v.log2()).sum::<f64>() / voiced.len() as f64;
                2f64.powf(mean_log2)
            };
            return Ok(Some(Mrq { hop_size, average_f0, f0, wav_sample_rate }));
        }
        Ok(None)
    }
}

impl FrqFile for Mrq {
    fn hop_size(&self) -> i32 {
        self.hop_size
    }
    fn average_f0(&self) -> f64 {
        self.average_f0
    }
    fn f0(&self) -> &[f64] {
        &self.f0
    }
    fn wav_sample_rate(&self) -> i32 {
        self.wav_sample_rate
    }
}

fn take<'a>(reader: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    ensure!(reader.len() >= len, "unexpected end of stream");
    let (head, tail) = reader.split_at(len);
    *reader = tail;
    Ok(head)
}

fn read_i32(reader: &mut impl Read) -> Result<i32> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf)?;
    Ok(i32::from_le_bytes(buf))
}

fn read_f32(reader: &mut impl Read) -> Result<f32> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf)?;
    Ok(f32::from_le_bytes(buf))
}

fn read_f64(reader: &mut impl Read) -> Result<f64> {
    let mut buf = [0u8; 8];
    reader.read_exact(&mut buf)?;
    Ok(f64::from_le_bytes(buf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frq_round_trips() {
        let frq = Frq::build(&[0.5; 600], vec![0.0, 440.0, 220.0]);
        let mut bytes = Vec::new();

        frq.save(&mut bytes).unwrap();
        let back = Frq::read(&mut bytes.as_slice()).unwrap();

        assert_eq!(back, frq);
        assert_eq!(back.average_f0, 330.0);
        assert_eq!(back.amp[2], 0.5 * 32768.0);
    }

    #[test]
    fn unvoiced_frames_are_interpolated() {
        assert_eq!(completion(&[0.0, 100.0, 0.0, 200.0, 0.0]), vec![100.0, 100.0, 150.0, 200.0, 200.0]);
    }

    #[test]
    fn mrq_finds_entry_by_file_name() {
        let mut bytes = b"mrq ".to_vec();
        bytes.extend_from_slice(&1i32.to_le_bytes());
        bytes.extend_from_slice(&1i32.to_le_bytes());
        let name: Vec<u16> = "a.wav".encode_utf16().collect();
        bytes.extend_from_slice(&(name.len() as i32).to_le_bytes());
        name.iter().for_each(|u| bytes.extend_from_slice(&u.to_le_bytes()));
        bytes.extend_from_slice(&20i32.to_le_bytes());
        bytes.extend_from_slice(&2i32.to_le_bytes());
        bytes.extend_from_slice(&44100i32.to_le_bytes());
        bytes.extend_from_slice(&256i32.to_le_bytes());
        bytes.extend_from_slice(&200f32.to_le_bytes());
        bytes.extend_from_slice(&800f32.to_le_bytes());

        let mrq = Mrq::read(&bytes, "a.wav").unwrap().unwrap();

        assert_eq!(mrq.f0, vec![200.0, 800.0]);
        assert!((mrq.average_f0 - 400.0).abs() < 1e-9);
        assert!(Mrq::read(&bytes, "b.wav").unwrap().is_none());
    }
}

//! Loads the audio of wave parts so the parts canvas can size and draw them.
//!
//! Only uncompressed WAV is read here; decoding the other formats belongs to
//! openutau-audio, which replaces this module once it lands.

use std::path::Path;
use std::sync::Arc;

use openutau_core::format::wave_peaks::WavePeaks;
use openutau_core::ustx::{UPart, UProject};

pub struct DecodedWave {
    pub channels: usize,
    pub sample_rate: i32,
    pub samples: Vec<f32>,
}

pub fn load_wave_parts(project: &mut UProject) {
    let time_axis = project.time_axis.clone();
    for wave in project.parts.iter_mut().filter_map(UPart::as_wave_mut) {
        match read_wav(Path::new(&wave.file_path)) {
            Ok(decoded) => {
                let frames = decoded.samples.len() / decoded.channels.max(1);
                wave.file_duration_ms = frames as f64 * 1000.0 / decoded.sample_rate as f64;
                wave.channels = decoded.channels as i32;
                wave.sample_rate = decoded.sample_rate;
                let samples = Arc::new(decoded.samples);
                wave.peaks = Some(Arc::new(WavePeaks::new(samples.clone(), decoded.channels, decoded.sample_rate)));
                wave.samples = Some(samples);
                wave.missing = false;
            }
            Err(e) => {
                log::warn!("Failed to load {}: {e}", wave.file_path);
                wave.missing = true;
            }
        }
        wave.update_duration(&time_axis);
    }
}

pub fn read_wav(path: &Path) -> anyhow::Result<DecodedWave> {
    let bytes = std::fs::read(path)?;
    anyhow::ensure!(bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE", "not a WAV file");
    let mut format = None;
    let mut data = None;
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into()?) as usize;
        let body = &bytes[pos + 8..(pos + 8 + size).min(bytes.len())];
        match id {
            b"fmt " if body.len() >= 16 => {
                let tag = u16::from_le_bytes([body[0], body[1]]);
                let channels = u16::from_le_bytes([body[2], body[3]]) as usize;
                let rate = u32::from_le_bytes(body[4..8].try_into()?) as i32;
                let bits = u16::from_le_bytes([body[14], body[15]]);
                let tag = if tag == 0xFFFE && body.len() >= 26 { u16::from_le_bytes([body[24], body[25]]) } else { tag };
                format = Some((tag, channels, rate, bits));
            }
            b"data" => data = Some(body),
            _ => {}
        }
        pos += 8 + size + (size & 1);
    }
    let (tag, channels, sample_rate, bits) = format.ok_or_else(|| anyhow::anyhow!("no fmt chunk"))?;
    let data = data.ok_or_else(|| anyhow::anyhow!("no data chunk"))?;
    anyhow::ensure!(channels > 0, "no channels");
    let samples: Vec<f32> = match (tag, bits) {
        (1, 8) => data.iter().map(|&b| (b as f32 - 128.0) / 128.0).collect(),
        (1, 16) => data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect(),
        (1, 24) => data
            .chunks_exact(3)
            .map(|c| (i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8) as f32 / 8_388_608.0)
            .collect(),
        (1, 32) => data
            .chunks_exact(4)
            .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0)
            .collect(),
        (3, 32) => data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
        _ => anyhow::bail!("unsupported WAV format {tag}/{bits}"),
    };
    Ok(DecodedWave { channels, sample_rate, samples })
}

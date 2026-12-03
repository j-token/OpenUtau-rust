use std::io::{Cursor, Read, Seek};

use anyhow::{Context, Result};

/// Fully decoded Ogg Opus stream, as the C# `OpusOggWaveReader` (Concentus) produces it: 48 kHz
/// stereo 16-bit, every packet after the `OpusHead`/`OpusTags` headers decoded in order. Pre-skip
/// is not applied and packets that fail to decode are skipped, as in Concentus.
pub(crate) struct OpusOggData {
    pub samples: Vec<f32>,
    pub total_time_ms: f64,
}

pub(crate) const OPUS_SAMPLE_RATE: u32 = 48000;
pub(crate) const OPUS_CHANNELS: u16 = 2;
/// 120 ms at 48 kHz, the longest Opus packet.
const MAX_FRAME_SAMPLES: usize = 5760;

/// The length `decode` reports, from the last page's granule position without decoding.
pub(crate) fn total_time_ms(source: impl Read + Seek) -> Result<f64> {
    let mut reader = ogg::PacketReader::new(source);
    let mut last_granule = 0u64;
    while let Some(packet) = reader.read_packet().context("Failed to read Ogg page")? {
        if packet.absgp_page() != u64::MAX {
            last_granule = packet.absgp_page();
        }
    }
    Ok(last_granule as f64 * 1000.0 / OPUS_SAMPLE_RATE as f64)
}

pub(crate) fn decode(bytes: Vec<u8>) -> Result<OpusOggData> {
    let mut reader = ogg::PacketReader::new(Cursor::new(bytes));
    let mut decoder = opus::Decoder::new(OPUS_SAMPLE_RATE, opus::Channels::Stereo).context("Failed to create Opus decoder")?;
    let mut pcm = vec![0i16; MAX_FRAME_SAMPLES * OPUS_CHANNELS as usize];
    let mut samples = Vec::new();
    let mut last_granule = 0u64;
    let mut header_packets_left = 2;
    while let Some(packet) = reader.read_packet().context("Failed to read Ogg page")? {
        if packet.absgp_page() != u64::MAX {
            last_granule = packet.absgp_page();
        }
        if header_packets_left > 0 && (packet.data.starts_with(b"OpusHead") || packet.data.starts_with(b"OpusTags")) {
            header_packets_left -= 1;
            continue;
        }
        let Ok(frames) = decoder.decode(&packet.data, &mut pcm, false) else {
            continue;
        };
        samples.extend(pcm[..frames * OPUS_CHANNELS as usize].iter().map(|&s| s as f32 / 32768.0));
    }
    Ok(OpusOggData { samples, total_time_ms: last_granule as f64 * 1000.0 / OPUS_SAMPLE_RATE as f64 })
}

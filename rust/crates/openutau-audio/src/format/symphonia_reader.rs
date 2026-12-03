use std::fs::File;
use std::path::Path;

use anyhow::{anyhow, Context, Result};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Stream parameters known from the container, before decoding.
pub(crate) struct ProbeInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: Option<u64>,
}

fn open(path: &Path, extension: &str) -> Result<Box<dyn FormatReader>> {
    let file = File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(extension);
    symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| anyhow!("Unsupported audio file format: {e}"))
}

pub(crate) fn probe(path: &Path, extension: &str) -> Result<ProbeInfo> {
    let format = open(path, extension)?;
    let track = format.default_track(TrackType::Audio).context("No audio track")?;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).context("No audio codec parameters")?;
    Ok(ProbeInfo {
        sample_rate: params.sample_rate.context("Unknown sample rate")?,
        channels: params.channels.as_ref().map(|c| c.count() as u16).context("Unknown channel count")?,
        frames: track.num_frames,
    })
}

/// The default audio track's length summed from packet durations, for containers that do not
/// state it; nothing is decoded.
pub(crate) fn count_frames(path: &Path, extension: &str) -> Result<u64> {
    let mut format = open(path, extension)?;
    let track_id = format.default_track(TrackType::Audio).context("No audio track")?.id;
    let mut frames = 0u64;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(Error::ResetRequired) => break,
            Err(e) => return Err(anyhow!("Failed to read audio: {e}")),
        };
        if packet.track_id == track_id {
            frames += packet.dur.get();
        }
    }
    Ok(frames)
}

/// Decodes the default audio track to interleaved f32. Undecodable packets are skipped.
pub(crate) fn decode(path: &Path, extension: &str) -> Result<Vec<f32>> {
    let mut format = open(path, extension)?;
    let track = format.default_track(TrackType::Audio).context("No audio track")?;
    let track_id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).context("No audio codec parameters")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| anyhow!("Unsupported codec: {e}"))?;

    let mut samples = Vec::new();
    let mut block = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(Error::ResetRequired) => break,
            Err(e) => return Err(anyhow!("Failed to read audio: {e}")),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buffer) => {
                block.resize(buffer.samples_interleaved(), 0f32);
                buffer.copy_to_slice_interleaved(&mut block);
                samples.extend_from_slice(&block);
            }
            Err(Error::DecodeError(_)) => {}
            Err(e) => return Err(anyhow!("Failed to decode audio: {e}")),
        }
    }
    Ok(samples)
}

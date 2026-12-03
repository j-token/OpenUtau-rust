//! Port of `DawAudio.cs`: the data plane's index space, PCM encoding, hashing, frame headers and
//! part audio extraction (API.md §5.2, §6.2, §8).

use openutau_audio::signal_chain::{MixPlanner, SampleSlot, SignalSource, SlotMixSource, SlotState};
use openutau_core::ustx::PartId;

use crate::messages::{parse_plain_digits, DawError};

/// The engine's fixed format (`PlaybackManager`), never negotiated (§1).
pub const SAMPLE_RATE: i32 = 44100;
pub const CHANNELS: i32 = 2;

/// A received line starting with this is a data-plane frame header, not a control line.
pub const FRAME_PREFIX: &str = "audio ";

/// 256 MiB, about 12.7 minutes of stereo float32. The length is peer-controlled, so anything
/// larger is refused before allocating.
pub const MAX_FRAME_BYTES: usize = 1 << 28;

/// One phrase of a part as `(phrase hash, start ms, end ms)` on the project timeline.
pub type PhrasePlacement = (u64, f64, f64);

/// Index into OpenUtau's interleaved stereo sample space, which is absolute project samples
/// with two floats per frame.
pub fn ms_to_interleaved_index(ms: f64) -> i32 {
    if ms <= 0.0 {
        return 0;
    }
    (ms * SAMPLE_RATE as f64 / 1000.0) as i32 * CHANNELS
}

/// Mixes the rendered phrases covering `[start_ms, end_ms)` of one voice part, with the
/// pre-fader output trim applied.
///
/// `None` while any current phrase is unrendered: partial audio would be advertised under a
/// hash that the finished audio never has.
pub fn try_extract_part(
    part: PartId,
    start_ms: f64,
    end_ms: f64,
    planner: &MixPlanner,
    placements: &[PhrasePlacement],
) -> Option<Vec<f32>> {
    let phrase_hashes: Vec<u64> = placements.iter().map(|p| p.0).collect();
    if !planner.is_part_ready(part, Some(&phrase_hashes)) {
        return None;
    }
    let pcm_list = planner.try_get_part_placements(part, false, placements)?;
    let start = ms_to_interleaved_index(start_ms);
    let count = ms_to_interleaved_index(end_ms) - start;
    if count <= 0 {
        return None;
    }
    let slots = pcm_list
        .into_iter()
        .map(|p| SampleSlot::new(p.pos_ms, p.dur_ms, p.channels, Some(p.pcm), SlotState::Ready))
        .collect();
    let mut source = SlotMixSource::default();
    source.set_slots(slots);
    // Mix adds into the buffer, so it has to start zeroed.
    let mut buffer = vec![0.0f32; count as usize];
    source.mix(start, &mut buffer);
    // §8: OpenUtau pans constant-power, so a centred track plays at cos(π/4) per channel. The
    // trim keeps the pre-fader wire audio at that level; it never follows volume, pan or mute.
    let trim = 0.5f32.sqrt();
    for sample in &mut buffer {
        *sample *= trim;
    }
    Some(buffer)
}

pub fn to_pcm_bytes(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

pub fn from_pcm_bytes(bytes: &[u8]) -> Result<Vec<f32>, DawError> {
    if bytes.len() % 4 != 0 {
        return Err(DawError::Protocol(format!(
            "PCM payload of {} bytes is not a whole number of float32 samples.",
            bytes.len()
        )));
    }
    Ok(bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

/// Standard XXH64, seed 0. The plugin hashes with its own library, so this must stay the
/// reference algorithm.
pub fn hash(pcm: &[u8]) -> u64 {
    xxhash_rust::xxh64::xxh64(pcm, 0)
}

/// Hashes are decimal strings on the wire: a 64-bit value exceeds the 2^53 safe-integer range
/// of `double`-based JSON parsers (§5.2).
pub fn format_hash(hash: u64) -> String {
    hash.to_string()
}

pub fn try_parse_hash(text: &str) -> Option<u64> {
    parse_plain_digits(text)
}

pub fn build_frame_header(hash: &str, length: usize) -> Vec<u8> {
    format!("{FRAME_PREFIX}{hash} {length}\n").into_bytes()
}

pub fn is_frame_header(line: &str) -> bool {
    line.starts_with(FRAME_PREFIX)
}

/// Parses `audio <hash> <length>` (without the newline). A header that cannot be trusted
/// would desynchronize the stream, and a hostile length must not drive an allocation.
pub fn try_parse_frame_header(line: &str) -> Option<(String, usize)> {
    let rest = line.strip_prefix(FRAME_PREFIX)?;
    let parts: Vec<&str> = rest.split(' ').collect();
    if parts.len() != 2 {
        return None;
    }
    try_parse_hash(parts[0])?;
    let length: i32 = parse_plain_digits(parts[1])?;
    let length = length as usize;
    if length > MAX_FRAME_BYTES {
        return None;
    }
    Some((parts[0].to_string(), length))
}

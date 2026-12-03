//! Port of `DawAudioTest.cs`: index space, PCM encoding, hashing, frame headers and part
//! extraction (§5.2, §6.1).

use openutau_audio::signal_chain::{MixPlanner, SlotSpec};
use openutau_core::ustx::PartId;
use openutau_daw::audio;
use openutau_daw::DawError;

const PART: PartId = 7;
const RAMP_DURATION_MS: f64 = 2000.0;

/// One stereo slot at 0 ms whose pcm is the absolute sample index, so any extracted window
/// describes itself. Without `ready` the slot stays pending: the part is unrendered.
fn ramp_planner(ready: bool) -> MixPlanner {
    let planner = MixPlanner::new();
    planner.begin_session(&[SlotSpec::new(PART, 0, 1, 0.0, RAMP_DURATION_MS, 2)]);
    if ready {
        let ramp: Vec<f32> = (0..176_400).map(|i| i as f32).collect();
        planner.register_pcm(PART, 1, 0.0, RAMP_DURATION_MS, 2, ramp);
    }
    planner
}

fn ramp_placements() -> [(u64, f64, f64); 1] {
    [(1, 0.0, RAMP_DURATION_MS)]
}

#[test]
fn engine_format_is_44100_hz_stereo() {
    assert_eq!(audio::SAMPLE_RATE, 44100);
    assert_eq!(audio::CHANNELS, 2);
}

#[test]
fn ms_maps_to_the_interleaved_stereo_index() {
    assert_eq!(audio::ms_to_interleaved_index(0.0), 0);
    assert_eq!(audio::ms_to_interleaved_index(-25.0), 0);
    assert_eq!(audio::ms_to_interleaved_index(1000.0), 88200);
    assert_eq!(audio::ms_to_interleaved_index(500.0), 44100);
}

#[test]
fn ms_index_matches_the_csharp_oracle_for_fractional_times() {
    assert_eq!(audio::ms_to_interleaved_index(0.017), 0);
    assert_eq!(audio::ms_to_interleaved_index(22.6757), 1998);
    assert_eq!(audio::ms_to_interleaved_index(1234.5678), 108888);
    assert_eq!(audio::ms_to_interleaved_index(0.0113), 0);
}

#[test]
fn index_is_always_frame_aligned() {
    let mut ms = 0.0;
    while ms < 5.0 {
        assert_eq!(audio::ms_to_interleaved_index(ms) % 2, 0, "at {ms} ms");
        ms += 0.017;
    }
}

#[test]
fn pcm_round_trips_through_bytes() {
    let samples = [0.0f32, 1.0, -1.0, 0.5, -0.25, f32::from_bits(1)];

    let pcm = audio::to_pcm_bytes(&samples);

    assert_eq!(pcm.len(), 24);
    assert_eq!(audio::from_pcm_bytes(&pcm).unwrap(), samples);
}

#[test]
fn partial_float_is_a_protocol_error() {
    let error = audio::from_pcm_bytes(&[0u8; 7]).unwrap_err();

    assert!(matches!(error, DawError::Protocol(_)));
}

#[test]
fn hash_is_stable_and_content_addressed() {
    let one = audio::to_pcm_bytes(&[1.0, 2.0, 3.0]);
    let same = audio::to_pcm_bytes(&[1.0, 2.0, 3.0]);
    let other = audio::to_pcm_bytes(&[1.0, 2.0, 4.0]);

    assert_eq!(audio::hash(&one), audio::hash(&same));
    assert_ne!(audio::hash(&one), audio::hash(&other));
}

#[test]
fn hash_of_empty_input_is_the_xxh64_reference_vector() {
    assert_eq!(audio::hash(&[]), 0xEF46DB3751D8E999);
}

#[test]
fn shared_pcm_vector_hashes_to_the_value_the_plugin_expects() {
    let pcm = audio::to_pcm_bytes(&[1.0, -1.0, 0.5]);

    assert_eq!(pcm, [0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x80, 0xBF, 0x00, 0x00, 0x00, 0x3F]);
    assert_eq!(audio::hash(&pcm), 12033956788804169010);
    assert_eq!(audio::format_hash(audio::hash(&pcm)), "12033956788804169010");
}

#[test]
fn ramp_of_4096_bytes_hashes_like_the_csharp_oracle() {
    let ramp: Vec<u8> = (0..4096).map(|i| (i % 256) as u8).collect();

    assert_eq!(audio::hash(&ramp), 1111936925623318180);
}

#[test]
fn hash_is_a_decimal_string_beyond_double_precision() {
    let text = audio::format_hash(u64::MAX);

    assert_eq!(text, "18446744073709551615");
    assert_eq!(audio::try_parse_hash(&text), Some(u64::MAX));
}

#[test]
fn malformed_hashes_are_refused() {
    for text in ["", "-1", "0x1f", " 12", "12 ", "+1", "18446744073709551616", "\u{0661}"] {
        assert_eq!(audio::try_parse_hash(text), None, "{text:?}");
    }
}

#[test]
fn hash_with_leading_zeros_parses_like_ulong_parse() {
    assert_eq!(audio::try_parse_hash("00012"), Some(12));
}

#[test]
fn frame_header_round_trips() {
    let header = audio::build_frame_header("13507256038857166760", 4096);

    let line = String::from_utf8(header).unwrap();
    assert_eq!(line, "audio 13507256038857166760 4096\n");
    assert_eq!(
        audio::try_parse_frame_header(line.trim_end_matches('\n')),
        Some(("13507256038857166760".to_string(), 4096))
    );
}

#[test]
fn malformed_frame_headers_are_refused() {
    let lines = [
        "notaudio 1 2",
        "audio 1",
        "audio 1 2 3",
        "audio abc 2",
        "audio 1 -2",
        "audio 1 abc",
        "audio 1 268435457",
        "audio 1  2",
        "audio 1 2 ",
        "audio 1 +2",
        "audio 1 2147483648",
        "audio 18446744073709551616 2",
    ];
    for line in lines {
        assert_eq!(audio::try_parse_frame_header(line), None, "{line:?}");
    }
}

#[test]
fn frame_header_keeps_the_hash_text_and_reads_padded_lengths() {
    assert_eq!(audio::try_parse_frame_header("audio 1 02"), Some(("1".to_string(), 2)));
    assert_eq!(audio::try_parse_frame_header("audio 007 2"), Some(("007".to_string(), 2)));
}

#[test]
fn frame_header_accepts_the_largest_legal_length() {
    assert_eq!(audio::try_parse_frame_header("audio 1 268435456"), Some(("1".to_string(), 268435456)));
}

#[test]
fn control_lines_are_not_frame_headers() {
    assert!(!audio::is_frame_header("notification:ping {}"));
    assert!(!audio::is_frame_header("close"));
    assert!(audio::is_frame_header("audio 1 2"));
}

#[test]
fn extraction_reads_the_parts_absolute_window_with_the_output_trim() {
    let planner = ramp_planner(true);

    let samples = audio::try_extract_part(PART, 500.0, 1000.0, &planner, &ramp_placements()).unwrap();

    let trim = 0.5f32.sqrt();
    assert_eq!(samples.len(), 44100);
    assert_eq!(samples[0], 44100.0 * trim);
    assert_eq!(samples[44099], 88199.0 * trim);
}

#[test]
fn extracting_twice_gives_the_same_samples() {
    let planner = ramp_planner(true);

    let first = audio::try_extract_part(PART, 0.0, 500.0, &planner, &ramp_placements()).unwrap();
    let second = audio::try_extract_part(PART, 0.0, 500.0, &planner, &ramp_placements()).unwrap();

    assert_eq!(first, second);
}

#[test]
fn unrendered_or_empty_parts_are_not_extracted() {
    let placements = ramp_placements();

    assert_eq!(audio::try_extract_part(PART, 0.0, 500.0, &MixPlanner::new(), &placements), None);
    assert_eq!(audio::try_extract_part(PART, 0.0, 500.0, &ramp_planner(false), &placements), None);
    assert_eq!(audio::try_extract_part(PART, 0.0, 0.0, &ramp_planner(true), &placements), None);
}

#[test]
fn extraction_matches_the_engine_placement() {
    let samples: Vec<f32> = (0..88200).map(|i| i as f32 / 100000.0).collect();
    let planner = MixPlanner::new();
    planner.begin_session(&[SlotSpec::new(PART, 0, 1, 0.0, 500.0, 2)]);
    planner.register_pcm(PART, 1, 0.0, 500.0, 2, samples.clone());

    let extracted = audio::try_extract_part(PART, 0.0, 500.0, &planner, &[(1, 0.0, 500.0)]).unwrap();

    let trim = 0.5f32.sqrt();
    let expected: Vec<f32> = samples[..44100].iter().map(|s| s * trim).collect();
    assert_eq!(extracted, expected);
}

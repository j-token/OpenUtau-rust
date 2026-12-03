use std::path::PathBuf;
use std::sync::Arc;

use openutau_audio::format::{
    correct_sample_scale, get_mono_samples, get_samples, get_stereo_samples, open_file, read_info, write_mono16_wav, write_wav16, write_wav_float,
    AudioInfo, WaveEncoding,
};
use openutau_audio::sample_provider::VecSampleProvider;

fn temp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("openutau-audio-tests");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn mono16_wav_has_naudio_layout_and_clamps() {
    let path = temp_path("mono16.wav");

    write_mono16_wav(&path, &[0.0, 0.5, 2.0, -2.0]).unwrap();

    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(46 + 8, bytes.len());
    assert_eq!(b"RIFF", &bytes[0..4]);
    assert_eq!((bytes.len() - 8) as u32, u32::from_le_bytes(bytes[4..8].try_into().unwrap()));
    assert_eq!(18, u32::from_le_bytes(bytes[16..20].try_into().unwrap()));
    assert_eq!(b"data", &bytes[38..42]);
    assert_eq!(8, u32::from_le_bytes(bytes[42..46].try_into().unwrap()));
    let pcm: Vec<i16> = bytes[46..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    assert_eq!(vec![0, 16383, 32767, -32767], pcm);
}

#[test]
fn float_wav_has_fact_chunk_and_round_trips() {
    let path = temp_path("float.wav");
    let samples = [0.25f32, -0.5, 0.125, 1.5];

    write_wav_float(&path, &samples, 22050, 2).unwrap();

    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(b"fact", &bytes[38..42]);
    assert_eq!(2, u32::from_le_bytes(bytes[46..50].try_into().unwrap()));
    let file = open_file(&path).unwrap();
    assert_eq!(WaveEncoding::IeeeFloat, file.format().encoding);
    assert_eq!(2, file.channels());
    assert_eq!(22050, file.sample_rate());
    assert_eq!(samples.to_vec(), file.read_samples().unwrap());
}

#[test]
fn pcm16_wav_reads_back_scaled_by_32768() {
    let path = temp_path("stereo16.wav");
    write_wav16(&path, &[1.0, -1.0, 0.5, 0.0], 44100, 2).unwrap();

    let file = open_file(&path).unwrap();

    assert_eq!(vec![32767.0 / 32768.0, -32767.0 / 32768.0, 16383.0 / 32768.0, 0.0], file.read_samples().unwrap());
    // 8 bytes at 176400 B/s is 453.5 ticks of 100 ns, truncated like .NET TimeSpan.
    assert_eq!(0.0453, file.total_time_ms());
}

#[test]
fn wav_info_matches_the_opened_file() {
    let path = temp_path("info.wav");
    write_wav16(&path, &[0.0; 8820], 44100, 2).unwrap();

    let info = read_info(&path).unwrap();

    assert_eq!(AudioInfo { channels: 2, total_time_ms: 100.0 }, info);
}

#[test]
fn stereo_samples_resample_to_44100_and_keep_channels() {
    let path = temp_path("tone22k.wav");
    let samples: Vec<f32> = (0..22050).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
    write_wav_float(&path, &samples, 22050, 1).unwrap();
    let file = open_file(&path).unwrap();

    let resampled = get_stereo_samples(&file).unwrap();

    assert!((resampled.len() as i64 - 44100).abs() <= 4, "length {}", resampled.len());
    assert!(resampled.iter().all(|s| s.is_finite() && s.abs() < 0.6));
}

#[test]
fn mono_samples_take_the_left_channel() {
    let path = temp_path("leftright.wav");
    write_wav_float(&path, &[0.25, 0.75, -0.5, 0.5], 44100, 2).unwrap();
    let file = open_file(&path).unwrap();

    assert_eq!(vec![0.25, -0.5], get_mono_samples(&file).unwrap());
}

#[test]
fn samples_at_44100_pass_through_untouched() {
    let samples: Vec<f32> = (0..100_000).map(|i| i as f32 / 100_000.0).collect();

    let read = get_samples(Box::new(VecSampleProvider::new(Arc::new(samples.clone()), 44100, 1)));

    assert_eq!(samples, read);
}

#[test]
fn downsampling_48000_produces_the_expected_length() {
    let samples: Vec<f32> = (0..96000).map(|i| (i as f32 * 0.01).sin()).collect();

    let read = get_samples(Box::new(VecSampleProvider::new(Arc::new(samples), 48000, 2)));

    assert!((read.len() as i64 - 88200).abs() <= 8, "length {}", read.len());
}

#[test]
fn unknown_files_are_rejected() {
    let path = temp_path("unknown.bin");
    std::fs::write(&path, b"not audio at all").unwrap();

    assert!(open_file(&path).is_err());
    assert!(read_info(&path).is_err());
}

#[test]
fn sample_scale_correction_detects_16_bit_values() {
    let mut samples = [16384.0f32, -32768.0];

    correct_sample_scale(&mut samples);

    assert_eq!([0.5, -1.0], samples);
}

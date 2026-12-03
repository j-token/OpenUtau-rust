//! `SingersViewModel.RegenFrq`: rewrites the .frq files of oto samples from a fresh f0 estimate.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{bail, Result};
use openutau_audio::format as wave;
use openutau_audio::sample_provider::to_mono;
use openutau_classic::frq::Frq;
use openutau_classic::voicebank_files::get_frq_file;
use openutau_ml::analysis::crepe::{self, Crepe};
use openutau_worldline::F0Method;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrqMethod {
    Harvest,
    Dio,
    Pyin,
    Crepe,
}

impl FrqMethod {
    /// The submenu of "Regenerate .frq", in the original's order.
    pub const MENU: [(&'static str, FrqMethod); 4] =
        [("HARVEST", FrqMethod::Harvest), ("DIO", FrqMethod::Dio), ("pYIN", FrqMethod::Pyin), ("CREPE", FrqMethod::Crepe)];
}

/// Runs on half the processors, as the original's `Parallel.ForEach` does. `progress` gets the
/// number of files done after each one.
pub fn regenerate(files: &[String], method: FrqMethod, progress: impl Fn(usize) + Sync) -> Result<()> {
    let step_ms = Frq::HOP_SIZE as f64 * 1000.0 / Frq::WAV_SAMPLE_RATE as f64;
    let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
    let workers = (processors / 2).max(1).min(files.len());
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| -> Result<()> {
                    let crepe = if method == FrqMethod::Crepe { Some(Crepe::new()?) } else { None };
                    while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        regenerate_file(file, method, step_ms, crepe.as_ref())?;
                        progress(done.fetch_add(1, Ordering::Relaxed) + 1);
                    }
                    Ok(())
                })
            })
            .collect();
        handles.into_iter().try_for_each(|handle| handle.join().unwrap_or_else(|_| bail!("A .frq worker panicked")))
    })
}

fn regenerate_file(file: &str, method: FrqMethod, step_ms: f64, crepe: Option<&Crepe>) -> Result<()> {
    if !Path::new(file).exists() {
        bail!("File {file} missing!");
    }
    let wave = wave::open_file(Path::new(file))?;
    let frq = match crepe {
        // CREPE reads the file at its own rate; the WORLD methods read it at 44.1 kHz.
        Some(crepe) => {
            let samples = to_mono(&wave.read_samples()?, wave.channels(), 1.0, 0.0);
            let f0 = crepe.compute_f0(&samples, wave.sample_rate(), step_ms, crepe::DEFAULT_THRESHOLD)?;
            Frq::build(&samples, f0)
        }
        None => {
            let samples = wave::get_mono_samples(&wave)?;
            let world_method = match method {
                FrqMethod::Harvest => F0Method::Harvest,
                FrqMethod::Pyin => F0Method::Pyin,
                FrqMethod::Dio | FrqMethod::Crepe => F0Method::Dio,
            };
            let f0 = openutau_worldline::f0_contour(&samples, Frq::WAV_SAMPLE_RATE, step_ms, world_method);
            Frq::build(&samples, f0)
        }
    };
    let mut bytes = Vec::new();
    frq.save(&mut bytes)?;
    std::fs::write(get_frq_file(file), bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_regenerated_frq_of_a_220_hz_sawtooth_averages_near_220_hz() {
        let temp = tempfile::tempdir().unwrap();
        let wav = temp.path().join("a.wav");
        let tone: Vec<f32> = (0..22050).map(|i| ((i as f32 * 220.0 / 44100.0).fract() - 0.5) * 0.6).collect();
        wave::write_mono16_wav(&wav, &tone).unwrap();
        let file = wav.to_string_lossy().into_owned();

        regenerate(std::slice::from_ref(&file), FrqMethod::Harvest, |_| {}).unwrap();

        let frq = Frq::load(&file).unwrap().unwrap();
        assert_eq!(frq.hop_size, 256);
        assert!((frq.average_f0 - 220.0).abs() < 5.0, "average f0 {}", frq.average_f0);
    }

    #[test]
    fn a_missing_sample_fails_the_regeneration() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("missing.wav").to_string_lossy().into_owned();

        let result = regenerate(&[file], FrqMethod::Dio, |_| {});

        assert!(result.is_err());
    }
}

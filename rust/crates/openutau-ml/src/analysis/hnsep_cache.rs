//! The harmonic part of a whole source file, saved next to it the way hifisampler does (C#
//! `Analysis/HnsepCache.cs`): a torch.save of the [1, 1, samples] tensor as
//! "<name without extension>_hnsep", so caches written by hifisampler and by OpenUtau are
//! interchangeable. Like .frq files, it is kept with the voicebank; a cache of another length (an
//! edited source) is rebuilt.

use std::path::{Path, PathBuf};

use openutau_render::renderers::cache_lock;

use crate::torch_file;

pub fn path_of(source_file: &str) -> PathBuf {
    let source = Path::new(source_file);
    let stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    source.with_file_name(format!("{stem}_hnsep"))
}

/// `samples` is the whole source file at the separator's sample rate; `separate` runs when there
/// is no usable cache.
pub fn harmonic(
    source_file: &str,
    samples: &[f32],
    separate: impl FnOnce(&[f32]) -> anyhow::Result<Vec<f32>>,
) -> anyhow::Result<Vec<f32>> {
    let path = path_of(source_file);
    let lock = cache_lock(&path.to_string_lossy());
    let _guard = lock.lock();
    if let Some(cached) = load(&path, samples.len()) {
        return Ok(cached);
    }
    let harmonic = separate(samples)?;
    save(&path, &harmonic);
    Ok(harmonic)
}

fn load(path: &Path, length: usize) -> Option<Vec<f32>> {
    if !path.exists() {
        return None;
    }
    match torch_file::read_float_tensor(path) {
        Ok((data, _)) if data.len() == length => return Some(data),
        Ok((data, _)) => log::info!("Rebuilding {}: {} samples cached, {length} in the source.", path.display(), data.len()),
        Err(e) => log::warn!("Rebuilding unreadable {}: {e:#}", path.display()),
    }
    None
}

fn save(path: &Path, harmonic: &[f32]) {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let saved = torch_file::write_float_tensor(&temp, harmonic, &[1, 1, harmonic.len()]).and_then(|()| Ok(std::fs::rename(&temp, path)?));
    if let Err(e) = saved {
        // A read-only voicebank still renders, without the cache.
        log::warn!("Failed to save {}: {e:#}", path.display());
        let _ = std::fs::remove_file(&temp);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn samples(n: usize) -> Vec<f32> {
        (0..n).map(|i| (i as f64 * 0.05).sin() as f32).collect()
    }

    #[test]
    fn the_cache_is_named_as_hifisampler_names_it() {
        assert_eq!(path_of(&Path::new("vb").join("_あ.wav").to_string_lossy()), Path::new("vb").join("_あ_hnsep"));
    }

    #[test]
    fn separates_once_then_loads_a_1_1_samples_tensor() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("_あ.wav").to_string_lossy().into_owned();
        let x = samples(5000);
        let calls = Cell::new(0);
        let half = |s: &[f32]| {
            calls.set(calls.get() + 1);
            Ok(s.iter().map(|v| v * 0.5).collect())
        };

        let first = harmonic(&source, &x, half).unwrap();
        let second = harmonic(&source, &x, half).unwrap();

        assert_eq!(calls.get(), 1);
        assert_eq!(first, second);
        let (data, shape) = torch_file::read_float_tensor(&path_of(&source)).unwrap();
        assert_eq!(shape, vec![1, 1, 5000]);
        assert_eq!(data, first);
    }

    #[test]
    fn rebuilds_a_cache_of_another_length_or_an_unreadable_one() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("a.wav").to_string_lossy().into_owned();
        let calls = Cell::new(0);
        let copy = |s: &[f32]| {
            calls.set(calls.get() + 1);
            Ok(s.to_vec())
        };

        harmonic(&source, &samples(1000), copy).unwrap();
        assert_eq!(harmonic(&source, &samples(1200), copy).unwrap().len(), 1200);
        assert_eq!(calls.get(), 2);

        std::fs::write(path_of(&source), "not a torch file").unwrap();
        harmonic(&source, &samples(1200), copy).unwrap();
        assert_eq!(calls.get(), 3);
        harmonic(&source, &samples(1200), copy).unwrap();
        assert_eq!(calls.get(), 3);
    }
}

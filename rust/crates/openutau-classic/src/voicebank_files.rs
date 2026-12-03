use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{bail, Result};
use once_cell::sync::Lazy;
use openutau_core::ustx::UOto;
use parking_lot::Mutex;

use crate::text;

/// Converts a non-wav sample into a wav file at the given path. Provided by the audio crate.
pub type SampleDecoder = dyn Fn(&Path, &Path) -> Result<()> + Send + Sync;

/// Copies samples and their analysis files into the render cache under hashed names.
pub struct VoicebankFiles {
    cache_path: PathBuf,
}

impl VoicebankFiles {
    pub fn new(cache_path: impl Into<PathBuf>) -> Self {
        VoicebankFiles { cache_path: cache_path.into() }
    }

    pub fn get_source_temp_path(&self, singer_id: &str, oto: &UOto, ext: Option<&str>) -> PathBuf {
        let ext = ext.filter(|e| !e.is_empty()).unwrap_or_else(|| text::extension(&oto.file));
        self.cache_path.join(format!(
            "src-{}-{}-{}{}",
            hash_hex(singer_id),
            hash_hex(&oto.set),
            hash_hex(&oto.file),
            ext
        ))
    }

    /// `manifest_files` are the extra per-sample files a resampler declares in its manifest.
    pub fn copy_source_temp(&self, source: &str, temp: &str, manifest_files: &[String], decoder: &SampleDecoder) -> Result<()> {
        let lock = cache_lock(temp);
        let _guard = lock.lock();
        decode_or_stamp(source, temp, decoder)?;
        for (src, dst) in meta_files(source, temp, manifest_files) {
            copy_or_stamp(&src, &dst)?;
        }
        Ok(())
    }

    pub fn copy_back_meta_files(&self, source: &str, temp: &str, manifest_files: &[String]) -> Result<()> {
        let lock = cache_lock(temp);
        let _guard = lock.lock();
        for (src, dst) in meta_files(source, temp, manifest_files) {
            copy_or_stamp(&dst, &src)?;
        }
        Ok(())
    }

    /// Deletes cached files created more than 7 days ago.
    pub fn release_source_temp(&self) {
        let expire = SystemTime::now() - Duration::from_secs(7 * 24 * 3600);
        log::info!("ReleaseSourceTemp {}", self.cache_path.display());
        for file in text::list_files(&self.cache_path, |_| true) {
            let created = std::fs::metadata(&file).and_then(|m| m.created().or_else(|_| m.modified()));
            if created.is_ok_and(|t| t < expire) {
                let _ = std::fs::remove_file(&file);
            }
        }
    }
}

/// One lock per cache file so concurrent renders do not copy the same file at once.
fn cache_lock(path: &str) -> Arc<Mutex<()>> {
    static LOCKS: Lazy<Mutex<HashMap<String, Arc<Mutex<()>>>>> = Lazy::new(Default::default);
    LOCKS.lock().entry(path.to_string()).or_default().clone()
}

fn hash_hex(s: &str) -> String {
    format!("{:08x}", xxhash_rust::xxh32::xxh32(s.as_bytes(), 0))
}

fn meta_files(source: &str, temp: &str, manifest_files: &[String]) -> Vec<(String, String)> {
    let ext = text::extension(source);
    let no_ext = &source[..source.len() - ext.len()];
    let ext_under = ext.replace('.', "_");
    let temp_ext = text::extension(temp);
    let temp_no_ext = &temp[..temp.len() - temp_ext.len()];
    let temp_ext_under = temp_ext.replace('.', "_");

    let mut files = Vec::new();
    for suffix in [".frq", ".pmk", ".llsm", ".uspec", ".dio", ".star", ".platinum", ".frc", ".vs4ufrq"] {
        files.push((format!("{no_ext}{ext_under}{suffix}"), format!("{temp_no_ext}{temp_ext_under}{suffix}")));
    }
    for suffix in [".llsm", ".uspec", ".dio", ".star", ".platinum", ".frc", ".pmk", ".vs4ufrq"] {
        files.push((format!("{source}{suffix}"), format!("{temp}{suffix}")));
    }
    for suffix in [".rudb", ".sc.npz", ".sc", "_hnsep", ".hifi.npz"] {
        files.push((format!("{no_ext}{suffix}"), format!("{temp_no_ext}{suffix}")));
    }
    for file in manifest_files {
        files.push((format!("{no_ext}{file}"), format!("{temp_no_ext}{file}")));
    }
    files
}

fn copy_or_stamp(source: &str, dest: &str) -> Result<()> {
    if Path::new(source).is_file() && !Path::new(dest).exists() {
        log::trace!("Copy {source} to {dest}");
        std::fs::copy(source, dest)?;
    }
    Ok(())
}

fn decode_or_stamp(source: &str, dest: &str, decoder: &SampleDecoder) -> Result<()> {
    if !Path::new(source).is_file() {
        log::error!("Source file {source} not found");
        bail!("Source file {source} not found");
    }
    if Path::new(dest).exists() {
        return Ok(());
    }
    if text::extension(source) == ".wav" {
        log::trace!("Copy {source} to {dest}");
        std::fs::copy(source, dest)?;
        return Ok(());
    }
    log::trace!("Decode {source} to {dest}");
    decoder(Path::new(source), Path::new(dest))
}

/// `a.wav` -> `a_wav.frq`.
pub fn get_frq_file(source: &str) -> String {
    let ext = text::extension(source);
    let no_ext = &source[..source.len() - ext.len()];
    format!("{no_ext}{}.frq", ext.replace('.', "_"))
}

pub fn get_mrq_file(source: &str) -> String {
    text::dir_of(Path::new(source)).join("desc.mrq").to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frq_file_replaces_the_extension_dot() {
        assert_eq!(get_frq_file("dir/a.wav"), "dir/a_wav.frq");
    }

    #[test]
    fn hash_is_lowercase_xxh32() {
        assert_eq!(hash_hex(""), "02cc5d05");
    }
}

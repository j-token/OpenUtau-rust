use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Result};
use indexmap::IndexMap;
use unicode_normalization::is_nfc;

use crate::text;
use crate::voicebank::{FileTrace, Oto, OtoSet, Voicebank};
use crate::voicebank_loader::{self, CHAR_TXT, CHAR_YAML};

#[derive(Debug, Default)]
pub struct VoicebankError {
    pub message_key: String,
    pub strings: Vec<String>,
    pub trace: Option<FileTrace>,
    pub sound_file: String,
    pub error: Option<anyhow::Error>,
}

impl VoicebankError {
    fn key(message_key: &str) -> Self {
        VoicebankError { message_key: message_key.into(), ..Default::default() }
    }
    fn traced(message_key: &str, trace: &Option<FileTrace>) -> Self {
        VoicebankError { message_key: message_key.into(), trace: trace.clone(), ..Default::default() }
    }
    fn sound(message_key: &str, sound_file: &Path) -> Self {
        VoicebankError { message_key: message_key.into(), sound_file: sound_file.to_string_lossy().into_owned(), ..Default::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoundInfo {
    pub duration_ms: f64,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
}

/// Reads a sound file's format. The default reads RIFF wav headers; the audio crate can supply
/// one that also opens compressed formats.
pub type SoundProbe = dyn Fn(&Path) -> Result<SoundInfo> + Send + Sync;

pub struct VoicebankErrorChecker {
    pub errors: Vec<VoicebankError>,
    pub infos: Vec<VoicebankError>,
    path: PathBuf,
    voicebank: Voicebank,
    file_durations: HashMap<PathBuf, f64>,
    probe: Box<SoundProbe>,
}

impl VoicebankErrorChecker {
    pub fn new(path: impl Into<PathBuf>, base_path: impl Into<PathBuf>) -> Self {
        Self::with_probe(path, base_path, Box::new(read_wav_info))
    }

    pub fn with_probe(path: impl Into<PathBuf>, base_path: impl Into<PathBuf>, probe: Box<SoundProbe>) -> Self {
        let path = path.into();
        let voicebank = Voicebank::new(path.join(CHAR_TXT), base_path);
        VoicebankErrorChecker { errors: Vec::new(), infos: Vec::new(), path, voicebank, file_durations: HashMap::new(), probe }
    }

    pub fn check(&mut self) {
        if !self.voicebank.file.is_file() {
            self.errors.push(VoicebankError::key("singererror.txtnotfound"));
            return;
        }
        if !self.path.join(CHAR_YAML).is_file() {
            self.infos.push(VoicebankError::key("singererror.yamlnotfound"));
        }
        if let Err(e) = voicebank_loader::load_voicebank(&mut self.voicebank) {
            self.errors.push(VoicebankError { message_key: "singererror.failedload".into(), error: Some(e), ..Default::default() });
            return;
        }
        let oto_sets = std::mem::take(&mut self.voicebank.oto_sets);
        for oto_set in &oto_sets {
            let dir = self.path.join(text::dir_of(&oto_set.file));
            for oto in &oto_set.otos {
                let line = oto.file_trace.as_ref().map(|t| t.line.as_str()).unwrap_or("");
                if line.is_empty() || line.starts_with("#Charset:") {
                    continue;
                }
                if !oto.is_valid {
                    self.errors.push(VoicebankError::traced("singererror.invalidoto", &oto.file_trace));
                    continue;
                }
                let file_path = dir.join(&oto.wav);
                let Some(file_duration) = self.try_get_file_duration(&file_path, oto) else {
                    continue;
                };
                if file_duration <= 0.0 {
                    let mut error = VoicebankError::sound("singererror.invalidduration", &file_path);
                    error.strings = vec![file_duration.to_string()];
                    self.errors.push(error);
                    continue;
                }
                self.check_oto(oto, file_duration);
            }
            self.check_nfd_files(oto_set);
        }
        let duplicates = find_duplication(&oto_sets);
        if !duplicates.is_empty() {
            let message: String = duplicates
                .iter()
                .map(|oto| {
                    let (file, line) = oto.file_trace.as_ref().map(|t| (t.file.to_string(), t.line_number.to_string())).unwrap_or_default();
                    format!("\n{file} line {line}: {}", oto.alias)
                })
                .collect();
            let mut error = VoicebankError::key("singererror.duplicatealias");
            error.strings = vec![message];
            self.errors.push(error);
        }
        for oto_set in &oto_sets {
            self.check_case_match_for_oto_set(oto_set);
            self.check_duplicated_name_ignoring_case(oto_set);
        }
        // "chatacter.txt" is misspelled in the C# too, so character.txt itself is never checked here.
        let base_path = self.voicebank.base_path.clone();
        self.check_case_match_for_file_reference(&base_path, ["chatacter.txt", "character.yaml", "prefix.map"].iter().map(|s| s.to_string()));
        self.voicebank.oto_sets = oto_sets;
    }

    fn try_get_file_duration(&mut self, file_path: &Path, oto: &Oto) -> Option<f64> {
        if let Some(duration) = self.file_durations.get(file_path) {
            return Some(*duration);
        }
        if !file_path.is_file() {
            let mut error = VoicebankError::traced("singererror.soundmissing", &oto.file_trace);
            error.sound_file = file_path.to_string_lossy().into_owned();
            self.errors.push(error);
            return None;
        }
        match (self.probe)(file_path) {
            Ok(info) => {
                if info.sample_rate != 44100 {
                    self.errors.push(VoicebankError::sound("singererror.samplerate", file_path));
                }
                if info.channels != 1 {
                    self.infos.push(VoicebankError::sound("singererror.mono", file_path));
                }
                if info.bits_per_sample != 16 {
                    self.errors.push(VoicebankError::sound("singererror.bitdepth", file_path));
                }
                self.file_durations.insert(file_path.to_path_buf(), info.duration_ms);
                Some(info.duration_ms)
            }
            Err(e) => {
                let mut error = VoicebankError::sound("singererror.soundnotopened", file_path);
                error.error = Some(e);
                self.errors.push(error);
                None
            }
        }
    }

    fn check_oto(&mut self, oto: &Oto, file_duration: f64) -> bool {
        let mut valid = true;
        let mut fail = |errors: &mut Vec<VoicebankError>, key: &str| {
            errors.push(VoicebankError::traced(key, &oto.file_trace));
            valid = false;
        };
        let errors = &mut self.errors;
        if oto.offset < 0.0 {
            fail(errors, "singererror.offsetshort");
        }
        if oto.offset > file_duration {
            fail(errors, "singererror.offsetoutofduration");
        }
        if oto.preutter < 0.0 {
            fail(errors, "singererror.preuttershort");
        }
        if oto.preutter + oto.offset > file_duration {
            fail(errors, "singererror.preutteroutofduration");
        }
        if oto.consonant < 0.0 {
            fail(errors, "singererror.consonantshort");
        }
        if oto.consonant + oto.offset > file_duration {
            fail(errors, "singererror.consonantoutofduration");
        }
        if oto.overlap + oto.offset > file_duration {
            fail(errors, "singererror.overlapoutofduration");
        }
        let cutoff = if oto.cutoff < 0.0 { oto.offset - oto.cutoff } else { file_duration - oto.cutoff };
        if cutoff < oto.offset + oto.preutter {
            fail(errors, "singererror.cutoffpreutter");
        }
        if cutoff < oto.offset + oto.overlap {
            fail(errors, "singererror.cutoffoverlap");
        }
        if cutoff <= oto.offset + oto.consonant {
            fail(errors, "singererror.cutoffconsonant");
        }
        if cutoff > file_duration {
            fail(errors, "singererror.cutoffoutofduration");
        }

        let infos = &mut self.infos;
        if oto.alias.starts_with(' ') || oto.alias.ends_with(' ') {
            infos.push(VoicebankError::traced("singererror.aliasstartwithspace", &oto.file_trace));
        } else if oto.alias.matches(' ').count() > 1 {
            infos.push(VoicebankError::traced("singererror.aliasmultiplespaces", &oto.file_trace));
        }
        if oto.alias.contains('　') {
            infos.push(VoicebankError::traced("singererror.aliasfullwidthspaces", &oto.file_trace));
        }
        if !is_nfc(&oto.alias) {
            infos.push(VoicebankError::traced("singererror.aliasisnfd", &oto.file_trace));
        }
        valid
    }

    fn check_nfd_files(&mut self, oto_set: &OtoSet) {
        let mut groups: IndexMap<&str, &Oto> = IndexMap::new();
        for oto in oto_set.otos.iter().filter(|o| o.is_valid) {
            groups.entry(oto.wav.as_str()).or_insert(oto);
        }
        for (wav, first) in groups {
            let Some(trace) = &first.file_trace else {
                continue;
            };
            let written = trace.line.split('=').next().unwrap_or("").trim();
            if wav != written && !is_nfc(wav) {
                let file = text::dir_of(&oto_set.file).join(wav);
                self.errors.push(VoicebankError::sound("singererror.wavisnfd", &file));
            }
        }
    }

    fn check_case_match_for_oto_set(&mut self, oto_set: &OtoSet) -> bool {
        let folder = text::dir_of(&oto_set.file);
        let mut names: Vec<String> = Vec::new();
        for name in oto_set.otos.iter().map(|o| o.wav.clone()).chain([oto_set.file.to_string_lossy().into_owned()]) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        self.check_case_match_for_file_reference(&folder, names.into_iter())
    }

    fn check_case_match_for_file_reference(&mut self, folder: &Path, correct_names: impl Iterator<Item = String>) -> bool {
        let mut lower_to_actual: HashMap<String, String> = HashMap::new();
        for file in text::list_files(folder, |_| true) {
            let name = text::file_name(&file);
            lower_to_actual.insert(name.to_lowercase(), name);
        }
        let mut valid = true;
        for name in correct_names {
            if name.trim().is_empty() {
                continue;
            }
            let Some(actual) = lower_to_actual.get(&name.to_lowercase()) else {
                continue;
            };
            if *actual != name {
                valid = false;
                let mut error = VoicebankError::key("singererror.wrongcase");
                error.strings = vec![
                    folder.join(&name).to_string_lossy().into_owned(),
                    folder.join(actual).to_string_lossy().into_owned(),
                ];
                self.errors.push(error);
            }
        }
        valid
    }

    fn check_duplicated_name_ignoring_case(&mut self, oto_set: &OtoSet) -> bool {
        let mut wav_names: Vec<&str> = Vec::new();
        for oto in &oto_set.otos {
            if !oto.wav.trim().is_empty() && !wav_names.contains(&oto.wav.as_str()) {
                wav_names.push(&oto.wav);
            }
        }
        let mut groups: IndexMap<String, Vec<&str>> = IndexMap::new();
        for name in wav_names {
            groups.entry(name.to_lowercase()).or_default().push(name);
        }
        let mut found = false;
        for names in groups.values().filter(|g| g.len() > 1) {
            found = true;
            let mut error = VoicebankError::key("singererror.duplicatename");
            error.strings = vec![oto_set.name.clone(), names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", ")];
            self.errors.push(error);
        }
        !found
    }
}

fn find_duplication(oto_sets: &[OtoSet]) -> Vec<&Oto> {
    let mut groups: IndexMap<&str, Vec<&Oto>> = IndexMap::new();
    for oto in oto_sets.iter().flat_map(|s| &s.otos).filter(|o| !o.alias.trim().is_empty()) {
        groups.entry(oto.alias.as_str()).or_default().push(oto);
    }
    groups.into_values().filter(|g| g.len() > 1).flatten().collect()
}

/// Format and length of a RIFF wav file.
pub fn read_wav_info(path: &Path) -> Result<SoundInfo> {
    let mut file = std::fs::File::open(path)?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header)?;
    ensure!(&header[0..4] == b"RIFF" && &header[8..12] == b"WAVE", "Not a wave file");
    let mut format: Option<(u16, u32, u32, u16)> = None;
    loop {
        let mut chunk = [0u8; 8];
        file.read_exact(&mut chunk)?;
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        match &chunk[0..4] {
            b"fmt " => {
                let mut fmt = vec![0u8; size as usize];
                file.read_exact(&mut fmt)?;
                ensure!(fmt.len() >= 16, "Invalid fmt chunk");
                let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
                let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
                let byte_rate = u32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]);
                let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
                format = Some((channels, sample_rate, byte_rate, bits));
                if size % 2 == 1 {
                    std::io::copy(&mut (&mut file).take(1), &mut std::io::sink())?;
                }
            }
            b"data" => {
                let Some((channels, sample_rate, byte_rate, bits_per_sample)) = format else {
                    bail!("data chunk before fmt chunk");
                };
                ensure!(byte_rate > 0, "Invalid byte rate");
                let duration_ms = size as f64 * 1000.0 / byte_rate as f64;
                return Ok(SoundInfo { duration_ms, sample_rate, channels, bits_per_sample });
            }
            _ => {
                let skip = size as u64 + (size % 2) as u64;
                std::io::copy(&mut (&mut file).take(skip), &mut std::io::sink())?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_wav(path: &Path, sample_rate: u32, samples: usize) {
        let data_len = (samples * 2) as u32;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.resize(bytes.len() + data_len as usize, 0);
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn reports_out_of_range_otos_and_wrong_sample_rate() {
        let dir = tempfile::tempdir().unwrap();
        let bank = dir.path().join("bank");
        std::fs::create_dir(&bank).unwrap();
        std::fs::write(bank.join(CHAR_TXT), "name=test").unwrap();
        std::fs::write(bank.join("oto.ini"), "a.wav=a,2000,0,0,0,0\na.wav=a,0,10,-50,5,0\nb.wav=b,0,0,0,0,0\n").unwrap();
        write_wav(&bank.join("a.wav"), 22050, 22050);

        let mut checker = VoicebankErrorChecker::new(&bank, dir.path());
        checker.check();
        let keys: Vec<&str> = checker.errors.iter().map(|e| e.message_key.as_str()).collect();

        assert!(keys.contains(&"singererror.samplerate"));
        assert!(keys.contains(&"singererror.offsetoutofduration"));
        assert!(keys.contains(&"singererror.duplicatealias"));
        // The loader marks b.wav invalid itself unless another test switched on the test mode.
        assert!(keys.contains(&"singererror.soundmissing") || keys.contains(&"singererror.invalidoto"));
        assert!(checker.infos.iter().any(|e| e.message_key == "singererror.yamlnotfound"));
    }

    #[test]
    fn wav_duration_comes_from_data_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 44100, 4410);

        let info = read_wav_info(&path).unwrap();

        assert_eq!(info.duration_ms, 100.0);
        assert_eq!(info.sample_rate, 44100);
    }
}

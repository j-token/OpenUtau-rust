use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::Result;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use openutau_core::ustx::Singer;
use zip::write::SimpleFileOptions;

use crate::installer::Progress;
use crate::voicebank_config::VoicebankConfig;

/// Packs a voicebank folder into a zip for distribution, skipping files matched by gitignore-style rules.
/// Only voicebanks that follow the classic packaging model (utau, enunu, diffsinger) are supported.
pub struct VoicebankPublisher<'a> {
    progress: &'a Progress,
    ignore_rules: Option<String>,
}

impl<'a> VoicebankPublisher<'a> {
    pub fn new(progress: &'a Progress, git_ignore: Option<&str>) -> Self {
        VoicebankPublisher { progress, ignore_rules: git_ignore.map(String::from) }
    }

    fn build_ignore(&self, root: &Path) -> Option<Gitignore> {
        let rules = self.ignore_rules.as_ref()?;
        let mut builder = GitignoreBuilder::new(root);
        for line in rules.split('\n') {
            if let Err(e) = builder.add_line(None, line.trim_end_matches('\r')) {
                log::warn!("Invalid ignore rule {line}: {e}");
            }
        }
        builder.build().ok()
    }

    pub fn publish(&self, singer: &dyn Singer, output_file: &Path) -> Result<()> {
        let location = PathBuf::from(singer.location());
        if !location.is_dir() {
            return Ok(());
        }
        (self.progress)(0.0, &format!("Publishing {}", singer.name()));
        let singer_type = singer.singer_type().name().to_string();
        if let Err(e) = modify_config(&location, |config| config.singer_type = Some(singer_type)) {
            log::warn!("Failed to write singer type: {e:#}");
        }
        let ignore = self.build_ignore(&location);
        let mut files = Vec::new();
        collect_files(&location, &mut files);
        let pack_list: Vec<PathBuf> = files
            .into_iter()
            .filter(|file| {
                let relative = file.strip_prefix(&location).unwrap_or(file);
                !ignore.as_ref().is_some_and(|ig| ig.matched_path_or_any_parents(relative, false).is_ignore())
            })
            .collect();
        let file_count = pack_list.len();
        let mut archive = zip::ZipWriter::new(File::create(output_file)?);
        let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (index, file) in pack_list.iter().enumerate() {
            (self.progress)(100.0 * (index + 1) as f64 / file_count as f64, &format!("Compressing {}", file.display()));
            let relative = file.strip_prefix(&location).unwrap_or(file).to_string_lossy().replace('\\', "/");
            archive.start_file(relative, options)?;
            std::io::copy(&mut File::open(file)?, &mut archive)?;
        }
        archive.finish()?;
        (self.progress)(0.0, &format!("Published {} to {}", singer.name(), output_file.display()));
        Ok(())
    }
}

fn modify_config(location: &Path, modify: impl FnOnce(&mut VoicebankConfig)) -> Result<()> {
    let yaml_file = location.join("character.yaml");
    let mut config = if yaml_file.is_file() { VoicebankConfig::load(&yaml_file)? } else { None }.unwrap_or_default();
    modify(&mut config);
    config.save(&yaml_file)
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    out.extend(crate::text::list_files(dir, |_| true));
    for sub in crate::text::list_dirs(dir) {
        collect_files(&sub, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classic_singer::ClassicSinger;
    use crate::voicebank::Voicebank;

    #[test]
    fn ignored_files_are_left_out_and_singer_type_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let bank = dir.path().join("bank");
        std::fs::create_dir_all(bank.join("sub")).unwrap();
        std::fs::write(bank.join("character.txt"), "name=a").unwrap();
        std::fs::write(bank.join("a.wav"), "x").unwrap();
        std::fs::write(bank.join("sub").join("a_wav.llsm"), "x").unwrap();
        let singer = ClassicSinger::new(Voicebank::new(bank.join("character.txt"), dir.path()));
        let output = dir.path().join("out.zip");
        let progress = |_: f64, _: &str| {};

        VoicebankPublisher::new(&progress, Some("*.llsm\n#comment")).publish(singer.as_ref(), &output).unwrap();

        let archive = zip::ZipArchive::new(File::open(&output).unwrap()).unwrap();
        let mut names: Vec<&str> = archive.file_names().collect();
        names.sort();
        assert_eq!(names, vec!["a.wav", "character.txt", "character.yaml"]);
        let config = VoicebankConfig::load(&bank.join("character.yaml")).unwrap().unwrap();
        assert_eq!(config.singer_type.as_deref(), Some("utau"));
    }
}

//! `OtoWatcher`, `YamlWatcher` and `PresampWatcher`: file system watchers that call back on changes
//! to files matching a name filter, unless paused.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::text;

#[derive(Clone, Copy, Debug)]
pub enum NameFilter {
    Exact(&'static str),
    Extension(&'static str),
}

impl NameFilter {
    fn matches(self, name: &str) -> bool {
        match self {
            NameFilter::Exact(expected) => text::file_name_eq(name, expected),
            NameFilter::Extension(ext) => text::has_extension(name, ext),
        }
    }
}

pub struct FileWatcher {
    paused: Arc<AtomicBool>,
    _watcher: RecommendedWatcher,
}

impl FileWatcher {
    pub fn new(path: &Path, filter: NameFilter, recursive: bool, label: &'static str, on_change: impl Fn() + Send + Sync + 'static) -> Result<FileWatcher> {
        let paused = Arc::new(AtomicBool::new(false));
        let paused_flag = paused.clone();
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
            let event = match result {
                Ok(event) => event,
                Err(e) => {
                    log::error!("{label} watcher error {e}");
                    return;
                }
            };
            if !matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)) {
                return;
            }
            let Some(path) = event.paths.iter().find(|p| filter.matches(&text::file_name(p))) else {
                return;
            };
            if paused_flag.load(Ordering::Relaxed) {
                return;
            }
            log::info!("{label} file \"{}\" {:?}", path.display(), event.kind);
            on_change();
        })?;
        let mode = if recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
        watcher.watch(path, mode)?;
        Ok(FileWatcher { paused, _watcher: watcher })
    }

    /// Watches oto.ini files in a voicebank and its subfolders.
    pub fn oto(path: &Path, on_change: impl Fn() + Send + Sync + 'static) -> Result<FileWatcher> {
        Self::new(path, NameFilter::Exact("oto.ini"), true, "Oto", on_change)
    }

    /// Watches .yaml files in a folder and its subfolders.
    pub fn yaml(path: &Path, on_change: impl Fn() + Send + Sync + 'static) -> Result<FileWatcher> {
        Self::new(path, NameFilter::Extension("yaml"), true, "YAML", on_change)
    }

    /// Watches the presamp.ini at the root of a voicebank.
    pub fn presamp(path: &Path, on_change: impl Fn() + Send + Sync + 'static) -> Result<FileWatcher> {
        Self::new(path, NameFilter::Exact("presamp.ini"), false, "Presamp", on_change)
    }

    pub fn paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn oto_change_calls_back_and_other_files_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = parking_lot::Mutex::new(tx);
        let _watcher = FileWatcher::oto(dir.path(), move || {
            let _ = tx.lock().send(());
        })
        .unwrap();

        std::fs::write(dir.path().join("other.txt"), "x").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        std::fs::write(dir.path().join("oto.ini"), "a.wav=a,0,0,0,0,0").unwrap();

        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}

//! The resampler and wavtool registry (C# `Classic/ToolsManager.cs`), on top of the tool discovery
//! in `openutau_classic::tools_manager`.

use std::sync::Arc;

use once_cell::sync::Lazy;
use openutau_classic::tools_manager::{find_resamplers, find_wavtools, ToolKind};
use openutau_classic::voicebank_files::VoicebankFiles;
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;
use parking_lot::RwLock;

use super::exe_resampler::ExeResampler;
use super::exe_wavtool::{ExeWavtool, UnixWavtool};
use super::sharp_wavtool::{SharpWavtool, NAME_CONVERGENCE};
use super::worldline_resampler::WorldlineResampler;
use super::{Resampler, Wavtool, HIFISAMPLER_RESAMPLER, WORLDLINE_RESAMPLER};

#[derive(Default)]
struct Tools {
    resamplers: Vec<Arc<dyn Resampler>>,
    wavtools: Vec<Arc<dyn Wavtool>>,
}

pub struct ToolsManager {
    tools: RwLock<Tools>,
}

static INSTANCE: Lazy<ToolsManager> = Lazy::new(|| {
    let manager = ToolsManager { tools: RwLock::new(Tools::default()) };
    manager.initialize();
    manager
});

static VOICEBANK_FILES: Lazy<VoicebankFiles> = Lazy::new(|| VoicebankFiles::new(PathManager::inst().cache_path.clone()));

pub(crate) fn voicebank_files() -> &'static VoicebankFiles {
    &VOICEBANK_FILES
}

impl ToolsManager {
    pub fn inst() -> &'static ToolsManager {
        &INSTANCE
    }

    pub fn initialize(&self) {
        self.search_resamplers();
        self.search_wavtools();
    }

    pub fn search_resamplers(&self) {
        let mut resamplers: Vec<Arc<dyn Resampler>> = vec![Arc::new(WorldlineResampler::new())];
        let wine_path = preferences::get().wine_path.clone();
        // A file named like a built-in resampler would replace it, so it is skipped.
        let built_in = [WORLDLINE_RESAMPLER, HIFISAMPLER_RESAMPLER];
        for tool in find_resamplers(&PathManager::inst().resamplers_path(), &wine_path, &built_in) {
            resamplers.push(Arc::new(ExeResampler::new(&tool, &wine_path)));
        }
        let mut tools = self.tools.write();
        // Resamplers registered by other crates survive a rescan.
        let registered: Vec<_> = tools.resamplers.iter().filter(|r| r.name() == HIFISAMPLER_RESAMPLER).cloned().collect();
        resamplers.splice(1..1, registered);
        tools.resamplers = resamplers;
    }

    pub fn search_wavtools(&self) {
        let wine_path = preferences::get().wine_path.clone();
        let mut wavtools: Vec<Arc<dyn Wavtool>> = vec![Arc::new(SharpWavtool::new(true)), Arc::new(SharpWavtool::new(false))];
        for tool in find_wavtools(&PathManager::inst().wavtools_path(), &wine_path) {
            wavtools.push(match tool.kind {
                ToolKind::WindowsExecutable => Arc::new(ExeWavtool::new(&tool, &wine_path)),
                ToolKind::UnixExecutable => Arc::new(UnixWavtool::new(&tool)),
            });
        }
        self.tools.write().wavtools = wavtools;
    }

    /// The seam for resamplers implemented in other crates (hifisampler in openutau-ml).
    pub fn register_resampler(&self, resampler: Arc<dyn Resampler>) {
        let mut tools = self.tools.write();
        tools.resamplers.retain(|r| r.name() != resampler.name());
        let after_worldline = tools.resamplers.len().min(1);
        tools.resamplers.insert(after_worldline, resampler);
    }

    pub fn resamplers(&self) -> Vec<Arc<dyn Resampler>> {
        self.tools.read().resamplers.clone()
    }

    pub fn wavtools(&self) -> Vec<Arc<dyn Wavtool>> {
        self.tools.read().wavtools.clone()
    }

    /// Unknown names fall back to worldline.
    pub fn get_resampler(&self, name: Option<&str>) -> Arc<dyn Resampler> {
        let tools = self.tools.read();
        let find = |n: &str| tools.resamplers.iter().find(|r| r.name() == n).cloned();
        name.and_then(find).or_else(|| find(WORLDLINE_RESAMPLER)).expect("the worldline resampler is always registered")
    }

    /// Unknown names fall back to convergence.
    pub fn get_wavtool(&self, name: Option<&str>) -> Arc<dyn Wavtool> {
        let tools = self.tools.read();
        let find = |n: &str| tools.wavtools.iter().find(|w| w.name() == n).cloned();
        name.and_then(find).or_else(|| find(NAME_CONVERGENCE)).expect("convergence is always registered")
    }

    /// The built-in worldline resampler only works with the built-in wavtools.
    pub fn supported_resamplers(&self, wavtool: Option<&dyn Wavtool>) -> Vec<Arc<dyn Resampler>> {
        let internal = wavtool.is_some_and(|w| w.is_internal());
        self.resamplers().into_iter().filter(|r| internal || r.name() != WORLDLINE_RESAMPLER).collect()
    }
}

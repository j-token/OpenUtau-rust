//! Reuse of source region analyses. A song sings the same oto region at many pitches and
//! lengths, and the WORLD analysis of a region depends only on its samples, f0 and config, so
//! each distinct region is analyzed once. Keys hold the whole input and are compared in full,
//! so a hit always returns what the analysis would compute.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use crate::AnalysisConfig;

const CAPACITY_BYTES: usize = 256 << 20;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct AnalysisKey {
    fs: i32,
    hop_size: i32,
    fft_size: i32,
    samples: Vec<u32>,
    harmonic: Option<Vec<u32>>,
    f0: Vec<u64>,
}

impl AnalysisKey {
    pub(crate) fn new(config: &AnalysisConfig, samples: &[f32], harmonic: Option<&[f32]>, f0: &[f64]) -> Self {
        Self {
            fs: config.fs,
            hop_size: config.hop_size,
            fft_size: config.fft_size,
            samples: samples.iter().map(|s| s.to_bits()).collect(),
            harmonic: harmonic.map(|h| h.iter().map(|s| s.to_bits()).collect()),
            f0: f0.iter().map(|f| f.to_bits()).collect(),
        }
    }

    fn size_bytes(&self) -> usize {
        self.samples.len() * 4 + self.harmonic.as_ref().map_or(0, |h| h.len() * 4) + self.f0.len() * 8
    }
}

/// The spectral features of a region, rows of `fft_size / 2 + 1` per frame.
#[derive(Debug)]
pub(crate) struct RegionAnalysis {
    pub sp_env: Vec<f64>,
    pub ap: Vec<f64>,
    pub sp_env_harmonic: Option<Vec<f64>>,
    pub rd: Option<Vec<f64>>,
}

impl RegionAnalysis {
    fn size_bytes(&self) -> usize {
        let rows = self.sp_env.len() + self.ap.len() + self.sp_env_harmonic.as_ref().map_or(0, Vec::len);
        (rows + self.rd.as_ref().map_or(0, Vec::len)) * 8
    }
}

#[derive(Default)]
struct Cache {
    entries: HashMap<AnalysisKey, Arc<RegionAnalysis>>,
    insertion_order: VecDeque<AnalysisKey>,
    size_bytes: usize,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// The cached analysis of `key`, or `analyze()` stored under it. Two threads missing the same key
/// at once both analyze; the results are equal.
pub(crate) fn get_or_analyze(key: AnalysisKey, analyze: impl FnOnce() -> RegionAnalysis) -> Arc<RegionAnalysis> {
    if let Some(found) = CACHE.lock().unwrap().get_or_insert_with(Cache::default).entries.get(&key) {
        return found.clone();
    }
    let analysis = Arc::new(analyze());
    let entry_bytes = key.size_bytes() * 2 + analysis.size_bytes();
    if entry_bytes > CAPACITY_BYTES {
        return analysis;
    }
    let mut guard = CACHE.lock().unwrap();
    let cache = guard.get_or_insert_with(Cache::default);
    while cache.size_bytes + entry_bytes > CAPACITY_BYTES {
        let Some(oldest) = cache.insertion_order.pop_front() else {
            break;
        };
        if let Some(evicted) = cache.entries.remove(&oldest) {
            cache.size_bytes -= oldest.size_bytes() * 2 + evicted.size_bytes();
        }
    }
    if !cache.entries.contains_key(&key) {
        cache.size_bytes += entry_bytes;
        cache.insertion_order.push_back(key.clone());
        cache.entries.insert(key, analysis.clone());
    }
    analysis
}

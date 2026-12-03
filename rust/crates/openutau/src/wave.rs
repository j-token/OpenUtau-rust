//! Loads the audio of wave parts so the parts canvas can size and draw them.
//!
//! As `UWavePart.Load` does, only what sizes the part is read here; the 44.1 kHz samples and
//! their peaks are built on a worker thread, and [`apply_loaded_audio`] hands them to the parts
//! on the UI thread. Until then a part draws without a waveform and plays silent.

use std::path::Path;
use std::sync::{Arc, Mutex};

use openutau_audio::format::{get_stereo_samples, open_file, read_info};
use openutau_core::format::wave_peaks::WavePeaks;
use openutau_core::ustx::{UPart, UProject, UWavePart};
use openutau_core::util::TimeAxis;

/// `GetStereoSamples` resamples every file to this rate.
const LOADED_SAMPLE_RATE: i32 = 44100;
/// The length `UWavePart.Load` gives a part whose file cannot be opened.
const MISSING_FILE_DURATION_MS: f64 = 10000.0;

struct LoadedAudio {
    file_duration_ms: f64,
    channels: usize,
    samples: Arc<Vec<f32>>,
    peaks: Arc<WavePeaks>,
}

/// Files a worker is decoding, and the results no part has taken yet, both by file path.
struct Loads {
    pending: Vec<String>,
    finished: Vec<(String, anyhow::Result<LoadedAudio>)>,
}

static LOADS: Mutex<Loads> = Mutex::new(Loads { pending: Vec::new(), finished: Vec::new() });

pub fn load_wave_parts(project: &mut UProject) {
    let time_axis = project.time_axis.clone();
    for wave in project.parts.iter_mut().filter_map(UPart::as_wave_mut) {
        if let Err(e) = load_wave_part(wave, &time_axis) {
            log::warn!("Failed to load {}: {e}", wave.file_path);
        }
    }
}

/// `UWavePart.Load`: any format `Wave.OpenFile` reads. A part whose file cannot be opened is
/// marked missing and keeps a 10 s length, so it still shows; the error is only for the log.
///
/// A part that already knows its length from the project file skips even the header read.
pub fn load_wave_part(wave: &mut UWavePart, time_axis: &TimeAxis) -> anyhow::Result<()> {
    if wave.file_duration_ms > 0.0 && Path::new(&wave.file_path).is_file() {
        wave.missing = false;
        wave.update_duration(time_axis);
        start_loading(wave.file_path.clone());
        return Ok(());
    }
    let info = match read_info(Path::new(&wave.file_path)) {
        Ok(info) => info,
        Err(e) => {
            mark_missing(wave, time_axis);
            return Err(e);
        }
    };
    wave.file_duration_ms = info.total_time_ms;
    wave.channels = info.channels as i32;
    wave.missing = false;
    wave.update_duration(time_axis);
    start_loading(wave.file_path.clone());
    Ok(())
}

fn mark_missing(wave: &mut UWavePart, time_axis: &TimeAxis) {
    wave.missing = true;
    if wave.file_duration_ms == 0.0 {
        wave.file_duration_ms = MISSING_FILE_DURATION_MS;
    }
    wave.update_duration(time_axis);
}

fn start_loading(path: String) {
    {
        let mut loads = LOADS.lock().unwrap();
        if loads.pending.contains(&path) {
            return;
        }
        loads.pending.push(path.clone());
    }
    let spawned = std::thread::Builder::new().name("wave-load".into()).spawn({
        let path = path.clone();
        move || {
            let result = decode(&path);
            LOADS.lock().unwrap().finished.push((path, result));
        }
    });
    if let Err(e) = spawned {
        let mut loads = LOADS.lock().unwrap();
        loads.pending.retain(|p| *p != path);
        loads.finished.push((path, Err(e.into())));
    }
}

fn decode(path: &str) -> anyhow::Result<LoadedAudio> {
    let started = std::time::Instant::now();
    let file = open_file(Path::new(path))?;
    let samples = Arc::new(get_stereo_samples(&file)?);
    log::info!("Loaded {path} {:?}", started.elapsed());
    let started = std::time::Instant::now();
    let peaks = Arc::new(WavePeaks::new(samples.clone(), file.channels(), LOADED_SAMPLE_RATE));
    log::info!("Built peaks {path} {:?}", started.elapsed());
    Ok(LoadedAudio { file_duration_ms: file.total_time_ms(), channels: file.channels(), samples, peaks })
}

/// Gives finished audio to every part of its file still without samples, and starts loading
/// for such parts nothing is loading, like those an undo brings back from before their audio
/// arrived. Returns whether a part changed.
pub fn apply_loaded_audio(project: &mut UProject) -> bool {
    let finished = {
        let mut loads = LOADS.lock().unwrap();
        let finished = std::mem::take(&mut loads.finished);
        loads.pending.retain(|path| !finished.iter().any(|(done, _)| done == path));
        finished
    };
    let time_axis = project.time_axis.clone();
    let mut changed = false;
    for (path, result) in &finished {
        let waiting = project.parts.iter_mut().filter_map(UPart::as_wave_mut).filter(|w| w.file_path == *path && w.samples.is_none());
        for wave in waiting {
            match result {
                Ok(audio) => {
                    wave.file_duration_ms = audio.file_duration_ms;
                    wave.channels = audio.channels as i32;
                    wave.missing = false;
                    wave.sample_rate = LOADED_SAMPLE_RATE;
                    wave.samples = Some(audio.samples.clone());
                    wave.peaks = Some(audio.peaks.clone());
                    wave.update_duration(&time_axis);
                }
                Err(e) => {
                    log::error!("Failed to load wave part {path}: {e:#}");
                    mark_missing(wave, &time_axis);
                }
            }
            changed = true;
        }
    }
    let unloaded: Vec<String> = project
        .parts
        .iter()
        .filter_map(UPart::as_wave)
        .filter(|w| w.samples.is_none() && !w.missing)
        .map(|w| w.file_path.clone())
        .collect();
    if !unloaded.is_empty() {
        let pending = LOADS.lock().unwrap().pending.clone();
        for path in unloaded.into_iter().filter(|p| !pending.contains(p)) {
            start_loading(path);
        }
    }
    changed
}

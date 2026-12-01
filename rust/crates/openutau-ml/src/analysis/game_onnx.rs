//! GAME on ONNX Runtime (C# `Analysis/GameOnnxBackend.cs`): encoder, segmenter (a D3PM loop),
//! bd2dur and estimator, in process.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use once_cell::sync::OnceCell;

use ort::session::RunOptions;
use ort::value::{DynValue, PrimitiveTensorElementType};

use crate::onnx::{self, OnnxRunnerChoice, SharedSession};
use crate::package::{self, GAME_PACKAGE_ID};

use super::game::{GameBackend, GameConfig, GameOptions};
use super::midi_extractor::Cancelled;
use super::transcribed_note::TranscribedNote;

const MODEL_FILES: [&str; 4] = ["encoder.onnx", "segmenter.onnx", "estimator.onnx", "bd2dur.onnx"];

struct Sessions {
    encoder: SharedSession,
    segmenter: SharedSession,
    estimator: SharedSession,
    bd2dur: SharedSession,
}

/// A tensor kept between runs, since a run takes its inputs by value.
struct Shaped<T> {
    shape: Vec<usize>,
    data: Vec<T>,
}

impl<T: PrimitiveTensorElementType + std::fmt::Debug + Clone + 'static> Shaped<T> {
    fn of(value: &DynValue) -> anyhow::Result<Self> {
        let (shape, data) = onnx::extract_shaped(value)?;
        Ok(Self { shape, data })
    }

    fn value(&self) -> anyhow::Result<DynValue> {
        onnx::tensor(&self.shape, self.data.clone())
    }
}

pub struct GameOnnxBackend {
    config: GameConfig,
    location: PathBuf,
    sessions: OnceCell<Sessions>,
    run_options: OnceCell<RunOptions>,
    stopping: AtomicBool,
}

impl GameOnnxBackend {
    pub fn new(config: GameConfig, location: PathBuf) -> Self {
        Self { config, location, sessions: OnceCell::new(), run_options: OnceCell::new(), stopping: AtomicBool::new(false) }
    }

    /// Whether config.json and the four models are installed, without loading them.
    pub fn is_installed(location: Option<&Path>) -> bool {
        let Some(location) = location.map(Path::to_path_buf).or_else(|| package::installed_path(GAME_PACKAGE_ID)) else {
            return false;
        };
        location.join("config.json").is_file() && MODEL_FILES.iter().all(|f| location.join(f).is_file())
    }

    fn create_session(&self, model_file: &str) -> anyhow::Result<SharedSession> {
        let model_path = self.location.join(model_file);
        log::info!("GAME(ONNX): Loading model {} (exists={})", model_path.display(), model_path.is_file());
        Ok(SharedSession::new(onnx::session_from_file(&model_path, OnnxRunnerChoice::Default)?))
    }

    fn run_options(&self) -> anyhow::Result<&RunOptions> {
        self.run_options.get_or_try_init(|| Ok(RunOptions::new()?))
    }

    fn sessions(&self) -> anyhow::Result<&Sessions> {
        let sessions = self.sessions.get_or_try_init(|| {
            Ok::<_, anyhow::Error>(Sessions {
                encoder: self.create_session("encoder.onnx")?,
                segmenter: self.create_session("segmenter.onnx")?,
                estimator: self.create_session("estimator.onnx")?,
                bd2dur: self.create_session("bd2dur.onnx")?,
            })
        })?;
        if self.stopping.load(Ordering::SeqCst) {
            self.run_options()?.terminate()?;
            return Err(Cancelled.into());
        }
        Ok(sessions)
    }

    fn run_pipeline(&self, batch: &[&[f32]], options: &GameOptions) -> anyhow::Result<Vec<Vec<TranscribedNote>>> {
        let sessions = self.sessions()?;
        let run_options = self.run_options()?;
        let batch_size = batch.len();
        let max_len = batch.iter().map(|s| s.len()).max().unwrap_or(0);
        let mut waveform = vec![0.0f32; batch_size * max_len];
        for (b, samples) in batch.iter().enumerate() {
            waveform[b * max_len..b * max_len + samples.len()].copy_from_slice(samples);
        }
        let duration: Vec<f32> = batch.iter().map(|s| s.len() as f32 / self.config.sample_rate as f32).collect();

        let (x_seg, x_est, mask_t) = sessions.encoder.run(|session| {
            let outputs = session.run_with_options(
                vec![("waveform", onnx::tensor(&[batch_size, max_len], waveform)?), ("duration", onnx::tensor(&[batch_size], duration)?)],
                run_options,
            )?;
            Ok((
                Shaped::<f32>::of(onnx::output(&outputs, "x_seg")?)?,
                Shaped::<f32>::of(onnx::output(&outputs, "x_est")?)?,
                Shaped::<bool>::of(onnx::output(&outputs, "maskT")?)?,
            ))
        })?;

        let frames = x_seg.shape.get(1).copied().unwrap_or(0);
        let known_boundaries = Shaped { shape: vec![batch_size, frames], data: vec![false; batch_size * frames] };
        let mut boundaries = Shaped { shape: vec![batch_size, frames], data: vec![false; batch_size * frames] };
        let language = self.config.languages.as_ref().map(|_| Shaped {
            shape: vec![batch_size],
            data: vec![self.config.language_id(options.language_code.as_deref()) as i64; batch_size],
        });
        let run_segmenter = |previous: Option<&Shaped<bool>>, t: Option<f32>| -> anyhow::Result<Shaped<bool>> {
            sessions.segmenter.run(|session| {
                let mut inputs: Vec<(&str, DynValue)> = vec![("x_seg", x_seg.value()?)];
                if let Some(language) = &language {
                    inputs.push(("language", language.value()?));
                }
                inputs.push(("known_boundaries", known_boundaries.value()?));
                if let Some(previous) = previous {
                    inputs.push(("prev_boundaries", previous.value()?));
                }
                if let Some(t) = t {
                    inputs.push(("t", onnx::tensor(&[batch_size], vec![t; batch_size])?));
                }
                inputs.push(("maskT", mask_t.value()?));
                inputs.push(("threshold", onnx::scalar_tensor(options.boundary_threshold)?));
                inputs.push(("radius", onnx::scalar_tensor(options.boundary_radius as i64)?));
                let outputs = session.run_with_options(inputs, run_options)?;
                Shaped::of(onnx::output(&outputs, "boundaries")?)
            })
        };
        if self.config.is_loop {
            let step = 1.0 / options.sampling_steps as f32;
            for i in 0..options.sampling_steps {
                boundaries = run_segmenter(Some(&boundaries), Some(i as f32 * step))?;
            }
        } else {
            boundaries = run_segmenter(None, None)?;
        }

        let (durations, mask_n) = sessions.bd2dur.run(|session| {
            let outputs = session.run_with_options(vec![("boundaries", boundaries.value()?), ("maskT", mask_t.value()?)], run_options)?;
            Ok((Shaped::<f32>::of(onnx::output(&outputs, "durations")?)?, Shaped::<bool>::of(onnx::output(&outputs, "maskN")?)?))
        })?;
        let notes_per_item = mask_n.shape.get(1).copied().unwrap_or(0);

        let (presence, scores) = sessions.estimator.run(|session| {
            let outputs = session.run_with_options(
                vec![
                    ("x_est", x_est.value()?),
                    ("boundaries", boundaries.value()?),
                    ("maskT", mask_t.value()?),
                    ("maskN", mask_n.value()?),
                    ("threshold", onnx::scalar_tensor(options.score_threshold)?),
                ],
                run_options,
            )?;
            Ok((onnx::extract::<bool>(onnx::output(&outputs, "presence")?)?, onnx::extract::<f32>(onnx::output(&outputs, "scores")?)?))
        })?;

        Ok((0..batch_size)
            .map(|b| {
                (0..notes_per_item)
                    .map(|i| b * notes_per_item + i)
                    .take_while(|&at| mask_n.data[at])
                    .map(|at| TranscribedNote::new(durations.data[at], scores[at], presence[at]))
                    .collect()
            })
            .collect())
    }

    fn cancelled_if_stopping(&self, result: anyhow::Result<Vec<Vec<TranscribedNote>>>) -> anyhow::Result<Vec<Vec<TranscribedNote>>> {
        match result {
            Err(e) if self.stopping.load(Ordering::SeqCst) && !e.is::<Cancelled>() => Err(Cancelled.into()),
            other => other,
        }
    }
}

impl GameBackend for GameOnnxBackend {
    fn name(&self) -> &'static str {
        "ONNX"
    }

    fn config(&self) -> &GameConfig {
        &self.config
    }

    fn ensure_loaded(&self) -> anyhow::Result<()> {
        self.sessions().map(|_| ())
    }

    fn run_inference(&self, samples: &[f32], options: &GameOptions) -> anyhow::Result<Vec<TranscribedNote>> {
        let mut notes = self.cancelled_if_stopping(self.run_pipeline(&[samples], options))?;
        Ok(notes.swap_remove(0))
    }

    fn run_inference_batch(&self, batch: &[&[f32]], options: &GameOptions) -> anyhow::Result<Vec<Vec<TranscribedNote>>> {
        self.cancelled_if_stopping(self.run_pipeline(batch, options))
    }

    fn supports_batch(&self) -> bool {
        true
    }

    fn interrupt(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        if let Some(run_options) = self.run_options.get() {
            if let Err(e) = run_options.terminate() {
                log::warn!("Failed to interrupt GAME: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_missing_a_model_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), "{}").unwrap();
        for file in &MODEL_FILES[..3] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }

        assert!(!GameOnnxBackend::is_installed(Some(dir.path())));

        std::fs::write(dir.path().join(MODEL_FILES[3]), "").unwrap();
        assert!(GameOnnxBackend::is_installed(Some(dir.path())));
    }
}

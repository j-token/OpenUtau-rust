//! GAME through the native GAME-ggml CLI in long-lived `serve` mode (C#
//! `Analysis/GameGgmlBackend.cs`). Requests are a 36-byte little-endian header plus the float32
//! waveform on stdin; each answer is one JSON line on stdout. The subprocess announces
//! `{"type":"ready"}` once its weights are loaded, and exits on the quit magic.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use parking_lot::Mutex;
use serde_json::Value;

use openutau_core::util::path_manager::PathManager;

use crate::package::{self, GAME_PACKAGE_ID};

use super::game::{GameBackend, GameConfig, GameOptions};
use super::midi_extractor::Cancelled;
use super::transcribed_note::TranscribedNote;

/// One package holds both the CLI and the GGUF weights.
const GGML_PACKAGE_ID: &str = "game-ggml-medium";

// Must match serv_proto::MAGIC_INFERENCE / MAGIC_QUIT in GAME-ggml's src/cli/main.cpp.
const MAGIC_INFERENCE: u32 = 0x53455256;
const MAGIC_QUIT: u32 = 0x54495155;

struct ServeProcess {
    child: Child,
    stdout: BufReader<ChildStdout>,
}

pub struct GameGgmlBackend {
    config: GameConfig,
    cli_path: PathBuf,
    gguf_path: PathBuf,
    process: Mutex<Option<ServeProcess>>,
    /// Apart from the process so that an interrupt can send the quit magic during a read.
    stdin: Mutex<Option<ChildStdin>>,
    stopping: AtomicBool,
}

impl GameGgmlBackend {
    pub fn resolve_cli_path() -> Option<PathBuf> {
        let exe_name = if cfg!(windows) { "game_ggml_cli.exe" } else { "game_ggml_cli" };
        let exe = PathManager::inst().dependency_path().join(GGML_PACKAGE_ID).join(exe_name);
        exe.is_file().then_some(exe)
    }

    /// The largest .gguf in `location`, else in the game-ggml-medium package, else in the game
    /// package (where older installs put it).
    pub fn resolve_gguf_path(location: Option<&Path>) -> Option<PathBuf> {
        if let Some(location) = location {
            return find_largest_gguf(location);
        }
        find_largest_gguf(&PathManager::inst().dependency_path().join(GGML_PACKAGE_ID))
            .or_else(|| find_largest_gguf(&package::installed_path(GAME_PACKAGE_ID)?))
    }

    pub fn is_installed(location: Option<&Path>) -> bool {
        let gguf = Self::resolve_gguf_path(location);
        Self::resolve_cli_path().is_some() && gguf.is_some_and(|g| g.with_file_name("config.json").is_file())
    }

    /// config.json next to the GGUF weights.
    pub fn load_config(location: Option<&Path>) -> anyhow::Result<GameConfig> {
        let gguf = Self::resolve_gguf_path(location).ok_or_else(|| anyhow!("GAME GGML backend is missing .gguf weights."))?;
        let config_path = gguf.with_file_name("config.json");
        if !config_path.is_file() {
            bail!("GAME GGML backend is missing config.json at {}", config_path.display());
        }
        GameConfig::load(&config_path)
    }

    /// A backend that starts its subprocess on first use; fails when not installed.
    pub fn create() -> anyhow::Result<Self> {
        let (Some(cli_path), Some(gguf_path)) = (Self::resolve_cli_path(), Self::resolve_gguf_path(None)) else {
            bail!("GAME GGML backend is not installed: missing CLI binary or .gguf weights.");
        };
        Ok(Self {
            config: Self::load_config(None)?,
            cli_path,
            gguf_path,
            process: Mutex::new(None),
            stdin: Mutex::new(None),
            stopping: AtomicBool::new(false),
        })
    }

    fn start(&self, process: &mut Option<ServeProcess>) -> anyhow::Result<()> {
        if let Some(running) = process.as_mut() {
            if matches!(running.child.try_wait(), Ok(None)) {
                return Ok(());
            }
        }
        log::info!("GAME(GGML): launching serve subprocess cli={} gguf={}", self.cli_path.display(), self.gguf_path.display());
        ensure_executable(&self.cli_path);
        let mut command = Command::new(&self.cli_path);
        command.arg("serve").arg(&self.gguf_path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|e| anyhow!("Failed to start game_ggml_cli: {e}"))?;
        let stderr = child.stderr.take();
        // Drained so a full stderr pipe cannot block the subprocess.
        std::thread::spawn(move || {
            for line in BufReader::new(stderr?).lines() {
                log::info!("GAME(GGML)[stderr] {}", line.ok()?);
            }
            Some(())
        });
        *self.stdin.lock() = child.stdin.take();
        let mut stdout = BufReader::new(child.stdout.take().ok_or_else(|| anyhow!("No stdout from game_ggml_cli."))?);
        let first = read_json_line(&mut stdout);
        *process = Some(ServeProcess { child, stdout });
        match first {
            Some(line) if message_type(&line).as_deref() != Some("error") => Ok(()),
            Some(line) => bail!("GAME GGML backend failed to initialize: {}", error_message(&line).unwrap_or(line)),
            None => bail!("GAME GGML backend failed to initialize: subprocess closed stdout before ready"),
        }
    }

    fn send_quit(&self) {
        if let Some(stdin) = self.stdin.lock().as_mut() {
            // The pipe may already be broken.
            let _ = stdin.write_all(&MAGIC_QUIT.to_le_bytes()).and_then(|()| stdin.flush());
        }
    }

    fn wait_or_kill(child: &mut Child, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl GameBackend for GameGgmlBackend {
    fn name(&self) -> &'static str {
        "GGML"
    }

    fn config(&self) -> &GameConfig {
        &self.config
    }

    fn ensure_loaded(&self) -> anyhow::Result<()> {
        self.start(&mut self.process.lock())
    }

    fn run_inference(&self, samples: &[f32], options: &GameOptions) -> anyhow::Result<Vec<TranscribedNote>> {
        let mut process = self.process.lock();
        self.start(&mut process)?;
        let Some(running) = process.as_mut() else {
            return Err(Cancelled.into());
        };
        if self.stopping.load(Ordering::SeqCst) || !matches!(running.child.try_wait(), Ok(None)) {
            return Err(Cancelled.into());
        }

        let request = request_bytes(samples, options, self.config.language_id(options.language_code.as_deref()));
        {
            let mut stdin = self.stdin.lock();
            let stdin = stdin.as_mut().ok_or(Cancelled)?;
            stdin.write_all(&request)?;
            stdin.flush()?;
        }

        let Some(line) = read_json_line(&mut running.stdout) else {
            return Err(anyhow::Error::new(Cancelled).context("GGML subprocess closed stdout during inference."));
        };
        match message_type(&line).as_deref() {
            Some("notes") => Ok(parse_notes(&line)),
            Some("error") => bail!("GGML inference error: {}", error_message(&line).unwrap_or_default()),
            _ => bail!("Unexpected GGML response: {line}"),
        }
    }

    fn interrupt(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.send_quit();
        // The quit magic ends the read the inference is blocked in, which frees the process.
        if let Some(mut process) = self.process.try_lock_for(Duration::from_secs(3)) {
            if let Some(running) = process.as_mut() {
                Self::wait_or_kill(&mut running.child, Duration::from_secs(3));
            }
        }
    }
}

impl Drop for GameGgmlBackend {
    fn drop(&mut self) {
        self.send_quit();
        if let Some(mut running) = self.process.get_mut().take() {
            Self::wait_or_kill(&mut running.child, Duration::from_secs(2));
        }
    }
}

fn find_largest_gguf(directory: &Path) -> Option<PathBuf> {
    std::fs::read_dir(directory)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("gguf")))
        .filter_map(|p| Some((p.metadata().ok()?.len(), p)))
        .max_by_key(|(len, _)| *len)
        .map(|(_, p)| p)
}

fn request_bytes(samples: &[f32], options: &GameOptions, language_id: i32) -> Vec<u8> {
    let mut request = Vec::with_capacity(36 + samples.len() * 4);
    request.extend_from_slice(&MAGIC_INFERENCE.to_le_bytes());
    request.extend_from_slice(&language_id.to_le_bytes());
    request.extend_from_slice(&options.seed.to_le_bytes());
    request.extend_from_slice(&options.sampling_steps.to_le_bytes());
    request.extend_from_slice(&options.boundary_threshold.to_le_bytes());
    request.extend_from_slice(&options.boundary_radius.to_le_bytes());
    request.extend_from_slice(&options.score_threshold.to_le_bytes());
    request.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    for sample in samples {
        request.extend_from_slice(&sample.to_le_bytes());
    }
    request
}

/// One JSON object per line; `None` at the end of the stream.
fn read_json_line(stdout: &mut impl BufRead) -> Option<String> {
    let mut line = String::new();
    stdout.read_line(&mut line).ok()?;
    let line = line.trim_end_matches(['\r', '\n']);
    (!line.is_empty()).then(|| line.to_string())
}

fn message_type(json: &str) -> Option<String> {
    serde_json::from_str::<Value>(json).ok()?.get("type")?.as_str().map(str::to_string)
}

fn error_message(json: &str) -> Option<String> {
    serde_json::from_str::<Value>(json).ok()?.get("message")?.as_str().map(str::to_string)
}

/// Each note carries its own duration ("d"); the notes of a chunk are contiguous, so the absolute
/// offsets the CLI also writes are not needed.
fn parse_notes(json: &str) -> Vec<TranscribedNote> {
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let Some(notes) = root.get("notes").and_then(Value::as_array) else {
        return Vec::new();
    };
    notes
        .iter()
        .map(|n| {
            let duration = n.get("d").and_then(Value::as_f64).unwrap_or(0.0).max(0.0) as f32;
            let pitch = n.get("p").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let voiced = n.get("v").and_then(Value::as_i64).is_some_and(|v| v != 0);
            TranscribedNote::new(duration, pitch, voiced)
        })
        .collect()
}

fn ensure_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)) {
            log::warn!("GAME(GGML): failed to set executable permission on {}: {e}", path.display());
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_gguf_in_an_explicit_location_wins() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("small.gguf"), [0u8; 1]).unwrap();
        std::fs::write(dir.path().join("medium.gguf"), [0u8; 2]).unwrap();

        assert_eq!(GameGgmlBackend::resolve_gguf_path(Some(dir.path())), Some(dir.path().join("medium.gguf")));
    }

    #[test]
    fn config_is_read_next_to_the_gguf_without_the_onnx_package() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("model.gguf"), [0u8; 1]).unwrap();
        std::fs::write(dir.path().join("config.json"), r#"{"samplerate":32000,"timestep":0.02,"languages":{"zh":1}}"#).unwrap();

        let config = GameGgmlBackend::load_config(Some(dir.path())).unwrap();

        assert_eq!(config.sample_rate, 32000);
        assert_eq!(config.timestep, 0.02);
        assert_eq!(config.languages.unwrap()["zh"], 1);
    }

    #[test]
    fn a_gguf_without_config_json_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("model.gguf"), [0u8; 1]).unwrap();

        let error = GameGgmlBackend::load_config(Some(dir.path())).unwrap_err();

        assert!(error.to_string().contains("config.json"));
    }

    #[test]
    fn the_request_header_is_36_bytes_before_the_waveform() {
        let options = GameOptions { seed: 7, ..Default::default() };

        let request = request_bytes(&[0.5, -1.0], &options, 3);

        assert_eq!(request.len(), 44);
        assert_eq!(&request[0..4], b"VRES");
        assert_eq!(&request[4..8], &3i32.to_le_bytes());
        assert_eq!(&request[8..16], &7u64.to_le_bytes());
        assert_eq!(&request[16..20], &8i32.to_le_bytes());
        assert_eq!(&request[32..36], &2u32.to_le_bytes());
        assert_eq!(&request[36..40], &0.5f32.to_le_bytes());
    }

    #[test]
    fn notes_take_their_durations_and_clamp_negative_ones() {
        let notes = parse_notes(r#"{"type":"notes","count":2,"notes":[{"o":0,"d":0.5,"p":60.2,"v":1},{"d":-0.1,"p":0,"v":0}]}"#);

        assert_eq!(notes, vec![TranscribedNote::new(0.5, 60.2, true), TranscribedNote::new(0.0, 0.0, false)]);
    }
}

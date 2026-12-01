use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

/// After the host fails to start, calls fail fast for this long instead of respawning every time.
const RESPAWN_BACKOFF: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum CallError {
    /// The host is missing, died or did not answer in time. It has been stopped and restarts on the next call.
    Host(String),
    /// The host answered with an error, e.g. the plugin threw.
    Plugin(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Host(message) => write!(f, "plugin host: {message}"),
            CallError::Plugin(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for CallError {}

#[derive(Clone, Debug)]
pub struct LaunchSpec {
    pub dotnet: PathBuf,
    pub host_dll: PathBuf,
    pub plugins_dir: PathBuf,
    pub data_dir: PathBuf,
    pub include_host_builtins: bool,
}

struct HostProcess {
    child: Child,
    stdin: ChildStdin,
    responses: Receiver<String>,
    next_request_id: u64,
}

impl HostProcess {
    fn spawn(spec: &LaunchSpec) -> std::io::Result<HostProcess> {
        let mut command = Command::new(&spec.dotnet);
        command
            .arg(&spec.host_dll)
            .arg("--plugins")
            .arg(&spec.plugins_dir)
            .arg("--data")
            .arg(&spec.data_dir)
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if spec.include_host_builtins {
            command.arg("--include-builtins");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let (sender, responses) = mpsc::channel();
        std::thread::Builder::new().name("plugin-host-stdout".into()).spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        })?;
        std::thread::Builder::new().name("plugin-host-stderr".into()).spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                log::info!("[plugin host] {line}");
            }
        })?;
        log::info!("Started plugin host {} (pid {})", spec.host_dll.display(), child.id());
        Ok(HostProcess { child, stdin, responses, next_request_id: 1 })
    }

    fn call(&mut self, method: &str, params: &Value, timeout: Duration) -> Result<Value, CallError> {
        let id = self.next_request_id;
        self.next_request_id += 1;
        let request = serde_json::json!({ "id": id, "method": method, "params": params });
        let mut line = serde_json::to_string(&request).map_err(|e| CallError::Host(e.to_string()))?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| CallError::Host(format!("cannot write to host: {e}")))?;

        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let line = match self.responses.recv_timeout(remaining) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => {
                    return Err(CallError::Host(format!("'{method}' timed out after {}s", timeout.as_secs())))
                }
                Err(RecvTimeoutError::Disconnected) => return Err(CallError::Host("host exited".into())),
            };
            let Ok(response) = serde_json::from_str::<Value>(&line) else {
                log::warn!("[plugin host] unexpected output: {line}");
                continue;
            };
            if response.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if response.get("ok").and_then(Value::as_bool) == Some(true) {
                return Ok(response.get("result").cloned().unwrap_or(Value::Null));
            }
            let message = response.get("error").and_then(Value::as_str).unwrap_or("unknown error");
            return Err(CallError::Plugin(message.to_string()));
        }
    }

    fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for HostProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct HostState {
    process: Option<HostProcess>,
    /// Increases with every start, so phonemizers can tell their host-side instance is gone.
    generation: u64,
    last_spawn_failure: Option<Instant>,
}

/// One host process shared by all plugin phonemizers. Calls are serialized: the host is single-threaded.
pub struct Bridge {
    spec: LaunchSpec,
    state: Mutex<HostState>,
}

impl Bridge {
    pub fn new(spec: LaunchSpec) -> Self {
        Bridge { spec, state: Mutex::new(HostState { process: None, generation: 0, last_spawn_failure: None }) }
    }

    /// Runs `f` with exclusive use of a running host, starting or restarting it as needed.
    pub fn session<R>(&self, f: impl FnOnce(&mut Session) -> R) -> R {
        let mut state = self.state.lock();
        let mut session = Session { spec: &self.spec, state: &mut state };
        f(&mut session)
    }

    /// Like `session` but never starts the host; returns None when it is not running.
    pub fn session_if_running<R>(&self, f: impl FnOnce(&mut Session) -> R) -> Option<R> {
        let mut state = self.state.lock();
        if !state.process.as_mut().is_some_and(HostProcess::is_running) {
            return None;
        }
        let mut session = Session { spec: &self.spec, state: &mut state };
        Some(f(&mut session))
    }
}

pub struct Session<'a> {
    spec: &'a LaunchSpec,
    state: &'a mut HostState,
}

impl Session<'_> {
    /// Starts the host if needed and returns its generation.
    pub fn ensure_running(&mut self) -> Result<u64, CallError> {
        if self.state.process.as_mut().is_some_and(HostProcess::is_running) {
            return Ok(self.state.generation);
        }
        self.state.process = None;
        if self.state.last_spawn_failure.is_some_and(|t| t.elapsed() < RESPAWN_BACKOFF) {
            return Err(CallError::Host("host is not running".into()));
        }
        match HostProcess::spawn(self.spec) {
            Ok(process) => {
                self.state.process = Some(process);
                self.state.generation += 1;
                self.state.last_spawn_failure = None;
                Ok(self.state.generation)
            }
            Err(e) => {
                self.state.last_spawn_failure = Some(Instant::now());
                Err(CallError::Host(format!("cannot start {}: {e}", self.spec.dotnet.display())))
            }
        }
    }

    pub fn call<P: Serialize, R: DeserializeOwned>(
        &mut self,
        method: &str,
        params: &P,
        timeout: Duration,
    ) -> Result<R, CallError> {
        let params = serde_json::to_value(params).map_err(|e| CallError::Host(e.to_string()))?;
        self.ensure_running()?;
        let process = self.state.process.as_mut().expect("host started above");
        let result = process.call(method, &params, timeout);
        if let Err(CallError::Host(message)) = &result {
            log::warn!("Plugin host failed during '{method}': {message}. Restarting it on the next call.");
            self.state.process = None;
        }
        let value = result?;
        serde_json::from_value(value).map_err(|e| CallError::Host(format!("bad '{method}' response: {e}")))
    }
}

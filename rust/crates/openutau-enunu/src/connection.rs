//! `EnunuConnection`: the ENUNU server's commands. It holds only what belongs to the server (port
//! and features); everything about a phrase is passed in, so one instance serves all tracks and
//! threads.

use std::collections::HashMap;

use anyhow::bail;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::client::EnunuClient;

/// Command names, as the server expects them.
pub mod command {
    pub const VER_CHECK: &str = "ver_check";
    pub const TIMING: &str = "timing";
    pub const ACOUSTIC: &str = "acoustic";
    pub const PITCH: &str = "pitch";
    pub const ACOUSTIC_F0: &str = "acoustic_f0";
    pub const SYNTHE: &str = "synthe";
    pub const CONFIG: &str = "config";
}

/// request[4]: how long the server keeps the voicebank's models loaded after the last use.
const ENGINE_LIFETIME_SEC: &str = "600";
/// request[5]: style shift in semitones. Required by ENUNUServer 2 and ignored by older servers.
/// Always 0: style shifts are sent per note as S flags in the UST.
const STYLE_SHIFT: i32 = 0;
const REQUEST_TIMEOUT_SEC: u64 = 300;
const VER_CHECK_TIMEOUT_SEC: u64 = 1;
const DETECT_PORT: &str = "15556";
const FALLBACK_PORT: &str = "15555";

pub trait EnunuResponse {
    fn error(&self) -> Option<&str>;
}

macro_rules! response {
    ($name:ident, $result:ty) => {
        #[derive(Clone, Debug, Default, Deserialize)]
        #[serde(default)]
        pub struct $name {
            pub error: Option<String>,
            pub result: $result,
        }

        impl EnunuResponse for $name {
            fn error(&self) -> Option<&str> {
                self.error.as_deref()
            }
        }
    };
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct EnunuDiffusionSetting {
    pub method: Option<String>,
    pub steps: i32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct EnunuServerFeatures {
    pub commands: Option<Vec<String>>,
    pub style_shift: bool,
    pub pitch_n_frames: bool,
    pub diffusion: Option<HashMap<String, EnunuDiffusionSetting>>,
}

impl EnunuServerFeatures {
    pub fn has(&self, command: &str) -> bool {
        self.commands.as_ref().is_some_and(|commands| commands.iter().any(|c| c == command))
    }

    pub fn supports_pitch(&self) -> bool {
        self.has(command::PITCH) && self.has(command::ACOUSTIC_F0)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct VersionResult {
    pub name: Option<String>,
    pub version: Option<String>,
    pub author: Option<String>,
    /// Added by ENUNUServer 2. `None` on older servers.
    pub features: Option<EnunuServerFeatures>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TimingResult {
    pub path_full_timing: Option<String>,
    pub path_mono_timing: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct AcousticResult {
    pub path_f0: Option<String>,
    pub path_spectrogram: Option<String>,
    pub path_aperiodicity: Option<String>,
    pub path_mel: Option<String>,
    pub path_vuv: Option<String>,
    /// Only in acoustic_f0 responses.
    pub lf0_conditioning: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PitchResult {
    pub path_f0: Option<String>,
    pub lf0_conditioning: bool,
    pub n_frames: i32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SyntheResult {
    pub path_wav: Option<String>,
}

response!(VersionResponse, VersionResult);
response!(TimingResponse, TimingResult);
response!(AcousticResponse, AcousticResult);
response!(PitchResponse, PitchResult);
response!(SyntheResponse, SyntheResult);

/// One element of a request array.
#[derive(Clone, Debug, PartialEq)]
pub enum RequestArg {
    Text(String),
    Int(i32),
    Numbers(Vec<f64>),
}

/// The request JSON as System.Text.Json writes it: whole doubles have no decimal point.
pub fn request_json(request: &[RequestArg]) -> anyhow::Result<String> {
    let mut parts = Vec::with_capacity(request.len());
    for arg in request {
        parts.push(match arg {
            RequestArg::Text(text) => serde_json::to_string(text)?,
            RequestArg::Int(value) => value.to_string(),
            RequestArg::Numbers(values) => {
                if let Some(bad) = values.iter().find(|v| !v.is_finite()) {
                    bail!(".NET number values such as positive and negative infinity cannot be written as valid JSON. ({bad})");
                }
                let numbers: Vec<String> = values.iter().map(|v| v.to_string()).collect();
                format!("[{}]", numbers.join(","))
            }
        });
    }
    Ok(format!("[{}]", parts.join(",")))
}

/// [command, ust, wav, voicebank, engine lifetime, style shift, ...extra]. acoustic_f0 puts the
/// editor f0 in extra, at request[6].
pub fn command_request(command: &str, ust_path: &str, wav_path: &str, voicebank_name_hash: &str, editor_f0: Option<&[f64]>) -> Vec<RequestArg> {
    let mut request = vec![
        RequestArg::Text(command.into()),
        RequestArg::Text(ust_path.into()),
        RequestArg::Text(wav_path.into()),
        RequestArg::Text(voicebank_name_hash.into()),
        RequestArg::Text(ENGINE_LIFETIME_SEC.into()),
        RequestArg::Int(STYLE_SHIFT),
    ];
    if let Some(f0) = editor_f0 {
        request.push(RequestArg::Numbers(f0.to_vec()));
    }
    request
}

struct ServerState {
    port: String,
    features: Option<EnunuServerFeatures>,
}

pub struct EnunuConnection {
    client: EnunuClient,
    detect_port: String,
    fallback_port: String,
    state: Mutex<Option<ServerState>>,
    lf0_conditioning: Mutex<HashMap<String, bool>>,
}

static CONNECTION: Lazy<EnunuConnection> = Lazy::new(|| EnunuConnection::new(EnunuClient::inst().clone(), DETECT_PORT, FALLBACK_PORT));

impl EnunuConnection {
    pub fn new(client: EnunuClient, detect_port: &str, fallback_port: &str) -> EnunuConnection {
        EnunuConnection {
            client,
            detect_port: detect_port.into(),
            fallback_port: fallback_port.into(),
            state: Mutex::new(None),
            lf0_conditioning: Mutex::new(HashMap::new()),
        }
    }

    pub fn inst() -> &'static EnunuConnection {
        &CONNECTION
    }

    /// Connects if needed and returns the server's features (`None` for older servers).
    pub fn get_features(&self) -> anyhow::Result<Option<EnunuServerFeatures>> {
        self.ensure_connected()?;
        Ok(self.state.lock().as_ref().and_then(|s| s.features.clone()))
    }

    /// Whether the voicebank's acoustic model takes the editor pitch (has an lf0_model). `None`
    /// until a pitch or acoustic_f0 response has told.
    pub fn lf0_conditioning(&self, voicebank_name_hash: &str) -> Option<bool> {
        self.lf0_conditioning.lock().get(voicebank_name_hash).copied()
    }

    pub fn timing(&self, ust_path: &str, voicebank_name_hash: &str) -> anyhow::Result<TimingResponse> {
        self.request(&command_request(command::TIMING, ust_path, "", voicebank_name_hash, None))
    }

    pub fn acoustic(&self, ust_path: &str, voicebank_name_hash: &str) -> anyhow::Result<AcousticResponse> {
        self.request(&command_request(command::ACOUSTIC, ust_path, "", voicebank_name_hash, None))
    }

    pub fn pitch(&self, ust_path: &str, voicebank_name_hash: &str) -> anyhow::Result<PitchResponse> {
        let response: PitchResponse = self.request(&command_request(command::PITCH, ust_path, "", voicebank_name_hash, None))?;
        self.lf0_conditioning.lock().insert(voicebank_name_hash.into(), response.result.lf0_conditioning);
        Ok(response)
    }

    /// `editor_f0`: Hz per frame. Frames with 0 use the model's own pitch.
    pub fn acoustic_f0(&self, ust_path: &str, voicebank_name_hash: &str, editor_f0: &[f64]) -> anyhow::Result<AcousticResponse> {
        let response: AcousticResponse =
            self.request(&command_request(command::ACOUSTIC_F0, ust_path, "", voicebank_name_hash, Some(editor_f0)))?;
        if let Some(value) = response.result.lf0_conditioning {
            self.lf0_conditioning.lock().insert(voicebank_name_hash.into(), value);
        }
        Ok(response)
    }

    pub fn synthe(&self, ust_path: &str, wav_path: &str, voicebank_name_hash: &str) -> anyhow::Result<SyntheResponse> {
        self.request(&command_request(command::SYNTHE, ust_path, wav_path, voicebank_name_hash, None))
    }

    fn request<T: DeserializeOwned + EnunuResponse>(&self, request: &[RequestArg]) -> anyhow::Result<T> {
        let port = self.ensure_connected()?;
        let message = self.client.send(&request_json(request)?, &port, REQUEST_TIMEOUT_SEC);
        let Some(message) = message.filter(|m| !m.is_empty()) else {
            let command = match &request[0] {
                RequestArg::Text(command) => command.as_str(),
                _ => "",
            };
            bail!("ENUNU server did not respond to {command}.");
        };
        let response: T = serde_json::from_str(&message)?;
        if let Some(error) = response.error() {
            bail!("{error}");
        }
        Ok(response)
    }

    fn ensure_connected(&self) -> anyhow::Result<String> {
        let mut state = self.state.lock();
        if state.is_none() {
            *state = Some(self.detect()?);
        }
        Ok(state.as_ref().unwrap().port.clone())
    }

    fn detect(&self) -> anyhow::Result<ServerState> {
        let message = self.client.send(&request_json(&[RequestArg::Text(command::VER_CHECK.into())])?, &self.detect_port, VER_CHECK_TIMEOUT_SEC);
        let response: VersionResponse = match message.filter(|m| !m.is_empty()) {
            Some(message) => serde_json::from_str(&message)?,
            None => VersionResponse::default(),
        };
        if let Some(error) = &response.error {
            log::error!("{error}");
        } else if let Some(name) = &response.result.name {
            let features = response.result.features;
            log::info!(
                "ENUNU server {name} {} on {}, new commands: {}",
                response.result.version.as_deref().unwrap_or(""),
                self.detect_port,
                features.as_ref().is_some_and(|f| f.supports_pitch())
            );
            return Ok(ServerState { port: self.detect_port.clone(), features });
        }
        Ok(ServerState { port: self.fallback_port.clone(), features: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::mock_server;

    #[test]
    fn command_requests_match_the_server_format() {
        assert_eq!(
            request_json(&command_request(command::ACOUSTIC, "a.tmp", "", "hash", None)).unwrap(),
            "[\"acoustic\",\"a.tmp\",\"\",\"hash\",\"600\",0]"
        );
        assert_eq!(
            request_json(&command_request(command::ACOUSTIC_F0, "a.tmp", "", "hash", Some(&[0.0, 220.5]))).unwrap(),
            "[\"acoustic_f0\",\"a.tmp\",\"\",\"hash\",\"600\",0,[0,220.5]]"
        );
    }

    #[test]
    fn non_ascii_paths_are_not_escaped() {
        let json = request_json(&command_request(command::TIMING, "C:\\歌\\a.tmp", "", "h", None)).unwrap();

        assert!(json.starts_with("[\"timing\",\"C:\\\\歌\\\\a.tmp\""));
    }

    #[test]
    fn infinite_f0_cannot_be_sent() {
        assert!(request_json(&[RequestArg::Numbers(vec![f64::INFINITY])]).is_err());
    }

    #[test]
    fn reads_features_only_from_new_servers() {
        let legacy: VersionResponse =
            serde_json::from_str("{\"result\": {\"name\": \"SimpleENUNUServer\", \"version\": \"0.5.0\", \"author\": \"x\"}}").unwrap();
        assert!(legacy.result.features.is_none());

        let current: VersionResponse = serde_json::from_str(
            "{\"result\": {\"name\": \"SimpleENUNUServer\", \"version\": \"2.0.0\", \"author\": \"roku10shi\", \
             \"features\": {\"commands\": [\"timing\", \"acoustic\", \"pitch\", \"acoustic_f0\", \"synthe\", \"config\"], \
             \"style_shift\": true, \"pitch_n_frames\": true, \
             \"diffusion\": {\"mgc\": {\"method\": \"ddim\", \"steps\": 25}}}}}",
        )
        .unwrap();
        let features = current.result.features.unwrap();
        assert!(features.supports_pitch());
        assert!(features.has(command::CONFIG));
        assert_eq!(features.diffusion.unwrap()["mgc"].steps, 25);
    }

    #[test]
    fn reads_responses() {
        let pitch: PitchResponse = serde_json::from_str("{\"result\": {\"path_f0\": \"p.npy\", \"lf0_conditioning\": true, \"n_frames\": 12}}").unwrap();
        assert!(pitch.error().is_none());
        assert!(pitch.result.lf0_conditioning);
        assert_eq!(pitch.result.n_frames, 12);

        let acoustic: AcousticResponse = serde_json::from_str("{\"result\": {\"path_f0\": \"f.npy\", \"path_mel\": null}}").unwrap();
        assert!(acoustic.result.lf0_conditioning.is_none());
        let error: AcousticResponse = serde_json::from_str("{\"error\": \"boom\"}").unwrap();
        assert_eq!(error.error(), Some("boom"));
    }

    fn connection_to(detect_port: &str, fallback_port: &str) -> EnunuConnection {
        EnunuConnection::new(EnunuClient::with_host("127.0.0.1"), detect_port, fallback_port)
    }

    #[test]
    fn new_server_is_used_on_the_detect_port_and_remembers_lf0_conditioning() {
        let (port, server) = mock_server(3, |request| {
            if request.contains("ver_check") {
                "{\"result\": {\"name\": \"S\", \"version\": \"2\", \"features\": {\"commands\": [\"pitch\", \"acoustic_f0\"]}}}".into()
            } else if request.contains("\"pitch\"") {
                "{\"result\": {\"path_f0\": \"p.npy\", \"lf0_conditioning\": false, \"n_frames\": 3}}".into()
            } else {
                "{\"result\": {\"path_f0\": \"f.npy\", \"lf0_conditioning\": true}}".into()
            }
        });
        let connection = connection_to(&port, "1");

        assert!(connection.get_features().unwrap().unwrap().supports_pitch());
        assert_eq!(connection.pitch("a.tmp", "h").unwrap().result.n_frames, 3);
        assert_eq!(connection.lf0_conditioning("h"), Some(false));
        connection.acoustic_f0("a.tmp", "h", &[0.0, 1.5]).unwrap();

        assert_eq!(connection.lf0_conditioning("h"), Some(true));
        let requests = server.join().unwrap();
        assert_eq!(requests[2], "[\"acoustic_f0\",\"a.tmp\",\"\",\"h\",\"600\",0,[0,1.5]]");
    }

    #[test]
    fn server_errors_become_errors() {
        let (port, server) = mock_server(2, |request| {
            if request.contains("ver_check") {
                "{\"result\": {\"name\": \"S\"}}".into()
            } else {
                "{\"error\": \"model not found\"}".into()
            }
        });
        let connection = connection_to(&port, "1");

        let error = connection.timing("a.tmp", "h").unwrap_err();

        assert_eq!(error.to_string(), "model not found");
        assert!(connection.get_features().unwrap().is_none());
        server.join().unwrap();
    }

    #[test]
    fn without_a_detected_server_requests_go_to_the_fallback_port_and_fail_without_reply() {
        let (fallback_port, fallback) = mock_server(1, |_| "{\"error\": \"old server\"}".into());
        let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
        let connection = connection_to(&unused, &fallback_port);

        let error = connection.acoustic("a.tmp", "h").unwrap_err();

        assert_eq!(error.to_string(), "old server");
        assert!(fallback.join().unwrap()[0].starts_with("[\"acoustic\""));
    }
}

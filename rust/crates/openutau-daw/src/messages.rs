//! Port of `DawMessages.cs`: message kinds, version negotiation, the response envelope and the
//! payload DTOs (API.md §4-§6).

use std::fmt;

use openutau_core::ustx::UProject;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::json::{self, named_float, null_as_empty};

pub mod kind {
    pub const INIT: &str = "init";
    pub const UPDATE_USTX: &str = "updateUstx";
    pub const UPDATE_PART_LAYOUT: &str = "updatePartLayout";
    pub const GET_AUDIO: &str = "getAudio";
    pub const UPDATE_TRACKS: &str = "updateTracks";
    pub const UPDATE_PROJECT_INFO: &str = "updateProjectInfo";
    pub const PING: &str = "ping";
    pub const PLAYBACK_STARTED: &str = "playbackStarted";
    pub const PLAYHEAD: &str = "playhead";
    pub const BPM: &str = "bpm";
}

#[derive(Debug)]
pub enum DawError {
    /// `DawProtocolException`: a framing or envelope violation, or a closed connection.
    Protocol(String),
    /// `TimeoutException`: a request outlived its budget; the transport is already stopped.
    Timeout(String),
    /// `InvalidOperationException`.
    InvalidOperation(String),
    /// The friendly `MessageCustomizableException` the UI shows as is.
    Customizable { message: String, translation_key: String },
    Io(std::io::Error),
    Other(String),
}

impl fmt::Display for DawError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DawError::Protocol(message)
            | DawError::Timeout(message)
            | DawError::InvalidOperation(message)
            | DawError::Other(message)
            | DawError::Customizable { message, .. } => f.write_str(message),
            DawError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DawError {}

impl From<std::io::Error> for DawError {
    fn from(error: std::io::Error) -> Self {
        DawError::Io(error)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DawApiVersion {
    pub major: i32,
    pub minor: i32,
}

/// `int.TryParse` with `NumberStyles.None`: ASCII digits only, no sign, no whitespace.
pub(crate) fn parse_plain_digits<T: std::str::FromStr>(text: &str) -> Option<T> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

impl DawApiVersion {
    pub const CURRENT_STRING: &'static str = "1.2";
    pub const CURRENT: DawApiVersion = DawApiVersion { major: 1, minor: 2 };

    pub fn try_parse(text: &str) -> Option<DawApiVersion> {
        if text.trim().is_empty() {
            return None;
        }
        let parts: Vec<&str> = text.split('.').collect();
        if parts.len() != 2 {
            return None;
        }
        Some(DawApiVersion { major: parse_plain_digits(parts[0])?, minor: parse_plain_digits(parts[1])? })
    }

    /// Only the major component gates compatibility (§4, §10).
    pub fn is_compatible_with(&self, other: DawApiVersion) -> bool {
        self.major == other.major
    }
}

impl fmt::Display for DawApiVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The `response:<uuid>` envelope (§5.1). `data` keeps its JSON text verbatim, as the C#
/// `JsonElement` does, so re-sending an envelope never reorders or reformats it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DawResult {
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub data: Option<Box<RawValue>>,
    #[serde(default)]
    pub error: Option<String>,
}

impl DawResult {
    pub fn ok() -> Self {
        DawResult { success: true, data: None, error: None }
    }

    pub fn ok_with<T: Serialize>(data: &T) -> Self {
        let raw = RawValue::from_string(json::to_string(data)).expect("a serialized payload is valid JSON");
        DawResult { success: true, data: Some(raw), error: None }
    }

    /// Reads an envelope line payload. `Ok(None)` is the JSON literal `null`.
    pub fn parse(text: &str) -> Result<Option<DawResult>, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn fail(error: impl Into<String>) -> Self {
        DawResult { success: false, data: None, error: Some(error.into()) }
    }

    /// Reads `data`, failing on a refused envelope or a missing payload so a caller never
    /// silently sees a default value.
    pub fn unwrap_data<T: DeserializeOwned>(&self) -> Result<T, DawError> {
        if !self.success {
            return Err(DawError::Protocol(format!(
                "Plugin returned an error: {}",
                self.error.as_deref().unwrap_or("(none)")
            )));
        }
        let Some(data) = &self.data else {
            return Err(DawError::Protocol("Plugin returned a successful response with no data.".into()));
        };
        serde_json::from_str(data.get()).map_err(|_| {
            DawError::Protocol(format!(
                "Plugin response data could not be read as {}.",
                short_type_name::<T>()
            ))
        })
    }
}

pub(crate) fn short_type_name<T>() -> &'static str {
    let full = std::any::type_name::<T>();
    full.rsplit("::").next().unwrap_or(full)
}

/// The `ustx` field of `init` and `updateUstx`: the YAML `.ustx` file text, byte for byte.
/// Must run on the document thread, like every other access to the project.
pub fn serialize_ustx(project: &mut UProject) -> Result<String, DawError> {
    if project.file_path.is_empty() {
        return Err(DawError::Customizable {
            message: "The project has not been saved. Save it before connecting a DAW plugin.".into(),
            translation_key: "<translate:dawintegration.unsavedproject>".into(),
        });
    }
    openutau_core::format::ustx::to_yaml(project).map_err(|e| DawError::Other(e.to_string()))
}

/// `ping` and `playbackStarted` carry no fields.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct DawEmptyPayload {}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InitRequest {
    #[serde(default, deserialize_with = "null_as_empty")]
    pub ustx: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InitResponse {
    #[serde(rename = "apiVersion", default = "current_version_string", deserialize_with = "null_as_empty")]
    pub api_version: String,
}

fn current_version_string() -> String {
    DawApiVersion::CURRENT_STRING.into()
}

impl Default for InitResponse {
    fn default() -> Self {
        InitResponse { api_version: current_version_string() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateUstxNotification {
    #[serde(default, deserialize_with = "null_as_empty")]
    pub ustx: String,
}

/// One `updatePartLayout` entry. `audio_hash` is a decimal XXH64 string.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DawPartLayout {
    #[serde(rename = "trackNo", default)]
    pub track_no: i32,
    #[serde(rename = "startMs", default, with = "named_float")]
    pub start_ms: f64,
    #[serde(rename = "endMs", default, with = "named_float")]
    pub end_ms: f64,
    #[serde(rename = "audioHash", default, deserialize_with = "null_as_empty")]
    pub audio_hash: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdatePartLayoutRequest {
    #[serde(default)]
    pub parts: Vec<DawPartLayout>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdatePartLayoutResponse {
    #[serde(rename = "missingAudios", default)]
    pub missing_audios: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GetAudioRequest {
    #[serde(default, deserialize_with = "null_as_empty")]
    pub hash: String,
}

/// One `updateTracks` entry in OpenUtau's own scale: volume in dB, pan -100..100, and the
/// effective mute (solo resolved). `singer` and `engine` are v1.2 fields, left off the wire
/// (`None`) for a peer that negotiated a lower minor (§10).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DawTrackInfo {
    #[serde(default, deserialize_with = "null_as_empty")]
    pub name: String,
    #[serde(default, with = "named_float")]
    pub volume: f64,
    #[serde(default, with = "named_float")]
    pub pan: f64,
    #[serde(default)]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub singer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateTracksNotification {
    #[serde(default)]
    pub tracks: Vec<DawTrackInfo>,
}

/// v1.1. An unsaved project reports `saved` false and an empty `name`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateProjectInfoNotification {
    #[serde(default, deserialize_with = "null_as_empty")]
    pub name: String,
    #[serde(default)]
    pub saved: bool,
}

/// v1.1. `position_ms` is on the same shared timeline as `DawPartLayout::start_ms`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayheadNotification {
    #[serde(rename = "positionMs", default, with = "named_float")]
    pub position_ms: f64,
    #[serde(default)]
    pub playing: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BpmNotification {
    #[serde(default, with = "named_float")]
    pub bpm: f64,
}

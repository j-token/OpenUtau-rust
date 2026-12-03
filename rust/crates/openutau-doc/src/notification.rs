use std::sync::Arc;

use openutau_core::ustx::{NoteId, PartId, SingerRef, UOto};

/// A warning kept by the document until cleared. A warning replaces an earlier one with the same key.
/// Title and detail are string resource keys, formatted with `args` in the UI language.
#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    pub key: String,
    pub title_key: String,
    pub detail_key: Option<String>,
    pub args: Vec<String>,
}

/// Ports of `Commands/Notifications.cs`: events that change no document data undoably.
/// Variants carrying renderer types of the original (`RenderPhrase`, real curve updates) are left
/// to the render crate.
#[derive(Clone)]
pub enum Notification {
    ErrorMessage {
        message: String,
        /// The text of the original exception, if any.
        error: Option<String>,
    },
    /// A toast in `window_type` ("MainWindow" or "Pianoroll"); the text comes from `translation_key`.
    Toast {
        window_type: String,
        message: String,
        translation_key: String,
        title: Option<String>,
        kind: String,
        /// 0 keeps the toast open.
        duration_sec: i64,
        error: Option<String>,
    },
    Loading {
        window: String,
        start_loading: bool,
        load_object: String,
    },
    LoadPart {
        part_id: PartId,
        tick: i32,
    },
    /// Published after `DocManager::load_project` installed a project.
    LoadProject,
    /// Saves the project (to its own path when `path` is empty), then is published.
    SaveProject {
        path: String,
    },
    ValidateProject,
    Phonemized {
        part_id: PartId,
    },
    SelectExpression {
        exp_key: String,
        selector_index: i32,
        update_shadow: bool,
    },
    SetPlayPosTick {
        play_pos_tick: i32,
        waiting_rendering: bool,
        pause: bool,
    },
    SetRangeSelection {
        start_tick: i32,
        end_tick: i32,
    },
    SeekPlayPosTick {
        play_pos_tick: i32,
        pause: bool,
    },
    ProgressBar {
        progress: f64,
        info: String,
    },
    PhraseRenderState {
        part_id: PartId,
        start_tick: i32,
        end_tick: i32,
        rendered: bool,
    },
    RebuildPhraseBlocks {
        part_id: PartId,
    },
    Warning(Warning),
    /// Clears the warning with `key`, or all warnings when `None`.
    ClearWarnings {
        key: Option<String>,
    },
    VolumeChange {
        track_no: usize,
        volume: f64,
    },
    PanChange {
        track_no: usize,
        pan: f64,
    },
    SoloTrack {
        track_no: usize,
        solo: bool,
    },
    SingersChanged,
    /// Packages in the Dependencies folder were installed, removed or edited.
    PackagesChanged,
    SingersRefreshed {
        singer: Option<SingerRef>,
    },
    /// `track_no` -1 checks all tracks; `validate` false forces remapping.
    VoiceColorRemapping {
        track_no: i32,
        validate: bool,
    },
    OtoChanged {
        external: bool,
    },
    WillRemoveTrack {
        track_no: usize,
    },
    FocusNote {
        part_id: PartId,
        note_id: NoteId,
    },
    /// `focus_tick` -1 means none.
    PreRender {
        part_id: Option<PartId>,
        focus_tick: i32,
    },
    PartRendered {
        part_id: PartId,
    },
    GotoOto {
        singer: Option<SingerRef>,
        oto: Option<Arc<UOto>>,
    },
    NotePresetChanged,
}

impl Notification {
    pub fn error(message: impl Into<String>) -> Self {
        Notification::ErrorMessage { message: message.into(), error: None }
    }

    pub fn error_with(message: impl Into<String>, error: impl std::fmt::Display) -> Self {
        Notification::ErrorMessage { message: message.into(), error: Some(error.to_string()) }
    }

    pub fn toast(window_type: &str, message: &str, translation_key: &str) -> Self {
        Notification::Toast {
            window_type: window_type.into(),
            message: message.into(),
            translation_key: translation_key.into(),
            title: None,
            kind: "Warning".into(),
            duration_sec: 4,
            error: None,
        }
    }

    pub fn pre_render() -> Self {
        Notification::PreRender { part_id: None, focus_tick: -1 }
    }

    /// Silent notifications are not logged.
    pub fn silent(&self) -> bool {
        matches!(
            self,
            Notification::SetPlayPosTick { .. }
                | Notification::SetRangeSelection { .. }
                | Notification::SeekPlayPosTick { .. }
                | Notification::ProgressBar { .. }
                | Notification::PhraseRenderState { .. }
                | Notification::RebuildPhraseBlocks { .. }
                | Notification::VolumeChange { .. }
                | Notification::PanChange { .. }
        )
    }
}

impl std::fmt::Display for Notification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Notification::ErrorMessage { message, error } => {
                write!(f, "Error message: {message} {}", error.as_deref().unwrap_or(""))
            }
            Notification::Toast { message, .. } => write!(f, "Toast notification: {message}"),
            Notification::Loading { start_loading: true, load_object, .. } => write!(f, "Start loading {load_object}"),
            Notification::Loading { load_object, .. } => write!(f, "Finish loading {load_object}"),
            Notification::LoadPart { .. } => f.write_str("Load part"),
            Notification::LoadProject => f.write_str("Load project"),
            Notification::SaveProject { .. } => f.write_str("Save project"),
            Notification::ValidateProject => f.write_str("Validate Project"),
            Notification::Phonemized { .. } => f.write_str("Phonemized"),
            Notification::SelectExpression { exp_key, .. } => write!(f, "Select expression {exp_key}"),
            Notification::SetPlayPosTick { play_pos_tick, .. } => write!(f, "Set play position to tick {play_pos_tick}"),
            Notification::SetRangeSelection { start_tick, end_tick } => {
                write!(f, "Set range selection {start_tick}-{end_tick}")
            }
            Notification::SeekPlayPosTick { play_pos_tick, .. } => write!(f, "Seek play position to tick {play_pos_tick}"),
            Notification::ProgressBar { progress, info } => write!(f, "Set progress {progress} {info}"),
            Notification::PhraseRenderState { start_tick, end_tick, rendered, .. } => {
                let state = if *rendered { "Rendered" } else { "Unrendered" };
                write!(f, "Phrase Status | {start_tick}-{end_tick} {state}")
            }
            Notification::RebuildPhraseBlocks { .. } => f.write_str("Rebuild phrase blocks"),
            Notification::Warning(w) => write!(f, "Warning: {} {}", w.title_key, w.args.join(", ")),
            Notification::ClearWarnings { key: None } => f.write_str("Clear warnings"),
            Notification::ClearWarnings { key: Some(key) } => write!(f, "Clear warning {key}"),
            Notification::VolumeChange { track_no, volume } => write!(f, "Set track {track_no} volume to {volume}"),
            Notification::PanChange { track_no, pan } => write!(f, "Set track {track_no} panning to {pan}"),
            Notification::SoloTrack { solo, .. } => write!(f, "Solo track {solo}"),
            Notification::SingersChanged => f.write_str("Singers changed."),
            Notification::PackagesChanged => f.write_str("Packages changed."),
            Notification::SingersRefreshed { .. } => f.write_str("Singers refreshed."),
            Notification::VoiceColorRemapping { .. } => f.write_str("Voice color remapping."),
            Notification::OtoChanged { .. } => f.write_str("Oto changed."),
            Notification::WillRemoveTrack { track_no } => write!(f, "Will remove track {track_no}."),
            Notification::FocusNote { note_id, .. } => write!(f, "Focus note {note_id}."),
            Notification::PreRender { .. } => f.write_str("Pre-render notification."),
            Notification::PartRendered { .. } => f.write_str("Part rendered."),
            Notification::GotoOto { .. } => f.write_str("Goto oto."),
            Notification::NotePresetChanged => f.write_str("Note preset changed."),
        }
    }
}

impl std::fmt::Debug for Notification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

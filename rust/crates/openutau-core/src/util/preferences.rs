use std::collections::HashMap;
use std::path::{Path, PathBuf};

use once_cell::sync::Lazy;
use parking_lot::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ustx::UMixFx;
use crate::util::path_manager::PathManager;

/// Field names, order and defaults follow the C# `SerializablePreferences`, so the C# prefs.json can be read.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct SerializablePreferences {
    pub main_window_size: WindowSize,
    pub pianoroll_window_size: WindowSize,
    pub undo_limit: i32,
    pub singer_search_paths: Vec<String>,
    pub playback_device: String,
    pub playback_device_number: i32,
    pub playback_device_index: Option<i32>,
    pub show_prefs: bool,
    pub show_tips: bool,
    pub theme_name: String,
    pub ui_font_path: String,
    pub ui_font_family: String,
    pub use_ui_font_for_notes: bool,
    pub degree_style: i32,
    pub use_track_color: bool,
    pub clear_cache_on_quit: bool,
    pub pre_render: bool,
    pub num_render_threads: i32,
    pub default_renderer: String,
    pub worldline_r: i32,
    pub onnx_runner: String,
    pub onnx_gpu: i32,
    pub merge_phrases_sec: f32,
    pub game_backend: String,
    pub diff_singer_depth: f64,
    pub diff_singer_steps: i32,
    pub diff_singer_steps_variance: i32,
    pub diff_singer_steps_pitch: i32,
    pub diff_singer_tensor_cache: bool,
    pub diff_singer_variance_local_pitch_patch: bool,
    pub diff_singer_lang_code_hide: bool,
    pub diff_singer_merge_nearby_phrases: bool,
    pub metronome: bool,
    pub skip_rendering_muted_tracks: bool,
    pub language: String,
    pub sorting_order: Option<String>,
    pub recent_files: Vec<String>,
    pub skip_update: String,
    pub additional_singer_path: String,
    pub install_to_additional_singers_path: bool,
    pub load_deep_folder_singer: bool,
    pub prefer_comma_separator: bool,
    pub resampler_logging: bool,
    pub recent_singers: Vec<String>,
    pub favorite_singers: Vec<String>,
    pub singer_phonemizers: HashMap<String, String>,
    pub recent_phonemizers: Vec<String>,
    /// 0 = Automatic, 1 = MiniAudio, 2 = SDL.
    pub audio_back_end: u32,
    pub use_system_default_audio_device: bool,
    pub play_pos_marker_margin: f64,
    pub metronome_volume: i32,
    pub metronome_high_frequency: i32,
    pub metronome_low_frequency: i32,
    pub lock_start_time: i32,
    pub playback_auto_scroll: i32,
    pub reverse_log_order: bool,
    pub show_portrait: bool,
    pub show_icon: bool,
    pub show_ghost_notes: bool,
    pub note_hover_glow: bool,
    pub reduce_animations: bool,
    pub show_playback_note_highlight: bool,
    pub show_playback_note_bounce: bool,
    pub edit_tool: EditTool,
    pub play_tone: bool,
    pub play_sine_when_no_singer: bool,
    /// Legacy; migrated to `real_time_pitch_mode` on load.
    pub real_time_pitch_generation: bool,
    pub real_time_pitch_mode: i32,
    pub show_vibrato: bool,
    pub show_pitch: bool,
    pub show_final_pitch: bool,
    pub show_waveform: bool,
    pub show_phoneme: bool,
    pub show_expressions: bool,
    pub show_phonemizer_tags: bool,
    pub show_note_params: bool,
    pub default_resamplers: HashMap<String, String>,
    pub default_wavtools: HashMap<String, String>,
    pub lyric_helper: String,
    pub lyrics_helper_brackets: bool,
    pub render_status_in_track_bar: bool,
    pub oto_editor: i32,
    #[serde(rename = "VLabelerPath")]
    pub v_labeler_path: String,
    pub set_param_path: String,
    /// Deprecated, migrated to `channel`.
    pub beta: bool,
    /// Release channel for the auto updater: "stable", "beta" or "alpha".
    pub channel: String,
    pub remember_mid: bool,
    pub remember_ust: bool,
    pub remember_vsqx: bool,
    pub wine_path: String,
    pub use_wayland: bool,
    pub default_snap_curve: bool,
    pub phonetic_assistant: String,
    pub recent_open_singer_directory: String,
    pub recent_open_project_directory: String,
    pub lock_unselected_notes_pitch: bool,
    pub lock_unselected_notes_vibrato: bool,
    pub lock_unselected_notes_expressions: bool,
    pub lyric_live_preview: bool,
    pub lyric_apply_selection_only: bool,
    pub voicebank_publish_use_ignore: bool,
    pub voicebank_publish_ignores: String,
    pub recovery_path: String,
    pub detach_piano_roll: bool,
    pub mix_fx_apply_on_export_mixdown: bool,
    pub mix_fx_user_presets: Vec<MixFxUserPreset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<i32>,
    pub prefer_port_audio: Option<bool>,
    pub ui_scale: f64,
}

pub const DEFAULT_VOICEBANK_PUBLISH_IGNORES: &str = "#Adobe Audition
*.pkf

#UTAU Engines
*.ctspec
*.d4c
*.dio
*.frc
*.frt
#*.frq
*.harvest
*.lessaudio
*.llsm
*.mrq
*.pitchtier
*.pkf
*.platinum
*.pmk
*.sc.npz
*.star
*.uspec
*.vs4ufrq

#UTAU related tools
\\$read
*.setParam-Scache
*.lbp
*.lbp.caches/*

#OpenUtau
errors.txt";

/// Values of the C# `LivePitchMode` enum.
pub mod live_pitch_mode {
    pub const OFF: i32 = 0;
    pub const NORMAL: i32 = 1;
    pub const FAST: i32 = 2;
}

/// The C# `Renderers.getRendererOptions()`.
const RENDERER_OPTIONS: [&str; 3] = ["WORLDLINE-R", "WORLDLINE-R1.1", "CLASSIC"];

impl Default for SerializablePreferences {
    fn default() -> Self {
        let use_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland");
        SerializablePreferences {
            main_window_size: WindowSize::default(),
            pianoroll_window_size: WindowSize::default(),
            undo_limit: 100,
            singer_search_paths: Vec::new(),
            playback_device: String::new(),
            playback_device_number: 0,
            playback_device_index: None,
            show_prefs: true,
            show_tips: true,
            theme_name: "Light".into(),
            ui_font_path: String::new(),
            ui_font_family: String::new(),
            use_ui_font_for_notes: false,
            degree_style: 0,
            use_track_color: false,
            clear_cache_on_quit: false,
            pre_render: true,
            num_render_threads: 2,
            default_renderer: String::new(),
            worldline_r: 0,
            onnx_runner: String::new(),
            onnx_gpu: 0,
            merge_phrases_sec: 0.0,
            game_backend: "onnx".into(),
            diff_singer_depth: 1.0,
            diff_singer_steps: 20,
            diff_singer_steps_variance: 20,
            diff_singer_steps_pitch: 10,
            diff_singer_tensor_cache: true,
            diff_singer_variance_local_pitch_patch: false,
            diff_singer_lang_code_hide: false,
            diff_singer_merge_nearby_phrases: false,
            metronome: false,
            skip_rendering_muted_tracks: false,
            language: String::new(),
            sorting_order: None,
            recent_files: Vec::new(),
            skip_update: String::new(),
            additional_singer_path: String::new(),
            install_to_additional_singers_path: true,
            load_deep_folder_singer: true,
            prefer_comma_separator: false,
            resampler_logging: false,
            recent_singers: Vec::new(),
            favorite_singers: Vec::new(),
            singer_phonemizers: HashMap::new(),
            recent_phonemizers: Vec::new(),
            audio_back_end: 0,
            use_system_default_audio_device: true,
            play_pos_marker_margin: 0.9,
            metronome_volume: 60,
            metronome_high_frequency: 2200,
            metronome_low_frequency: 1320,
            lock_start_time: 0,
            playback_auto_scroll: 2,
            reverse_log_order: true,
            show_portrait: true,
            show_icon: true,
            show_ghost_notes: true,
            note_hover_glow: true,
            reduce_animations: false,
            show_playback_note_highlight: true,
            show_playback_note_bounce: false,
            edit_tool: EditTool::default(),
            play_tone: true,
            play_sine_when_no_singer: true,
            real_time_pitch_generation: false,
            real_time_pitch_mode: live_pitch_mode::OFF,
            show_vibrato: true,
            show_pitch: true,
            show_final_pitch: true,
            show_waveform: true,
            show_phoneme: true,
            show_expressions: true,
            show_phonemizer_tags: true,
            show_note_params: true,
            default_resamplers: HashMap::new(),
            default_wavtools: HashMap::new(),
            lyric_helper: String::new(),
            lyrics_helper_brackets: false,
            render_status_in_track_bar: true,
            oto_editor: 0,
            v_labeler_path: String::new(),
            set_param_path: String::new(),
            beta: false,
            channel: "stable".into(),
            remember_mid: false,
            remember_ust: true,
            remember_vsqx: true,
            wine_path: String::new(),
            use_wayland,
            default_snap_curve: true,
            phonetic_assistant: String::new(),
            recent_open_singer_directory: String::new(),
            recent_open_project_directory: String::new(),
            lock_unselected_notes_pitch: true,
            lock_unselected_notes_vibrato: true,
            lock_unselected_notes_expressions: true,
            lyric_live_preview: true,
            lyric_apply_selection_only: true,
            voicebank_publish_use_ignore: true,
            voicebank_publish_ignores: DEFAULT_VOICEBANK_PUBLISH_IGNORES.into(),
            recovery_path: String::new(),
            detach_piano_roll: true,
            mix_fx_apply_on_export_mixdown: true,
            mix_fx_user_presets: Vec::new(),
            theme: None,
            prefer_port_audio: Some(false),
            ui_scale: 1.0,
        }
    }
}

impl SerializablePreferences {
    pub fn migrate_real_time_pitch_mode(&mut self) {
        if self.real_time_pitch_generation && self.real_time_pitch_mode == live_pitch_mode::OFF {
            self.real_time_pitch_mode = live_pitch_mode::NORMAL;
        }
        self.real_time_pitch_generation = false;
        if !(live_pitch_mode::OFF..=live_pitch_mode::FAST).contains(&self.real_time_pitch_mode) {
            self.real_time_pitch_mode = live_pitch_mode::OFF;
        }
    }

    /// The load-time migrations and validations of the C# `Preferences.Load`.
    /// Culture names are not validated: there is no culture database to check them against.
    fn migrate(&mut self) {
        if self.beta {
            self.channel = "beta".into();
            self.beta = false;
        }
        if !["stable", "beta", "alpha"].contains(&self.channel.as_str()) {
            self.channel = "stable".into();
        }
        if self.default_renderer == "Classic" {
            self.default_renderer = "CLASSIC".into();
        }
        if !RENDERER_OPTIONS.contains(&self.default_renderer.as_str()) {
            self.default_renderer = String::new();
        }
        if !onnx_runner_options().contains(&self.onnx_runner.as_str()) {
            self.onnx_runner = String::new();
        }
        if cfg!(windows) {
            self.wine_path = String::new();
        }
        if let Some(theme) = self.theme.take() {
            self.theme_name = if theme == 1 { "Dark" } else { "Light" }.into();
        }
        if let Some(prefer_port_audio) = self.prefer_port_audio.take() {
            self.audio_back_end = if prefer_port_audio { 1 } else { 0 };
        }
        if self.ui_scale < 0.75 || self.ui_scale > 2.0 {
            self.ui_scale = 1.0;
        }
        self.migrate_real_time_pitch_mode();
        self.recent_singers.retain(|s| !s.trim().is_empty());
        self.favorite_singers.retain(|s| !s.trim().is_empty());
    }
}

/// Superset of the C# `Onnx.getRunnerOptions()` per OS; availability of GPUs is checked by the ML crate.
fn onnx_runner_options() -> &'static [&'static str] {
    if cfg!(windows) {
        &["CPU", "DirectML"]
    } else if cfg!(target_os = "macos") {
        &["CPU", "WebGPU"]
    } else {
        &["CPU", "CUDA"]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct WindowSize {
    pub width: f64,
    pub height: f64,
    pub position_x: Option<i32>,
    pub position_y: Option<i32>,
    pub state: i32,
}

impl Default for WindowSize {
    fn default() -> Self {
        WindowSize { width: 1200.0, height: 650.0, position_x: None, position_y: None, state: 0 }
    }
}

impl WindowSize {
    pub fn try_get_position(&self) -> Option<(i32, i32)> {
        Some((self.position_x?, self.position_y?))
    }

    /// `state`: 0 normal, 1 minimized, 2 maximized, 3 full screen.
    pub fn set(&mut self, width: f64, height: f64, pos_x: i32, pos_y: i32, state: i32) {
        if state == 0 {
            self.width = width;
            self.height = height;
        }
        self.position_x = Some(pos_x);
        self.position_y = Some(pos_y);
        // Full screen comes back maximized so the taskbar stays visible; minimized comes back normal.
        self.state = if state == 2 || state == 3 { 2 } else { 0 };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditTools {
    CursorTool = 0,
    PenTool = 10,
    PenPlusTool = 11,
    EraserTool = 20,
    KnifeTool = 30,
    PitchPointTool = 40,
    DrawPitchTool = 50,
    PitchLineTool = 60,
    PitchSCurveTool = 70,
    PitchSineWaveTool = 80,
    PitchSmoothenTool = 90,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct EditTool {
    pub base_tool: i32,
    pub pen_tool_variation: i32,
    pub overwrite_pitch: bool,
}

impl Default for EditTool {
    fn default() -> Self {
        EditTool { base_tool: 1, pen_tool_variation: 0, overwrite_pitch: false }
    }
}

impl EditTool {
    /// `None` for a base tool value with no matching `EditTools` (C# would hold an undefined enum value).
    pub fn current_tool(&self) -> Option<EditTools> {
        if self.base_tool == 1 {
            return Some(if self.pen_tool_variation == 1 { EditTools::PenPlusTool } else { EditTools::PenTool });
        }
        Some(match self.base_tool * 10 {
            0 => EditTools::CursorTool,
            10 => EditTools::PenTool,
            20 => EditTools::EraserTool,
            30 => EditTools::KnifeTool,
            40 => EditTools::PitchPointTool,
            50 => EditTools::DrawPitchTool,
            60 => EditTools::PitchLineTool,
            70 => EditTools::PitchSCurveTool,
            80 => EditTools::PitchSineWaveTool,
            90 => EditTools::PitchSmoothenTool,
            _ => return None,
        })
    }

    pub fn is_pitch_tool(&self) -> bool {
        (5..=9).contains(&self.base_tool)
    }

    pub fn is_match(&self, tools: &[EditTools]) -> bool {
        self.current_tool().is_some_and(|tool| tools.contains(&tool))
    }
}

/// Named full-rack FX snapshot. `fx` is stored with the C# property names (PascalCase).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct MixFxUserPreset {
    pub name: String,
    #[serde(serialize_with = "serialize_pascal_mix_fx", deserialize_with = "deserialize_pascal_mix_fx")]
    pub fx: UMixFx,
}

fn snake_to_pascal(key: &str) -> String {
    key.split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map(|first| first.to_ascii_uppercase().to_string() + chars.as_str()).unwrap_or_default()
        })
        .collect()
}

fn pascal_to_snake(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 4);
    for (i, c) in key.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn rename_keys(value: serde_json::Value, rename: fn(&str) -> String) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            serde_json::Value::Object(map.into_iter().map(|(k, v)| (rename(&k), v)).collect())
        }
        other => other,
    }
}

fn serialize_pascal_mix_fx<S: Serializer>(fx: &UMixFx, serializer: S) -> Result<S::Ok, S::Error> {
    let value = serde_json::to_value(fx).map_err(serde::ser::Error::custom)?;
    rename_keys(value, snake_to_pascal).serialize(serializer)
}

fn deserialize_pascal_mix_fx<'de, D: Deserializer<'de>>(deserializer: D) -> Result<UMixFx, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    serde_json::from_value(rename_keys(value, pascal_to_snake)).map_err(serde::de::Error::custom)
}

static DEFAULT: Lazy<RwLock<SerializablePreferences>> = Lazy::new(|| {
    let path = PathManager::inst().prefs_file_path();
    let (prefs, needs_save) = load_from(&path);
    if needs_save {
        write_to(&prefs, &path);
    }
    RwLock::new(prefs)
});

/// The process-wide preferences (C# `Preferences.Default`), loaded from prefs.json on first use.
pub fn get() -> RwLockReadGuard<'static, SerializablePreferences> {
    DEFAULT.read()
}

pub fn get_mut() -> RwLockWriteGuard<'static, SerializablePreferences> {
    DEFAULT.write()
}

pub fn save() {
    write_to(&get(), &PathManager::inst().prefs_file_path());
}

pub fn reset() {
    *get_mut() = shipped_defaults();
    save();
}

pub fn get_singer_search_paths() -> Vec<String> {
    get().singer_search_paths.clone()
}

pub fn set_singer_search_paths(paths: Vec<String>) {
    get_mut().singer_search_paths = paths;
    save();
}

/// Adds .ustx files always, and .mid/.ust/.vsqx files when the user enabled remembering them.
pub fn add_recent_file_if_enabled(file_path: &str) {
    let ext = Path::new(file_path).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let enabled = {
        let prefs = get();
        match ext.as_str() {
            ".ustx" => true,
            ".mid" | ".midi" => prefs.remember_mid,
            ".ust" => prefs.remember_ust,
            ".vsqx" => prefs.remember_vsqx,
            _ => false,
        }
    };
    if enabled {
        add_recent_file(file_path);
    }
}

fn add_recent_file(file_path: &str) {
    if file_path.is_empty() || !Path::new(file_path).is_file() {
        return;
    }
    let templates_path = PathManager::inst().templates_path().to_string_lossy().into_owned();
    {
        let mut prefs = get_mut();
        let recent = &mut prefs.recent_files;
        recent.retain(|f| f != file_path);
        recent.insert(0, file_path.to_string());
        recent.retain(|f| !f.is_empty() && Path::new(f).is_file() && !f.contains(&templates_path));
        recent.truncate(16);
    }
    save();
}

/// Returns the preferences and whether they must be written back (a reset happened).
pub fn load_from(path: &Path) -> (SerializablePreferences, bool) {
    if !path.is_file() {
        return (shipped_defaults(), true);
    }
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => {
            log::error!("Failed to load prefs: {e}");
            return (SerializablePreferences::default(), false);
        }
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim() == "null" {
        return (shipped_defaults(), true);
    }
    match serde_json::from_str::<SerializablePreferences>(text) {
        Ok(mut prefs) => {
            prefs.migrate();
            (prefs, false)
        }
        Err(e) => {
            log::error!("Failed to load prefs: {e}");
            (SerializablePreferences::default(), false)
        }
    }
}

pub fn write_to(prefs: &SerializablePreferences, path: &Path) {
    let result = serde_json::to_string_pretty(prefs)
        .map_err(anyhow::Error::from)
        .and_then(|json| super::write_utf8_with_bom(path, &json).map_err(anyhow::Error::from));
    if let Err(e) = result {
        log::error!("Failed to save prefs: {e}");
    }
}

/// Defaults, overridden by a `prefs-default.json` shipped next to the executable.
fn shipped_defaults() -> SerializablePreferences {
    let shipped_path: Option<PathBuf> =
        std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join("prefs-default.json")));
    let Some(shipped_path) = shipped_path.filter(|p| p.is_file()) else {
        return SerializablePreferences::default();
    };
    match std::fs::read_to_string(&shipped_path).map_err(anyhow::Error::from).and_then(|text| {
        serde_json::from_str::<Option<SerializablePreferences>>(text.strip_prefix('\u{feff}').unwrap_or(&text))
            .map_err(anyhow::Error::from)
    }) {
        Ok(Some(prefs)) => prefs,
        Ok(None) => SerializablePreferences::default(),
        Err(e) => {
            log::error!("failed to load prefs-default.json: {e}");
            SerializablePreferences::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csharp_prefs_json_loads_and_migrates() {
        let json = r#"{
  "MainWindowSize": { "Width": 1000, "Height": 600, "PositionX": 10, "PositionY": null, "State": 2 },
  "UndoLimit": 50,
  "VLabelerPath": "C:\\vlabeler.exe",
  "Theme": 1,
  "PreferPortAudio": true,
  "DefaultRenderer": "Classic",
  "RealTimePitchGeneration": true,
  "RecentSingers": ["a", " ", ""],
  "MixFxUserPresets": [{ "Name": "mine", "Fx": { "Enabled": true, "ReverbWet": 0.5 } }],
  "UnknownField": 1
}"#;
        let dir = std::env::temp_dir().join(format!("ou-prefs-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("prefs.json");
        std::fs::write(&path, json).unwrap();

        let (prefs, needs_save) = load_from(&path);

        assert!(!needs_save);
        assert_eq!(prefs.main_window_size.width, 1000.0);
        assert_eq!(prefs.main_window_size.try_get_position(), None);
        assert_eq!(prefs.undo_limit, 50);
        assert_eq!(prefs.v_labeler_path, "C:\\vlabeler.exe");
        assert_eq!(prefs.theme_name, "Dark");
        assert_eq!(prefs.theme, None);
        assert_eq!(prefs.audio_back_end, 1);
        assert_eq!(prefs.default_renderer, "CLASSIC");
        assert_eq!(prefs.real_time_pitch_mode, live_pitch_mode::NORMAL);
        assert_eq!(prefs.recent_singers, vec!["a".to_string()]);
        assert!(prefs.mix_fx_user_presets[0].fx.enabled);
        assert_eq!(prefs.mix_fx_user_presets[0].fx.reverb_wet, 0.5);
        assert!(prefs.show_tips);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn serialized_prefs_use_csharp_names() {
        let json = serde_json::to_string(&SerializablePreferences::default()).unwrap();

        assert!(json.starts_with(r#"{"MainWindowSize":{"Width":1200.0,"Height":650.0,"PositionX":null"#));
        assert!(json.contains(r#""VLabelerPath":"""#));
        assert!(json.contains(r#""PreferPortAudio":false"#));
        assert!(!json.contains(r#""Theme""#));
    }

    #[test]
    fn mix_fx_preset_round_trips_with_pascal_case_keys() {
        let preset = MixFxUserPreset { name: "p".into(), fx: UMixFx::default() };

        let json = serde_json::to_string(&preset).unwrap();
        let back: MixFxUserPreset = serde_json::from_str(&json).unwrap();

        assert!(json.contains(r#""EqMidFreq":3000.0"#));
        assert_eq!(back, preset);
    }
}

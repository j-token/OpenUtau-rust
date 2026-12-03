use std::path::Path;
use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use crate::ustx::{PitchPoint, PitchPointShape};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct PortamentoPreset {
    pub name: String,
    pub portamento_length: i32,
    pub portamento_start: i32,
    pub pitch_points: Vec<PitchPointJson>,
}

/// Pitch points in note presets use the C# field names (`X`, `Y`, `shape`).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PitchPointJson {
    #[serde(rename = "X")]
    pub x: f32,
    #[serde(rename = "Y")]
    pub y: f32,
    pub shape: i32,
}

impl From<PitchPointJson> for PitchPoint {
    fn from(p: PitchPointJson) -> Self {
        let shape = match p.shape {
            1 => PitchPointShape::L,
            2 => PitchPointShape::I,
            3 => PitchPointShape::O,
            4 => PitchPointShape::Sp,
            _ => PitchPointShape::Io,
        };
        PitchPoint::new(p.x, p.y, shape)
    }
}

impl From<&PitchPoint> for PitchPointJson {
    fn from(p: &PitchPoint) -> Self {
        let shape = match p.shape {
            PitchPointShape::Io => 0,
            PitchPointShape::L => 1,
            PitchPointShape::I => 2,
            PitchPointShape::O => 3,
            PitchPointShape::Sp => 4,
        };
        PitchPointJson { x: p.x, y: p.y, shape }
    }
}

impl Default for PortamentoPreset {
    fn default() -> Self {
        PortamentoPreset::new("Default", 80, -40)
    }
}

impl PortamentoPreset {
    pub fn new(name: &str, length: i32, start: i32) -> Self {
        PortamentoPreset { name: name.into(), portamento_length: length, portamento_start: start, pitch_points: Vec::new() }
    }

    pub fn from_points(name: &str, points: &[PitchPoint]) -> Self {
        let start = points.first().map(|p| p.x).unwrap_or(0.0);
        let end = points.last().map(|p| p.x).unwrap_or(0.0);
        PortamentoPreset {
            name: name.into(),
            portamento_length: (end - start) as i32,
            portamento_start: start as i32,
            pitch_points: points.iter().map(PitchPointJson::from).collect(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct VibratoPreset {
    pub name: String,
    pub vibrato_length: f32,
    pub vibrato_period: f32,
    pub vibrato_depth: f32,
    pub vibrato_in: f32,
    pub vibrato_out: f32,
    pub vibrato_shift: f32,
    pub vibrato_drift: f32,
    pub vibrato_vol_link: f32,
}

impl Default for VibratoPreset {
    fn default() -> Self {
        VibratoPreset::new("Default", 75.0, 175.0, 25.0, 10.0, 10.0, 0.0, 0.0, 0.0)
    }
}

impl VibratoPreset {
    #[allow(clippy::too_many_arguments)]
    pub fn new(name: &str, length: f32, period: f32, depth: f32, fade_in: f32, fade_out: f32, shift: f32, drift: f32, vol_link: f32) -> Self {
        VibratoPreset {
            name: name.into(),
            vibrato_length: length,
            vibrato_period: period,
            vibrato_depth: depth,
            vibrato_in: fade_in,
            vibrato_out: fade_out,
            vibrato_shift: shift,
            vibrato_drift: drift,
            vibrato_vol_link: vol_link,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct NotePresets {
    pub default_lyric: String,
    pub splitted_lyric: String,
    pub default_portamento: PortamentoPreset,
    pub portamento_presets: Vec<PortamentoPreset>,
    pub default_pitch_shape: i32,
    pub default_vibrato: VibratoPreset,
    pub vibrato_presets: Vec<VibratoPreset>,
    pub auto_vibrato_toggle: bool,
    pub auto_vibrato_note_duration: i32,
}

impl Default for NotePresets {
    fn default() -> Self {
        NotePresets {
            default_lyric: "a".into(),
            splitted_lyric: "+".into(),
            default_portamento: PortamentoPreset::new("Standard", 80, -40),
            portamento_presets: Vec::new(),
            default_pitch_shape: 0,
            default_vibrato: VibratoPreset::new("Standard", 75.0, 175.0, 25.0, 10.0, 10.0, 0.0, 0.0, 0.0),
            vibrato_presets: Vec::new(),
            auto_vibrato_toggle: false,
            auto_vibrato_note_duration: 481,
        }
    }
}

impl NotePresets {
    pub fn with_builtin_presets() -> Self {
        let mut presets = NotePresets::default();
        presets.portamento_presets = vec![
            PortamentoPreset::new("Standard", 80, -40),
            PortamentoPreset::new("Fast", 50, -25),
            PortamentoPreset::new("Slow", 120, -60),
            PortamentoPreset::new("Snap", 2, -1),
        ];
        presets.vibrato_presets = vec![
            VibratoPreset::new("Standard", 75.0, 175.0, 25.0, 10.0, 10.0, 0.0, 0.0, 0.0),
            VibratoPreset::new("UTAU Default", 65.0, 180.0, 35.0, 20.0, 20.0, 0.0, 0.0, 0.0),
            VibratoPreset::new("UTAU Strong", 65.0, 210.0, 55.0, 25.0, 25.0, 0.0, 0.0, 0.0),
            VibratoPreset::new("UTAU Weak", 65.0, 165.0, 20.0, 25.0, 25.0, 0.0, 0.0, 0.0),
        ];
        presets
    }

    pub fn default_pitch_shape(&self) -> PitchPointShape {
        PitchPoint::from(PitchPointJson { x: 0.0, y: 0.0, shape: self.default_pitch_shape }).shape
    }
}

static CURRENT: Lazy<RwLock<Arc<NotePresets>>> = Lazy::new(|| RwLock::new(Arc::new(NotePresets::default())));

pub fn current() -> Arc<NotePresets> {
    CURRENT.read().clone()
}

pub fn set(presets: NotePresets) {
    *CURRENT.write() = Arc::new(presets);
}

/// Loads presets from disk; a missing file gets the built-in presets and is written back.
pub fn load(path: &Path) {
    let presets = match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text)).unwrap_or_else(|e| {
            log::error!("Failed to load note presets: {e}");
            NotePresets::default()
        }),
        Err(_) => {
            let presets = NotePresets::with_builtin_presets();
            save_to(path, &presets);
            presets
        }
    };
    set(presets);
}

pub fn save(path: &Path) {
    save_to(path, &current());
}

fn save_to(path: &Path, presets: &NotePresets) {
    match serde_json::to_string(presets) {
        Ok(text) => {
            if let Err(e) = super::write_utf8_with_bom(path, &text) {
                log::error!("Failed to save note presets: {e}");
            }
        }
        Err(e) => log::error!("Failed to serialize note presets: {e}"),
    }
}

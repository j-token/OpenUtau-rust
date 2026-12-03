use serde::{Deserialize, Serialize};

/// Per-track post-processing effects. `None` or `enabled == false` bypasses the chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "snake_case")]
pub struct UMixFx {
    pub enabled: bool,
    // Default true so files written before these switches existed load with every module on.
    pub eq_enabled: bool,
    pub comp_enabled: bool,
    pub reverb_enabled: bool,
    pub eq_preset: String,
    pub comp_preset: String,
    pub reverb_preset: String,
    pub eq_low_db: f64,
    pub eq_mid_freq: f64,
    pub eq_mid_db: f64,
    pub eq_high_db: f64,
    pub comp_threshold_db: f64,
    pub comp_ratio: f64,
    pub comp_makeup_db: f64,
    pub reverb_size: f64,
    pub reverb_damp: f64,
    pub reverb_wet: f64,
    // 0 so legacy files without this field render as they did.
    pub reverb_pre_delay_ms: f64,
}

impl Default for UMixFx {
    fn default() -> Self {
        UMixFx {
            enabled: false,
            eq_enabled: true,
            comp_enabled: true,
            reverb_enabled: true,
            eq_preset: "vocal_air".into(),
            comp_preset: "gentle".into(),
            reverb_preset: "small_room".into(),
            eq_low_db: 0.0,
            eq_mid_freq: 3000.0,
            eq_mid_db: 1.5,
            eq_high_db: 3.0,
            comp_threshold_db: -18.0,
            comp_ratio: 2.0,
            comp_makeup_db: 2.5,
            reverb_size: 0.30,
            reverb_damp: 0.7,
            reverb_wet: 1.0,
            reverb_pre_delay_ms: 0.0,
        }
    }
}

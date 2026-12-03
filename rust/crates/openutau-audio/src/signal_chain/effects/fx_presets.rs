//! Preset tables of the Mix-FX dialog. Names are stable identifiers stored in projects and
//! preferences; labels live under the `mixfx.preset.*` string keys.

pub const OFF: &str = "off";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqParams {
    pub low_db: f64,
    pub mid_freq: f64,
    pub mid_q: f64,
    pub mid_db: f64,
    pub high_db: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompParams {
    pub threshold_db: f64,
    pub ratio: f64,
    pub attack_ms: f64,
    pub release_ms: f64,
    pub makeup_db: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReverbParams {
    pub room_size: f64,
    pub damp: f64,
    pub width: f64,
    pub wet: f64,
    pub dry: f64,
    pub pre_delay_ms: f64,
}

pub const EQ_PRESET_NAMES: [&str; 5] = ["off", "vocal_air", "warm", "demud", "telephone"];
pub const COMP_PRESET_NAMES: [&str; 4] = ["off", "gentle", "pop", "limit"];
pub const REVERB_PRESET_NAMES: [&str; 5] = ["off", "small_room", "vocal_plate", "hall", "ambient"];

pub fn eq(name: &str) -> Option<EqParams> {
    let p = |low_db, mid_freq, mid_q, mid_db, high_db| EqParams { low_db, mid_freq, mid_q, mid_db, high_db };
    Some(match name {
        "off" => p(0.0, 1000.0, 0.707, 0.0, 0.0),
        "vocal_air" => p(0.0, 3000.0, 0.707, 1.5, 3.0),
        "warm" => p(2.0, 500.0, 0.707, 0.0, -1.0),
        "demud" => p(0.0, 200.0, 1.0, -3.0, 0.0),
        "telephone" => p(-6.0, 1500.0, 0.707, 4.0, -6.0),
        _ => return None,
    })
}

pub fn comp(name: &str) -> Option<CompParams> {
    let p = |threshold_db, ratio, attack_ms, release_ms, makeup_db| CompParams { threshold_db, ratio, attack_ms, release_ms, makeup_db };
    Some(match name {
        "off" => p(0.0, 1.0, 10.0, 100.0, 0.0),
        "gentle" => p(-18.0, 2.0, 10.0, 120.0, 2.5),
        "pop" => p(-14.0, 3.0, 5.0, 80.0, 4.0),
        "limit" => p(-3.0, 10.0, 1.0, 50.0, 0.0),
        _ => return None,
    })
}

pub fn reverb(name: &str) -> Option<ReverbParams> {
    let p = |room_size, damp, width, wet, dry, pre_delay_ms| ReverbParams { room_size, damp, width, wet, dry, pre_delay_ms };
    Some(match name {
        "off" => p(0.0, 0.0, 1.0, 0.0, 1.0, 0.0),
        "small_room" => p(0.30, 0.7, 0.8, 0.18, 0.85, 12.0),
        "vocal_plate" => p(0.55, 0.3, 1.0, 0.22, 0.85, 25.0),
        "hall" => p(0.85, 0.4, 1.0, 0.28, 0.80, 40.0),
        "ambient" => p(0.92, 0.2, 1.0, 0.35, 0.70, 60.0),
        _ => return None,
    })
}

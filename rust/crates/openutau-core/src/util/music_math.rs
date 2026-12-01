use crate::ustx::PitchPointShape;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyColor {
    White,
    Black,
}

pub const KEYS_IN_OCTAVE: [(&str, KeyColor); 12] = [
    ("C", KeyColor::White),
    ("C#", KeyColor::Black),
    ("D", KeyColor::White),
    ("D#", KeyColor::Black),
    ("E", KeyColor::White),
    ("F", KeyColor::White),
    ("F#", KeyColor::Black),
    ("G", KeyColor::White),
    ("G#", KeyColor::Black),
    ("A", KeyColor::White),
    ("A#", KeyColor::Black),
    ("B", KeyColor::White),
];

pub const SOLFEGES: [&str; 12] = ["do", "", "re", "", "mi", "fa", "", "sol", "", "la", "", "ti"];
pub const NUMBERED_NOTATIONS: [&str; 12] = ["1", "", "2", "", "3", "4", "", "5", "", "6", "", "7"];

pub const TONE_COUNT: i32 = 12 * 11;

pub const ZOOM_RATIOS: [f64; 9] = [4.0, 2.0, 1.0, 0.5, 0.25, 0.125, 0.0625, 0.03125, 0.015625];

fn semitone_ratio() -> f64 {
    2f64.powf(1.0 / 12.0)
}

fn name_in_octave(name: &str) -> Option<i32> {
    Some(match name {
        "C" => 0,
        "C#" | "Db" => 1,
        "D" => 2,
        "D#" | "Eb" => 3,
        "E" => 4,
        "F" => 5,
        "F#" | "Gb" => 6,
        "G" => 7,
        "G#" | "Ab" => 8,
        "A" => 9,
        "A#" | "Bb" => 10,
        "B" => 11,
        _ => return None,
    })
}

pub fn get_tone_name(note_num: i32) -> String {
    if note_num < 0 {
        return String::new();
    }
    format!("{}{}", KEYS_IN_OCTAVE[(note_num % 12) as usize].0, note_num / 12 - 1)
}

pub fn name_to_tone(name: &str) -> i32 {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() < 2 {
        return -1;
    }
    let key_len = if chars[1] == '#' || chars[1] == 'b' { 2 } else { 1 };
    let key: String = chars[..key_len].iter().collect();
    let octave_text: String = chars[key_len..].iter().collect();
    let Ok(octave) = octave_text.parse::<i32>() else {
        return -1;
    };
    let Some(in_octave) = name_in_octave(&key) else {
        return -1;
    };
    12 * (octave + 1) + in_octave
}

pub fn try_parse_tone_range(range: &str) -> Option<(i32, i32)> {
    let start = name_to_tone(range);
    if start >= 0 {
        return Some((start, start));
    }
    let chars: Vec<char> = range.chars().collect();
    for i in 1..chars.len().saturating_sub(1) {
        if chars[i] != '-' {
            continue;
        }
        let start = name_to_tone(&chars[..i].iter().collect::<String>());
        let end = name_to_tone(&chars[i + 1..].iter().collect::<String>());
        if start >= 0 && end >= 0 {
            return Some((start, end));
        }
    }
    None
}

pub fn is_black_key(note_num: i32) -> bool {
    KEYS_IN_OCTAVE[note_num.rem_euclid(12) as usize].1 == KeyColor::Black
}

pub fn is_center_key(note_num: i32) -> bool {
    note_num % 12 == 0
}

pub fn get_zoom_ratio(quarter_width: f64, beat_per_bar: i32, beat_unit: i32, min_width: f64) -> f64 {
    let mut i: i32 = match beat_unit {
        2 => 0,
        4 => 1,
        8 => 2,
        16 => 3,
        _ => 1,
    };
    if beat_per_bar % 4 == 0 {
        i -= 1;
    }
    if quarter_width * beat_per_bar as f64 * 4.0 <= min_width * beat_unit as f64 {
        // Integer division as in the original implementation.
        return (beat_per_bar / beat_unit * 4) as f64;
    }
    while ((i + 1) as usize) < ZOOM_RATIOS.len() && quarter_width * ZOOM_RATIOS[(i + 1) as usize] > min_width {
        i += 1;
    }
    ZOOM_RATIOS[i.max(0) as usize]
}

const EPSILON: f64 = 0.001;

pub fn sin_easing_in_out(x0: f64, x1: f64, y0: f64, y1: f64, x: f64) -> f64 {
    if x1 - x0 < EPSILON {
        return y1;
    }
    y0 + (y1 - y0) * (1.0 - ((x - x0) / (x1 - x0) * std::f64::consts::PI).cos()) / 2.0
}

pub fn sin_easing_in_out_x(x0: f64, x1: f64, y0: f64, y1: f64, y: f64) -> f64 {
    (1.0 - (y - y0) * 2.0 / (y1 - y0)).acos() / std::f64::consts::PI * (x1 - x0) + x0
}

pub fn sin_easing_in(x0: f64, x1: f64, y0: f64, y1: f64, x: f64) -> f64 {
    if x1 - x0 < EPSILON {
        return y1;
    }
    y0 + (y1 - y0) * (1.0 - ((x - x0) / (x1 - x0) * std::f64::consts::PI / 2.0).cos())
}

pub fn sin_easing_in_x(x0: f64, x1: f64, y0: f64, y1: f64, y: f64) -> f64 {
    (1.0 - (y - y0) / (y1 - y0)).acos() / std::f64::consts::PI * 2.0 * (x1 - x0) + x0
}

pub fn sin_easing_out(x0: f64, x1: f64, y0: f64, y1: f64, x: f64) -> f64 {
    if x1 - x0 < EPSILON {
        return y1;
    }
    y0 + (y1 - y0) * ((x - x0) / (x1 - x0) * std::f64::consts::PI / 2.0).sin()
}

pub fn sin_easing_out_x(x0: f64, x1: f64, y0: f64, y1: f64, y: f64) -> f64 {
    ((y - y0) / (y1 - y0)).asin() / std::f64::consts::PI * 2.0 * (x1 - x0) + x0
}

pub fn linear(x0: f64, x1: f64, y0: f64, y1: f64, x: f64) -> f64 {
    if x1 - x0 < EPSILON {
        return y1;
    }
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}

pub fn linear_x(x0: f64, x1: f64, y0: f64, y1: f64, y: f64) -> f64 {
    (y - y0) / (y1 - y0) * (x1 - x0) + x0
}

pub fn interpolate_shape(x0: f64, x1: f64, y0: f64, y1: f64, x: f64, shape: PitchPointShape) -> f64 {
    match shape {
        PitchPointShape::Io | PitchPointShape::Sp => sin_easing_in_out(x0, x1, y0, y1, x),
        PitchPointShape::I => sin_easing_in(x0, x1, y0, y1, x),
        PitchPointShape::O => sin_easing_out(x0, x1, y0, y1, x),
        PitchPointShape::L => linear(x0, x1, y0, y1, x),
    }
}

pub fn interpolate_shape_x(x0: f64, x1: f64, y0: f64, y1: f64, y: f64, shape: PitchPointShape) -> f64 {
    match shape {
        PitchPointShape::Io | PitchPointShape::Sp => sin_easing_in_out_x(x0, x1, y0, y1, y),
        PitchPointShape::I => sin_easing_in_x(x0, x1, y0, y1, y),
        PitchPointShape::O => sin_easing_out_x(x0, x1, y0, y1, y),
        PitchPointShape::L => linear_x(x0, x1, y0, y1, y),
    }
}

pub fn decibel_to_linear(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

pub fn linear_to_decibel(v: f64) -> f64 {
    v.log10() * 20.0
}

pub fn tone_to_freq(tone: f64) -> f64 {
    440.0 * semitone_ratio().powf(tone - 69.0)
}

pub fn freq_to_tone(freq: f64) -> f64 {
    (freq / 440.0).ln() / semitone_ratio().ln() + 69.0
}

pub fn get_snap_divs(resolution: i32) -> Vec<i32> {
    let mut result = Vec::new();
    for base_div in [4, 6] {
        let mut div = base_div;
        let mut ticks = resolution * 4 / div;
        result.push(div);
        while ticks % 2 == 0 {
            ticks /= 2;
            div *= 2;
            result.push(div);
        }
    }
    result
}

/// Returns `(ticks, div)` of the coarsest snap unit not finer than `min_ticks`.
pub fn get_snap_unit(resolution: i32, min_ticks: f64, triplet: bool) -> (i32, i32) {
    let mut div = if triplet { 6 } else { 4 };
    let mut ticks = resolution * 4 / div;
    while ticks % 2 == 0 && (ticks / 2) as f64 >= min_ticks {
        ticks /= 2;
        div *= 2;
    }
    (ticks, div)
}

pub fn tempo_ms_to_tick(tempo: f64, ms: f64) -> f64 {
    (tempo * 480.0 * ms) / (60.0 * 1000.0)
}

pub fn tempo_tick_to_ms(tempo: f64, tick: i32) -> f64 {
    (60.0 * 1000.0 * tick as f64) / (tempo * 480.0)
}

pub fn pan_to_channel_volumes(pan: f32) -> (f32, f32) {
    let angle = (pan.clamp(-100.0, 100.0) + 100.0) / 200.0 * std::f32::consts::FRAC_PI_2;
    (angle.cos(), angle.sin())
}

/// C# `Math.Round` uses banker's rounding (round half to even); several
/// computations depend on it to stay bit-identical with the original.
pub fn round_half_even(value: f64) -> f64 {
    value.round_ties_even()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_names_round_trip() {
        assert_eq!(get_tone_name(60), "C4");
        assert_eq!(name_to_tone("C4"), 60);
        assert_eq!(name_to_tone("Bb3"), 58);
        assert_eq!(name_to_tone("x"), -1);
    }

    #[test]
    fn tone_range_with_dash_is_parsed() {
        assert_eq!(try_parse_tone_range("C4-E4"), Some((60, 64)));
        assert_eq!(try_parse_tone_range("A#3"), Some((58, 58)));
        assert_eq!(try_parse_tone_range("bad"), None);
    }

    #[test]
    fn snap_divs_for_480() {
        assert_eq!(get_snap_divs(480), vec![4, 8, 16, 32, 64, 128, 6, 12, 24, 48, 96, 192, 384]);
    }

    #[test]
    fn banker_rounding_matches_dotnet() {
        assert_eq!(round_half_even(2.5), 2.0);
        assert_eq!(round_half_even(3.5), 4.0);
        assert_eq!(round_half_even(-2.5), -2.0);
        assert_eq!(round_half_even(2.4), 2.0);
    }
}

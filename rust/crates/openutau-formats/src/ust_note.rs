//! `Classic/UstNote.cs`: one note block of a UST file.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{bail, Result};
use openutau_core::ustx::{abbr, PitchPoint, PitchPointShape, UNote, UPitch, UTrack, UVibrato, UVoicePart};

use openutau_classic::ini::IniLine;
use openutau_classic::text::{format_double as format_f64, format_single as format_f32, parse_float, NEW_LINE};

#[derive(Clone, Debug, Default)]
pub(crate) struct UstNote {
    pub lyric: String,
    pub position: i32,
    pub duration: i32,
    pub note_num: i32,
    pub tempo: Option<f64>,
    pub velocity: Option<i32>,
    pub intensity: Option<i32>,
    pub modulation: Option<i32>,
    pub decay: Option<i32>,
    pub flags: Option<String>,
    pub filename: Option<String>,
    pub alias: Option<String>,
    pub pitch: Option<UPitch>,
    pub vibrato: Option<UVibrato>,
}

impl UstNote {
    pub fn rest(position: i32, duration: i32) -> Self {
        UstNote { position, duration, lyric: "R".into(), note_num: 60, ..Default::default() }
    }

    /// `note_index` locates the note's phonemes in `part`; spacer notes made for export have none.
    pub fn from_note(track: &UTrack, part: &UVoicePart, note: &UNote, note_index: Option<usize>) -> Self {
        let mut ust_note = UstNote {
            lyric: note.lyric.clone(),
            position: note.position,
            duration: note.duration,
            note_num: note.tone,
            pitch: Some(note.pitch.clone()),
            vibrato: Some(note.vibrato),
            ..Default::default()
        };
        let phoneme = note_index.and_then(|index| part.phonemes.iter().find(|p| p.parent == Some(index)));
        if let (Some(phoneme), Some(index)) = (phoneme, note_index) {
            let leading = &part.notes[part.notes[index].extends.unwrap_or(index)];
            let table = &track.exp_table;
            ust_note.velocity = Some(phoneme.get_expression(table, leading, abbr::VEL).0 as i32);
            ust_note.intensity = Some(phoneme.get_expression(table, leading, abbr::VOL).0 as i32);
            ust_note.modulation = Some(phoneme.get_expression(table, leading, abbr::MOD).0 as i32);
            ust_note.flags = Some(flags_to_string(&phoneme.resampler_flags(table, leading)));
            if let (Some(oto), Some(singer)) = (&phoneme.oto, &track.singer_ref) {
                if !oto.file.is_empty() {
                    let relative = openutau_core::format::ustx::relative_path(Path::new(&singer.location()), Path::new(&oto.file));
                    ust_note.filename = Some(relative);
                    ust_note.alias = Some(oto.alias.clone());
                }
            }
        }
        ust_note
    }

    pub fn write(&self, out: &mut String, for_plugin: bool) {
        let mut line = |text: String| {
            out.push_str(&text);
            out.push_str(NEW_LINE);
        };
        line(format!("Length={}", self.duration));
        line(format!("Lyric={}", self.lyric));
        line(format!("NoteNum={}", self.note_num));
        line("PreUtterance=".into());
        if let Some(tempo) = self.tempo {
            line(format!("Tempo={}", format_f64(tempo)));
        }
        if let Some(velocity) = self.velocity {
            line(format!("Velocity={velocity}"));
        }
        if let Some(intensity) = self.intensity {
            line(format!("Intensity={intensity}"));
        }
        if let Some(modulation) = self.modulation {
            line(format!("Modulation={modulation}"));
        }
        if let Some(flags) = self.flags.as_ref().filter(|f| !f.is_empty()) {
            line(format!("Flags={flags}"));
        }
        if for_plugin {
            if let Some(filename) = self.filename.as_ref().filter(|f| !f.is_empty()) {
                line(format!("@filename={filename}"));
            }
            if let Some(alias) = self.alias.as_ref().filter(|a| !a.is_empty()) {
                line(format!("@alias={alias}"));
            }
        }
        self.write_pitch(&mut line);
        if let Some(v) = self.vibrato.filter(|v| v.length() > 0.0) {
            line(format!(
                "VBR={},{},{},{},{},{},{}",
                format_f32(v.length()),
                format_f32(v.period()),
                format_f32(v.depth()),
                format_f32(v.fade_in()),
                format_f32(v.fade_out()),
                format_f32(v.shift()),
                format_f32(v.drift())
            ));
        }
    }

    fn write_pitch(&self, line: &mut impl FnMut(String)) {
        let Some(points) = self.pitch.as_ref().map(|p| &p.data).filter(|d| d.len() >= 2) else {
            return;
        };
        line(format!("PBS={};{}", format_f32(points[0].x), format_f32(points[0].y)));
        // Spline points have no UST shape and are left out of PBM, as in the original.
        let pbm: Vec<&str> = points
            .iter()
            .filter_map(|p| match p.shape {
                PitchPointShape::O => Some("r"),
                PitchPointShape::L => Some("s"),
                PitchPointShape::I => Some("j"),
                PitchPointShape::Io => Some(""),
                PitchPointShape::Sp => None,
            })
            .collect();
        let pbw: Vec<String> = points.windows(2).map(|w| format_f32(w[1].x - w[0].x)).collect();
        let pby: Vec<String> = points[1..].iter().map(|p| format_f32(p.y)).collect();
        line(format!("PBW={}", pbw.join(",")));
        line(format!("PBY={}", pby.join(",")));
        line(format!("PBM={}", pbm.join(",")));
    }

    /// Returns the tempo the block sets, if any.
    pub fn parse(&mut self, last_note_pos: i32, last_note_end: i32, lines: &[IniLine]) -> Result<Option<f32>> {
        let mut note_tempo = None;
        let (mut pbs, mut pbw, mut pby, mut pbm) = (None, None, None, None);
        let (mut delta, mut duration, mut length) = (None, None, None);
        for ini_line in lines {
            let Some((param, value)) = ini_line.line.split_once('=') else {
                bail!("Line does not match format <param>=<value>.\n{ini_line}");
            };
            let param = param.trim();
            let parsed = parse_ust_float(value);
            let float_value = parsed.unwrap_or(0.0);
            let mut error = false;
            match param {
                "Length" => {
                    error = parsed.is_none();
                    length = Some(float_value as i32);
                }
                "Delta" => {
                    error = parsed.is_none();
                    delta = Some(float_value as i32);
                }
                "Duration" => {
                    error = parsed.is_none();
                    duration = Some(float_value as i32);
                }
                "Lyric" => self.lyric = value.strip_prefix('?').unwrap_or(value).to_string(),
                "NoteNum" => {
                    error = parsed.is_none();
                    self.note_num = float_value as i32;
                }
                "Velocity" => {
                    error = parsed.is_none();
                    self.velocity = Some(float_value as i32);
                }
                "Intensity" => {
                    error = parsed.is_none();
                    self.intensity = Some(float_value as i32);
                }
                "Modulation" => {
                    error = parsed.is_none();
                    self.modulation = Some(float_value as i32);
                }
                "VoiceOverlap" | "PreUtterance" => error = parsed.is_none(),
                "Envelope" => self.parse_envelope(value),
                "VBR" => self.parse_vibrato(value),
                "PBS" => pbs = Some(value),
                "PBW" => pbw = Some(value),
                "PBY" => pby = Some(value),
                "PBM" => pbm = Some(value),
                "Tempo" => {
                    if parsed.is_some() {
                        note_tempo = Some(float_value);
                    }
                }
                "Flags" => self.flags = Some(value.to_string()),
                _ => {}
            }
            if error {
                bail!("Invalid {param}\n${ini_line}");
            }
        }
        // UST 2.0 places notes by Delta from the previous note's start, with Duration shorter than
        // Length when a rest follows; older USTs chain notes by Length.
        if let (Some(delta), Some(duration), Some(_)) = (delta, duration, length) {
            self.position = last_note_pos + delta;
            self.duration = duration;
        } else if let Some(length) = length {
            self.position = last_note_end;
            self.duration = length;
        }
        self.parse_pitch_bend(pbs, pbw, pby, pbm);
        Ok(note_tempo)
    }

    fn parse_envelope(&mut self, ust: &str) {
        let parts: Vec<f32> = ust.split(',').map(|s| parse_float(s).unwrap_or(-1.0)).collect();
        if parts.len() < 7 {
            return;
        }
        self.decay = Some(100 - parts[5] as i32);
    }

    fn parse_pitch_bend(&mut self, pbs: Option<&str>, pbw: Option<&str>, pby: Option<&str>, pbm: Option<&str>) {
        let is_given = |s: &Option<&str>| s.is_some_and(|s| !s.trim().is_empty());
        let mut pitch = self.pitch.clone().unwrap_or_default();
        let points = &mut pitch.data;

        if let Some(pbs) = pbs.filter(|_| is_given(&pbs)) {
            let parts: Vec<&str> = if pbs.contains(';') { pbs.split(';').collect() } else { pbs.split(',').collect() };
            let x = parts.first().and_then(|s| parse_ust_float(s)).unwrap_or(0.0);
            let y = parts.get(1).and_then(|s| parse_ust_float(s)).unwrap_or(0.0);
            let point = PitchPoint::new(x, y, PitchPointShape::Io);
            match points.first_mut() {
                Some(first) => *first = point,
                None => points.push(point),
            }
        }
        if points.is_empty() {
            return;
        }

        let parse_list = |s: Option<&str>| -> Vec<f32> {
            match s.filter(|s| !s.trim().is_empty()) {
                Some(s) => s.split(',').map(|v| parse_ust_float(v).unwrap_or(0.0)).collect(),
                None => Vec::new(),
            }
        };
        let mut x = points[0].x;
        let w = parse_list(pbw);
        let mut y = parse_list(pby);
        if !w.is_empty() || !y.is_empty() {
            let replace_widths_only = points.len() > 1 && points.len() - 1 == w.len() && y.is_empty();
            let replace_heights_only = points.len() > 1 && w.is_empty() && points.len() - 1 == y.len();
            if replace_widths_only {
                for (i, width) in w.iter().enumerate() {
                    x += width;
                    points[i + 1].x = x;
                }
            } else if replace_heights_only {
                for (i, height) in y.iter().enumerate() {
                    points[i + 1].y = *height;
                }
            } else {
                while w.len() > y.len() {
                    y.push(0.0);
                }
                points.truncate(1);
                for (width, height) in w.iter().zip(&y) {
                    x += width;
                    points.push(PitchPoint::new(x, *height, PitchPointShape::Io));
                }
            }
        }
        if let Some(pbm) = pbm.filter(|s| !s.trim().is_empty()) {
            for (point, mode) in points.iter_mut().zip(pbm.split(',')) {
                point.shape = match mode {
                    "r" => PitchPointShape::O,
                    "s" => PitchPointShape::L,
                    "j" => PitchPointShape::I,
                    _ => PitchPointShape::Io,
                };
            }
        }
        if points.len() > 1 {
            self.pitch = Some(pitch);
        }
    }

    fn parse_vibrato(&mut self, ust: &str) {
        let args: Vec<f32> = ust.split(',').map(|s| parse_float(s).unwrap_or(0.0)).collect();
        let mut vibrato = UVibrato::default();
        let setters: [fn(&mut UVibrato, f32); 7] = [
            UVibrato::set_length,
            UVibrato::set_period,
            UVibrato::set_depth,
            UVibrato::set_in,
            UVibrato::set_out,
            UVibrato::set_shift,
            UVibrato::set_drift,
        ];
        for (set, value) in setters.iter().zip(&args) {
            set(&mut vibrato, *value);
        }
        self.vibrato = Some(vibrato);
    }
}

/// `UstNote.ParseFloat`: an empty value reads as zero.
pub(crate) fn parse_ust_float(s: &str) -> Option<f32> {
    if s.is_empty() {
        return Some(0.0);
    }
    parse_float(s)
}

fn flags_to_string(flags: &[(String, Option<i32>, String)]) -> String {
    let mut text = String::new();
    for (flag, value, _) in flags {
        text.push_str(flag);
        if let Some(value) = value {
            let _ = write!(text, "{value}");
        }
    }
    text
}

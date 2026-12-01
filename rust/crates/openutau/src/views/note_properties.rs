//! `NotePropertiesControl`: the title, and the basic, portamento, vibrato and expressions
//! expanders, enabled with the first selected note's values, or disabled with the note
//! defaults while no note is selected.
//!
//! Fluent's Expander, TextBox, ComboBox, Slider and ToggleSwitch templates are not ported; the
//! offsets below were measured on the original at 100% scale, relative to the panel.

use gpui::{rgb, Corners, Rgba};
use openutau_core::api as phonemizer;
use openutau_core::ustx::{UNote, UProject, UVoicePart};
use openutau_core::util::music_math;
use openutau_core::util::note_presets::NotePresets;
use openutau_doc::commands::{ChangeNoteTuningCommand, PitchPointCommand, VibratoField, VibratoFieldCommand};
use openutau_doc::UCommand;

use crate::i18n::Strings;
use crate::theme::{line_height, Theme};
use crate::views::paint::{DrawList, DrawOp, Layer, Rect};

const FONT_SIZE: f32 = 12.0;
const SCROLL_TOP: f32 = 48.0;
const TITLE_PADDING: f32 = 4.0;
const EXPANDER_RIGHT_MARGIN: f32 = 4.0;
const EXPANDER_GAP: f32 = 4.0;
const HEADER_HEIGHT: f32 = 32.0;
const HEADER_TEXT_X: f32 = 8.0;
/// The content `StackPanel` inside the expander border.
const CONTENT_PADDING_X: f32 = 5.0;
const LABEL_PADDING: f32 = 4.0;
const CONTROL_HEIGHT: f32 = 20.0;
const TEXT_INSET_X: f32 = 4.0;
/// TextBox `MinWidth` overflows the 50 px column it is centred in.
const NUMBER_BOX_WIDTH: f32 = 64.0;
const SLIDER_THUMB: (f32, f32) = (20.0, 10.0);
const SLIDER_THUMB_FILL: (f32, f32) = (16.0, 6.0);
const TOGGLE_SWITCH: (f32, f32) = (40.0, 20.0);
const TOGGLE_CONTENT_GAP: f32 = 12.0;
const KNOB_RADIUS: f32 = 5.0;
/// `ScrollViewer` with `AllowAutoHide`: the collapsed scroll bar is a 2 px line inset from both ends.
const SCROLL_INDICATOR: (f32, f32) = (2.0, 16.0);

struct Colors {
    border: Rgba,
    header_border: Rgba,
    header_fill: Option<Rgba>,
    header_text: Rgba,
    box_border: Rgba,
    box_fill: Rgba,
    combo_border: Rgba,
    combo_fill: Rgba,
    button_fill: Rgba,
    text: Rgba,
    glyph: Rgba,
    toggle: Rgba,
    /// The slider track before the thumb, and after it.
    track_filled: Rgba,
    track: Rgba,
    thumb: Rgba,
    scroll_indicator: Rgba,
}

/// Fluent's light theme, measured on the original, with the panel enabled while a note is
/// selected.
fn colors(enabled: bool, theme: &Theme) -> Colors {
    if theme.is_dark_mode {
        return dark_colors(enabled, theme);
    }
    let common = Colors {
        border: rgb(0xCCCCCC),
        header_border: rgb(0xCCCCCC),
        header_fill: None,
        header_text: theme.foreground,
        box_border: rgb(0xB9B9B9),
        box_fill: rgb(0xD1D1D1),
        combo_border: rgb(0xB9B9B9),
        combo_fill: rgb(0xCCCCCC),
        button_fill: rgb(0xD0D0D0),
        text: rgb(0x757575),
        glyph: rgb(0x969696),
        toggle: rgb(0x909090),
        track_filled: rgb(0xCCCCCC),
        track: rgb(0xCCCCCC),
        thumb: rgb(0xCACACA),
        scroll_indicator: rgb(0x777777),
    };
    if !enabled {
        return common;
    }
    Colors {
        box_border: rgb(0xC4C4C4),
        box_fill: theme.background,
        combo_border: rgb(0xC4C4C4),
        combo_fill: theme.background,
        button_fill: rgb(0xCCCCCC),
        text: theme.foreground,
        glyph: rgb(0x757575),
        toggle: rgb(0xA6A6A6),
        track_filled: theme.system_accent,
        track: rgb(0x999999),
        thumb: theme.system_accent,
        ..common
    }
}

/// Fluent's dark theme, measured on the original like [`colors`]. The expander headers are
/// filled, with white text.
fn dark_colors(enabled: bool, theme: &Theme) -> Colors {
    let common = Colors {
        border: rgb(0x515055),
        header_border: rgb(0x454449),
        header_fill: Some(rgb(0x08080A)),
        header_text: rgb(0xFFFFFF),
        box_border: rgb(0x55525B),
        box_fill: rgb(0x2C2932),
        combo_border: rgb(0x636069),
        combo_fill: rgb(0x504F55),
        button_fill: rgb(0x2C2932),
        text: rgb(0x8D8C94),
        glyph: rgb(0x7B7A80),
        toggle: rgb(0x7B787F),
        track_filled: rgb(0x343138),
        track: rgb(0x343138),
        thumb: rgb(0x343233),
        scroll_indicator: rgb(0x8D8D8F),
    };
    if !enabled {
        return common;
    }
    Colors {
        box_border: rgb(0x54515A),
        box_fill: rgb(0x17151A),
        combo_border: rgb(0x54515A),
        combo_fill: theme.background,
        button_fill: rgb(0x504F55),
        text: rgb(0xFFFFFF),
        glyph: rgb(0x9F9CA5),
        toggle: rgb(0x868094),
        track_filled: theme.system_accent,
        track: rgb(0x7C7982),
        thumb: theme.system_accent,
        ..common
    }
}

enum Row {
    TextBox { label: &'static str, value: String },
    Button { label: &'static str, text: String },
    ComboBox { label: &'static str },
    SaveRemove,
    /// `track_shift`: rows whose TextBox keeps its style margin are 4 px taller, which moves
    /// the vertically centred slider 2 px below the box.
    Slider { label: &'static str, tag: SliderTag, value: f64, range: (f64, f64), reversed: bool, track_shift: f32 },
    Toggle { on: bool },
}

struct Expander {
    header: &'static str,
    content_height: f32,
    /// Each row's control top, from the top of the content.
    rows: Vec<(f32, Row)>,
}

/// What `NotePropertiesViewModel.OnSelectNotes` shows: the first selected note, or the note
/// defaults while nothing is selected.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteValues {
    pub lyric: String,
    pub phonemizer: String,
    pub tone: String,
    pub tuning: f64,
    /// `TuningFontWeight`: bold while any selected note is tuned.
    pub tuning_bold: bool,
    pub portamento_length: f64,
    pub portamento_start: f64,
    pub vibrato_enabled: bool,
    pub vibrato_length: f64,
    pub vibrato_period: f64,
    pub vibrato_depth: f64,
    pub vibrato_in: f64,
    pub vibrato_out: f64,
    pub vibrato_shift: f64,
    pub vibrato_drift: f64,
    pub vibrato_vol_link: f64,
}

impl NoteValues {
    pub fn defaults(presets: &NotePresets) -> Self {
        let portamento = &presets.default_portamento;
        let vibrato = &presets.default_vibrato;
        NoteValues {
            lyric: String::new(),
            phonemizer: "Default".into(),
            tone: String::new(),
            tuning: 0.0,
            tuning_bold: false,
            portamento_length: portamento.portamento_length as f64,
            portamento_start: portamento.portamento_start as f64,
            vibrato_enabled: false,
            vibrato_length: vibrato.vibrato_length as f64,
            vibrato_period: vibrato.vibrato_period as f64,
            vibrato_depth: vibrato.vibrato_depth as f64,
            vibrato_in: vibrato.vibrato_in as f64,
            vibrato_out: vibrato.vibrato_out as f64,
            vibrato_shift: vibrato.vibrato_shift as f64,
            vibrato_drift: vibrato.vibrato_drift as f64,
            vibrato_vol_link: vibrato.vibrato_vol_link as f64,
        }
    }

    pub fn of_note(note: &UNote, phonemizer: String, presets: &NotePresets) -> Self {
        let defaults = Self::defaults(presets);
        let (portamento_length, portamento_start) = match (note.pitch.data.first(), note.pitch.data.last()) {
            (Some(first), Some(last)) if note.pitch.data.len() >= 2 => ((last.x - first.x) as f64, first.x as f64),
            _ => (defaults.portamento_length, defaults.portamento_start),
        };
        let vibrato = &note.vibrato;
        NoteValues {
            lyric: note.lyric.clone(),
            phonemizer,
            tone: music_math::get_tone_name(note.tone),
            tuning: note.tuning as f64,
            tuning_bold: note.tuning != 0,
            portamento_length,
            portamento_start,
            vibrato_enabled: vibrato.length() != 0.0,
            vibrato_length: vibrato.length() as f64,
            vibrato_period: vibrato.period() as f64,
            vibrato_depth: vibrato.depth() as f64,
            vibrato_in: vibrato.fade_in() as f64,
            vibrato_out: vibrato.fade_out() as f64,
            vibrato_shift: vibrato.shift() as f64,
            vibrato_drift: vibrato.drift() as f64,
            vibrato_vol_link: vibrato.vol_link() as f64,
        }
    }
}

/// `PhonemizerOverrideText`: the note's own phonemizer, or the track's after "Default".
pub fn phonemizer_text(note: &UNote, track_phonemizer_id: &str) -> String {
    if note.lyric.starts_with('+') {
        return note_phonemizer_name(None);
    }
    match note.phonemizer_override.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => note_phonemizer_name(Some(id)),
        None if track_phonemizer_id.is_empty() => "Default".into(),
        None => format!("Default ({})", note_phonemizer_name(Some(track_phonemizer_id))),
    }
}

fn note_phonemizer_name(id: Option<&str>) -> String {
    let Some(id) = id else {
        return "Default".into();
    };
    let factory = phonemizer::all_factories().into_iter().find(|f| f.id == id || f.name == id || f.id.rsplit('.').next() == Some(id));
    match factory {
        Some(f) if !f.tag.is_empty() => f.tag,
        Some(f) if !f.language.is_empty() => f.language,
        Some(f) => f.to_string(),
        None => id.to_string(),
    }
}

pub struct PanelState {
    pub selected_count: usize,
    pub values: NoteValues,
}

/// The `Tag` of a fader `Slider`, which `SetNoteParams` dispatches on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderTag {
    Tuning,
    PortamentoLength,
    PortamentoStart,
    Vibrato(VibratoField),
}

impl SliderTag {
    /// `TickFrequency` with `IsSnapToTickEnabled`.
    fn tick(self) -> f64 {
        match self {
            SliderTag::Vibrato(_) => 0.1,
            _ => 1.0,
        }
    }
}

fn expanders(values: &NoteValues) -> Vec<Expander> {
    const STYLE_MARGIN_SHIFT: f32 = 2.0;
    let slider = |label, tag, value: f64, min, max| Row::Slider {
        label,
        tag,
        value,
        range: (min, max),
        reversed: false,
        track_shift: STYLE_MARGIN_SHIFT,
    };
    let vibrato = |field| SliderTag::Vibrato(field);
    let vibrato_rows = [
        Row::Slider {
            label: "notedefaults.vibrato.length",
            tag: vibrato(VibratoField::Length),
            value: values.vibrato_length,
            range: (0.0, 100.0),
            reversed: true,
            track_shift: STYLE_MARGIN_SHIFT,
        },
        slider("notedefaults.vibrato.period", vibrato(VibratoField::Period), values.vibrato_period, 5.0, 500.0),
        slider("notedefaults.vibrato.depth", vibrato(VibratoField::Depth), values.vibrato_depth, 5.0, 200.0),
        slider("notedefaults.vibrato.in", vibrato(VibratoField::FadeIn), values.vibrato_in, 0.0, 100.0),
        slider("notedefaults.vibrato.out", vibrato(VibratoField::FadeOut), values.vibrato_out, 0.0, 100.0),
        slider("notedefaults.vibrato.shift", vibrato(VibratoField::Shift), values.vibrato_shift, 0.0, 100.0),
        slider("notedefaults.vibrato.drift", vibrato(VibratoField::Drift), values.vibrato_drift, -100.0, 100.0),
        slider("notedefaults.vibrato.vollink", vibrato(VibratoField::VolumeLink), values.vibrato_vol_link, -100.0, 100.0),
    ];
    let mut vibrato_content = vec![
        (10.0, Row::Toggle { on: values.vibrato_enabled }),
        (38.0, Row::ComboBox { label: "notedefaults.preset" }),
        (63.0, Row::SaveRemove),
    ];
    vibrato_content.extend(vibrato_rows.into_iter().enumerate().map(|(i, row)| (87.0 + 24.0 * i as f32, row)));
    vec![
        Expander {
            header: "noteproperty.basic",
            content_height: 102.0,
            rows: vec![
                (4.0, Row::TextBox { label: "notedefaults.lyric", value: values.lyric.clone() }),
                (28.0, Row::Button { label: "noteproperty.phonemizer", text: values.phonemizer.clone() }),
                (53.0, Row::TextBox { label: "noteproperty.tone", value: values.tone.clone() }),
                (
                    76.0,
                    Row::Slider {
                        label: "noteproperty.tuning",
                        tag: SliderTag::Tuning,
                        value: values.tuning,
                        range: (-100.0, 100.0),
                        reversed: false,
                        track_shift: 0.0,
                    },
                ),
            ],
        },
        Expander {
            header: "notedefaults.portamento",
            content_height: 130.0,
            rows: vec![
                (6.0, Row::ComboBox { label: "notedefaults.preset" }),
                (31.0, Row::SaveRemove),
                (55.0, slider("notedefaults.portamento.length", SliderTag::PortamentoLength, values.portamento_length, 2.0, 320.0)),
                (
                    81.0,
                    Row::Slider {
                        label: "notedefaults.portamento.start",
                        tag: SliderTag::PortamentoStart,
                        value: values.portamento_start,
                        range: (-200.0, 200.0),
                        reversed: false,
                        track_shift: 0.0,
                    },
                ),
                (104.0, Row::ComboBox { label: "context.pitch.shape" }),
            ],
        },
        // The rows after the last slider (the long note check box and its minimum length) are
        // below the 650 px window; the content height matches the original's scroll bar.
        Expander { header: "notedefaults.vibrato", content_height: 361.0, rows: vibrato_content },
        Expander { header: "exps.caption", content_height: 0.0, rows: Vec::new() },
    ]
}

fn format_number(value: f64) -> String {
    format!("{value}")
}

pub fn paint_note_properties(
    list: &mut DrawList,
    area: Rect,
    state: &PanelState,
    theme: &Theme,
    strings: &Strings,
    measure: &dyn Fn(&str, f32) -> f32,
) {
    let colors = colors(state.selected_count > 0, theme);
    let mut panel = Layer::default();
    panel.rect(area, theme.background);
    let text_top = |top: f32, height: f32| top + ((height - line_height(FONT_SIZE)) / 2.0).round();
    let title = format!("{} ({} notes)", strings.get("noteproperty"), state.selected_count);
    panel.text(area.x + TITLE_PADDING, area.y + TITLE_PADDING, title, FONT_SIZE, theme.foreground);

    let viewport = viewport(area);
    let mut content = Layer::clipped(viewport);
    let left = area.x;
    let right = area.x + area.w - EXPANDER_RIGHT_MARGIN;
    let expanders = expanders(&state.values);
    let tops = expander_tops(viewport.y, &expanders);
    for (expander, &top) in expanders.iter().zip(&tops) {
        let header = Rect::new(left, top, right - left, HEADER_HEIGHT);
        match colors.header_fill {
            Some(fill) => filled_box(&mut content, header, fill, colors.header_border),
            None => stroke_rect(&mut content, header, colors.header_border),
        }
        content.text(left + HEADER_TEXT_X, text_top(top, HEADER_HEIGHT), strings.get(expander.header), FONT_SIZE, colors.header_text);
        let chevron_y = top + HEADER_HEIGHT / 2.0;
        let chevron = vec![(right - 32.0, chevron_y + 2.5), (right - 25.5, chevron_y - 4.0), (right - 19.0, chevron_y + 2.5)];
        content.ops.push(DrawOp::Polyline { points: chevron, width: 1.0, color: colors.header_text });

        let content_top = top + HEADER_HEIGHT;
        if expander.content_height > 0.0 {
            let body = Rect::new(left, content_top - 1.0, right - left, expander.content_height + 1.0);
            stroke_rect(&mut content, body, colors.border);
        }
        let inner_left = left + CONTENT_PADDING_X;
        let inner_right = right - CONTENT_PADDING_X;
        for (offset, row) in &expander.rows {
            let row_top = content_top + offset;
            let label_x = inner_left + LABEL_PADDING;
            let label_top = text_top(row_top, CONTROL_HEIGHT);
            let label = match row {
                Row::TextBox { label, .. } | Row::Button { label, .. } | Row::ComboBox { label } | Row::Slider { label, .. } => Some(*label),
                Row::SaveRemove | Row::Toggle { .. } => None,
            };
            if let Some(key) = label {
                let bold = state.values.tuning_bold && matches!(row, Row::Slider { tag: SliderTag::Tuning, .. });
                let text = strings.get(key).to_string().into();
                content.ops.push(DrawOp::Text { x: label_x, y: label_top, text, size: FONT_SIZE, color: theme.foreground, bold });
            }
            match row {
                Row::TextBox { value, .. } => {
                    let field = Rect::new(inner_left + 143.0, row_top, inner_right - inner_left - 143.0, CONTROL_HEIGHT);
                    text_box(&mut content, field, value, &colors, label_top);
                }
                Row::Button { text, .. } => {
                    let button = Rect::new(inner_left + 143.0, row_top, inner_right - inner_left - 143.0, CONTROL_HEIGHT);
                    content.rect(button, colors.button_fill);
                    content.text(button.x + TEXT_INSET_X, label_top, text.clone(), FONT_SIZE, colors.text);
                }
                Row::ComboBox { .. } => {
                    let combo = Rect::new(inner_left + 143.0, row_top, inner_right - inner_left - 143.0, CONTROL_HEIGHT);
                    filled_box(&mut content, combo, colors.combo_fill, colors.combo_border);
                    let (cx, cy) = (combo.x + combo.w - 16.5, row_top + 9.0);
                    let points = vec![(cx - 5.5, cy - 2.5), (cx, cy + 3.0), (cx + 5.5, cy - 2.5)];
                    content.ops.push(DrawOp::Polyline { points, width: 1.0, color: colors.glyph });
                }
                Row::SaveRemove => {
                    let column = (inner_right - inner_left - 143.0 - 20.0) / 2.0;
                    for (i, key) in ["button.save", "button.remove"].into_iter().enumerate() {
                        let x = (inner_left + 143.0 + i as f32 * (column + 20.0)).round();
                        let button = Rect::new(x, row_top, column.round(), CONTROL_HEIGHT);
                        content.rect(button, colors.button_fill);
                        let text = strings.get(key);
                        let text_x = button.x + ((button.w - measure(text, FONT_SIZE)) / 2.0).round();
                        content.text(text_x, label_top, text, FONT_SIZE, colors.text);
                    }
                }
                Row::Slider { value, range, reversed, track_shift, .. } => {
                    let column_x = inner_left + 150.0;
                    let field = Rect::new(column_x + (50.0 - NUMBER_BOX_WIDTH) / 2.0, row_top, NUMBER_BOX_WIDTH, CONTROL_HEIGHT);
                    text_box(&mut content, field, &format_number(*value), &colors, label_top);
                    let track = slider_track(inner_left, inner_right, row_top, *track_shift);
                    slider(&mut content, track, *value, *range, *reversed, &colors, theme.background);
                }
                Row::Toggle { on } => {
                    let switch = toggle_switch(inner_left, row_top);
                    let (fill, knob_color, knob_x) = if *on {
                        (colors.thumb, theme.background, switch.x + switch.w - 5.0 - 2.0 * KNOB_RADIUS)
                    } else {
                        (theme.background, colors.toggle, switch.x + 5.0)
                    };
                    let border = if *on { colors.thumb } else { colors.toggle };
                    content.ops.push(DrawOp::Quad {
                        rect: switch,
                        color: fill,
                        radius: Corners::all(TOGGLE_SWITCH.1 / 2.0),
                        border: Some((1.0, border)),
                    });
                    let knob = Rect::new(knob_x, row_top + 5.0, 2.0 * KNOB_RADIUS, 2.0 * KNOB_RADIUS);
                    content.ops.push(DrawOp::Quad { rect: knob, color: knob_color, radius: Corners::all(KNOB_RADIUS), border: None });
                    let text_x = switch.x + switch.w + TOGGLE_CONTENT_GAP;
                    let text_color = if state.selected_count > 0 { theme.foreground } else { colors.toggle };
                    let text = strings.get(if *on { "button.on" } else { "button.off" });
                    content.text(text_x, label_top, text, FONT_SIZE, text_color);
                }
            }
        }
    }
    let content_bottom = match (expanders.last(), tops.last()) {
        (Some(last), Some(top)) => top + HEADER_HEIGHT + last.content_height,
        _ => viewport.y,
    };
    scroll_indicator(&mut content, viewport, content_bottom - viewport.y, colors.scroll_indicator);
    list.layers.push(panel);
    list.layers.push(content);
}

fn viewport(area: Rect) -> Rect {
    Rect::new(area.x, area.y + SCROLL_TOP, area.w, area.h - SCROLL_TOP)
}

fn expander_tops(first_top: f32, expanders: &[Expander]) -> Vec<f32> {
    let mut top = first_top;
    expanders
        .iter()
        .map(|expander| {
            let this_top = top;
            top += HEADER_HEIGHT + expander.content_height + EXPANDER_GAP;
            this_top
        })
        .collect()
}

fn slider_track(inner_left: f32, inner_right: f32, row_top: f32, track_shift: f32) -> Rect {
    let column_x = inner_left + 150.0;
    Rect::new(column_x + 70.0, row_top + track_shift, inner_right - column_x - 70.0, CONTROL_HEIGHT)
}

fn toggle_switch(inner_left: f32, row_top: f32) -> Rect {
    Rect::new(inner_left, row_top, TOGGLE_SWITCH.0, TOGGLE_SWITCH.1)
}

#[derive(Clone, Copy, Debug)]
pub struct SliderHit {
    pub tag: SliderTag,
    pub track: Rect,
    pub range: (f64, f64),
    pub reversed: bool,
}

impl SliderHit {
    /// The value at a pointer x, snapped to the slider's ticks: the thumb centre follows the
    /// pointer between the track ends.
    pub fn value_at(&self, x: f32) -> f64 {
        let travel = self.track.w - SLIDER_THUMB.0;
        let mut fraction = ((x - self.track.x - SLIDER_THUMB.0 / 2.0) / travel).clamp(0.0, 1.0) as f64;
        if self.reversed {
            fraction = 1.0 - fraction;
        }
        let value = self.range.0 + fraction * (self.range.1 - self.range.0);
        let tick = self.tag.tick();
        ((value / tick).round() * tick * 10.0).round() / 10.0
    }
}

#[derive(Clone, Copy, Debug)]
pub enum PanelHit {
    Slider(SliderHit),
    VibratoToggle,
}

/// `SetNoteParams` for a slider value: the commands for the selected notes, first note first.
pub fn slider_commands(
    project: &UProject,
    part: &UVoicePart,
    selection: &[&UNote],
    tag: SliderTag,
    value: f64,
    presets: &NotePresets,
) -> Vec<Box<dyn UCommand>> {
    let part_id = part.id;
    let ids = || selection.iter().map(|n| n.id).collect::<Vec<_>>();
    let mut commands: Vec<Box<dyn UCommand>> = vec![];
    match tag {
        SliderTag::Tuning => {
            let tuning = vec![value as i32; selection.len()];
            commands.push(Box::new(ChangeNoteTuningCommand::new(project, part_id, ids(), tuning)));
        }
        SliderTag::PortamentoLength => {
            let length = value as f32;
            for note in selection {
                let data = &note.pitch.data;
                let Some(first) = data.first().filter(|_| data.len() >= 2) else {
                    continue;
                };
                let old_length = data[data.len() - 1].x - first.x;
                if old_length <= 0.0 {
                    continue;
                }
                let scale = length / old_length;
                for (index, point) in data.iter().enumerate().skip(1) {
                    let delta_x = first.x + (point.x - first.x) * scale - point.x;
                    if delta_x != 0.0 {
                        commands.push(Box::new(PitchPointCommand::move_point(part_id, note.id, index, delta_x, 0.0)));
                    }
                }
            }
        }
        SliderTag::PortamentoStart => {
            let old_start = selection
                .first()
                .and_then(|n| n.pitch.data.first())
                .map_or(presets.default_portamento.portamento_start as f32, |p| p.x);
            let delta_x = value as f32 - old_start;
            if delta_x != 0.0 {
                for note in selection {
                    for index in 0..note.pitch.data.len() {
                        commands.push(Box::new(PitchPointCommand::move_point(part_id, note.id, index, delta_x, 0.0)));
                    }
                }
            }
        }
        SliderTag::Vibrato(VibratoField::Length) => {
            for (i, note) in selection.iter().enumerate() {
                let too_short = presets.auto_vibrato_toggle && note.duration < presets.auto_vibrato_note_duration;
                if i > 0 && too_short {
                    if note.vibrato.length() != 0.0 {
                        commands.push(Box::new(VibratoFieldCommand::new(project, part_id, note.id, VibratoField::Length, 0.0)));
                    }
                } else {
                    commands.push(Box::new(VibratoFieldCommand::new(project, part_id, note.id, VibratoField::Length, value as f32)));
                }
            }
        }
        SliderTag::Vibrato(field) => {
            for note in selection {
                commands.push(Box::new(VibratoFieldCommand::new(project, part_id, note.id, field, value as f32)));
            }
        }
    }
    commands
}

/// `SetVibratoEnable`: the toggle turns the vibrato off, or back on at the default length.
pub fn vibrato_toggle_commands(project: &UProject, part: &UVoicePart, selection: &[&UNote], presets: &NotePresets) -> Vec<Box<dyn UCommand>> {
    let Some(first) = selection.first() else {
        return vec![];
    };
    let was_enabled = first.vibrato.length() != 0.0;
    let default_length = presets.default_vibrato.vibrato_length;
    let mut commands: Vec<Box<dyn UCommand>> = vec![];
    for (i, note) in selection.iter().enumerate() {
        let too_short = presets.auto_vibrato_toggle && note.duration < presets.auto_vibrato_note_duration;
        let length = if was_enabled || (i > 0 && too_short) { 0.0 } else { default_length };
        if note.vibrato.length() != length {
            commands.push(Box::new(VibratoFieldCommand::new(project, part.id, note.id, VibratoField::Length, length)));
        }
    }
    commands
}

pub fn hit_test(area: Rect, values: &NoteValues, x: f32, y: f32) -> Option<PanelHit> {
    let viewport = viewport(area);
    if !viewport.contains(x, y) {
        return None;
    }
    let inner_left = area.x + CONTENT_PADDING_X;
    let inner_right = area.x + area.w - EXPANDER_RIGHT_MARGIN - CONTENT_PADDING_X;
    let expanders = expanders(values);
    let tops = expander_tops(viewport.y, &expanders);
    for (expander, top) in expanders.iter().zip(tops) {
        for (offset, row) in &expander.rows {
            let row_top = top + HEADER_HEIGHT + offset;
            match row {
                Row::Slider { tag, range, reversed, track_shift, .. } => {
                    let track = slider_track(inner_left, inner_right, row_top, *track_shift);
                    if track.contains(x, y) {
                        return Some(PanelHit::Slider(SliderHit { tag: *tag, track, range: *range, reversed: *reversed }));
                    }
                }
                Row::Toggle { .. } if toggle_switch(inner_left, row_top).contains(x, y) => return Some(PanelHit::VibratoToggle),
                _ => {}
            }
        }
    }
    None
}

fn stroke_rect(layer: &mut Layer, rect: Rect, color: Rgba) {
    layer.ops.push(DrawOp::Quad { rect, color: gpui::rgba(0), radius: Corners::default(), border: Some((1.0, color)) });
}

fn filled_box(layer: &mut Layer, rect: Rect, fill: Rgba, border: Rgba) {
    layer.ops.push(DrawOp::Quad { rect, color: fill, radius: Corners::default(), border: Some((1.0, border)) });
}

fn text_box(layer: &mut Layer, rect: Rect, value: &str, colors: &Colors, text_top: f32) {
    filled_box(layer, rect, colors.box_fill, colors.box_border);
    if !value.is_empty() {
        layer.text(rect.x + TEXT_INSET_X, text_top, value.to_string(), FONT_SIZE, colors.text);
    }
}

/// The `fader` Slider: a 2 px track through the row middle, and a thumb with a 2 px border of
/// the background that cuts the track either side.
fn slider(layer: &mut Layer, track: Rect, value: f64, range: (f64, f64), reversed: bool, colors: &Colors, background: Rgba) {
    let middle = track.y + track.h / 2.0;
    let mut fraction = ((value - range.0) / (range.1 - range.0)).clamp(0.0, 1.0) as f32;
    if reversed {
        fraction = 1.0 - fraction;
    }
    let thumb_x = (track.x + fraction * (track.w - SLIDER_THUMB.0)).round();
    let thumb_center = thumb_x + SLIDER_THUMB.0 / 2.0;
    // A reversed slider fills from the right end.
    let (filled_from, filled_to) = if reversed { (thumb_center, track.x + track.w) } else { (track.x, thumb_center) };
    layer.rect(Rect::new(track.x, middle - 1.0, track.w, 2.0), colors.track);
    layer.rect(Rect::new(filled_from, middle - 1.0, filled_to - filled_from, 2.0), colors.track_filled);
    let thumb = Rect::new(thumb_x, middle - SLIDER_THUMB.1 / 2.0, SLIDER_THUMB.0, SLIDER_THUMB.1);
    layer.rect(thumb, background);
    let inset_x = (SLIDER_THUMB.0 - SLIDER_THUMB_FILL.0) / 2.0;
    let inset_y = (SLIDER_THUMB.1 - SLIDER_THUMB_FILL.1) / 2.0;
    layer.rect(Rect::new(thumb.x + inset_x, thumb.y + inset_y, SLIDER_THUMB_FILL.0, SLIDER_THUMB_FILL.1), colors.thumb);
}

fn scroll_indicator(layer: &mut Layer, viewport: Rect, content_height: f32, color: Rgba) {
    if content_height <= viewport.h {
        return;
    }
    let (width, inset) = SCROLL_INDICATOR;
    let track = viewport.h - 2.0 * inset;
    let length = (track * viewport.h / content_height).round();
    let x = viewport.x + viewport.w - EXPANDER_RIGHT_MARGIN;
    layer.rect(Rect::new(x, viewport.y + inset, width, length), color);
}

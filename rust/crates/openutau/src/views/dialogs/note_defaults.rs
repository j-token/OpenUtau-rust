//! `NoteDefaultsDialog`: the lyric, portamento, pitch shape and vibrato new notes get, and
//! the presets of the last two. Every change is saved to the note presets file at once.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    canvas, div, prelude::*, px, AnyElement, App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollHandle, SharedString, UTF16Selection,
    Window,
};
use openutau_core::util::note_presets::{self, NotePresets, PortamentoPreset, VibratoPreset};
use openutau_core::util::path_manager::PathManager;

use super::drop_down::{self, DropDown};
use super::text_box::{TextBox, TextBoxKey};
use super::type_in::{self, TypeInOptions};
use super::widgets::{
    button, centered, check_box, combo_box, label, slider_enabled, slider_value_at, text_line_height, BoundsCell, ClickHandler, Look,
    FONT_SIZE,
};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const WIDTH: f32 = 600.0;
const HEIGHT: f32 = 560.0;
const STACK_MARGIN: f32 = 5.0;
/// `HeaderedContentControl.groupbox`: margin 5, the border 8 px below the header's top,
/// padding 12,12,12,8 inside a 1 px border with radius 3.
const GROUP_MARGIN: f32 = 5.0;
const GROUP_BORDER_TOP: f32 = 8.0;
const GROUP_PADDING: (f32, f32, f32, f32) = (12.0, 12.0, 12.0, 8.0);
const GROUP_RADIUS: f32 = 3.0;
const HEADER_LEFT: f32 = 5.0;
const HEADER_PADDING_X: f32 = 2.0;
/// The Fluent `Label` padding.
const LABEL_PADDING: f32 = 4.0;
/// A row with only a `Label` and a check box, measured on the original.
const LABEL_ROW: f32 = 23.0;
const CHECK_BOX_SIZE: f32 = 20.0;
/// A text box with its bottom margin, and a combo box or button with margin 0,4.
const TEXT_ROW: f32 = 24.0;
const COMBO_ROW: f32 = 28.0;
const CONTROL_MARGIN_Y: f32 = 4.0;
const COLUMN_GAP: f32 = 20.0;
const LABEL_COLUMN: f32 = 173.0;
const FADER_LABEL_COLUMN: f32 = 180.0;
const FADER_EDITOR: f32 = 50.0;
const PRESET_BUTTON: f32 = 80.0;
/// The halves of the fade in and out row: `ColumnDefinitions="70,10,40,20,*"`.
const FADE_LABEL_COLUMN: f32 = 70.0;
const FADE_EDITOR_GAP: f32 = 10.0;
const FADE_EDITOR: f32 = 40.0;
/// The slider track is centred in a 24 px row; `slider` draws in 20.
const SLIDER_TOP: f32 = 2.0;

const PITCH_SHAPES: [&str; 5] =
    ["context.pitch.easeinout", "context.pitch.linear", "context.pitch.easein", "context.pitch.easeout", "context.pitch.smooth"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    PortamentoLength,
    PortamentoStart,
    VibratoLength,
    VibratoPeriod,
    VibratoDepth,
    VibratoIn,
    VibratoOut,
    VibratoShift,
    VibratoDrift,
    VibratoVolLink,
    AutoVibratoLength,
}

const FIELDS: [Field; 11] = [
    Field::PortamentoLength,
    Field::PortamentoStart,
    Field::VibratoLength,
    Field::VibratoPeriod,
    Field::VibratoDepth,
    Field::VibratoIn,
    Field::VibratoOut,
    Field::VibratoShift,
    Field::VibratoDrift,
    Field::VibratoVolLink,
    Field::AutoVibratoLength,
];

impl Field {
    /// The slider's minimum, maximum and tick frequency.
    fn range(self) -> (f64, f64, f64) {
        match self {
            Field::PortamentoLength => (2.0, 320.0, 1.0),
            Field::PortamentoStart => (-200.0, 200.0, 1.0),
            Field::VibratoLength | Field::VibratoIn | Field::VibratoOut | Field::VibratoShift => (0.0, 100.0, 0.1),
            Field::VibratoPeriod => (5.0, 500.0, 0.1),
            Field::VibratoDepth => (5.0, 200.0, 0.1),
            Field::VibratoDrift | Field::VibratoVolLink => (-100.0, 100.0, 0.1),
            Field::AutoVibratoLength => (10.0, 1920.0, 1.0),
        }
    }

    /// An `IntEditor`, which takes only whole numbers; the others are `FloatEditor`s.
    fn is_integer(self) -> bool {
        matches!(self, Field::PortamentoLength | Field::PortamentoStart)
    }

    fn label(self) -> &'static str {
        match self {
            Field::PortamentoLength => "notedefaults.portamento.length",
            Field::PortamentoStart => "notedefaults.portamento.start",
            Field::VibratoLength => "notedefaults.vibrato.length",
            Field::VibratoPeriod => "notedefaults.vibrato.period",
            Field::VibratoDepth => "notedefaults.vibrato.depth",
            Field::VibratoIn => "notedefaults.vibrato.in",
            Field::VibratoOut => "notedefaults.vibrato.out",
            Field::VibratoShift => "notedefaults.vibrato.shift",
            Field::VibratoDrift => "notedefaults.vibrato.drift",
            Field::VibratoVolLink => "notedefaults.vibrato.vollink",
            Field::AutoVibratoLength => "notedefaults.vibrato.autominlength",
        }
    }

    fn get(self, presets: &NotePresets) -> f64 {
        let vibrato = &presets.default_vibrato;
        match self {
            Field::PortamentoLength => presets.default_portamento.portamento_length as f64,
            Field::PortamentoStart => presets.default_portamento.portamento_start as f64,
            Field::VibratoLength => vibrato.vibrato_length as f64,
            Field::VibratoPeriod => vibrato.vibrato_period as f64,
            Field::VibratoDepth => vibrato.vibrato_depth as f64,
            Field::VibratoIn => vibrato.vibrato_in as f64,
            Field::VibratoOut => vibrato.vibrato_out as f64,
            Field::VibratoShift => vibrato.vibrato_shift as f64,
            Field::VibratoDrift => vibrato.vibrato_drift as f64,
            Field::VibratoVolLink => vibrato.vibrato_vol_link as f64,
            Field::AutoVibratoLength => presets.auto_vibrato_note_duration as f64,
        }
    }

    /// The editor text of `value`, as C#'s `int` and `float` `ToString` write it.
    fn text(self, value: f64) -> String {
        if self.is_integer() || self == Field::AutoVibratoLength {
            (value as i32).to_string()
        } else {
            (value as f32).to_string()
        }
    }

    fn parse(self, text: &str) -> Option<f64> {
        let text = text.trim();
        if self.is_integer() {
            text.parse::<i32>().ok().map(f64::from)
        } else {
            text.parse::<f32>().ok().filter(|v| v.is_finite()).map(f64::from)
        }
    }
}

/// `Math.Round(x, 1)`, which rounds halves to even.
fn round_tenth(value: f32) -> f32 {
    (value * 10.0).round_ties_even() / 10.0
}

/// Stores `value` the way the view model's subscriptions do: vibrato values are clamped to
/// the slider ranges, and fade in and fade out are kept from adding up to more than 100.
/// Returns the other field a change of fade in or out moved.
fn set_field(presets: &mut NotePresets, field: Field, value: f64) -> Option<Field> {
    let value = value as f32;
    let vibrato = &mut presets.default_vibrato;
    match field {
        Field::PortamentoLength => presets.default_portamento.portamento_length = value as i32,
        Field::PortamentoStart => presets.default_portamento.portamento_start = value as i32,
        Field::VibratoLength => vibrato.vibrato_length = value.clamp(0.0, 100.0),
        Field::VibratoPeriod => vibrato.vibrato_period = value.clamp(5.0, 500.0),
        Field::VibratoDepth => vibrato.vibrato_depth = value.clamp(5.0, 200.0),
        Field::VibratoIn => {
            vibrato.vibrato_in = value.clamp(0.0, 100.0);
            let out = round_tenth(vibrato.vibrato_out.min(100.0 - vibrato.vibrato_in));
            if out != vibrato.vibrato_out {
                vibrato.vibrato_out = out;
                return Some(Field::VibratoOut);
            }
        }
        Field::VibratoOut => {
            vibrato.vibrato_out = value.clamp(0.0, 100.0);
            let fade_in = round_tenth(vibrato.vibrato_in.min(100.0 - vibrato.vibrato_out));
            if fade_in != vibrato.vibrato_in {
                vibrato.vibrato_in = fade_in;
                return Some(Field::VibratoIn);
            }
        }
        Field::VibratoShift => vibrato.vibrato_shift = value.clamp(0.0, 100.0),
        Field::VibratoDrift => vibrato.vibrato_drift = value.clamp(-100.0, 100.0),
        Field::VibratoVolLink => vibrato.vibrato_vol_link = value.clamp(-100.0, 100.0),
        Field::AutoVibratoLength => presets.auto_vibrato_note_duration = value.max(10.0) as i32,
    }
    None
}

/// The default vibrato after applying `preset`, clamped to the slider ranges.
fn applied_vibrato(preset: &VibratoPreset, name: &str) -> VibratoPreset {
    VibratoPreset::new(
        name,
        preset.vibrato_length.clamp(0.0, 100.0),
        preset.vibrato_period.clamp(5.0, 500.0),
        preset.vibrato_depth.clamp(5.0, 200.0),
        preset.vibrato_in.clamp(0.0, 100.0),
        preset.vibrato_out.clamp(0.0, 100.0),
        preset.vibrato_shift.clamp(0.0, 100.0),
        preset.vibrato_drift.clamp(-100.0, 100.0),
        preset.vibrato_vol_link.clamp(-100.0, 100.0),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Input {
    Lyric,
    SplittedLyric,
    Field(Field),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Combo {
    Portamento,
    PitchShape,
    Vibrato,
}

pub struct NoteDefaultsDialog {
    look: Look,
    focus: FocusHandle,
    scroll: ScrollHandle,
    lyric: TextBox,
    splitted_lyric: TextBox,
    editors: HashMap<Field, TextBox>,
    input: Option<Input>,
    input_bounds: HashMap<Input, BoundsCell>,
    slider_bounds: HashMap<Field, BoundsCell>,
    dragging: Option<Field>,
    combo_bounds: HashMap<Combo, BoundsCell>,
    open_combo: Option<Combo>,
    /// The presets last applied, which Remove deletes. They start as the defaults
    /// themselves, which are no item of the lists.
    applied_portamento: Option<usize>,
    applied_vibrato: Option<usize>,
}

pub fn open(owner: &Window, cx: &mut App, look: Look) {
    let dialog = DialogOptions {
        title: look.get("pianoroll.menu.notedefaults"),
        size: (WIDTH, HEIGHT),
        resizable: true,
        placement: Placement::CenterScreen,
    };
    super::open_dialog(owner, cx, dialog, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let presets = note_presets::current();
        let mut dialog = NoteDefaultsDialog {
            look,
            focus,
            scroll: ScrollHandle::new(),
            lyric: TextBox::new(&presets.default_lyric),
            splitted_lyric: TextBox::new(&presets.splitted_lyric),
            editors: HashMap::new(),
            input: None,
            input_bounds: HashMap::new(),
            slider_bounds: HashMap::new(),
            dragging: None,
            combo_bounds: HashMap::new(),
            open_combo: None,
            applied_portamento: None,
            applied_vibrato: None,
        };
        dialog.reload_editors(&presets);
        dialog
    });
}

fn change(edit: impl FnOnce(&mut NotePresets)) {
    let mut presets = (*note_presets::current()).clone();
    edit(&mut presets);
    note_presets::set(presets);
    note_presets::save(&PathManager::inst().note_presets_file_path());
}

impl NoteDefaultsDialog {
    fn reload_editors(&mut self, presets: &NotePresets) {
        for field in FIELDS {
            self.reload_editor(field, presets);
        }
    }

    fn reload_editor(&mut self, field: Field, presets: &NotePresets) {
        let text = field.text(field.get(presets));
        self.editors.entry(field).or_default().text = text;
    }

    fn set_value(&mut self, field: Field, value: f64) {
        let mut moved = None;
        change(|presets| moved = set_field(presets, field, value));
        if let Some(moved) = moved {
            self.reload_editor(moved, &note_presets::current());
        }
    }

    fn drag_slider(&mut self, field: Field, x: Pixels, cx: &mut Context<Self>) {
        let (min, max, tick) = field.range();
        let Some(value) = self.slider_bounds.get(&field).and_then(|probe| slider_value_at(probe, x, min, max, tick)) else {
            return;
        };
        if (field.get(&note_presets::current()) - value).abs() > f64::EPSILON {
            self.set_value(field, value);
            self.reload_editor(field, &note_presets::current());
            cx.notify();
        }
    }

    fn text_box(&self, input: Input) -> Option<&TextBox> {
        match input {
            Input::Lyric => Some(&self.lyric),
            Input::SplittedLyric => Some(&self.splitted_lyric),
            Input::Field(field) => self.editors.get(&field),
        }
    }

    fn text_box_mut(&mut self, input: Input) -> &mut TextBox {
        match input {
            Input::Lyric => &mut self.lyric,
            Input::SplittedLyric => &mut self.splitted_lyric,
            Input::Field(field) => self.editors.entry(field).or_default(),
        }
    }

    fn on_text_edited(&mut self, input: Input) {
        match input {
            Input::Lyric => {
                let text = self.lyric.text.clone();
                change(|presets| presets.default_lyric = text);
            }
            Input::SplittedLyric => {
                let text = self.splitted_lyric.text.clone();
                change(|presets| presets.splitted_lyric = text);
            }
            Input::Field(field) => {
                if let Some(value) = self.editors.get(&field).and_then(|editor| field.parse(&editor.text)) {
                    self.set_value(field, value);
                }
            }
        }
    }

    fn focus_input(&mut self, input: Input, x: f32, window: &Window) {
        self.blur_input();
        self.input = Some(input);
        let look = self.look;
        self.text_box_mut(input).click(x, window, &look);
    }

    /// An editor left with text that is no number shows its value again.
    fn blur_input(&mut self) {
        let Some(input) = self.input.take() else {
            return;
        };
        self.text_box_mut(input).focused = false;
        if let Input::Field(field) = input {
            if self.editors.get(&field).and_then(|editor| field.parse(&editor.text)).is_none() {
                self.reload_editor(field, &note_presets::current());
            }
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.input else {
            return;
        };
        match self.text_box_mut(input).key(event, cx) {
            TextBoxKey::Ignored => return,
            TextBoxKey::Edited => self.on_text_edited(input),
            TextBoxKey::Moved => {}
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn combo_items(&self, combo: Combo) -> (Vec<SharedString>, Option<usize>) {
        let presets = note_presets::current();
        match combo {
            Combo::Portamento => {
                (presets.portamento_presets.iter().map(|p| SharedString::from(p.name.clone())).collect(), self.applied_portamento)
            }
            Combo::Vibrato => (presets.vibrato_presets.iter().map(|p| SharedString::from(p.name.clone())).collect(), self.applied_vibrato),
            Combo::PitchShape => {
                let shape = usize::try_from(presets.default_pitch_shape).ok();
                (PITCH_SHAPES.iter().map(|key| SharedString::from(self.look.get(key))).collect(), shape)
            }
        }
    }

    fn select(&mut self, combo: Combo, index: usize) {
        self.open_combo = None;
        match combo {
            Combo::PitchShape => change(|presets| presets.default_pitch_shape = index as i32),
            Combo::Portamento => {
                let Some(preset) = note_presets::current().portamento_presets.get(index).cloned() else {
                    return;
                };
                self.applied_portamento = Some(index);
                change(|presets| {
                    presets.default_portamento.portamento_length = preset.portamento_length;
                    presets.default_portamento.portamento_start = preset.portamento_start;
                });
            }
            Combo::Vibrato => {
                let Some(preset) = note_presets::current().vibrato_presets.get(index).cloned() else {
                    return;
                };
                self.applied_vibrato = Some(index);
                change(|presets| presets.default_vibrato = applied_vibrato(&preset, &presets.default_vibrato.name));
            }
        }
        self.reload_editors(&note_presets::current());
    }

    fn save_preset(&mut self, combo: Combo, name: String, cx: &mut Context<Self>) {
        if name.is_empty() {
            return;
        }
        change(|presets| match combo {
            Combo::Portamento => {
                let current = &presets.default_portamento;
                let preset = PortamentoPreset::new(&name, current.portamento_length, current.portamento_start);
                presets.portamento_presets.push(preset);
            }
            Combo::Vibrato => {
                let preset = applied_vibrato(&presets.default_vibrato, &name);
                presets.vibrato_presets.push(preset);
            }
            Combo::PitchShape => {}
        });
        cx.notify();
    }

    fn remove_applied_preset(&mut self, combo: Combo, cx: &mut Context<Self>) {
        let applied = match combo {
            Combo::Portamento => self.applied_portamento.take(),
            Combo::Vibrato => self.applied_vibrato.take(),
            Combo::PitchShape => None,
        };
        let Some(index) = applied else {
            return;
        };
        change(|presets| match combo {
            Combo::Portamento if index < presets.portamento_presets.len() => {
                presets.portamento_presets.remove(index);
            }
            Combo::Vibrato if index < presets.vibrato_presets.len() => {
                presets.vibrato_presets.remove(index);
            }
            _ => {}
        });
        cx.notify();
    }

    fn ask_preset_name(&mut self, combo: Combo, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        let options = TypeInOptions { title: self.look.get("notedefaults.preset.namenew"), text: "", prompt: None, height: None };
        type_in::open(
            window,
            cx,
            self.look,
            options,
            Box::new(move |name, _, cx| {
                let _ = entity.update(cx, |this, cx| this.save_preset(combo, name, cx));
            }),
        );
    }

    /// `NotePresets.Reset()`: the built-in presets and default values.
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.blur_input();
        let presets = NotePresets::with_builtin_presets();
        note_presets::set(presets.clone());
        note_presets::save(&PathManager::inst().note_presets_file_path());
        self.lyric.text = presets.default_lyric.clone();
        self.splitted_lyric.text = presets.splitted_lyric.clone();
        self.reload_editors(&presets);
        self.applied_portamento = None;
        self.applied_vibrato = None;
        cx.notify();
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        let combo = self.open_combo?;
        let bounds = self.combo_bounds.get(&combo)?.get()?;
        let (items, selected) = self.combo_items(combo);
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.select(combo, index);
                cx.notify();
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.open_combo = None);
        Some(drop_down::combo_list(window, bounds, items, selected, drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }
}

impl EntityInputHandler for NoteDefaultsDialog {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.text_box(self.input?)?.text_for_range_utf16(range, adjusted))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.text_box(self.input?)?.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.text_box(self.input?)?.marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.input {
            self.text_box_mut(input).unmark_text();
        }
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.input else {
            return;
        };
        self.text_box_mut(input).replace_text_in_range(range, text);
        self.on_text_edited(input);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.input else {
            return;
        };
        self.text_box_mut(input).replace_and_mark_text_in_range(range, text, selected);
        self.on_text_edited(input);
        cx.notify();
    }

    fn bounds_for_range(&mut self, range: Range<usize>, element: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let look = self.look;
        Some(self.text_box(self.input?)?.bounds_for_range_utf16(range, element, window, &look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

/// A control placed at `left`, `width` wide, in a row of a `Grid`.
fn cell(left: f32, top: f32, width: f32, child: impl IntoElement) -> gpui::Div {
    div().absolute().left(px(left)).top(px(top)).w(px(width)).child(child)
}

/// The Fluent `TextBox` `MinWidth` of 64 is wider than the editor columns; Avalonia centres a
/// stretched control that does not fit its column.
const EDITOR_MIN_WIDTH: f32 = 64.0;

fn editor_cell(column_left: f32, column_width: f32, child: impl IntoElement) -> gpui::Div {
    let width = column_width.max(EDITOR_MIN_WIDTH);
    cell(column_left + (column_width - width) / 2.0, 0.0, width, child)
}

fn row(height: f32) -> gpui::Div {
    div().relative().flex_none().w_full().h(px(height))
}

impl NoteDefaultsDialog {
    fn label(&self, key: &'static str, row_height: f32) -> gpui::Div {
        let text = self.look.get(key);
        // Measured: a taller fallback-font line rises above the top padding by half its extra
        // height, rounded to a whole pixel, in every row, and further in rows too short for it.
        let line = text_line_height(text, FONT_SIZE);
        let fallback_rise = ((crate::theme::line_height(FONT_SIZE).round() - line) / 2.0).floor();
        let row_overflow = ((row_height - 2.0 * LABEL_PADDING - line) / 2.0).floor();
        let overflow = fallback_rise.min(row_overflow).min(0.0);
        let top = LABEL_PADDING + overflow;
        div().absolute().left(px(LABEL_PADDING)).top(px(top)).child(label(text, FONT_SIZE, self.look.theme.foreground))
    }

    fn text_box_element(&self, input: Input, enabled: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(text_box) = self.text_box(input) else {
            return div().into_any_element();
        };
        let probe = self.input_bounds.get(&input).cloned().unwrap_or_default();
        let mut element = div()
            .id(SharedString::from(format!("{input:?}")))
            .relative()
            .child(text_box.render_enabled(window, &self.look, enabled))
            .child(super::widgets::bounds_probe(probe.clone()));
        if !enabled {
            return element.into_any_element();
        }
        element = element.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.open_combo = None;
                let left = probe.get().map_or(0.0, |bounds| f32::from(bounds.origin.x));
                this.focus_input(input, f32::from(event.position.x) - left, window);
                cx.notify();
            }),
        );
        if self.input == Some(input) {
            let entity = cx.entity();
            let focus = self.focus.clone();
            element = element.child(
                canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                    .absolute()
                    .size_full(),
            );
        }
        element.into_any_element()
    }

    fn slider_element(&self, field: Field, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let (min, max, _) = field.range();
        let value = field.get(&note_presets::current());
        let probe = self.slider_bounds.get(&field).cloned().unwrap_or_default();
        let element = div()
            .id(SharedString::from(format!("slider-{field:?}")))
            .child(slider_enabled(value, min, max, &self.look, probe, enabled));
        if !enabled {
            return element.into_any_element();
        }
        element
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.blur_input();
                    this.open_combo = None;
                    this.dragging = Some(field);
                    this.drag_slider(field, event.position.x, cx);
                }),
            )
            .into_any_element()
    }

    /// `Grid ColumnDefinitions="180,20,50,20,*"`: label, editor and slider.
    fn fader_row(&self, field: Field, width: f32, enabled: bool, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let editor_left = FADER_LABEL_COLUMN + COLUMN_GAP;
        let slider_left = editor_left + FADER_EDITOR + COLUMN_GAP;
        row(TEXT_ROW)
            .child(self.label(field.label(), TEXT_ROW))
            .child(editor_cell(editor_left, FADER_EDITOR, self.text_box_element(Input::Field(field), enabled, window, cx)))
            .child(cell(slider_left, SLIDER_TOP, width - slider_left, self.slider_element(field, enabled, cx)))
    }

    /// One half of the fade row: `ColumnDefinitions="70,10,40,20,*"`.
    fn fade_half(&self, field: Field, left: f32, width: f32, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let editor_left = left + FADE_LABEL_COLUMN + FADE_EDITOR_GAP;
        let slider_left = editor_left + FADE_EDITOR + COLUMN_GAP;
        div()
            .absolute()
            .left(px(left))
            .top_0()
            .w(px(width))
            .h(px(TEXT_ROW))
            .child(self.label(field.label(), TEXT_ROW))
            .child(editor_cell(editor_left - left, FADE_EDITOR, self.text_box_element(Input::Field(field), true, window, cx)))
            .child(cell(slider_left - left, SLIDER_TOP, left + width - slider_left, self.slider_element(field, true, cx)))
    }

    fn combo(&self, combo: Combo, cx: &mut Context<Self>) -> impl IntoElement {
        let (items, selected) = self.combo_items(combo);
        let text = selected.and_then(|index| items.get(index)).map(|item| item.to_string()).unwrap_or_default();
        let probe = self.combo_bounds.get(&combo).cloned().unwrap_or_default();
        let on_click: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
            this.blur_input();
            this.open_combo = if this.open_combo == Some(combo) { None } else { Some(combo) };
            cx.notify();
        }));
        combo_box(SharedString::from(format!("{combo:?}")), &text, true, &self.look, probe, on_click)
    }

    /// `Grid ColumnDefinitions="173,20,*,20,80,20,80"`: the preset combo, Save and Remove.
    fn preset_row(&self, combo: Combo, width: f32, cx: &mut Context<Self>) -> gpui::Div {
        let combo_left = LABEL_COLUMN + COLUMN_GAP;
        let remove_left = width - PRESET_BUTTON;
        let save_left = remove_left - COLUMN_GAP - PRESET_BUTTON;
        let save: ClickHandler = Box::new(cx.listener(move |this, _, window, cx| this.ask_preset_name(combo, window, cx)));
        let remove: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| this.remove_applied_preset(combo, cx)));
        let look = &self.look;
        row(COMBO_ROW)
            .child(self.label("notedefaults.preset", COMBO_ROW))
            .child(cell(combo_left, CONTROL_MARGIN_Y, save_left - COLUMN_GAP - combo_left, self.combo(combo, cx)))
            .child(cell(save_left, CONTROL_MARGIN_Y, PRESET_BUTTON, button(format!("save-{combo:?}"), look.get("button.save"), true, look, save)))
            .child(cell(remove_left, CONTROL_MARGIN_Y, PRESET_BUTTON, button(format!("remove-{combo:?}"), look.get("button.remove"), true, look, remove)))
    }

    fn group(&self, header: &'static str, rows: Vec<gpui::Div>) -> gpui::Div {
        let theme = self.look.theme;
        let (left, top, right, bottom) = GROUP_PADDING;
        let border = div()
            .absolute()
            .top(px(GROUP_BORDER_TOP))
            .left_0()
            .right_0()
            .bottom_0()
            .rounded(px(GROUP_RADIUS))
            .border_1()
            .border_color(self.look.border());
        let header = div()
            .absolute()
            .left(px(HEADER_LEFT))
            .top_0()
            .px(px(HEADER_PADDING_X))
            .bg(theme.background)
            .child(label(self.look.get(header), FONT_SIZE, theme.foreground));
        div()
            .relative()
            .flex_none()
            .m(px(GROUP_MARGIN))
            .pt(px(GROUP_BORDER_TOP + 1.0 + top))
            .pl(px(1.0 + left))
            .pr(px(1.0 + right))
            .pb(px(1.0 + bottom))
            .child(border)
            .child(header)
            .child(div().flex().flex_col().children(rows))
    }
}

impl Render for NoteDefaultsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for field in FIELDS {
            self.slider_bounds.entry(field).or_default();
            self.input_bounds.entry(Input::Field(field)).or_default();
        }
        for input in [Input::Lyric, Input::SplittedLyric] {
            self.input_bounds.entry(input).or_default();
        }
        for combo in [Combo::Portamento, Combo::PitchShape, Combo::Vibrato] {
            self.combo_bounds.entry(combo).or_default();
        }
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);

        let look = self.look;
        let theme = look.theme;
        let presets = note_presets::current();
        let window_width = f32::from(window.viewport_size().width);
        let width = window_width - 2.0 * (STACK_MARGIN + GROUP_MARGIN + 1.0) - GROUP_PADDING.0 - GROUP_PADDING.2;
        let wide_left = LABEL_COLUMN + COLUMN_GAP;

        let lyric = vec![
            row(TEXT_ROW)
                .child(self.label("notedefaults.lyric.enter", TEXT_ROW))
                .child(cell(wide_left, 0.0, width - wide_left, self.text_box_element(Input::Lyric, true, window, cx))),
            row(TEXT_ROW)
                .child(self.label("notedefaults.lyric.knife", TEXT_ROW))
                .child(cell(wide_left, 0.0, width - wide_left, self.text_box_element(Input::SplittedLyric, true, window, cx))),
        ];
        let portamento = vec![
            self.preset_row(Combo::Portamento, width, cx),
            self.fader_row(Field::PortamentoLength, width, true, window, cx),
            self.fader_row(Field::PortamentoStart, width, true, window, cx),
            row(COMBO_ROW)
                .child(self.label("context.pitch.shape", COMBO_ROW))
                .child(cell(wide_left, CONTROL_MARGIN_Y, width - wide_left, self.combo(Combo::PitchShape, cx))),
        ];
        let half = (width - COLUMN_GAP) / 2.0;
        let auto_vibrato = presets.auto_vibrato_toggle;
        let toggle: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.blur_input();
            change(|presets| presets.auto_vibrato_toggle = !presets.auto_vibrato_toggle);
            cx.notify();
        }));
        let vibrato = vec![
            self.preset_row(Combo::Vibrato, width, cx),
            self.fader_row(Field::VibratoLength, width, true, window, cx),
            self.fader_row(Field::VibratoPeriod, width, true, window, cx),
            self.fader_row(Field::VibratoDepth, width, true, window, cx),
            row(TEXT_ROW)
                .child(self.fade_half(Field::VibratoIn, 0.0, half, window, cx))
                .child(self.fade_half(Field::VibratoOut, half + COLUMN_GAP, half, window, cx)),
            self.fader_row(Field::VibratoShift, width, true, window, cx),
            self.fader_row(Field::VibratoDrift, width, true, window, cx),
            self.fader_row(Field::VibratoVolLink, width, true, window, cx),
            row(LABEL_ROW)
                .child(self.label("notedefaults.vibrato.autotoggle", LABEL_ROW))
                .child(cell(wide_left, centered(LABEL_ROW, CHECK_BOX_SIZE), CHECK_BOX_SIZE, check_box("auto-vibrato", auto_vibrato, &look, toggle))),
            self.fader_row(Field::AutoVibratoLength, width, auto_vibrato, window, cx),
        ];
        let reset: ClickHandler = Box::new(cx.listener(|this, _, _, cx| this.reset(cx)));
        let reset = button("reset", look.get("notedefaults.reset"), true, &look, reset).my(px(CONTROL_MARGIN_Y));

        let content = div()
            .id("note-defaults-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .m(px(STACK_MARGIN))
                    .flex()
                    .flex_col()
                    .child(self.group("notedefaults.lyric", lyric))
                    .child(self.group("notedefaults.portamento", portamento))
                    .child(self.group("notedefaults.vibrato", vibrato))
                    .child(reset),
            );
        div()
            .id("note-defaults")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.blur_input();
                    this.open_combo = None;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if let Some(field) = this.dragging {
                    if event.pressed_button == Some(MouseButton::Left) {
                        this.drag_slider(field, event.position.x, cx);
                    } else {
                        this.dragging = None;
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = None))
            .child(content)
            .child(super::widgets::scroll_indicator(self.scroll.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raising_fade_in_lowers_fade_out_to_keep_the_sum_at_100() {
        let mut presets = NotePresets::default();
        presets.default_vibrato.vibrato_out = 30.0;

        let moved = set_field(&mut presets, Field::VibratoIn, 85.0);

        assert_eq!(moved, Some(Field::VibratoOut));
        assert_eq!(presets.default_vibrato.vibrato_in, 85.0);
        assert_eq!(presets.default_vibrato.vibrato_out, 15.0);
    }

    #[test]
    fn fades_within_100_leave_the_other_fade_alone() {
        let mut presets = NotePresets::default();
        presets.default_vibrato.vibrato_in = 20.0;

        let moved = set_field(&mut presets, Field::VibratoOut, 50.0);

        assert_eq!(moved, None);
        assert_eq!(presets.default_vibrato.vibrato_in, 20.0);
    }

    #[test]
    fn vibrato_values_are_clamped_to_the_slider_ranges() {
        let mut presets = NotePresets::default();

        set_field(&mut presets, Field::VibratoDepth, 1.0);
        set_field(&mut presets, Field::AutoVibratoLength, 3.7);

        assert_eq!(presets.default_vibrato.vibrato_depth, 5.0);
        assert_eq!(presets.auto_vibrato_note_duration, 10);
    }

    #[test]
    fn int_editors_reject_fractions_and_float_editors_take_them() {
        assert_eq!(Field::PortamentoLength.parse("12.5"), None);
        assert_eq!(Field::PortamentoLength.parse("-40"), Some(-40.0));
        assert_eq!(Field::VibratoPeriod.parse("17.5"), Some(17.5));
        assert_eq!(Field::VibratoPeriod.text(175.0), "175");
    }
}

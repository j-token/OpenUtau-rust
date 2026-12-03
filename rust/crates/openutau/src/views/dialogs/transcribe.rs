//! `TranscribeDialog` and `MainWindow.Transcribe`: picks GAME or SOME and their options, then
//! transcribes a wave part to notes behind a progress box the user can close to cancel.
//!
//! The original offers to download a missing GAME or RMVPE package and runs once more. This
//! port has no package registry to download from, so it shows the missing package error.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures::channel::{mpsc, oneshot};
use futures::StreamExt;
use gpui::{
    canvas, div, prelude::*, px, AnyElement, AnyWindowHandle, App, Bounds, Context, ElementInputHandler, EntityInputHandler,
    FocusHandle, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, SharedString,
    UTF16Selection, Window,
};
use openutau_core::ustx::{UProject, UVoicePart, UWavePart};
use openutau_ml::analysis::game::{self, Game, GameOptions};
use openutau_ml::analysis::midi_extractor::{BatchingStrategy, MidiExtractor};
use openutau_ml::analysis::rmvpe::{RmvpeResult, RmvpeTranscriber};
use openutau_ml::analysis::some::SomeTranscriber;
use openutau_ml::package::collect_missing_packages;
use openutau_render::renderer::MessageCustomizableError;
use parking_lot::Mutex;

use super::drop_down::{self, DropDown};
use crate::theme::UiFont;
use super::message_box::{self, MessageBoxButtons};
use super::text_box::{TextBox, TextBoxKey};
use super::widgets::{
    bounds_probe, button, check_box, combo_box, label, slider, slider_value_at, text_line_height, BoundsCell, ClickHandler, Look,
    CONTROL_HEIGHT, FONT_SIZE,
};
use super::{DialogOptions, Placement};

const WIDTH: f32 = 380.0;
const MARGIN: f32 = 12.0;
const SPACING: f32 = 8.0;
const OPTIONS_SPACING: f32 = 6.0;
const OPTIONS_PADDING: f32 = 8.0;
const OPTIONS_RADIUS: f32 = 4.0;
/// Fluent's `RadioButton`: 32 px tall, the 20 px glyph and its 14 px content 8 px after it.
const RADIO_ROW: f32 = 32.0;
const RADIO_FONT_SIZE: f32 = 14.0;
const GLYPH: f32 = 20.0;
const GLYPH_CONTENT_GAP: f32 = 8.0;
/// The app style's 20x20 `CheckBox`.
const CHECK_ROW: f32 = 20.0;
const RADIO_SPACING: f32 = 16.0;
const RMVPE_TEXT_GAP: f32 = 6.0;
const LABEL_COLUMN: f32 = 160.0;
const EDITOR_COLUMN: f32 = 60.0;
/// Fluent's `TextBox` keeps its 64 px `MinWidth` in the 60 px column, centred over it.
const EDITOR_WIDTH: f32 = 64.0;
const EDITOR_OVERFLOW: f32 = (EDITOR_COLUMN - EDITOR_WIDTH) / 2.0;
const EDITOR_GAP: f32 = 8.0;
/// The Fluent `Label` padding.
const LABEL_PADDING: f32 = 4.0;
const CONTROL_MARGIN_Y: f32 = 4.0;
const BUTTON_GAP: f32 = 8.0;
const BUTTONS_TOP: f32 = 4.0;
const SAMPLING_STEPS: [i32; 5] = [1, 2, 4, 8, 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algorithm {
    Some,
    Game,
}

/// What the dialog chose, `TranscribeViewModel.BuildGameOptions` and `BuildBatchingStrategy`.
#[derive(Clone, Debug)]
pub struct Choice {
    pub algorithm: Algorithm,
    pub predict_pitd: bool,
    pub game: GameOptions,
    pub batching: BatchingStrategy,
}

pub struct Transcription {
    pub voice_part: UVoicePart,
    pub pitch: Option<RmvpeResult>,
}

pub type OnTranscribed = Box<dyn FnOnce(Transcription, &mut App)>;

struct Availability {
    some: bool,
    game: bool,
    rmvpe: bool,
    /// The GAME config's language codes, sorted.
    languages: Vec<String>,
}

impl Availability {
    fn detect() -> Self {
        let mut game = Game::is_installed(None);
        let mut languages = Vec::new();
        if game {
            match game::load_resolved_config() {
                Ok(config) => {
                    languages = config.languages.map(|l| l.into_keys().collect()).unwrap_or_default();
                    languages.sort();
                }
                Err(_) => game = false,
            }
        }
        Availability { some: SomeTranscriber::is_installed(None), game, rmvpe: RmvpeTranscriber::is_installed(), languages }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    BoundaryThreshold,
    BoundaryRadius,
    ScoreThreshold,
    BatchSize,
    MaxBatchDuration,
}

const FIELDS: [Field; 5] = [Field::BoundaryThreshold, Field::BoundaryRadius, Field::ScoreThreshold, Field::BatchSize, Field::MaxBatchDuration];

impl Field {
    /// The slider's minimum, maximum and tick frequency.
    fn range(self) -> (f64, f64, f64) {
        match self {
            Field::BoundaryThreshold | Field::ScoreThreshold => (0.0, 1.0, 0.01),
            Field::BoundaryRadius => (0.0, 10.0, 1.0),
            Field::BatchSize => (1.0, 32.0, 1.0),
            Field::MaxBatchDuration => (10.0, 600.0, 10.0),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Field::BoundaryThreshold => "dialogs.transcribe.game.segthreshold",
            Field::BoundaryRadius => "dialogs.transcribe.game.segradius",
            Field::ScoreThreshold => "dialogs.transcribe.game.estthreshold",
            Field::BatchSize => "dialogs.transcribe.game.batchsize",
            Field::MaxBatchDuration => "dialogs.transcribe.game.batchduration",
        }
    }

    /// The binding's text: `StringFormat=F2` and `F0` for the floats, the plain integers.
    fn text(self, value: f64) -> String {
        match self {
            Field::BoundaryThreshold | Field::ScoreThreshold => format!("{value:.2}"),
            Field::MaxBatchDuration => format!("{value:.0}"),
            Field::BoundaryRadius | Field::BatchSize => (value as i32).to_string(),
        }
    }

    /// The binding converts back what parses; integers take no fraction.
    fn parse(self, text: &str) -> Option<f64> {
        let text = text.trim();
        match self {
            Field::BoundaryRadius | Field::BatchSize => text.parse::<i32>().ok().map(f64::from),
            _ => text.parse::<f32>().ok().filter(|v| v.is_finite()).map(f64::from),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Combo {
    Language,
    SamplingSteps,
}

pub struct TranscribeDialog {
    look: Look,
    focus: FocusHandle,
    availability: Availability,
    algorithm: Algorithm,
    predict_pitd: bool,
    language_index: usize,
    sampling_steps_index: usize,
    values: HashMap<Field, f64>,
    editors: HashMap<Field, TextBox>,
    input: Option<Field>,
    input_bounds: HashMap<Field, BoundsCell>,
    slider_bounds: HashMap<Field, BoundsCell>,
    dragging: Option<Field>,
    combo_bounds: [BoundsCell; 2],
    open_combo: Option<Combo>,
    on_confirm: Option<Box<dyn FnOnce(Choice, &mut App)>>,
}

/// `MainWindow.Transcribe`: the dialog, then the transcription of `wave` behind a progress box.
/// `on_done` gets the notes and the pitch to add to the project.
pub fn transcribe(owner: &mut Window, cx: &mut App, look: Look, project: &UProject, wave: &UWavePart, part_name: &str, on_done: OnTranscribed) {
    let availability = Availability::detect();
    if !availability.some && !availability.game {
        let message = look.get("dialogs.transcribe.allnotfound").replace("{0}", game::DOWNLOAD_URL);
        let caption = look.get("dialogs.transcribe.caption");
        message_box::show(owner, cx, look, &message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
        return;
    }
    let owner_handle = owner.window_handle();
    let project = timing_snapshot(project);
    let wave = wave.clone();
    let part_name = part_name.to_string();
    let on_confirm = Box::new(move |choice: Choice, cx: &mut App| {
        let _ = owner_handle.update(cx, |_, window, cx| run(window, cx, look, project, wave, part_name, choice, on_done));
    });
    open(owner, cx, look, availability, on_confirm);
}

/// What the extractors read of the project: its tempo and time signatures and the note presets.
fn timing_snapshot(project: &UProject) -> UProject {
    UProject {
        expressions: project.expressions.clone(),
        time_signatures: project.time_signatures.clone(),
        tempos: project.tempos.clone(),
        time_axis: project.time_axis.clone(),
        tracks: Vec::new(),
        ..UProject::default()
    }
}

fn open(owner: &Window, cx: &mut App, look: Look, availability: Availability, on_confirm: Box<dyn FnOnce(Choice, &mut App)>) {
    let algorithm = if availability.game { Algorithm::Game } else { Algorithm::Some };
    let values: HashMap<Field, f64> = HashMap::from([
        (Field::BoundaryThreshold, 0.2f32 as f64),
        (Field::BoundaryRadius, 2.0),
        (Field::ScoreThreshold, 0.2f32 as f64),
        (Field::BatchSize, 1.0),
        (Field::MaxBatchDuration, 60.0),
    ]);
    let height = content_height(&look, &availability, algorithm);
    let options = DialogOptions { title: look.get("dialogs.transcribe.caption"), size: (WIDTH, height), resizable: false, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let editors = FIELDS
            .iter()
            .map(|&field| {
                let mut editor = TextBox::new(&field.text(values[&field]));
                editor.right_aligned_width = Some(EDITOR_WIDTH);
                (field, editor)
            })
            .collect();
        TranscribeDialog {
            look,
            focus,
            availability,
            algorithm,
            predict_pitd: false,
            language_index: 0,
            sampling_steps_index: 3,
            values,
            editors,
            input: None,
            input_bounds: FIELDS.iter().map(|&f| (f, BoundsCell::default())).collect(),
            slider_bounds: FIELDS.iter().map(|&f| (f, BoundsCell::default())).collect(),
            dragging: None,
            combo_bounds: Default::default(),
            open_combo: None,
            on_confirm: Some(on_confirm),
        }
    });
}

/// `SizeToContent="Height"`: the stack of rows with its margin and spacing.
fn content_height(look: &Look, availability: &Availability, algorithm: Algorithm) -> f32 {
    let heading = text_line_height(look.get("dialogs.transcribe.midialgorithm"), FONT_SIZE);
    let mut rows = vec![heading, RADIO_ROW, CHECK_ROW];
    if algorithm == Algorithm::Game && availability.game {
        rows.push(options_height(look, availability));
    }
    rows.push(BUTTONS_TOP + CONTROL_HEIGHT + 2.0 * CONTROL_MARGIN_Y);
    let spacing = SPACING * (rows.len() - 1) as f32;
    2.0 * MARGIN + rows.iter().sum::<f32>() + spacing
}

fn options_height(look: &Look, availability: &Availability) -> f32 {
    let combo_row = CONTROL_HEIGHT + 2.0 * CONTROL_MARGIN_Y;
    let mut rows = vec![text_line_height(look.get("dialogs.transcribe.game.options"), FONT_SIZE)];
    if !availability.languages.is_empty() {
        rows.push(combo_row);
    }
    rows.push(combo_row);
    rows.extend([CONTROL_HEIGHT + CONTROL_MARGIN_Y; 5]);
    let spacing = OPTIONS_SPACING * (rows.len() - 1) as f32;
    2.0 * (OPTIONS_PADDING + 1.0) + rows.iter().sum::<f32>() + spacing
}

impl TranscribeDialog {
    fn can_run(&self) -> bool {
        match self.algorithm {
            Algorithm::Some => self.availability.some,
            Algorithm::Game => self.availability.game,
        }
    }

    fn game_options_visible(&self) -> bool {
        self.algorithm == Algorithm::Game && self.availability.game
    }

    fn resize(&self, window: &mut Window) {
        let height = content_height(&self.look, &self.availability, self.algorithm);
        window.resize(gpui::size(px(WIDTH), px(height)));
    }

    fn choice(&self) -> Choice {
        let value = |field: Field| self.values[&field];
        let language_code = self.language_index.checked_sub(1).and_then(|i| self.availability.languages.get(i)).cloned();
        Choice {
            algorithm: self.algorithm,
            predict_pitd: self.predict_pitd,
            game: GameOptions {
                language_code,
                sampling_steps: SAMPLING_STEPS[self.sampling_steps_index],
                boundary_threshold: value(Field::BoundaryThreshold) as f32,
                boundary_radius: value(Field::BoundaryRadius) as i32,
                score_threshold: value(Field::ScoreThreshold) as f32,
                ..GameOptions::default()
            },
            batching: BatchingStrategy { max_batch_size: value(Field::BatchSize) as usize, max_batch_duration: value(Field::MaxBatchDuration) as f32 },
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_run() {
            return;
        }
        let choice = self.choice();
        let on_confirm = self.on_confirm.take();
        super::close(window);
        if let Some(on_confirm) = on_confirm {
            cx.defer(move |cx| on_confirm(choice, cx));
        }
    }

    /// `OnRmvpeRowPressed`: toggles the pitch extraction, or tells where to put the model.
    fn toggle_rmvpe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.availability.rmvpe {
            self.predict_pitd = !self.predict_pitd;
            cx.notify();
            return;
        }
        self.predict_pitd = false;
        let model_path = RmvpeTranscriber::model_path().to_string_lossy().into_owned();
        let message = self.look.get("errors.failed.transcribe.rmvpe").replace("{0}", &model_path);
        let error = anyhow::anyhow!("Could not find file '{model_path}'.").context("RMVPE not found");
        message_box::show_error(window, cx, self.look, &error, &message);
    }

    /// The text binding stores any number; only the slider keeps to its range.
    fn set_value(&mut self, field: Field, value: f64) {
        self.values.insert(field, value);
    }

    fn reload_editor(&mut self, field: Field) {
        let text = field.text(self.values[&field]);
        self.editors.entry(field).or_default().text = text;
    }

    fn drag_slider(&mut self, field: Field, x: Pixels, cx: &mut Context<Self>) {
        let (min, max, tick) = field.range();
        let Some(value) = self.slider_bounds.get(&field).and_then(|probe| slider_value_at(probe, x, min, max, tick)) else {
            return;
        };
        if (self.values[&field] - value).abs() > f64::EPSILON {
            self.values.insert(field, value);
            self.reload_editor(field);
            cx.notify();
        }
    }

    fn blur_input(&mut self) {
        let Some(field) = self.input.take() else {
            return;
        };
        self.editors.entry(field).or_default().focused = false;
        self.reload_editor(field);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.input {
            match self.editors.entry(field).or_default().key(event, cx) {
                TextBoxKey::Ignored => {}
                TextBoxKey::Edited => {
                    if let Some(value) = self.editors.get(&field).and_then(|editor| field.parse(&editor.text)) {
                        self.set_value(field, value);
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                TextBoxKey::Moved => {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
            }
        }
        match event.keystroke.key.as_str() {
            "escape" => super::close(window),
            "enter" if self.can_run() => self.confirm(window, cx),
            _ => {}
        }
    }

    fn combo_items(&self, combo: Combo) -> (Vec<SharedString>, usize) {
        match combo {
            Combo::Language => {
                let universal = SharedString::from(self.look.get("dialogs.transcribe.game.language.universal"));
                let items = std::iter::once(universal).chain(self.availability.languages.iter().map(|l| SharedString::from(l.clone()))).collect();
                (items, self.language_index)
            }
            Combo::SamplingSteps => (SAMPLING_STEPS.iter().map(|s| SharedString::from(s.to_string())).collect(), self.sampling_steps_index),
        }
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        let combo = self.open_combo?;
        let bounds = self.combo_bounds[combo as usize].get()?;
        let (items, selected) = self.combo_items(combo);
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                match combo {
                    Combo::Language => this.language_index = index,
                    Combo::SamplingSteps => this.sampling_steps_index = index,
                }
                this.open_combo = None;
                cx.notify();
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.open_combo = None);
        Some(drop_down::combo_list(window, bounds, items, Some(selected), drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }
}

impl EntityInputHandler for TranscribeDialog {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.editors.get(&self.input?)?.text_for_range_utf16(range, adjusted))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.editors.get(&self.input?)?.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.editors.get(&self.input?)?.marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.input {
            self.editors.entry(field).or_default().unmark_text();
        }
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.input else {
            return;
        };
        let editor = self.editors.entry(field).or_default();
        editor.replace_text_in_range(range, text);
        if let Some(value) = field.parse(&editor.text) {
            self.set_value(field, value);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.input else {
            return;
        };
        self.editors.entry(field).or_default().replace_and_mark_text_in_range(range, text, selected);
        cx.notify();
    }

    fn bounds_for_range(&mut self, range: Range<usize>, element: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let look = self.look;
        Some(self.editors.get(&self.input?)?.bounds_for_range_utf16(range, element, window, &look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

/// The Fluent `RadioButton` glyph: a ring, filled with the accent and a white dot when checked.
fn radio_glyph(checked: bool, enabled: bool, look: &Look) -> gpui::Div {
    let theme = look.theme;
    let ring = div().relative().flex_none().size(px(GLYPH)).rounded_full();
    if checked {
        let dot = div().absolute().left(px(5.0)).top(px(5.0)).size(px(10.0)).rounded_full().bg(crate::theme::white());
        let fill = if enabled { theme.accent1 } else { theme.foreground_disabled };
        return ring.bg(fill).child(dot);
    }
    let stroke = if enabled { look.base(0.6) } else { theme.foreground_disabled };
    ring.border_1().border_color(stroke)
}

impl TranscribeDialog {
    fn radio(&self, algorithm: Algorithm, text: &'static str, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.look.theme;
        let foreground = if enabled { theme.foreground } else { theme.foreground_disabled };
        let id = match algorithm {
            Algorithm::Game => "radio-game",
            Algorithm::Some => "radio-some",
        };
        let mut radio = div()
            .id(id)
            .flex_none()
            .h(px(RADIO_ROW))
            .flex()
            .items_center()
            .child(radio_glyph(self.algorithm == algorithm, enabled, &self.look))
            .child(div().w(px(GLYPH_CONTENT_GAP)))
            .child(label(text, RADIO_FONT_SIZE, foreground));
        if enabled {
            radio = radio.on_click(cx.listener(move |this, _, window, cx| {
                this.algorithm = algorithm;
                this.resize(window);
                cx.notify();
            }));
        }
        radio.into_any_element()
    }

    fn text_box_element(&self, field: Field, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = self.editors.get(&field) else {
            return div().into_any_element();
        };
        let probe = self.input_bounds.get(&field).cloned().unwrap_or_default();
        let mut element = div()
            .id(SharedString::from(format!("{field:?}")))
            .relative()
            .child(editor.render(window, &self.look))
            .child(bounds_probe(probe.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_combo = None;
                    if this.input != Some(field) {
                        this.blur_input();
                    }
                    this.input = Some(field);
                    let left = probe.get().map_or(0.0, |bounds| f32::from(bounds.origin.x));
                    let look = this.look;
                    this.editors.entry(field).or_default().click(f32::from(event.position.x) - left, window, &look);
                    cx.notify();
                }),
            );
        if self.input == Some(field) {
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

    fn row_label(&self, key: &'static str) -> gpui::Div {
        div().flex_none().w(px(LABEL_COLUMN)).pl(px(LABEL_PADDING)).pt(px(LABEL_PADDING)).child(label(self.look.get(key), FONT_SIZE, self.look.theme.foreground))
    }

    /// `Grid ColumnDefinitions="160,60,8,*"`: label, editor and slider.
    fn fader_row(&self, field: Field, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let (min, max, _) = field.range();
        let probe = self.slider_bounds.get(&field).cloned().unwrap_or_default();
        let slider = div()
            .id(SharedString::from(format!("slider-{field:?}")))
            .flex_1()
            .h_full()
            .child(slider(self.values[&field], min, max, &self.look, probe))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.blur_input();
                    this.open_combo = None;
                    this.dragging = Some(field);
                    this.drag_slider(field, event.position.x, cx);
                }),
            );
        div()
            .flex()
            .h(px(CONTROL_HEIGHT + CONTROL_MARGIN_Y))
            .child(self.row_label(field.label()))
            .child(
                div()
                    .flex_none()
                    .relative()
                    .w(px(EDITOR_COLUMN))
                    .child(div().absolute().left(px(EDITOR_OVERFLOW)).w(px(EDITOR_WIDTH)).child(self.text_box_element(field, window, cx))),
            )
            .child(div().flex_none().w(px(EDITOR_GAP)))
            .child(slider)
    }

    fn combo_row(&self, combo: Combo, key: &'static str, cx: &mut Context<Self>) -> gpui::Div {
        let (items, selected) = self.combo_items(combo);
        let text = items.get(selected).map(|item| item.to_string()).unwrap_or_default();
        let on_click: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
            this.blur_input();
            this.open_combo = if this.open_combo == Some(combo) { None } else { Some(combo) };
            cx.notify();
        }));
        let id = match combo {
            Combo::Language => "language",
            Combo::SamplingSteps => "sampling-steps",
        };
        let combo_box = combo_box(id, &text, true, &self.look, self.combo_bounds[combo as usize].clone(), on_click).flex_1().my(px(CONTROL_MARGIN_Y));
        div().flex().child(self.row_label(key)).child(combo_box)
    }

    fn game_options(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let look = self.look;
        let mut rows = div().flex().flex_col().gap(px(OPTIONS_SPACING)).child(
            label(look.get("dialogs.transcribe.game.options"), FONT_SIZE, look.theme.foreground).font_weight(FontWeight::SEMIBOLD),
        );
        if !self.availability.languages.is_empty() {
            rows = rows.child(self.combo_row(Combo::Language, "dialogs.transcribe.game.language", cx));
        }
        rows = rows.child(self.combo_row(Combo::SamplingSteps, "dialogs.transcribe.game.steps", cx));
        for field in FIELDS {
            rows = rows.child(self.fader_row(field, window, cx));
        }
        div().border_1().border_color(look.theme.foreground).rounded(px(OPTIONS_RADIUS)).p(px(OPTIONS_PADDING)).child(rows)
    }
}

impl Render for TranscribeDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let theme = look.theme;

        let heading = label(look.get("dialogs.transcribe.midialgorithm"), FONT_SIZE, theme.foreground).font_weight(FontWeight::SEMIBOLD);
        let radios = div()
            .flex()
            .gap(px(RADIO_SPACING))
            .child(self.radio(Algorithm::Game, "GAME", self.availability.game, cx))
            .child(self.radio(Algorithm::Some, "SOME", self.availability.some, cx));
        let rmvpe_color = if self.availability.rmvpe { theme.foreground } else { theme.foreground_disabled };
        let toggle_rmvpe: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.toggle_rmvpe(window, cx)));
        let rmvpe = div()
            .id("rmvpe")
            .flex()
            .items_center()
            .h(px(CHECK_ROW))
            .child(check_box("rmvpe-check", self.predict_pitd, &look, Box::new(|_, _, _| {})))
            .child(div().pl(px(RMVPE_TEXT_GAP)).child(label(look.get("dialogs.transcribe.rmvpe"), FONT_SIZE, rmvpe_color)))
            .on_click(toggle_rmvpe);

        let ok: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.confirm(window, cx)));
        let cancel: ClickHandler = Box::new(|_, window, _| super::close(window));
        let buttons = div()
            .mt(px(BUTTONS_TOP))
            .flex()
            .gap(px(BUTTON_GAP))
            .child(button("ok", look.get("button.ok"), self.can_run(), &look, ok).flex_1().my(px(CONTROL_MARGIN_Y)))
            .child(button("cancel", look.get("button.cancel"), true, &look, cancel).flex_1().my(px(CONTROL_MARGIN_Y)));

        let mut stack = div().m(px(MARGIN)).flex().flex_col().gap(px(SPACING)).child(heading).child(radios).child(rmvpe);
        if self.game_options_visible() {
            stack = stack.child(self.game_options(window, cx));
        }
        stack = stack.child(buttons);

        div()
            .id("transcribe")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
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
            .child(stack)
    }
}

enum Progress {
    Text(String),
    ConfirmLongChunk(oneshot::Sender<bool>),
}

type Interrupt = Arc<dyn Fn() + Send + Sync>;

/// Cancels the running model when the user closes the progress box.
#[derive(Clone, Default)]
struct Cancellation {
    cancelled: Arc<AtomicBool>,
    interrupt: Arc<Mutex<Option<Interrupt>>>,
}

impl Cancellation {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(interrupt) = self.interrupt.lock().clone() {
            interrupt();
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// `cts.Token.Register(() => model.Interrupt())`: false when already cancelled.
    fn register(&self, interrupt: Interrupt) -> bool {
        *self.interrupt.lock() = Some(interrupt);
        !self.is_cancelled()
    }
}

/// `RunTranscribe` on a background thread: the notes, then the pitch when asked for.
fn run_models(project: &UProject, wave: &UWavePart, choice: &Choice, cancellation: &Cancellation, texts: (&str, &str, &str), events: &mpsc::UnboundedSender<Progress>) -> anyhow::Result<Option<Transcription>> {
    let (midi_text, pitch_text, part_name) = texts;
    let confirm = || {
        let (reply, answer) = oneshot::channel();
        let _ = events.unbounded_send(Progress::ConfirmLongChunk(reply));
        futures::executor::block_on(answer).unwrap_or(false)
    };
    let progress = |processed: i32, total: i32| {
        let _ = events.unbounded_send(Progress::Text(format!("{midi_text} {part_name}\n{processed}s / {total}s")));
    };
    let voice_part = match choice.algorithm {
        Algorithm::Some => {
            let some = Arc::new(SomeTranscriber::new(None)?);
            let interrupted = some.clone();
            if !cancellation.register(Arc::new(move || interrupted.interrupt())) {
                return Ok(None);
            }
            some.transcribe(project, wave, None, None, Some(&confirm), &progress)?
        }
        Algorithm::Game => {
            let game = Arc::new(Game::new(None)?);
            let interrupted = game.clone();
            if !cancellation.register(Arc::new(move || interrupted.interrupt())) {
                return Ok(None);
            }
            game.transcribe(project, wave, Some(choice.game.clone()), Some(choice.batching), Some(&confirm), &progress)?
        }
    };
    let Some(voice_part) = voice_part else {
        return Ok(None);
    };
    let mut pitch = None;
    if choice.predict_pitd {
        let _ = events.unbounded_send(Progress::Text(format!("{pitch_text} {part_name}")));
        let rmvpe = Arc::new(RmvpeTranscriber::new()?);
        let interrupted = rmvpe.clone();
        if cancellation.register(Arc::new(move || interrupted.interrupt())) {
            pitch = rmvpe.infer(wave, 0.0, 0.0)?;
        }
    }
    Ok(Some(Transcription { voice_part, pitch }))
}

/// `MessageBox.ShowError` of an error that may carry a `<translate:key>` message.
fn error_text(error: &anyhow::Error, look: &Look) -> String {
    let Some(custom) = error.chain().find_map(|cause| cause.downcast_ref::<MessageCustomizableError>()) else {
        return error.to_string();
    };
    let dialog = crate::playback::ErrorDialog {
        message: custom.message.clone(),
        translatable_message: custom.translatable_message.clone(),
        detail: String::new(),
        missing_tool: false,
    };
    dialog.text(|key| look.strings.try_get(key))
}

#[allow(clippy::too_many_arguments)]
fn run(window: &mut Window, cx: &mut App, look: Look, project: UProject, wave: UWavePart, part_name: String, choice: Choice, on_done: OnTranscribed) {
    let midi_text = look.get("context.part.transcribing");
    let pitch_text = look.get("context.part.extractingpitch");
    let cancellation = Cancellation::default();
    let on_closed = {
        let cancellation = cancellation.clone();
        Box::new(move |_: &mut App| cancellation.cancel())
    };
    let Some(progress_box) = message_box::show_modal(window, cx, look, &format!("{midi_text} {part_name}"), midi_text, on_closed) else {
        return;
    };
    let owner: AnyWindowHandle = window.window_handle();
    let (events, mut received) = mpsc::unbounded();
    let work = {
        let cancellation = cancellation.clone();
        let part_name = part_name.clone();
        cx.background_spawn(async move { run_models(&project, &wave, &choice, &cancellation, (midi_text, pitch_text, &part_name), &events) })
    };
    cx.spawn(async move |cx| {
        while let Some(event) = received.next().await {
            let _ = cx.update(|cx| match event {
                Progress::Text(text) => message_box::set_text(&progress_box, &text, cx),
                Progress::ConfirmLongChunk(reply) => {
                    let _ = owner.update(cx, |_, window, cx| {
                        let message = look.get("dialogs.transcribe.longchunk.message");
                        let caption = look.get("dialogs.transcribe.caption");
                        let on_result = Box::new(move |result, _: &mut App| {
                            let _ = reply.send(result == message_box::MessageBoxResult::Yes);
                        });
                        message_box::show(window, cx, look, message, caption, MessageBoxButtons::YesNo, None, on_result);
                    });
                }
            });
        }
        let result = work.await;
        let _ = cx.update(|cx| {
            message_box::close(&progress_box, cx);
            if cancellation.is_cancelled() {
                return;
            }
            match result {
                Ok(Some(transcription)) => on_done(transcription, cx),
                Ok(None) => {}
                Err(e) => {
                    log::error!("Failed to transcribe part {part_name}: {e:#}");
                    let missing = collect_missing_packages(&e);
                    let message = if missing.is_empty() { String::new() } else { error_text(&e, &look) };
                    let _ = owner.update(cx, |_, window, cx| message_box::show_error(window, cx, look, &e, &message));
                }
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editors_show_two_decimals_for_thresholds_and_whole_seconds_for_batches() {
        assert_eq!(Field::BoundaryThreshold.text(0.2f32 as f64), "0.20");
        assert_eq!(Field::MaxBatchDuration.text(60.0), "60");
        assert_eq!(Field::BatchSize.text(4.0), "4");
    }

    #[test]
    fn integer_fields_reject_fractions() {
        assert_eq!(Field::BoundaryRadius.parse("2.5"), None);
        assert_eq!(Field::ScoreThreshold.parse(" 0.35 "), Some(0.35f32 as f64));
    }

    #[test]
    fn a_cancelled_run_does_not_start_the_next_model() {
        let cancellation = Cancellation::default();
        cancellation.cancel();

        assert!(!cancellation.register(Arc::new(|| {})));
    }
}

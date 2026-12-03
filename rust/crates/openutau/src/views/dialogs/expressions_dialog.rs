//! `ExpressionsDialog` and `ExpressionsViewModel`: the project's or a track's expression
//! descriptors, edited in a list and a form, and applied as one `ConfigureExpressionsCommand`.
//! The window does not block the main window, and only one is open at a time.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    canvas, deferred, div, point, prelude::*, px, AnyElement, AnyWindowHandle, App, Bounds, Context, ElementInputHandler,
    EntityInputHandler, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, Rgba, SharedString,
    UTF16Selection, Window,
};
use futures::StreamExt;
use openutau_core::ustx::{abbr, UExpressionDescriptor, UExpressionType, UProject};
use openutau_doc::commands::ConfigureExpressionsCommand;
use openutau_doc::{DocEvent, Notification, UCommand};

use super::message_box::{self, MessageBoxButtons};
use super::text_box::{TextBox, TextBoxKey};
use super::drop_down::{self, DropDown};
use super::widgets::{button, check_box, combo_box, label, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE};
use super::graph_editor::{GraphActions, GraphEditor};
use super::{DialogOptions, Placement};
use crate::theme::{TrackColor, UiFont};
use crate::views::menus::{popup_layout, render_popup, MenuEntry, MenuItem, PopupKind, PopupStyle};

const WIDTH: f32 = 1000.0;
const HEIGHT: f32 = 640.0;
const MARGIN: f32 = 10.0;
const LIST_WIDTH: f32 = 150.0;
const LIST_ITEM_HEIGHT: f32 = 24.0;
const LIST_ITEM_PADDING: f32 = 4.0;
const EDITOR_LEFT: f32 = 170.0;
const EDITOR_WIDTH: f32 = 420.0;
const LABEL_WIDTH: f32 = 140.0;
const LABEL_GAP: f32 = 10.0;
const ROW_GAP: f32 = 4.0;
const BUTTON_ROW_HEIGHT: f32 = CONTROL_HEIGHT + 2.0 * MARGIN;
const APPLY_WIDTH: f32 = 80.0;
/// The `TabStripItem` as measured on the original: 12 px headers (the TextBlock style), 12 px
/// padding, 48 px tall, and the 2 px pipe under the header text, 2 px above the bottom.
const TAB_HEIGHT: f32 = 48.0;
const TAB_PADDING_X: f32 = 12.0;
const TAB_PIPE: (f32, f32) = (2.0, 2.0);

const TYPE_KEYS: [&str; 4] = ["exps.type.numerical", "exps.type.options", "exps.type.curve", "exps.type.maskedcurve"];
const KINDS: [UExpressionType; 4] = [UExpressionType::Numerical, UExpressionType::Options, UExpressionType::Curve, UExpressionType::MaskedCurve];

/// One expression being edited: `ExpressionBuilder`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExpressionBuilder {
    pub name: String,
    pub abbr: String,
    pub kind: usize,
    pub min: f32,
    pub max: f32,
    pub default_value: f32,
    pub custom_default_value: f32,
    pub is_flag: bool,
    pub flag: String,
    pub option_values: String,
    pub skip_output_if_default: bool,
    /// The list shows `ToString()` once, when the item is added, so renaming does not change it.
    list_text: String,
}

/// A failed `Validate`: the message and the translatable message.
#[derive(Debug, PartialEq)]
pub struct Invalid {
    pub message: String,
    pub translatable: String,
}

impl ExpressionBuilder {
    pub fn new() -> Self {
        Self::with("new expression", "", 0.0, 100.0, false, "", "")
    }

    fn with(name: &str, abbr: &str, min: f32, max: f32, is_flag: bool, flag: &str, option_values: &str) -> Self {
        ExpressionBuilder {
            name: name.to_string(),
            abbr: abbr.to_string(),
            kind: 0,
            min,
            max,
            default_value: 0.0,
            custom_default_value: 0.0,
            is_flag,
            flag: flag.to_string(),
            option_values: option_values.to_string(),
            skip_output_if_default: false,
            list_text: name.to_string(),
        }
    }

    pub fn from_descriptor(descriptor: &UExpressionDescriptor) -> Self {
        let options = descriptor.option_list().join(",");
        let mut builder =
            Self::with(&descriptor.name, &descriptor.abbr, descriptor.min, descriptor.max, descriptor.is_flag, descriptor.flag(), &options);
        builder.kind = KINDS.iter().position(|kind| *kind == descriptor.kind).unwrap_or(0);
        builder.default_value = descriptor.default_value;
        builder.custom_default_value = descriptor.custom_default_value();
        builder.skip_output_if_default = descriptor.skip_output_if_default;
        builder
    }

    pub fn is_custom(&self) -> bool {
        !abbr::REQUIRED.contains(&self.abbr.as_str())
    }

    fn is_removable(&self, track_override: bool) -> bool {
        self.is_custom() || track_override
    }

    fn is_numerical(&self) -> bool {
        self.kind == 0
    }

    fn is_options(&self) -> bool {
        self.kind == 1
    }

    fn is_curve(&self) -> bool {
        self.kind == 2
    }

    pub fn validate(&self) -> Option<Invalid> {
        let invalid = |message: &str, translatable: String| Some(Invalid { message: message.to_string(), translatable });
        if self.name.trim().is_empty() {
            return invalid("Name must be set.", "<translate:errors.expression.name>".to_string());
        }
        if self.abbr.trim().is_empty() {
            return invalid("Abbreviation must be set.", "<translate:errors.expression.abbrset>".to_string());
        }
        let is_curve = matches!(KINDS[self.kind], UExpressionType::Curve | UExpressionType::MaskedCurve);
        if is_curve && self.min >= self.max {
            return invalid("Min must be smaller than max.", format!("<translate:errors.expression.min>: {}", self.name));
        }
        if self.is_numerical() {
            let abbr_length = self.abbr.trim().chars().count();
            if !(1..=4).contains(&abbr_length) {
                return invalid(
                    "Abbreviation must be between 1 and 4 characters long.",
                    format!("<translate:errors.expression.abbrlong>: {}", self.name),
                );
            }
            if self.min >= self.max {
                return invalid("Min must be smaller than max.", format!("<translate:errors.expression.min>: {}", self.name));
            }
            if self.default_value < self.min || self.default_value > self.max {
                return invalid(
                    "Default value must be between min and max.",
                    format!("<translate:errors.expression.default>: {}", self.name),
                );
            }
            if self.custom_default_value < self.min || self.custom_default_value > self.max {
                return invalid(
                    "Project/Track default value must be between min and max.",
                    format!("<translate:errors.expression.customDefault>: {}", self.name),
                );
            }
        }
        None
    }

    pub fn build(&self) -> UExpressionDescriptor {
        let name = self.name.trim();
        let abbr = self.abbr.trim().to_lowercase();
        match KINDS[self.kind] {
            UExpressionType::Numerical => {
                let mut descriptor = UExpressionDescriptor::numerical_with_flag(name, &abbr, self.min, self.max, self.default_value, &self.flag);
                descriptor.set_custom_default_value(self.custom_default_value);
                descriptor.skip_output_if_default = self.skip_output_if_default;
                descriptor
            }
            UExpressionType::Options => {
                let options: Vec<&str> = self.option_values.split(',').collect();
                UExpressionDescriptor::options(name, &abbr, self.is_flag, &options)
            }
            UExpressionType::Curve => UExpressionDescriptor::curve(name, &abbr, self.min, self.max, self.default_value),
            // No default: a masked curve has no value where none is set. Min and max scale its lane.
            UExpressionType::MaskedCurve => UExpressionDescriptor::masked_curve(name, &abbr, self.min, self.max, self.min),
        }
    }
}

impl Default for ExpressionBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// The checks of `Apply` for one list: the first invalid builder, then repeated abbreviations,
/// then repeated flags.
fn check_list(builders: &[ExpressionBuilder]) -> Result<(), (Option<usize>, Invalid)> {
    if let Some((index, invalid)) = builders.iter().enumerate().find_map(|(i, b)| b.validate().map(|invalid| (i, invalid))) {
        return Err((Some(index), invalid));
    }
    let repeated = |values: Vec<&str>| {
        let mut seen: Vec<&str> = Vec::new();
        let mut repeated: Vec<&str> = Vec::new();
        for value in values {
            if seen.contains(&value) {
                if !repeated.contains(&value) {
                    repeated.push(value);
                }
            } else {
                seen.push(value);
            }
        }
        repeated.join(", ")
    };
    let abbrs = repeated(builders.iter().map(|b| b.abbr.as_str()).collect());
    if !abbrs.is_empty() {
        let message = format!("Abbreviations must be unique: {abbrs}");
        return Err((None, Invalid { message, translatable: format!("<translate:errors.expression.abbrunique>: {abbrs}") }));
    }
    let flags = repeated(builders.iter().map(|b| b.flag.as_str()).filter(|f| !f.is_empty()).collect());
    if !flags.is_empty() {
        let message = format!("Flags must be unique: {flags}");
        return Err((None, Invalid { message, translatable: format!("<translate:errors.expression.flagunique>: {flags}") }));
    }
    Ok(())
}

/// `MessageBox.Translate`: every `<translate:key>` replaced, or the plain message when a key
/// has no string.
fn translate(invalid: &Invalid, look: &Look) -> String {
    if invalid.translatable.trim().is_empty() {
        return invalid.message.clone();
    }
    let mut text = invalid.translatable.clone();
    let mut rest = invalid.translatable.as_str();
    while let Some(start) = rest.find("<translate:") {
        let after = &rest[start + "<translate:".len()..];
        let Some(end) = after.find('>') else {
            break;
        };
        let key = &after[..end];
        let Some(translated) = look.strings.try_get(key) else {
            return invalid.message.clone();
        };
        text = text.replace(&format!("<translate:{key}>"), translated);
        rest = &after[end + 1..];
    }
    text
}

/// `float.ToString()`: the shortest text that reads back as the same value.
fn float_text(value: f32) -> String {
    value.to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Project,
    Track,
    Graphs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Name,
    Abbr,
    Flag,
    Min,
    Max,
    Default,
    CustomDefault,
    OptionValues,
}

const FIELDS: [Field; 8] =
    [Field::Name, Field::Abbr, Field::Flag, Field::Min, Field::Max, Field::Default, Field::CustomDefault, Field::OptionValues];

impl Field {
    fn index(self) -> usize {
        FIELDS.iter().position(|f| *f == self).unwrap_or(0)
    }

    fn is_float(self) -> bool {
        matches!(self, Field::Min | Field::Max | Field::Default | Field::CustomDefault)
    }

    fn value(self, builder: &ExpressionBuilder) -> String {
        match self {
            Field::Name => builder.name.clone(),
            Field::Abbr => builder.abbr.clone(),
            Field::Flag => builder.flag.clone(),
            Field::OptionValues => builder.option_values.clone(),
            Field::Min | Field::Max | Field::Default | Field::CustomDefault => float_text(self.float(builder)),
        }
    }

    fn float(self, builder: &ExpressionBuilder) -> f32 {
        match self {
            Field::Min => builder.min,
            Field::Max => builder.max,
            Field::Default => builder.default_value,
            Field::CustomDefault => builder.custom_default_value,
            _ => 0.0,
        }
    }

    fn set_float(self, builder: &mut ExpressionBuilder, value: f32) {
        match self {
            Field::Min => builder.min = value,
            Field::Max => builder.max = value,
            Field::Default => builder.default_value = value,
            Field::CustomDefault => builder.custom_default_value = value,
            _ => {}
        }
    }

    fn set_text(self, builder: &mut ExpressionBuilder, text: &str) {
        match self {
            Field::Name => builder.name = text.to_string(),
            Field::Abbr => builder.abbr = text.to_string(),
            Field::Flag => builder.flag = text.to_string(),
            Field::OptionValues => builder.option_values = text.to_string(),
            _ => {}
        }
    }
}

/// What the dialog changes in the main window.
pub struct ExpressionsActions {
    /// Runs `ConfigureExpressionsCommand` with the project's descriptors and, for a track's
    /// window, the track's.
    pub apply: Rc<dyn Fn(Vec<UExpressionDescriptor>, Option<(usize, Vec<UExpressionDescriptor>)>, &mut App)>,
    /// The renderers' suggested expressions of every track, for `GetSuggestions`.
    pub suggestions: Rc<dyn Fn(&mut App) -> Vec<Vec<UExpressionDescriptor>>>,
}

/// The track a window edits: its index, name and expressions.
pub struct TrackExpressions {
    pub track_no: usize,
    pub name: String,
    pub descriptors: Vec<UExpressionDescriptor>,
}

/// `OnNext`'s news: the expressions after a `ConfigureExpressionsCommand` (done or undone)
/// or a project load, and what the graph editor shows after those, graph edits and track
/// changes.
struct DocNews {
    project_loaded: bool,
    expressions_changed: bool,
    project: Vec<UExpressionDescriptor>,
    tracks: Vec<(String, Vec<UExpressionDescriptor>)>,
    graph_project: UProject,
}

/// The window's subscription to the document: the main window subscribes `listener` and
/// hands the feed to `open`.
pub struct DocFeed {
    news: futures::channel::mpsc::UnboundedReceiver<DocNews>,
    /// Set while the window applies its own edits, which it doesn't reload for.
    applying: Rc<std::cell::Cell<bool>>,
    unsubscribe: Option<Box<dyn FnOnce(&mut App)>>,
}

impl DocFeed {
    pub fn set_unsubscribe(&mut self, unsubscribe: Box<dyn FnOnce(&mut App)>) {
        self.unsubscribe = Some(unsubscribe);
    }
}

pub fn doc_feed() -> (DocFeed, impl FnMut(&DocEvent, &UProject) + 'static) {
    let (sender, news) = futures::channel::mpsc::unbounded();
    let applying = Rc::new(std::cell::Cell::new(false));
    let listener_applying = applying.clone();
    let listener = move |event: &DocEvent, project: &UProject| {
        let (project_loaded, expressions_changed) = match event {
            DocEvent::Command { command, .. } if command.is::<ConfigureExpressionsCommand>() => (false, true),
            DocEvent::Notification(Notification::LoadProject) => (true, true),
            DocEvent::Command { command, .. } if changes_graph_view(*command) => (false, false),
            _ => return,
        };
        let news = DocNews {
            project_loaded,
            expressions_changed: expressions_changed && !listener_applying.get(),
            project: project.expressions.values().cloned().collect(),
            tracks: project.tracks.iter().map(|t| (t.track_name.clone(), t.track_expressions.clone())).collect(),
            graph_project: super::graph_editor::snapshot(project),
        };
        let _ = sender.unbounded_send(news);
    };
    (DocFeed { news, applying, unsubscribe: None }, listener)
}

/// `SetExpressionGraphsCommand` and the original's `TrackCommand`s: the graphs, or the tracks
/// that say which graph is used, changed.
fn changes_graph_view(command: &dyn UCommand) -> bool {
    use openutau_doc::commands::{
        AddTrackCommand, MoveTrackCommand, RemoveTrackCommand, SetTrackNoCommand, TrackChangePhonemizerCommand,
        TrackChangeRenderSettingCommand, TrackChangeSingerCommand, TrackTextCommand,
    };
    command.is::<openutau_expression_graph::SetExpressionGraphsCommand>()
        || command.is::<AddTrackCommand>()
        || command.is::<RemoveTrackCommand>()
        || command.is::<MoveTrackCommand>()
        || command.is::<SetTrackNoCommand>()
        || command.is::<TrackTextCommand>()
        || command.is::<TrackChangeSingerCommand>()
        || command.is::<TrackChangePhonemizerCommand>()
        || command.is::<TrackChangeRenderSettingCommand>()
}

enum Popup {
    Type,
    AddMenu { highlighted: Option<usize> },
}

pub struct ExpressionsDialog {
    look: Look,
    page: Page,
    project: Vec<ExpressionBuilder>,
    track: Option<(usize, String)>,
    track_builders: Vec<ExpressionBuilder>,
    selected: Vec<usize>,
    boxes: [TextBox; 8],
    box_probes: [BoundsCell; 8],
    input: Option<Field>,
    popup: Option<Popup>,
    type_probe: BoundsCell,
    add_probe: BoundsCell,
    focus: FocusHandle,
    list_scroll: gpui::ScrollHandle,
    actions: ExpressionsActions,
    applying: Rc<std::cell::Cell<bool>>,
    selected_background: Rgba,
    pub(crate) graphs: GraphEditor,
}

thread_local! {
    /// `ExpressionsDialog.open`: the open window and the track it edits.
    static OPEN: RefCell<Option<(AnyWindowHandle, Option<usize>)>> = const { RefCell::new(None) };
}

/// The first half of `ExpressionsDialog.Open`: brings the window to the front if it is open for
/// `track_no`, returning whether it was.
pub fn activate(track_no: Option<usize>, cx: &mut App) -> bool {
    let Some((handle, open_track)) = OPEN.with(|open| open.borrow().clone()) else {
        return false;
    };
    open_track == track_no && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
}

/// The rest of `ExpressionsDialog.Open`: closes the open window and opens one for `track`, or
/// for the project without a track.
pub fn open(
    owner: &Window,
    cx: &mut App,
    look: Look,
    project: Vec<UExpressionDescriptor>,
    track: Option<TrackExpressions>,
    track_color: TrackColor,
    actions: ExpressionsActions,
    graphs: (GraphActions, UProject),
    feed: DocFeed,
) {
    let selected_background = track_color.accent_light_semi();
    let track_no = track.as_ref().map(|t| t.track_no);
    if let Some((handle, _)) = OPEN.with(|open| open.borrow().clone()) {
        let _ = handle.update(cx, |_, window, _| super::close(window));
    }
    let options = DialogOptions { title: look.get("exps.caption"), size: (WIDTH, HEIGHT), resizable: true, placement: Placement::CenterScreen };
    let handle = super::open_window(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let DocFeed { mut news, applying, unsubscribe } = feed;
        cx.on_release(move |_: &mut ExpressionsDialog, cx| {
            if let Some(unsubscribe) = unsubscribe {
                unsubscribe(cx);
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(news) = news.next().await {
                if this.update_in(cx, |this, window, cx| this.on_next(news, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let page = if track.is_some() { Page::Track } else { Page::Project };
        let (track, track_builders) = match track {
            Some(t) => (Some((t.track_no, t.name)), t.descriptors.iter().map(ExpressionBuilder::from_descriptor).collect()),
            None => (None, Vec::new()),
        };
        let mut dialog = ExpressionsDialog {
            look,
            page,
            project: project.iter().map(ExpressionBuilder::from_descriptor).collect(),
            track,
            track_builders,
            selected: Vec::new(),
            boxes: Default::default(),
            box_probes: Default::default(),
            input: None,
            popup: None,
            type_probe: Default::default(),
            add_probe: Default::default(),
            focus,
            list_scroll: gpui::ScrollHandle::new(),
            actions,
            applying,
            selected_background,
            graphs: GraphEditor::new(look, track_color, graphs.0, graphs.1),
        };
        dialog.set_expressions_list();
        dialog
    });
    if let Some(handle) = handle {
        let any: AnyWindowHandle = handle.into();
        OPEN.with(|open| *open.borrow_mut() = Some((any, track_no)));
        let _ = handle.update(cx, |_, window, cx| {
            super::on_closing(window, cx, move |_, _| {
                OPEN.with(|open| {
                    let mut open = open.borrow_mut();
                    if open.as_ref().is_some_and(|(h, _)| *h == any) {
                        *open = None;
                    }
                });
            });
        });
    }
}

impl ExpressionsDialog {
    fn is_track_override(&self) -> bool {
        self.page == Page::Track
    }

    fn list(&self) -> &Vec<ExpressionBuilder> {
        if self.is_track_override() {
            &self.track_builders
        } else {
            &self.project
        }
    }

    fn list_mut(&mut self) -> &mut Vec<ExpressionBuilder> {
        if self.is_track_override() {
            &mut self.track_builders
        } else {
            &mut self.project
        }
    }

    /// `ExpressionsViewModel.Expression`: the first selected item.
    fn expression(&self) -> Option<&ExpressionBuilder> {
        self.selected.first().and_then(|&i| self.list().get(i))
    }

    fn window_title(&self) -> String {
        match (self.page, &self.track) {
            (Page::Track, Some((_, name))) => format!("{}: {name}", self.look.get("exps.track")),
            (_, Some(_)) => self.look.get("exps.project").to_string(),
            (_, None) => self.look.get("exps.caption").to_string(),
        }
    }

    /// `SetExpressionsList`: the page's list with its first item selected.
    fn set_expressions_list(&mut self) {
        self.selected.clear();
        if !self.list().is_empty() {
            self.select_only(0);
        } else {
            self.load_boxes();
        }
    }

    /// Setting `Expression`: the item alone is selected and the form shows it.
    fn select_only(&mut self, index: usize) {
        self.selected = vec![index];
        self.load_boxes();
    }

    fn load_boxes(&mut self) {
        self.input = None;
        let builder = self.expression().cloned();
        for field in FIELDS {
            let text = builder.as_ref().map_or_else(String::new, |b| field.value(b));
            self.boxes[field.index()] = TextBox::new(&text);
        }
    }

    /// A click on a list item in `SelectionMode="Multiple"` toggles it.
    fn toggle_item(&mut self, index: usize, cx: &mut Context<Self>) {
        self.commit_input();
        if let Some(position) = self.selected.iter().position(|&i| i == index) {
            self.selected.remove(position);
        } else {
            self.selected.push(index);
        }
        self.load_boxes();
        cx.notify();
    }

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.commit_input();
        self.popup = None;
        self.page = page;
        if page != Page::Graphs {
            self.set_expressions_list();
        }
        cx.notify();
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        self.commit_input();
        if self.is_track_override() {
            self.popup = Some(Popup::AddMenu { highlighted: None });
        } else {
            self.project.push(ExpressionBuilder::new());
            self.select_only(self.project.len() - 1);
        }
        cx.notify();
    }

    /// The items of the track page's add menu: the project's expressions the track does not
    /// override, then a new one.
    fn add_menu_items(&self) -> Vec<ExpressionBuilder> {
        self.project
            .iter()
            .filter(|exp| !self.track_builders.iter().any(|e| e.abbr == exp.abbr))
            .cloned()
            .chain(std::iter::once(ExpressionBuilder::new()))
            .collect()
    }

    /// `AddItemCommand`.
    fn add_to_track(&mut self, builder: &ExpressionBuilder, cx: &mut Context<Self>) {
        self.track_builders.push(ExpressionBuilder::from_descriptor(&builder.build()));
        if self.is_track_override() {
            self.select_only(self.track_builders.len() - 1);
        }
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        self.commit_input();
        let track_override = self.is_track_override();
        let removed: Vec<usize> =
            self.selected.iter().copied().filter(|&i| self.list().get(i).is_some_and(|b| b.is_removable(track_override))).collect();
        let mut index = 0;
        self.list_mut().retain(|_| {
            let keep = !removed.contains(&index);
            index += 1;
            keep
        });
        self.selected = self
            .selected
            .iter()
            .filter(|i| !removed.contains(i))
            .map(|&i| i - removed.iter().filter(|&&r| r < i).count())
            .collect();
        self.load_boxes();
        cx.notify();
    }

    fn get_suggestions(&mut self, cx: &mut Context<Self>) {
        self.commit_input();
        for suggestions in (self.actions.suggestions)(cx) {
            for suggestion in suggestions {
                if !self.project.iter().any(|b| b.abbr == suggestion.abbr) {
                    self.project.push(ExpressionBuilder::from_descriptor(&suggestion));
                }
            }
        }
        cx.notify();
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_input();
        let checked = check_list(&self.project).map_err(|e| (Page::Project, e)).and_then(|_| {
            if self.track.is_some() {
                check_list(&self.track_builders).map_err(|e| (Page::Track, e))
            } else {
                Ok(())
            }
        });
        if let Err((page, (index, invalid))) = checked {
            if let Some(index) = index {
                if page == self.page {
                    self.select_only(index);
                }
            }
            let text = translate(&invalid, &self.look);
            let title = self.look.get("errors.caption");
            message_box::show(window, cx, self.look, &text, title, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            cx.notify();
            return;
        }
        let project = self.project.iter().map(ExpressionBuilder::build).collect();
        let track = self.track.as_ref().map(|(no, _)| (*no, self.track_builders.iter().map(ExpressionBuilder::build).collect()));
        self.applying.set(true);
        (self.actions.apply)(project, track, cx);
        self.applying.set(false);
    }

    /// `OnNext`: starts over when the expressions change from elsewhere, since unapplied edits
    /// were made against the old ones, keeping the page. A track's window closes when another
    /// project is loaded.
    fn on_next(&mut self, news: DocNews, window: &mut Window, cx: &mut Context<Self>) {
        if news.project_loaded && self.track.is_some() {
            super::close(window);
            return;
        }
        self.graphs.show_project(news.graph_project);
        cx.notify();
        if !news.expressions_changed {
            return;
        }
        self.project = news.project.iter().map(ExpressionBuilder::from_descriptor).collect();
        if let Some((track_no, name)) = &mut self.track {
            if let Some((track_name, descriptors)) = news.tracks.get(*track_no) {
                *name = track_name.clone();
                self.track_builders = descriptors.iter().map(ExpressionBuilder::from_descriptor).collect();
            }
        }
        self.popup = None;
        if self.page != Page::Graphs {
            self.set_expressions_list();
        }
        cx.notify();
    }

    fn set_kind(&mut self, kind: usize, cx: &mut Context<Self>) {
        if let Some(&index) = self.selected.first() {
            if let Some(builder) = self.list_mut().get_mut(index) {
                builder.kind = kind;
            }
        }
        self.popup = None;
        cx.notify();
    }

    fn toggle_flag(&mut self, skip_output: bool, cx: &mut Context<Self>) {
        if let Some(&index) = self.selected.first() {
            if let Some(builder) = self.list_mut().get_mut(index) {
                if skip_output {
                    builder.skip_output_if_default = !builder.skip_output_if_default;
                } else {
                    builder.is_flag = !builder.is_flag;
                }
            }
        }
        cx.notify();
    }

    /// `FloatEditor` while typing: a text that reads as a new number sets the value, which
    /// writes its own text back; other text waits for the focus to leave.
    fn on_text_edited(&mut self, field: Field) {
        let Some(&index) = self.selected.first() else {
            return;
        };
        let text = self.boxes[field.index()].text.clone();
        let Some(builder) = self.list_mut().get_mut(index) else {
            return;
        };
        if !field.is_float() {
            field.set_text(builder, &text);
            return;
        }
        let Ok(value) = text.trim().parse::<f32>() else {
            return;
        };
        if value == field.float(builder) {
            return;
        }
        field.set_float(builder, value);
        let text = float_text(value);
        if self.boxes[field.index()].text != text {
            let mut text_box = TextBox::new(&text);
            text_box.focused = true;
            let end = text.encode_utf16().count();
            text_box.replace_text_in_range(Some(end..end), "");
            self.boxes[field.index()] = text_box;
        }
    }

    /// `FloatEditor.OnLostFocus`: text that is not a number shows the value again.
    fn commit_input(&mut self) {
        let Some(field) = self.input.take() else {
            return;
        };
        self.boxes[field.index()].focused = false;
        if !field.is_float() {
            return;
        }
        if self.boxes[field.index()].text.trim().parse::<f32>().is_err() {
            if let Some(builder) = self.expression() {
                let text = field.value(builder);
                self.boxes[field.index()] = TextBox::new(&text);
            }
        }
    }

    fn focus_input(&mut self, field: Field, x: f32, window: &Window) {
        if self.input != Some(field) {
            self.commit_input();
        }
        self.input = Some(field);
        let look = self.look;
        self.boxes[field.index()].click(x, window, &look);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Graphs {
            if self.graphs.on_key_down(event, cx) {
                cx.stop_propagation();
            }
            return;
        }
        let Some(field) = self.input else {
            return;
        };
        if event.keystroke.key == "escape" {
            self.commit_input();
            cx.notify();
            return;
        }
        let edited = self.boxes[field.index()].key(event, cx);
        if edited == TextBoxKey::Ignored {
            return;
        }
        if edited == TextBoxKey::Edited {
            self.on_text_edited(field);
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl ExpressionsDialog {
    /// The box typed into: one of the form's, or the graph editor's.
    fn typed_box(&mut self) -> Option<&mut TextBox> {
        if self.page == Page::Graphs {
            return self.graphs.active_box();
        }
        let field = self.input?;
        Some(&mut self.boxes[field.index()])
    }

    fn after_typing(&mut self) {
        if let (Some(field), true) = (self.input, self.page != Page::Graphs) {
            self.on_text_edited(field);
        }
    }
}

impl EntityInputHandler for ExpressionsDialog {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.typed_box()?.text_for_range_utf16(range, adjusted))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.typed_box()?.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        if self.page == Page::Graphs {
            return None;
        }
        self.boxes[self.input?.index()].marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text_box) = self.typed_box() {
            text_box.unmark_text();
        }
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text_box) = self.typed_box() else {
            return;
        };
        text_box.replace_text_in_range(range, text);
        self.after_typing();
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
        let Some(text_box) = self.typed_box() else {
            return;
        };
        text_box.replace_and_mark_text_in_range(range, text, selected);
        self.after_typing();
        cx.notify();
    }

    fn bounds_for_range(&mut self, range: Range<usize>, element: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let look = self.look;
        Some(self.typed_box()?.bounds_for_range_utf16(range, element, window, &look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl ExpressionsDialog {
    fn render_tabs(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.look.theme;
        let mut tabs = vec![(Page::Project, self.look.get("exps.project"))];
        if self.track.is_some() {
            tabs.push((Page::Track, self.look.get("exps.track")));
        }
        tabs.push((Page::Graphs, self.look.get("expressiongraph.tab")));
        let mut strip = div().flex_none().flex().h(px(TAB_HEIGHT));
        for (page, header) in tabs {
            let selected = self.page == page;
            let foreground = if selected { theme.foreground } else { self.look.base(0.6) };
            let mut item = div()
                .id(SharedString::from(format!("tab-{page:?}")))
                .relative()
                .flex_none()
                .h_full()
                .px(px(TAB_PADDING_X))
                .child(super::widgets::row_label(header, FONT_SIZE, foreground, TAB_HEIGHT))
                .on_click(cx.listener(move |this, _, _, cx| this.set_page(page, cx)));
            if selected {
                let (pipe_height, pipe_bottom) = TAB_PIPE;
                item = item.child(
                    div().absolute().left(px(TAB_PADDING_X)).right(px(TAB_PADDING_X)).bottom(px(pipe_bottom)).h(px(pipe_height)).bg(theme.accent1),
                );
            }
            strip = strip.child(item);
        }
        strip
    }

    fn render_list(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let look = self.look;
        let hover = look.base(0.1);
        let mut list = div()
            .id("expressions")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .bg(look.list_background())
            .flex()
            .flex_col();
        for (index, builder) in self.list().iter().enumerate() {
            let selected = self.selected.contains(&index);
            let item = div()
                .id(("expression", index))
                .flex_none()
                .h(px(LIST_ITEM_HEIGHT))
                .px(px(LIST_ITEM_PADDING))
                .overflow_hidden()
                .child(super::widgets::row_label(builder.list_text.clone(), FONT_SIZE, look.theme.foreground, LIST_ITEM_HEIGHT))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_item(index, cx)));
            let item = if selected { item.bg(self.selected_background) } else { item.hover(move |style| style.bg(hover)) };
            list = list.child(item);
        }
        list
    }

    fn form_label(&self, text: &str) -> gpui::Div {
        div()
            .flex_none()
            .w(px(LABEL_WIDTH))
            .mr(px(LABEL_GAP))
            .mb(px(ROW_GAP))
            .text_size(px(FONT_SIZE))
            .text_color(self.look.theme.foreground)
            .child(text.to_string())
    }

    fn form_row(&self, label_text: &str, control: impl IntoElement) -> AnyElement {
        div().flex().items_start().child(self.form_label(label_text)).child(div().flex_1().min_w_0().child(control)).into_any_element()
    }

    fn text_field(&self, field: Field, enabled: bool, margin_bottom: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let text_box = &self.boxes[field.index()];
        let probe = self.box_probes[field.index()].clone();
        let mut element = div()
            .id(SharedString::from(format!("field-{field:?}")))
            .relative()
            .mb(px(margin_bottom))
            .child(text_box.render_enabled(window, &self.look, enabled))
            .child(super::widgets::bounds_probe(probe.clone()));
        if enabled {
            element = element.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.popup = None;
                    let left = probe.get().map_or(0.0, |b| f32::from(b.origin.x));
                    this.focus_input(field, f32::from(event.position.x) - left, window);
                    cx.notify();
                }),
            );
        }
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

    fn render_form(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let look = self.look;
        let builder = self.expression().cloned();
        let is_selected = builder.is_some();
        let is_custom = is_selected && builder.as_ref().is_some_and(ExpressionBuilder::is_custom);
        // Without an expression the visibility bindings have no value and every row shows.
        let visible = |test: fn(&ExpressionBuilder) -> bool| builder.as_ref().is_none_or(test);
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(self.form_row(look.get("exps.name"), self.text_field(Field::Name, is_custom, ROW_GAP, window, cx)));
        rows.push(self.form_row(look.get("exps.abbr"), self.text_field(Field::Abbr, is_custom, ROW_GAP, window, cx)));
        let kind = builder.as_ref().map_or(0, |b| b.kind);
        let on_type: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.popup = if matches!(this.popup, Some(Popup::Type)) { None } else { Some(Popup::Type) };
            cx.notify();
        }));
        let type_text = if is_selected { look.get(TYPE_KEYS[kind]) } else { "" };
        let combo = combo_box("expression-type", type_text, is_custom, &look, self.type_probe.clone(), on_type).w_full().mb(px(ROW_GAP));
        rows.push(self.form_row(look.get("exps.type"), combo));
        if visible(ExpressionBuilder::is_options) {
            let checked = builder.as_ref().is_some_and(|b| b.is_flag);
            let on_click: ClickHandler = Box::new(cx.listener(|this, _, _, cx| this.toggle_flag(false, cx)));
            let check = if is_custom { check_box("is-flag", checked, &look, on_click) } else { check_box("is-flag", checked, &look, Box::new(|_, _, _| {})) };
            rows.push(self.form_row(look.get("exps.isflag"), check.mb(px(ROW_GAP))));
        }
        if visible(ExpressionBuilder::is_numerical) {
            rows.push(self.form_row(look.get("exps.flag"), self.text_field(Field::Flag, is_custom, ROW_GAP, window, cx)));
        }
        if visible(|b| !b.is_options()) {
            rows.push(self.form_row(look.get("exps.minvalue"), self.text_field(Field::Min, is_selected, ROW_GAP, window, cx)));
            rows.push(self.form_row(look.get("exps.maxvalue"), self.text_field(Field::Max, is_selected, ROW_GAP, window, cx)));
        }
        if visible(ExpressionBuilder::is_curve) {
            rows.push(self.form_row(look.get("exps.defaultvalue"), self.text_field(Field::Default, is_selected, ROW_GAP, window, cx)));
        }
        if visible(ExpressionBuilder::is_numerical) {
            rows.push(self.form_row(look.get("exps.systemdefault"), self.text_field(Field::Default, is_selected, ROW_GAP, window, cx)));
            let custom_label = if self.is_track_override() { look.get("exps.trackdefault") } else { look.get("exps.projectdefault") };
            rows.push(self.form_row(custom_label, self.text_field(Field::CustomDefault, is_selected, ROW_GAP, window, cx)));
        }
        if visible(ExpressionBuilder::is_options) {
            rows.push(self.form_row(look.get("exps.optionvalues"), self.text_field(Field::OptionValues, is_selected, 0.0, window, cx)));
            rows.push(
                div()
                    .ml(px(LABEL_WIDTH + LABEL_GAP))
                    .mb(px(ROW_GAP))
                    .child(label(look.get("exps.sepbycomma"), FONT_SIZE, look.theme.foreground))
                    .into_any_element(),
            );
        }
        if visible(ExpressionBuilder::is_numerical) {
            let checked = builder.as_ref().is_some_and(|b| b.skip_output_if_default);
            let on_click: ClickHandler = Box::new(cx.listener(|this, _, _, cx| this.toggle_flag(true, cx)));
            rows.push(self.form_row(look.get("exps.skipoutput"), check_box("skip-output", checked, &look, on_click)));
        }
        div().absolute().left(px(EDITOR_LEFT)).top(px(MARGIN)).w(px(EDITOR_WIDTH)).flex().flex_col().children(rows)
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> gpui::Div {
        let look = self.look;
        let removable = self.expression().is_none_or(|b| b.is_removable(self.is_track_override()));
        let add: ClickHandler = Box::new(cx.listener(|this, _, _, cx| this.add(cx)));
        let remove: ClickHandler = Box::new(cx.listener(|this, _, _, cx| this.remove(cx)));
        let suggestions: ClickHandler = Box::new(cx.listener(|this, _, _, cx| this.get_suggestions(cx)));
        let apply: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.apply(window, cx)));
        let add_remove = div()
            .relative()
            .m(px(MARGIN))
            .w(px(LIST_WIDTH))
            .flex()
            .gap(px(MARGIN))
            .child(button("add", "+", true, &look, add).flex_1().child(super::widgets::bounds_probe(self.add_probe.clone())))
            .child(button("remove", "-", removable, &look, remove).flex_1());
        let right = div()
            .flex()
            .child(button("suggestions", look.get("exps.getsuggestions"), !self.is_track_override(), &look, suggestions).m(px(MARGIN)))
            .child(button("apply", look.get("button.apply"), true, &look, apply).w(px(APPLY_WIDTH)).m(px(MARGIN)));
        div().flex_none().h(px(BUTTON_ROW_HEIGHT)).flex().justify_between().child(add_remove).child(right)
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        if self.page == Page::Graphs {
            return self.graphs.drop_down(window, cx);
        }
        if !matches!(self.popup, Some(Popup::Type)) {
            return None;
        }
        let bounds = self.type_probe.get()?;
        let items: Vec<SharedString> = TYPE_KEYS.iter().map(|key| SharedString::from(self.look.get(key))).collect();
        let selected = self.expression().map(|b| b.kind);
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| this.set_kind(index, cx));
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.popup = None);
        Some(drop_down::combo_list(window, bounds, items, selected, drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }

    fn render_popup(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.popup.as_ref()? {
            Popup::Type => None,
            Popup::AddMenu { highlighted } => {
                let bounds = self.add_probe.get()?;
                let items = self.add_menu_items();
                let entries: Vec<MenuEntry> = items
                    .iter()
                    .enumerate()
                    .map(|(i, b)| {
                        let header = if i + 1 == items.len() { b.name.clone() } else { format!("{}: {}", b.name, b.abbr) };
                        MenuEntry::Item(MenuItem::new(header))
                    })
                    .collect();
                let style = PopupStyle { theme: self.look.theme, family: self.look.family };
                let layout = popup_layout(window, &entries, style.family, PopupKind::Context);
                let menu = render_popup(
                    &entries,
                    &layout,
                    &style,
                    *highlighted,
                    |this: &mut Self, index, _, cx| {
                        if let Some(Popup::AddMenu { highlighted }) = &mut this.popup {
                            if *highlighted != Some(index) {
                                *highlighted = Some(index);
                                cx.notify();
                            }
                        }
                    },
                    move |this: &mut Self, index, _, cx| {
                        this.popup = None;
                        if let Some(builder) = items.get(index) {
                            this.add_to_track(&builder.clone(), cx);
                        }
                    },
                    cx,
                );
                // `Placement="Top"`: above the button, from its left edge.
                let origin = point(bounds.origin.x, bounds.origin.y - px(layout.height));
                Some(deferred(div().absolute().left(origin.x).top(origin.y).child(menu)).with_priority(1).into_any_element())
            }
        }
    }
}

impl Render for ExpressionsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        window.set_window_title(&self.window_title());
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let tabs = self.render_tabs(cx);
        let focus = self.focus.clone();
        let content = if self.page == Page::Graphs {
            div().relative().flex_1().min_h_0().child(self.graphs.render(&focus, window, cx)).into_any_element()
        } else {
            let row = div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .absolute()
                        .left(px(MARGIN))
                        .top(px(MARGIN))
                        .bottom(px(MARGIN))
                        .w(px(LIST_WIDTH))
                        .child(self.render_list(cx))
                        .child(super::widgets::scroll_indicator(self.list_scroll.clone())),
                )
                .child(self.render_form(window, cx));
            div().flex_1().min_h_0().flex().flex_col().child(row).child(self.render_buttons(cx)).into_any_element()
        };
        let popup = self.render_popup(window, cx);
        let graph_popups = if self.page == Page::Graphs { self.graphs.render_popups(window, cx) } else { Vec::new() };
        div()
            .id("expressions-dialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.commit_input();
                    this.popup = None;
                    cx.notify();
                }),
            )
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .flex()
            .flex_col()
            .child(tabs)
            .child(content)
            .children(popup)
            .children(graph_popups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_numerical_expression_needs_a_short_abbreviation() {
        let mut builder = ExpressionBuilder::new();
        builder.abbr = "toolong".to_string();

        let invalid = builder.validate().unwrap();

        assert_eq!(invalid.message, "Abbreviation must be between 1 and 4 characters long.");
        assert_eq!(invalid.translatable, "<translate:errors.expression.abbrlong>: new expression");
    }

    #[test]
    fn a_numerical_default_outside_the_range_is_invalid() {
        let mut builder = ExpressionBuilder::new();
        builder.abbr = "x".to_string();
        builder.default_value = 101.0;

        assert_eq!(builder.validate().unwrap().message, "Default value must be between min and max.");
    }

    #[test]
    fn repeated_abbreviations_are_listed_once() {
        let mut first = ExpressionBuilder::new();
        first.abbr = "x".to_string();
        let builders = vec![first.clone(), first.clone(), first];

        let (index, invalid) = check_list(&builders).unwrap_err();

        assert_eq!(index, None);
        assert_eq!(invalid.message, "Abbreviations must be unique: x");
    }

    #[test]
    fn options_build_from_the_comma_separated_values() {
        let mut builder = ExpressionBuilder::new();
        builder.abbr = " OPT ".to_string();
        builder.kind = 1;
        builder.option_values = "a,b,c".to_string();

        let descriptor = builder.build();

        assert_eq!(descriptor.abbr, "opt");
        assert_eq!(descriptor.option_list(), ["a", "b", "c"]);
        assert_eq!(descriptor.max, 2.0);
    }

    #[test]
    fn a_descriptor_round_trips_through_the_builder() {
        let mut descriptor = UExpressionDescriptor::numerical_with_flag("gender", "gen", -100.0, 100.0, 0.0, "g");
        descriptor.set_custom_default_value(10.0);

        let built = ExpressionBuilder::from_descriptor(&descriptor).build();

        assert_eq!(built, descriptor);
    }

    #[test]
    fn required_expressions_are_not_custom() {
        let mut builder = ExpressionBuilder::new();
        builder.abbr = "vel".to_string();

        assert!(!builder.is_custom());
        assert!(builder.is_removable(true));
        assert!(!builder.is_removable(false));
    }
}

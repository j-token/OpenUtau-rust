//! `ExpressionGraphEditor`: the project's expression graph library, with a node editor for the
//! selected graph. It lives on the Graphs page of the expressions window, which routes its
//! events, keys and typed text here.

mod canvas;
mod layout;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    anchored, canvas as paint_canvas, deferred, div, point, prelude::*, px, svg, AnyElement, App, Bounds, Context,
    DispatchPhase, ElementInputHandler, FocusHandle, FontWeight, KeyDownEvent, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, ScrollDelta, ScrollWheelEvent, SharedString, Window,
};
use openutau_core::format::expression_graph_yaml::format_single;
use openutau_core::ustx::{abbr, UProject};
use openutau_expression_graph::{
    create_default, effective_graph, expression_graph_slot, node_type, paste_nodes, project_graphs, remove_node,
    try_link, would_create_cycle, copy_nodes, Draft, ExpressionGraphFile, ExpressionGraphProgram, GraphFileError,
    ImportResult, RendererCapabilities, UExpressionGraph, UGraphLink, CATEGORIES,
};
use openutau_render::renderer::GraphCapabilities;
use openutau_render::renderers;

use self::canvas::{hit_test, input_dot_at, moved_past_threshold, output_index_of, Drag, EditedField, Hit, Op, Scene, SceneColors, View};
use self::layout::{layout_node, node_title, humanize, FieldKind, LayoutContext, NodeLayout};
use super::drop_down::{self, DropDown};
use super::expressions_dialog::ExpressionsDialog;
use super::message_box::{self, MessageBoxButtons};
use super::text_box::{TextBox, TextBoxKey};
use super::widgets::{bounds_probe, button, check_box, combo_box, label, text_tip, text_width, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE};
use crate::file_dialog;
use crate::theme::{with_opacity, TrackColor, UiFont};
use crate::views::menus::{popup_layout, render_popup, MenuEntry, MenuItem, PopupKind, PopupStyle};
use crate::views::paint::{paint_op, paint_text, Rect};

/// One slot per graph family: the Worldline-R variants use Worldline-R's.
const RENDERERS: [&str; 6] =
    [renderers::CLASSIC, renderers::WORLDLINE_R, renderers::ENUNU, renderers::VOGEN, renderers::DIFFSINGER, renderers::VOICEVOX];

const PANEL_LEFT: f32 = 10.0;
const PANEL_WIDTH: f32 = 210.0;
const CANVAS_LEFT: f32 = 230.0;
const CANVAS_MARGIN: f32 = 10.0;
/// The status line under the canvas: `Margin="0,4,10,8"` around one line.
const STATUS_HEIGHT: f32 = 28.0;
/// Measured: the status text sits 2 px lower than the 16 px line in its margin.
const STATUS_TEXT_BOTTOM: f32 = 6.0;
const LIST_ITEM_HEIGHT: f32 = 24.0;
const LIST_ITEM_PADDING: f32 = 4.0;
const BUTTON_SPACING: f32 = 4.0;
/// The panel's rows, measured from the page bottom to each row's top: the Styles.axaml margins
/// under buttons (4) and text boxes (4) on top of the 6 px spacing.
const LIST_BOTTOM: f32 = 232.0;
const LIBRARY_ROW: f32 = 222.0;
const FILE_ROW: f32 = 190.0;
const NAME_LABEL: f32 = 160.0;
const NAME_BOX: f32 = 138.0;
const RENDERER_LABEL: f32 = 108.0;
const PITCH_LABEL: f32 = 86.0;
const PITCH_COMBO: f32 = 60.0;
const DEFAULT_ROW: f32 = 30.0;
const CHECK_LABEL_GAP: f32 = 6.0;
const TEXT_HEIGHT: f32 = 16.0;
const HINT_MARGIN: f32 = 10.0;
const HINT_OPACITY: f32 = 0.6;
const HELP_BUTTON: f32 = 24.0;
const HELP_MARGIN: f32 = 6.0;
const HELP_ICON: f32 = 16.0;
const HELP_WIDTH: f32 = 380.0;
const HELP_TITLE_MARGIN: (f32, f32) = (14.0, 10.0);
const HELP_GRID_MARGIN: (f32, f32, f32, f32) = (14.0, 10.0, 14.0, 12.0);
const HELP_COLUMN_SPACING: f32 = 16.0;
const HELP_ROW_SPACING: f32 = 6.0;
const LINES_PER_NOTCH: f32 = 3.0;
const PIXELS_PER_NOTCH: f32 = 120.0;
const WHEEL_ZOOM: f32 = 1.1;
const LARGE_CHANGE_STEPS: f64 = 10.0;

/// The help rows: what to do and how.
const HELP_ROWS: [(&str, Option<&str>, Option<&str>); 12] = [
    ("expressiongraph.help.add", Some("expressiongraph.help.add.gesture"), None),
    ("expressiongraph.help.link", Some("expressiongraph.help.link.gesture"), None),
    ("expressiongraph.help.unlink", Some("expressiongraph.help.unlink.gesture"), None),
    ("expressiongraph.help.move", Some("expressiongraph.help.move.gesture"), None),
    ("expressiongraph.help.pan", Some("expressiongraph.help.pan.gesture"), None),
    ("expressiongraph.help.zoom", Some("expressiongraph.help.zoom.gesture"), None),
    ("expressiongraph.help.fit", None, Some("Home")),
    ("expressiongraph.help.select", Some("expressiongraph.help.select.gesture"), None),
    ("expressiongraph.help.selectall", None, Some("Ctrl+A / Esc")),
    ("expressiongraph.help.copy", None, Some("Ctrl+C / Ctrl+X / Ctrl+V")),
    ("expressiongraph.duplicatenodes", None, Some("Ctrl+D")),
    ("expressiongraph.delete", None, Some("Delete")),
];

/// An edit of the project's graphs, run as one undoable step; returns the project after it.
pub type EditGraphs = Rc<dyn Fn(Box<dyn FnOnce(&mut Draft)>, &mut App) -> Option<UProject>>;

/// What the editor changes in the main window. Each returns the project after the change.
pub struct GraphActions {
    pub edit: EditGraphs,
    pub undo: Rc<dyn Fn(&mut App) -> Option<UProject>>,
    pub redo: Rc<dyn Fn(&mut App) -> Option<UProject>>,
    pub import: Rc<dyn Fn(&Path, &mut App) -> Option<Result<(ImportResult, UProject), GraphFileError>>>,
}

/// The parts of a project the editor shows: its expressions, graphs and tracks.
pub fn snapshot(project: &UProject) -> UProject {
    UProject {
        expressions: project.expressions.clone(),
        expression_graphs: project.expression_graphs.clone(),
        default_expression_graphs: project.default_expression_graphs.clone(),
        tracks: project.tracks.clone(),
        ..UProject::default()
    }
}

thread_local! {
    /// Copied nodes, shared by every graph editor in this session.
    static CLIPBOARD: RefCell<Option<UExpressionGraph>> = const { RefCell::new(None) };
}

#[derive(Clone, Debug, PartialEq)]
enum Editing {
    Name,
    Field { node: i32, field: usize, name: String, number: bool, allow_empty: bool, original: String },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum MenuKind {
    New,
    Add { at: (f32, f32) },
    Node,
}

struct MenuLevel {
    entries: Vec<MenuEntry>,
    x: f32,
    y: f32,
    highlighted: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ListOpen {
    PitchCurve,
    Field { node: i32, field: usize },
}

#[derive(Default)]
struct Probes {
    host: BoundsCell,
    pitch_combo: BoundsCell,
    help_button: BoundsCell,
}

type Cx<'a> = Context<'a, ExpressionsDialog>;

pub struct GraphEditor {
    look: Look,
    track_color: TrackColor,
    actions: GraphActions,
    project: UProject,
    graphs: Vec<UExpressionGraph>,
    selected_id: Option<String>,
    name_box: TextBox,
    field_box: TextBox,
    editing: Option<Editing>,
    menu: Option<(MenuKind, Vec<MenuLevel>)>,
    list_open: Option<ListOpen>,
    help_open: bool,
    status: String,
    graph: Option<UExpressionGraph>,
    layouts: Vec<NodeLayout>,
    view: View,
    selection: Vec<i32>,
    drag: Drag,
    /// The pointer on the node layer while it is over the canvas: where pastes land.
    pointer: Option<(f32, f32)>,
    probes: Probes,
    list_scroll: gpui::ScrollHandle,
}

fn adds(modifiers: &Modifiers) -> bool {
    modifiers.control || modifiers.platform || modifiers.shift
}

impl GraphEditor {
    pub fn new(look: Look, track_color: TrackColor, actions: GraphActions, project: UProject) -> Self {
        let mut editor = GraphEditor {
            look,
            track_color,
            actions,
            project,
            graphs: Vec::new(),
            selected_id: None,
            name_box: TextBox::default(),
            field_box: TextBox::default(),
            editing: None,
            menu: None,
            list_open: None,
            help_open: false,
            status: String::new(),
            graph: None,
            layouts: Vec::new(),
            view: View::default(),
            selection: Vec::new(),
            drag: Drag::None,
            pointer: None,
            probes: Probes::default(),
            list_scroll: gpui::ScrollHandle::new(),
        };
        editor.refresh();
        editor
    }

    fn text(&self, key: &'static str) -> &'static str {
        self.look.get(key)
    }

    fn selected_graph(&self) -> Option<&UExpressionGraph> {
        self.graphs.iter().find(|g| Some(&g.id) == self.selected_id.as_ref())
    }

    /// `OnNext`: the project after a graph, expression or track change.
    pub fn show_project(&mut self, project: UProject) {
        self.project = project;
        self.refresh();
    }

    fn refresh(&mut self) {
        self.graphs = project_graphs(&self.project);
        if !self.graphs.iter().any(|g| Some(&g.id) == self.selected_id.as_ref()) {
            self.selected_id = self.graphs.first().map(|g| g.id.clone());
        }
        let graph = self.selected_graph().cloned();
        let focused = self.editing == Some(Editing::Name);
        self.name_box = TextBox::new(graph.as_ref().and_then(|g| g.name.as_deref()).unwrap_or(""));
        if focused {
            self.name_box.focused = true;
            self.name_box.move_caret(self.name_box.text.len(), false);
        }
        if matches!(self.editing, Some(Editing::Field { .. })) {
            self.editing = None;
        }
        if matches!(self.drag, Drag::Nodes { .. } | Drag::Link { .. } | Drag::Slider { .. }) {
            self.drag = Drag::None;
        }
        self.selection.retain(|id| graph.as_ref().is_some_and(|g| g.nodes.iter().any(|n| n.id == *id)));
        self.status = graph.as_ref().map_or_else(String::new, |g| self.describe(g));
        self.graph = graph;
    }

    /// Why the graph won't run, or which tracks use it.
    fn describe(&self, graph: &UExpressionGraph) -> String {
        if let Err(error) = ExpressionGraphProgram::compile(graph) {
            return format!("{}: {error}", self.text("expressiongraph.error"));
        }
        let tracks: Vec<&str> = self
            .project
            .tracks
            .iter()
            .filter(|t| effective_graph(&self.project, t).is_some_and(|g| g.id == graph.id))
            .map(|t| t.track_name.as_str())
            .collect();
        if tracks.is_empty() {
            self.text("expressiongraph.unused").to_string()
        } else {
            format!("{}: {}", self.text("expressiongraph.usedby"), tracks.join(", "))
        }
    }

    fn apply(&mut self, project: Option<UProject>) {
        if let Some(project) = project {
            self.show_project(project);
        }
    }

    fn edit_library(&mut self, cx: &mut App, change: impl FnOnce(&mut Draft) + 'static) {
        let project = (self.actions.edit)(Box::new(change), cx);
        self.apply(project);
    }

    fn edit_graph(&mut self, cx: &mut App, change: impl FnOnce(&mut UExpressionGraph) + 'static) {
        let Some(id) = self.graph.as_ref().map(|g| g.id.clone()) else {
            return;
        };
        self.edit_library(cx, move |draft| {
            if let Some(graph) = draft.find(&id) {
                change(graph);
            }
        });
    }

    fn set_parameter(&mut self, node: i32, name: String, value: String, cx: &mut App) {
        self.edit_graph(cx, move |g| {
            if let Some(node) = g.nodes.iter_mut().find(|n| n.id == node) {
                node.set(&name, &value);
            }
        });
    }

    fn select_graph(&mut self, id: String, cx: &mut Cx) {
        self.commit_text(cx);
        if self.selected_id.as_ref() != Some(&id) {
            self.selected_id = Some(id);
            self.refresh();
        }
        cx.notify();
    }

    fn create(&mut self, renderer: &'static str, cx: &mut Cx) {
        let name = format!("{renderer} {}", self.text("expressiongraph.graph"));
        let renders_pitch = renderers::get_or_create(renderer).is_some_and(|r| r.supports_render_pitch());
        let id = Rc::new(RefCell::new(None));
        let created = id.clone();
        let project = (self.actions.edit)(
            Box::new(move |draft| {
                let id = draft.new_id(&name);
                draft.graphs.push(create_default(&id, &name, renderer, renders_pitch));
                // The first graph for a renderer becomes its default.
                draft.defaults.entry(renderer.to_string()).or_insert_with(|| id.clone());
                *created.borrow_mut() = Some(id);
            }),
            cx,
        );
        self.selected_id = id.borrow_mut().take();
        self.apply(project);
        cx.notify();
    }

    fn duplicate(&mut self, cx: &mut Cx) {
        self.commit_text(cx);
        let Some(graph) = self.selected_graph().cloned() else {
            return;
        };
        let name = format!("{} ({})", graph.name.as_deref().unwrap_or(&graph.id), self.text("expressiongraph.copy"));
        let id = Rc::new(RefCell::new(None));
        let created = id.clone();
        let project = (self.actions.edit)(
            Box::new(move |draft| {
                let mut copy = graph;
                copy.id = draft.new_id(&name);
                copy.name = Some(name);
                *created.borrow_mut() = Some(copy.id.clone());
                draft.graphs.push(copy);
            }),
            cx,
        );
        self.selected_id = id.borrow_mut().take();
        self.apply(project);
        cx.notify();
    }

    fn delete_graph(&mut self, cx: &mut Cx) {
        self.commit_text(cx);
        if let Some(id) = self.selected_id.clone() {
            self.edit_library(cx, move |draft| draft.remove(&id));
        }
        cx.notify();
    }

    /// Saves the selected graph with the definitions of the expressions it uses.
    fn export(&mut self, window: &mut Window, cx: &mut Cx) {
        self.commit_text(cx);
        let Some(graph) = self.selected_graph() else {
            return;
        };
        let file_name = format!("{}.ougraph", graph.name.as_deref().unwrap_or(&graph.id));
        let task = file_dialog::save_file(window, self.text("expressiongraph.export"), None, Some(&file_name), &file_dialog::EXPRESSION_GRAPH);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = task.await {
                let _ = this.update_in(cx, |dialog, window, cx| dialog.graphs.export_to(&path, window, cx));
            }
        })
        .detach();
    }

    fn export_to(&mut self, path: &Path, window: &mut Window, cx: &mut Cx) {
        let Some(graph) = self.selected_graph() else {
            return;
        };
        if let Err(error) = ExpressionGraphFile::create(&self.project, graph).save(path) {
            message_box::show_error(window, cx, self.look, &anyhow::Error::from(error), "");
        }
    }

    fn import(&mut self, window: &mut Window, cx: &mut Cx) {
        self.commit_text(cx);
        let task = file_dialog::open_file(window, self.text("expressiongraph.import"), None, &file_dialog::EXPRESSION_GRAPH);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = task.await {
                let _ = this.update_in(cx, |dialog, window, cx| dialog.graphs.import_from(path, window, cx));
            }
        })
        .detach();
    }

    /// Adds a graph from a file, then says which expressions it added and which the project
    /// already defines differently.
    fn import_from(&mut self, path: PathBuf, window: &mut Window, cx: &mut Cx) {
        let Some(imported) = (self.actions.import)(&path, cx) else {
            return;
        };
        let (result, project) = match imported {
            Ok(imported) => imported,
            Err(error) => {
                let message = error.translate_key().map(|key| format!("{}: {}", self.look.get(key), path.display()));
                message_box::show_error(window, cx, self.look, &anyhow::Error::from(error), message.as_deref().unwrap_or(""));
                return;
            }
        };
        self.selected_id = Some(result.graph_id.clone());
        self.show_project(project);
        cx.notify();
        let upper = |abbrs: &[String]| abbrs.iter().map(|a| a.to_uppercase()).collect::<Vec<_>>().join(", ");
        let mut lines = Vec::new();
        if !result.added_expressions.is_empty() {
            lines.push(format!("{}: {}", self.text("expressiongraph.import.added"), upper(&result.added_expressions)));
        }
        if !result.conflicting_expressions.is_empty() {
            lines.push(format!("{}: {}", self.text("expressiongraph.import.conflicts"), upper(&result.conflicting_expressions)));
        }
        if !lines.is_empty() {
            let title = self.text("expressiongraph.import");
            message_box::show(window, cx, self.look, &lines.join("\n\n"), title, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
        }
    }

    fn commit_name(&mut self, cx: &mut App) {
        self.editing = None;
        self.name_box.focused = false;
        let name = self.name_box.text.trim().to_string();
        let Some(graph) = self.selected_graph() else {
            return;
        };
        if name.is_empty() || graph.name.as_deref() == Some(name.as_str()) {
            return;
        }
        let id = graph.id.clone();
        self.edit_library(cx, move |draft| {
            if let Some(target) = draft.find(&id) {
                target.name = Some(name);
            }
        });
    }

    /// `NumberBox` and the text field: a number that doesn't parse shows the value again, and an
    /// empty one removes the parameter where that's allowed.
    fn commit_field(&mut self, cx: &mut App) {
        let Some(Editing::Field { node, name, number, allow_empty, original, .. }) = self.editing.take() else {
            return;
        };
        let input = if number { self.field_box.text.trim().to_string() } else { self.field_box.text.clone() };
        if input == original {
            return;
        }
        if !number {
            self.set_parameter(node, name, input, cx);
        } else if input.is_empty() && allow_empty {
            self.edit_graph(cx, move |g| {
                if let Some(node) = g.nodes.iter_mut().find(|n| n.id == node) {
                    node.parameters.shift_remove(&name);
                }
            });
        } else if let Some(value) = openutau_expression_graph::parse_float(&input) {
            self.set_parameter(node, name, format_single(value), cx);
        }
    }

    fn commit_text(&mut self, cx: &mut App) {
        match self.editing {
            Some(Editing::Name) => self.commit_name(cx),
            Some(Editing::Field { .. }) => self.commit_field(cx),
            None => {}
        }
    }

    fn set_pitch_curve(&mut self, index: usize, cx: &mut Cx) {
        self.list_open = None;
        let Some(graph) = self.selected_graph() else {
            return;
        };
        let preferred = (index == 1).then(|| abbr::PITO.to_string());
        if preferred == graph.preferred_pitch_curve {
            cx.notify();
            return;
        }
        let id = graph.id.clone();
        self.edit_library(cx, move |draft| {
            if let Some(target) = draft.find(&id) {
                target.preferred_pitch_curve = preferred;
            }
        });
        cx.notify();
    }

    fn is_default(&self, graph: &UExpressionGraph) -> bool {
        let slot = graph.renderer.as_deref().map(expression_graph_slot);
        let defaults = self.project.default_expression_graphs.as_ref();
        slot.and_then(|slot| defaults.and_then(|d| d.get(slot))).is_some_and(|id| *id == graph.id)
    }

    /// Defaults are per slot: a Worldline-R2 graph is the default of Worldline-R's slot.
    fn toggle_default(&mut self, cx: &mut Cx) {
        self.commit_text(cx);
        let Some(graph) = self.selected_graph() else {
            return;
        };
        let Some(renderer) = graph.renderer.as_deref() else {
            return;
        };
        let is_default = !self.is_default(graph);
        let slot = expression_graph_slot(renderer).to_string();
        let id = graph.id.clone();
        self.edit_library(cx, move |draft| {
            if is_default {
                draft.defaults.insert(slot, id);
            } else if draft.defaults.get(&slot) == Some(&id) {
                draft.defaults.shift_remove(&slot);
            }
        });
        cx.notify();
    }

    // Canvas edits.

    pub fn delete_selected(&mut self, cx: &mut App) {
        if self.selection.is_empty() {
            return;
        }
        let ids = std::mem::take(&mut self.selection);
        self.edit_graph(cx, move |g| ids.iter().for_each(|&id| remove_node(g, id)));
    }

    pub fn copy_selected(&mut self) {
        if let Some(graph) = self.graph.as_ref().filter(|_| !self.selection.is_empty()) {
            let copied = copy_nodes(graph, &self.selection);
            CLIPBOARD.with(|c| *c.borrow_mut() = Some(copied));
        }
    }

    /// Pastes the copied nodes at `at`, or beside where they were copied from.
    fn paste_at(&mut self, at: Option<(f32, f32)>, cx: &mut App) {
        let Some(copied) = CLIPBOARD.with(|c| c.borrow().clone()).filter(|c| !c.nodes.is_empty()) else {
            return;
        };
        let (dx, dy) = match at {
            Some((x, y)) => {
                let left = copied.nodes.iter().map(|n| n.x).fold(f32::INFINITY, f32::min);
                let top = copied.nodes.iter().map(|n| n.y).fold(f32::INFINITY, f32::min);
                ((x - left).round_ties_even(), (y - top).round_ties_even())
            }
            None => (canvas::PASTE_OFFSET, canvas::PASTE_OFFSET),
        };
        self.paste(copied, dx, dy, cx);
    }

    fn paste(&mut self, copied: UExpressionGraph, dx: f32, dy: f32, cx: &mut App) {
        let pasted = Rc::new(RefCell::new(Vec::new()));
        let ids = pasted.clone();
        self.edit_graph(cx, move |g| *ids.borrow_mut() = paste_nodes(g, &copied, dx, dy));
        let pasted = pasted.borrow().clone();
        if !pasted.is_empty() {
            self.selection = pasted;
        }
    }

    pub fn duplicate_selected(&mut self, cx: &mut App) {
        let Some(graph) = self.graph.as_ref().filter(|_| !self.selection.is_empty()) else {
            return;
        };
        let copied = copy_nodes(graph, &self.selection);
        self.paste(copied, canvas::PASTE_OFFSET, canvas::PASTE_OFFSET, cx);
    }

    fn select_all(&mut self) {
        self.selection = self.layouts.iter().map(|l| l.id).collect();
    }

    fn fit_all(&mut self) {
        let nodes: Vec<Rect> = self.layouts.iter().map(NodeLayout::bounds).collect();
        let size = self.probes.host.get().map_or((0.0, 0.0), |b| (f32::from(b.size.width), f32::from(b.size.height)));
        self.view.fit(&nodes, size);
    }

    // Pointer.

    fn host_point(&self, position: gpui::Point<Pixels>) -> (f32, f32) {
        let origin = self.probes.host.get().map_or(point(px(0.0), px(0.0)), |b| b.origin);
        (f32::from(position.x - origin.x), f32::from(position.y - origin.y))
    }

    /// Avalonia's light dismiss: a press outside an open menu or flyout only closes it.
    fn dismiss_popups(&mut self) -> bool {
        let open = self.menu.is_some() || self.help_open;
        self.menu = None;
        self.help_open = false;
        open
    }

    fn on_press(&mut self, button: MouseButton, event: &MouseDownEvent, window: &mut Window, cx: &mut Cx) {
        cx.stop_propagation();
        if self.dismiss_popups() {
            cx.notify();
            return;
        }
        let host = self.host_point(event.position);
        let at = self.view.to_canvas(host);
        let hit = hit_test(&self.layouts, at);
        let on_edited_field = matches!((&self.editing, &hit), (Some(Editing::Field { node, field, .. }), Hit::Field { node: n, field: f }) if node == n && field == f);
        if !on_edited_field {
            self.commit_text(cx);
        }
        match button {
            MouseButton::Middle => self.begin_pan(host, false),
            MouseButton::Right => self.right_press(hit, at, event, window),
            MouseButton::Left => self.left_press(hit, at, host, event, window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn begin_pan(&mut self, host: (f32, f32), clears: bool) {
        self.drag = Drag::Pan { start: host, pan_start: self.view.offset, clears, moved: false };
    }

    fn right_press(&mut self, hit: Hit, at: (f32, f32), event: &MouseDownEvent, window: &mut Window) {
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        match hit {
            Hit::Header { node } => {
                // The menu acts on the selection, which the right-click made include this node.
                if !self.selection.contains(&node) {
                    self.selection = vec![node];
                }
                let entries = vec![
                    MenuEntry::Item(MenuItem::new(self.look.strings.try_get("expressiongraph.copynodes").unwrap_or("Copy")).gesture("Ctrl+C")),
                    MenuEntry::Item(MenuItem::new(self.look.strings.try_get("expressiongraph.duplicatenodes").unwrap_or("Duplicate")).gesture("Ctrl+D")),
                    MenuEntry::Item(MenuItem::new(self.look.strings.try_get("expressiongraph.deletenode").unwrap_or("Delete")).gesture("Delete")),
                ];
                self.open_menu(MenuKind::Node, entries, (x, y), window);
            }
            Hit::Empty if self.graph.is_some() => {
                let entries = self.add_menu_entries();
                self.open_menu(MenuKind::Add { at }, entries, (x, y), window);
            }
            _ => {}
        }
    }

    fn add_menu_entries(&self) -> Vec<MenuEntry> {
        let strings = self.look.strings;
        let mut entries: Vec<MenuEntry> = CATEGORIES
            .iter()
            .map(|(category, types)| {
                let header = strings.try_get(&format!("expressiongraph.category.{category}")).map_or_else(|| humanize(category), str::to_string);
                let children = types.iter().map(|t| MenuEntry::Item(MenuItem::new(node_title(&|k| strings.try_get(k), Some(t))))).collect();
                MenuEntry::Item(MenuItem::new(header).children(children))
            })
            .collect();
        if CLIPBOARD.with(|c| c.borrow().is_some()) {
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::Item(MenuItem::new(strings.try_get("expressiongraph.pastenodes").unwrap_or("Paste")).gesture("Ctrl+V")));
        }
        entries
    }

    fn open_menu(&mut self, kind: MenuKind, entries: Vec<MenuEntry>, (x, y): (f32, f32), window: &Window) {
        let layout = popup_layout(window, &entries, self.look.family, PopupKind::Context);
        let viewport = window.viewport_size();
        let x = x.min(f32::from(viewport.width) - layout.width).max(0.0);
        let y = if y + layout.height > f32::from(viewport.height) { (y - layout.height).max(0.0) } else { y };
        self.menu = Some((kind, vec![MenuLevel { entries, x, y, highlighted: None }]));
    }

    fn left_press(&mut self, hit: Hit, at: (f32, f32), host: (f32, f32), event: &MouseDownEvent, window: &mut Window, cx: &mut Cx) {
        match hit {
            Hit::OutputDot { node, output } => {
                self.drag = Drag::Link { from: node, output, end: at, detached: None };
            }
            Hit::InputDot { node, port } => self.begin_relink(node, &port, at),
            Hit::Field { node, field } => self.field_press(node, field, at, window, cx),
            Hit::Header { node } => self.header_press(node, host, &event.modifiers),
            Hit::Body => {}
            Hit::Empty if adds(&event.modifiers) => self.drag = Drag::Select { start: host, current: host },
            Hit::Empty => self.begin_pan(host, true),
        }
    }

    /// Pressing a linked input picks its link up; dropping it elsewhere removes it.
    fn begin_relink(&mut self, node: i32, port: &str, at: (f32, f32)) {
        let Some(graph) = self.graph.as_mut() else {
            return;
        };
        let Some(index) = graph.links.iter().position(|l| l.to == node && l.to_port.as_deref() == Some(port)) else {
            return;
        };
        let link = graph.links.remove(index);
        let output = output_index_of(graph, &link);
        self.drag = Drag::Link { from: link.from, output, end: at, detached: Some(link) };
    }

    fn header_press(&mut self, node: i32, host: (f32, f32), modifiers: &Modifiers) {
        if adds(modifiers) {
            if let Some(position) = self.selection.iter().position(|&id| id == node) {
                self.selection.remove(position);
            } else {
                self.selection.push(node);
            }
            return;
        }
        if !self.selection.contains(&node) {
            self.selection = vec![node];
        }
        let Some(graph) = &self.graph else {
            return;
        };
        // Dragging a selected node moves the whole selection.
        let starts = graph.nodes.iter().filter(|n| self.selection.contains(&n.id)).map(|n| (n.id, n.x, n.y)).collect();
        self.drag = Drag::Nodes { start: host, pressed: node, starts, moved: false };
    }

    fn field_of(&self, node: i32, field: usize) -> Option<(&NodeLayout, &layout::Field)> {
        let layout = self.layouts.iter().find(|l| l.id == node)?;
        Some((layout, layout.fields.get(field)?))
    }

    fn field_press(&mut self, node: i32, field: usize, at: (f32, f32), window: &mut Window, cx: &mut Cx) {
        let Some((layout, field_layout)) = self.field_of(node, field) else {
            return;
        };
        let left = layout.x + field_layout.rect.x;
        let local_x = at.0 - left;
        match field_layout.kind.clone() {
            FieldKind::Number { name, text, allow_empty } => self.begin_typing(node, field, name, text, true, allow_empty, local_x, window),
            FieldKind::Text { name, text } => self.begin_typing(node, field, name, text, false, false, local_x, window),
            FieldKind::Choice { .. } | FieldKind::Expression { .. } => self.list_open = Some(ListOpen::Field { node, field }),
            FieldKind::Bool { name, checked } => {
                let value = if checked { "false" } else { "true" };
                self.set_parameter(node, name, value.to_string(), cx);
            }
            FieldKind::Slider { parameter, value } => {
                let range = (parameter.minimum, parameter.maximum);
                let width = field_layout.rect.w;
                let thumb_center = left + canvas::slider_thumb_left(value, width, range) + layout::SLIDER_THUMB / 2.0;
                let on_thumb = (at.0 - thumb_center).abs() <= layout::SLIDER_THUMB / 2.0;
                let (grab, start) = if on_thumb {
                    (Some(at.0 - thumb_center), value)
                } else {
                    // A press on the track pages by `LargeChange` towards the pointer.
                    let step = parameter.step * LARGE_CHANGE_STEPS;
                    let paged = if at.0 > thumb_center { value + step } else { value - step };
                    (None, paged.clamp(parameter.minimum, parameter.maximum))
                };
                self.drag = Drag::Slider { node, field, value: start, committed: value, grab };
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_typing(&mut self, node: i32, field: usize, name: String, text: String, number: bool, allow_empty: bool, x: f32, window: &Window) {
        let editing = Editing::Field { node, field, name, number, allow_empty, original: text.clone() };
        if self.editing.as_ref() != Some(&editing) {
            self.field_box = TextBox::new(&text);
            self.editing = Some(editing);
        }
        let look = self.look;
        self.field_box.click(x, window, &look);
    }

    fn on_pointer_move(&mut self, position: gpui::Point<Pixels>, cx: &mut Cx) {
        let host = self.host_point(position);
        let inside = self.probes.host.get().is_some_and(|b| b.contains(&position));
        let at = self.view.to_canvas(host);
        self.pointer = inside.then_some(at);
        let zoom = self.view.zoom;
        let layouts = &self.layouts;
        match &mut self.drag {
            Drag::None => return,
            Drag::Pan { start, pan_start, moved, .. } => {
                *moved |= moved_past_threshold(*start, host);
                self.view.offset = (pan_start.0 + host.0 - start.0, pan_start.1 + host.1 - start.1);
            }
            Drag::Nodes { start, starts, moved, .. } => {
                *moved |= moved_past_threshold(*start, host);
                // The pointer moves on the host; nodes move on the zoomed layer.
                let delta = ((host.0 - start.0) / zoom, (host.1 - start.1) / zoom);
                if let Some(graph) = self.graph.as_mut() {
                    for (id, x, y) in starts.iter() {
                        if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == *id) {
                            node.x = (x + delta.0).round_ties_even();
                            node.y = (y + delta.1).round_ties_even();
                        }
                    }
                }
            }
            Drag::Select { current, .. } => *current = host,
            Drag::Link { end, .. } => *end = at,
            Drag::Slider { node, field, value, grab: Some(grab), .. } => {
                let Some(layout) = layouts.iter().find(|l| l.id == *node) else {
                    return;
                };
                if let Some(layout::Field { kind: FieldKind::Slider { parameter, .. }, rect }) = layout.fields.get(*field) {
                    let left = layout.x + rect.x;
                    *value = canvas::slider_value_at(at.0 - *grab, left, rect.w, (parameter.minimum, parameter.maximum));
                }
            }
            Drag::Slider { .. } => return,
        }
        cx.notify();
    }

    fn on_release(&mut self, position: gpui::Point<Pixels>, cx: &mut Cx) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        let host = self.host_point(position);
        match drag {
            Drag::None => return,
            Drag::Pan { clears: true, moved: false, .. } => self.selection.clear(),
            Drag::Pan { .. } => {}
            Drag::Select { start, current } => {
                let (a, b) = (self.view.to_canvas(start), self.view.to_canvas(current));
                let (left, top, right, bottom) = (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
                for layout in &self.layouts {
                    let r = layout.bounds();
                    let intersects = r.x < right && left < r.x + r.w && r.y < bottom && top < r.y + r.h;
                    if intersects && !self.selection.contains(&layout.id) {
                        self.selection.push(layout.id);
                    }
                }
            }
            Drag::Nodes { pressed, starts, moved, .. } => {
                let Some(graph) = &self.graph else {
                    return;
                };
                let positions: Vec<(i32, f32, f32)> = starts
                    .iter()
                    .filter_map(|(id, x, y)| graph.nodes.iter().find(|n| n.id == *id).filter(|n| n.x != *x || n.y != *y).map(|n| (n.id, n.x, n.y)))
                    .collect();
                if !positions.is_empty() {
                    self.edit_graph(cx, move |g| {
                        for (id, x, y) in positions {
                            if let Some(node) = g.nodes.iter_mut().find(|n| n.id == id) {
                                (node.x, node.y) = (x, y);
                            }
                        }
                    });
                } else if !moved {
                    // Clicking one of several selected nodes selects just it.
                    self.selection = vec![pressed];
                }
            }
            Drag::Link { from, output, detached, .. } => self.drop_link(from, output, detached, self.view.to_canvas(host), cx),
            Drag::Slider { node, field, value, committed, .. } => {
                let name = self.field_of(node, field).and_then(|(_, f)| match &f.kind {
                    FieldKind::Slider { parameter, .. } => Some(parameter.name.to_string()),
                    _ => None,
                });
                if let (Some(name), true) = (name, value != committed) {
                    self.set_parameter(node, name, value.to_string(), cx);
                }
            }
        }
        cx.notify();
    }

    fn drop_link(&mut self, from: i32, output: usize, removed: Option<UGraphLink>, end: (f32, f32), cx: &mut App) {
        let Some(graph) = self.graph.as_mut() else {
            return;
        };
        let from_port = graph
            .nodes
            .iter()
            .find(|n| n.id == from)
            .and_then(|n| node_type(n.kind.as_deref()))
            .and_then(|t| t.outputs.get(output))
            .map(|p| p.to_string());
        let same_port = |link: &UGraphLink, to: i32, port: &str| link.to == to && link.to_port.as_deref() == Some(port);
        match (input_dot_at(&self.layouts, end), removed) {
            (Some((to, port)), Some(removed)) if same_port(&removed, to, &port) => graph.links.push(removed),
            (Some((to, _)), removed) if would_create_cycle(graph, from, to) => {
                if let Some(removed) = removed {
                    graph.links.push(removed);
                }
                self.status = self.look.strings.try_get("expressiongraph.cycle").unwrap_or("That link would make a loop.").to_string();
            }
            (Some((to, port)), removed) => self.edit_graph(cx, move |g| {
                if let Some(removed) = removed {
                    g.links.retain(|l| !(l.to == removed.to && l.to_port == removed.to_port));
                }
                try_link(g, from, to, &port, from_port.as_deref());
            }),
            (None, Some(removed)) => self.edit_graph(cx, move |g| g.links.retain(|l| !(l.to == removed.to && l.to_port == removed.to_port))),
            (None, None) => {}
        }
    }

    fn on_wheel(&mut self, event: &ScrollWheelEvent, cx: &mut Cx) {
        let notches = match event.delta {
            ScrollDelta::Lines(lines) => lines.y / LINES_PER_NOTCH,
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / PIXELS_PER_NOTCH,
        };
        let host = self.host_point(event.position);
        self.view.zoom_at(host, self.view.zoom * WHEEL_ZOOM.powf(notches));
        cx.stop_propagation();
        cx.notify();
    }

    // Menus.

    fn on_menu_hover(&mut self, level: usize, index: usize, window: &mut Window, cx: &mut Cx) {
        let family = self.look.family;
        let Some((_, levels)) = self.menu.as_mut() else {
            return;
        };
        if level >= levels.len() || levels[level].highlighted == Some(index) {
            return;
        }
        levels.truncate(level + 1);
        let parent = &mut levels[level];
        parent.highlighted = Some(index);
        if let Some(MenuEntry::Item(item)) = parent.entries.get(index) {
            if item.has_sub_menu() {
                let layout = popup_layout(window, &parent.entries, family, PopupKind::Context);
                let item_y = parent.y + 1.0 + parent.entries[..index].iter().map(MenuEntry::height).sum::<f32>();
                let (dx, dy) = PopupKind::Context.submenu_offset();
                let child = MenuLevel { entries: item.children.clone(), x: parent.x + layout.width + dx, y: item_y + dy, highlighted: None };
                levels.push(child);
            }
        }
        cx.notify();
    }

    fn on_menu_click(&mut self, level: usize, index: usize, cx: &mut Cx) {
        let Some((kind, levels)) = self.menu.as_ref() else {
            return;
        };
        let parent_index = levels.first().and_then(|l| l.highlighted);
        if let Some(MenuEntry::Item(item)) = levels.get(level).and_then(|l| l.entries.get(index)) {
            if item.has_sub_menu() {
                return;
            }
        }
        let kind = *kind;
        self.menu = None;
        match (kind, level) {
            (MenuKind::New, 0) => {
                if let Some(renderer) = self.new_menu_renderers().get(index) {
                    self.create(renderer, cx);
                }
            }
            (MenuKind::Add { at }, 0) => self.paste_at(Some(at), cx),
            (MenuKind::Add { at }, 1) => {
                let kind = parent_index.and_then(|c| CATEGORIES.get(c)).and_then(|(_, types)| types.get(index));
                if let Some(&kind) = kind {
                    let (x, y) = (at.0.round_ties_even(), at.1.round_ties_even());
                    self.edit_graph(cx, move |g| {
                        openutau_expression_graph::add_node(g, kind, x, y);
                    });
                }
            }
            (MenuKind::Node, 0) => match index {
                0 => self.copy_selected(),
                1 => self.duplicate_selected(cx),
                _ => self.delete_selected(cx),
            },
            _ => {}
        }
        cx.notify();
    }

    /// The renderers the project's tracks use first.
    fn new_menu_renderers(&self) -> Vec<&'static str> {
        let mut used: Vec<&'static str> = Vec::new();
        for track in &self.project.tracks {
            let Some(renderer) = track.renderer_settings.renderer.as_deref() else {
                continue;
            };
            let slot = expression_graph_slot(renderer);
            let known = RENDERERS.iter().find(|r| **r == slot).copied();
            if let Some(slot) = known.filter(|s| !used.contains(s)) {
                used.push(slot);
            }
        }
        used.iter().copied().chain(RENDERERS.iter().copied().filter(|r| !used.contains(r))).collect()
    }

    // Keys.

    /// `OnKeyDown`, and typing into the name or a field. Returns whether the key was taken.
    pub fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Cx) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if self.menu.is_some() && key == "escape" {
            self.menu = None;
            cx.notify();
            return true;
        }
        if let Some(editing) = self.editing.clone() {
            if key == "enter" {
                self.commit_text(cx);
                cx.notify();
                return true;
            }
            let text_box = if editing == Editing::Name { &mut self.name_box } else { &mut self.field_box };
            let taken = text_box.key(event, cx) != TextBoxKey::Ignored;
            if taken {
                cx.notify();
            }
            return taken;
        }
        let command = modifiers.control || modifiers.platform;
        let handled = if command && !modifiers.alt {
            match key {
                "z" if !modifiers.shift => {
                    let project = (self.actions.undo)(cx);
                    self.apply(project);
                    true
                }
                "y" | "z" => {
                    let project = (self.actions.redo)(cx);
                    self.apply(project);
                    true
                }
                _ if modifiers.shift => false,
                "c" => {
                    self.copy_selected();
                    true
                }
                "x" => {
                    self.copy_selected();
                    self.delete_selected(cx);
                    true
                }
                "v" => {
                    self.paste_at(self.pointer, cx);
                    true
                }
                "d" => {
                    self.duplicate_selected(cx);
                    true
                }
                "a" => {
                    self.select_all();
                    true
                }
                _ => false,
            }
        } else if modifiers.modified() {
            false
        } else {
            match key {
                "delete" | "backspace" => {
                    self.delete_selected(cx);
                    true
                }
                "escape" => {
                    self.selection.clear();
                    true
                }
                "home" => {
                    self.fit_all();
                    true
                }
                _ => false,
            }
        };
        if handled {
            cx.notify();
        }
        handled
    }

    /// The box typed into, for the window's input handler.
    pub fn active_box(&mut self) -> Option<&mut TextBox> {
        match self.editing {
            Some(Editing::Name) => Some(&mut self.name_box),
            Some(Editing::Field { .. }) => Some(&mut self.field_box),
            None => None,
        }
    }

    /// A press anywhere on the page that no control took: the typed text is committed and any
    /// open menu closes.
    fn on_page_press(&mut self, cx: &mut Cx) {
        self.commit_text(cx);
        self.dismiss_popups();
        cx.notify();
    }

    // Rendering.

    fn compute_layouts(&self, window: &Window) -> Vec<NodeLayout> {
        let Some(graph) = &self.graph else {
            return Vec::new();
        };
        let family = self.look.family;
        let strings = self.look.strings;
        let renderer = graph.renderer.as_deref().and_then(renderers::get_or_create);
        let capabilities = renderer.as_deref().map(GraphCapabilities);
        let context = LayoutContext {
            project: &self.project,
            graph,
            renderer: capabilities.as_ref().map(|c| c as &dyn RendererCapabilities),
            text_width: &|text| text_width(window, text, FONT_SIZE, family),
            title_width: &|text| semibold_width(window, text, family),
            strings: &|key| strings.try_get(key),
        };
        graph
            .nodes
            .iter()
            .map(|node| match &self.editing {
                // A box grows with its text as it is typed.
                Some(Editing::Field { node: id, name, .. }) if *id == node.id => {
                    let mut typed = node.clone();
                    typed.set(name, &self.field_box.text);
                    let mut layout = layout_node(&typed, &context);
                    layout.fields.iter_mut().for_each(|f| restore_original(f, name, node));
                    layout
                }
                _ => layout_node(node, &context),
            })
            .collect()
    }

    fn scene_colors(&self) -> SceneColors {
        let theme = self.look.theme;
        SceneColors {
            background: theme.background,
            foreground: theme.foreground,
            foreground_secondary: theme.foreground_secondary,
            node_border: self.look.base(0.4),
            selected_border: self.track_color.accent,
            neutral_header: theme.neutral_accent,
            output_header: self.track_color.accent,
            warning_header: theme.palette.warning,
            field_border: self.look.border(),
            focus_border: theme.system_accent,
            check: theme.accent1,
            slider_track: self.look.base(0.4),
            marquee_stroke: self.track_color.accent,
            marquee_fill: self.track_color.accent_light_semi(),
        }
    }

    fn scene(&self, window: &Window) -> Vec<Op> {
        let mut ops = Vec::new();
        let Some(graph) = &self.graph else {
            return ops;
        };
        let colors = self.scene_colors();
        let family = self.look.family;
        let measure = |text: &str| text_width(window, text, FONT_SIZE, family);
        let scene = Scene { view: self.view, colors: &colors, selection: &self.selection, measure: &measure };
        let pending = match &self.drag {
            Drag::Link { from, output, end, .. } => Some((*from, *output, *end)),
            _ => None,
        };
        scene.links(&mut ops, graph, &self.layouts, pending);
        let edited = match &self.editing {
            Some(Editing::Field { node, field, .. }) => Some(EditedField { node: *node, field: *field, text_box: &self.field_box }),
            _ => None,
        };
        let slider = match &self.drag {
            Drag::Slider { node, field, value, .. } => Some((*node, *field, *value)),
            _ => None,
        };
        for layout in &self.layouts {
            match slider.filter(|(node, _, _)| *node == layout.id) {
                Some((_, field, value)) => {
                    let mut moved = layout.clone();
                    if let Some(FieldKind::Slider { value: shown, .. }) = moved.fields.get_mut(field).map(|f| &mut f.kind) {
                        *shown = value;
                    }
                    scene.node(&mut ops, &moved, edited.as_ref());
                }
                None => scene.node(&mut ops, layout, edited.as_ref()),
            }
        }
        if let Drag::Select { start, current } = self.drag {
            scene.marquee(&mut ops, start, current);
        }
        ops
    }

    pub fn render(&mut self, focus: &FocusHandle, window: &mut Window, cx: &mut Cx) -> AnyElement {
        self.layouts = self.compute_layouts(window);
        div()
            .id("graph-editor")
            .relative()
            .size_full()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| this.graphs.on_page_press(cx)))
            .child(self.render_panel(focus, window, cx))
            .child(self.render_canvas(window, cx))
            .child(self.render_status())
            .into_any_element()
    }

    fn render_status(&self) -> impl IntoElement {
        let theme = self.look.theme;
        div()
            .absolute()
            .left(px(CANVAS_LEFT))
            .right(px(CANVAS_MARGIN))
            .bottom(px(STATUS_TEXT_BOTTOM))
            .text_size(px(FONT_SIZE))
            .text_color(theme.foreground)
            .child(self.status.clone())
    }

    fn render_panel(&mut self, focus: &FocusHandle, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let graph = self.selected_graph().cloned();
        let has_graph = graph.is_some();
        let at = |bottom: f32| div().absolute().left(px(PANEL_LEFT)).w(px(PANEL_WIDTH)).top(gpui::relative(1.0)).mt(px(-bottom));

        let mut list = div().id("graph-list").size_full().overflow_y_scroll().track_scroll(&self.list_scroll).bg(look.list_background()).flex().flex_col();
        for graph in &self.graphs {
            let text = format!("{}  ·  {}", graph.name.as_deref().unwrap_or(&graph.id), graph.renderer.as_deref().unwrap_or(""));
            let id = graph.id.clone();
            let selected = Some(&graph.id) == self.selected_id.as_ref();
            let hover = look.base(0.1);
            let item = div()
                .id(SharedString::from(format!("graph-{}", graph.id)))
                .flex_none()
                .h(px(LIST_ITEM_HEIGHT))
                .px(px(LIST_ITEM_PADDING))
                .overflow_hidden()
                .child(super::widgets::row_label(text, FONT_SIZE, theme.foreground, LIST_ITEM_HEIGHT))
                .on_click(cx.listener(move |this, _, _, cx| this.graphs.select_graph(id.clone(), cx)));
            list = list.child(if selected { item.bg(self.track_color.accent_light_semi()) } else { item.hover(move |s| s.bg(hover)) });
        }
        let list = div()
            .absolute()
            .left(px(PANEL_LEFT))
            .top(px(CANVAS_MARGIN))
            .w(px(PANEL_WIDTH))
            .bottom(px(LIST_BOTTOM))
            .child(list)
            .child(super::widgets::scroll_indicator(self.list_scroll.clone()));

        let listen = |f: fn(&mut GraphEditor, &mut Window, &mut Cx)| -> ClickHandler { Box::new(cx.listener(move |this, _, window, cx| f(&mut this.graphs, window, cx))) };
        let new_button: ClickHandler = Box::new(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
            let editor = &mut this.graphs;
            editor.commit_text(cx);
            let entries = editor.new_menu_renderers().into_iter().map(|r| MenuEntry::Item(MenuItem::new(r))).collect();
            let position = event.position();
            editor.open_menu(MenuKind::New, entries, (f32::from(position.x), f32::from(position.y)), window);
            cx.notify();
        }));
        let row = |cells: Vec<gpui::Stateful<gpui::Div>>| {
            let columns = cells.len() as f32;
            let width = ((PANEL_WIDTH - (columns - 1.0) * BUTTON_SPACING) / columns).floor();
            let mut row = div().relative().h(px(CONTROL_HEIGHT));
            for (index, cell) in cells.into_iter().enumerate() {
                row = row.child(cell.absolute().left(px(index as f32 * (width + BUTTON_SPACING))).w(px(width)));
            }
            row
        };
        let library = row(vec![
            button("graph-new", self.text("expressiongraph.new"), true, &look, new_button),
            button("graph-duplicate", self.text("expressiongraph.duplicate"), has_graph, &look, listen(|e, _, cx| e.duplicate(cx))),
            button("graph-delete", self.text("expressiongraph.delete"), has_graph, &look, listen(|e, _, cx| e.delete_graph(cx))),
        ]);
        let files = row(vec![
            button("graph-import", self.text("expressiongraph.import"), true, &look, listen(|e, window, cx| e.import(window, cx))),
            button("graph-export", self.text("expressiongraph.export"), has_graph, &look, listen(|e, window, cx| e.export(window, cx))),
        ]);

        let name_editing = self.editing == Some(Editing::Name);
        let mut name_box = div().id("graph-name").relative().child(self.name_box.render_enabled(window, &look, has_graph));
        if has_graph {
            let probe = BoundsCell::default();
            name_box = name_box.child(bounds_probe(probe.clone())).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let editor = &mut this.graphs;
                    if editor.editing != Some(Editing::Name) {
                        editor.commit_text(cx);
                        editor.editing = Some(Editing::Name);
                    }
                    editor.dismiss_popups();
                    let left = probe.get().map_or(0.0, |b| f32::from(b.origin.x));
                    let look = editor.look;
                    editor.name_box.click(f32::from(event.position.x) - left, window, &look);
                    cx.notify();
                }),
            );
        }
        if name_editing || matches!(self.editing, Some(Editing::Field { .. })) {
            let entity = cx.entity();
            let focus = focus.clone();
            let input = paint_canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx));
            name_box = name_box.child(input.absolute().size_full());
        }

        let renderer_text = graph.as_ref().map_or(String::new(), |g| format!("{}: {}", self.text("expressiongraph.renderer"), g.renderer.as_deref().unwrap_or("")));
        let pitch_index = graph.as_ref().map_or(0, |g| usize::from(g.preferred_pitch_curve.as_deref() == Some(abbr::PITO)));
        let pitch_keys = ["expressiongraph.pitchcurve.pitd", "expressiongraph.pitchcurve.pito"];
        let on_pitch: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            let editor = &mut this.graphs;
            editor.commit_text(cx);
            editor.list_open = if editor.list_open == Some(ListOpen::PitchCurve) { None } else { Some(ListOpen::PitchCurve) };
            cx.notify();
        }));
        let pitch_text = if has_graph { self.text(pitch_keys[pitch_index]) } else { "" };
        let pitch = combo_box("graph-pitch-curve", pitch_text, has_graph, &look, self.probes.pitch_combo.clone(), on_pitch);
        let is_default = graph.as_ref().is_some_and(|g| self.is_default(g));
        let on_default: ClickHandler = if has_graph { listen(|e, _, cx| e.toggle_default(cx)) } else { Box::new(|_, _, _| {}) };
        let default_row = div()
            .flex()
            .gap(px(CHECK_LABEL_GAP))
            .child(check_box("graph-default", is_default, &look, on_default))
            .child(super::widgets::row_label(self.text("expressiongraph.default"), FONT_SIZE, theme.foreground, CONTROL_HEIGHT));

        div()
            .absolute()
            .inset_0()
            .child(list)
            .child(at(LIBRARY_ROW).child(library))
            .child(at(FILE_ROW).child(files))
            .child(at(NAME_LABEL).child(label(self.text("expressiongraph.name"), FONT_SIZE, theme.foreground)))
            .child(at(NAME_BOX).child(name_box))
            .child(at(RENDERER_LABEL).child(label(renderer_text, FONT_SIZE, theme.foreground)))
            .child(at(PITCH_LABEL).child(label(self.text("expressiongraph.pitchcurve"), FONT_SIZE, theme.foreground)))
            .child(at(PITCH_COMBO).child(pitch))
            .child(at(DEFAULT_ROW).child(default_row))
    }

    fn render_canvas(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let ops = self.scene(window);
        let probe = self.probes.host.clone();
        let entity = cx.entity();
        let family = look.family;
        let scene = paint_canvas(
            move |bounds, _, _| probe.set(Some(bounds)),
            move |bounds: Bounds<Pixels>, _, window, cx| {
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    for op in ops {
                        match op {
                            Op::Draw(op) => paint_op(op, bounds.origin, family, window, cx),
                            Op::Text { x, y, text, size, color, semibold, clip } => {
                                let weight = if semibold { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
                                let at = bounds.origin + point(px(x), px(y));
                                let mask = clip.map(|r| gpui::ContentMask {
                                    bounds: Bounds { origin: bounds.origin + point(px(r.x), px(r.y)), size: gpui::size(px(r.w), px(r.h)) },
                                });
                                window.with_content_mask(mask, |window| paint_text(at, text, (size, weight), color, family, window, cx));
                            }
                        }
                    }
                });
                let moving = entity.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        moving.update(cx, |this, cx| this.graphs.on_pointer_move(event.position, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        entity.update(cx, |this, cx| this.graphs.on_release(event.position, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let mut host = div()
            .id("graph-canvas")
            .relative()
            .size_full()
            .overflow_hidden()
            .child(scene)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| this.graphs.on_press(MouseButton::Left, e, window, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, window, cx| this.graphs.on_press(MouseButton::Right, e, window, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, e: &MouseDownEvent, window, cx| this.graphs.on_press(MouseButton::Middle, e, window, cx)))
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| this.graphs.on_wheel(e, cx)));
        for node in &self.layouts {
            let rect = self.view.to_host((node.x, node.y));
            let zoom = self.view.zoom;
            if let Some(problem) = &node.problem {
                host = host.child(
                    div()
                        .id(("graph-node-tip", node.id as u64))
                        .absolute()
                        .left(px(rect.0))
                        .top(px(rect.1))
                        .w(px(node.width * zoom))
                        .h(px(node.height * zoom))
                        .tooltip(text_tip(theme, family, problem.clone())),
                );
            }
        }
        if let Some(graph) = &self.graph {
            if graph.nodes.is_empty() {
                host = host.child(self.hint("expressiongraph.hint"));
            }
        } else {
            host = host.child(self.hint("expressiongraph.hint.nograph"));
        }
        host = host.child(self.render_help_button(cx));

        div()
            .absolute()
            .left(px(CANVAS_LEFT))
            .top(px(CANVAS_MARGIN))
            .right(px(CANVAS_MARGIN))
            .bottom(px(STATUS_HEIGHT))
            .rounded(px(4.0))
            .border_1()
            .border_color(look.base(0.4))
            .overflow_hidden()
            .child(host)
    }

    fn hint(&self, key: &'static str) -> impl IntoElement {
        let color = with_opacity(self.look.theme.foreground, HINT_OPACITY);
        div().absolute().left(px(HINT_MARGIN)).top(px(HINT_MARGIN)).child(label(self.text(key), FONT_SIZE, color))
    }

    fn render_help_button(&self, cx: &mut Cx) -> impl IntoElement {
        let theme = self.look.theme;
        let hover = theme.palette.background_pointer_over;
        let icon = svg().path(crate::icons::HELP.path()).size(px(HELP_ICON)).text_color(theme.foreground_secondary);
        div()
            .id("graph-help")
            .absolute()
            .top(px(HELP_MARGIN))
            .right(px(HELP_MARGIN))
            .size(px(HELP_BUTTON))
            .flex()
            .items_center()
            .justify_center()
            .hover(move |s| s.bg(hover))
            .child(icon)
            .child(bounds_probe(self.probes.help_button.clone()))
            .tooltip(text_tip(theme, self.look.family, self.text("expressiongraph.help")))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let editor = &mut this.graphs;
                    editor.commit_text(cx);
                    let open = !editor.help_open;
                    editor.dismiss_popups();
                    editor.help_open = open;
                    cx.notify();
                }),
            )
    }

    /// The open menus and the help flyout, over the window.
    pub fn render_popups(&self, window: &mut Window, cx: &mut Cx) -> Vec<AnyElement> {
        let mut popups = Vec::new();
        if let Some((_, levels)) = &self.menu {
            let style = PopupStyle { theme: self.look.theme, family: self.look.family };
            for (level, popup) in levels.iter().enumerate() {
                let layout = popup_layout(window, &popup.entries, style.family, PopupKind::Context);
                let menu = render_popup(
                    &popup.entries,
                    &layout,
                    &style,
                    popup.highlighted,
                    move |this: &mut ExpressionsDialog, index, window, cx| this.graphs.on_menu_hover(level, index, window, cx),
                    move |this: &mut ExpressionsDialog, index, _, cx| this.graphs.on_menu_click(level, index, cx),
                    cx,
                );
                let element = deferred(anchored().position(point(px(popup.x), px(popup.y))).child(menu)).with_priority(level + 1);
                popups.push(element.into_any_element());
            }
        }
        if self.help_open {
            if let Some(button) = self.probes.help_button.get() {
                popups.push(self.render_help(button, window));
            }
        }
        popups
    }

    /// The help flyout, `Placement="BottomEdgeAlignedRight"` under the button.
    fn render_help(&self, button: Bounds<Pixels>, window: &Window) -> AnyElement {
        let look = self.look;
        let theme = look.theme;
        let family = look.family;
        let (left, top, right, bottom) = HELP_GRID_MARGIN;
        let rows: Vec<(String, String)> = HELP_ROWS
            .iter()
            .map(|&(what, gesture_key, gesture)| {
                let how = gesture_key.map_or_else(|| gesture.unwrap_or("").to_string(), |k| look.get(k).to_string());
                (look.get(what).to_string(), how)
            })
            .collect();
        let inner = HELP_WIDTH - left - right;
        let first_column = rows.iter().map(|(what, _)| text_width(window, what, FONT_SIZE, family).ceil()).fold(0.0, f32::max).min(inner);
        let mut grid = div().flex().flex_col().gap(px(HELP_ROW_SPACING)).pl(px(left)).pr(px(right)).pt(px(top)).pb(px(bottom));
        for (what, how) in rows {
            grid = grid.child(
                div()
                    .flex()
                    .gap(px(HELP_COLUMN_SPACING))
                    .child(div().flex_none().w(px(first_column)).text_color(theme.foreground).child(what))
                    .child(div().flex_1().min_w_0().text_color(theme.foreground_secondary).child(how)),
            );
        }
        let (title_x, title_y) = HELP_TITLE_MARGIN;
        let flyout = div()
            .w(px(HELP_WIDTH + 2.0))
            .bg(theme.background)
            .border_1()
            .border_color(theme.menu_border)
            .ui_font(family)
            .text_size(px(FONT_SIZE))
            .line_height(px(TEXT_HEIGHT))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().px(px(title_x)).py(px(title_y)).font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(look.get("expressiongraph.help")))
            .child(div().h(px(1.0)).bg(theme.menu_border))
            .child(grid);
        let x = f32::from(button.origin.x + button.size.width) - (HELP_WIDTH + 2.0);
        let y = f32::from(button.origin.y + button.size.height);
        deferred(anchored().position(point(px(x), px(y))).child(flyout)).with_priority(1).into_any_element()
    }

    /// The open list of the pitch curve combo or a node's choice, for the window to show.
    pub fn drop_down(&self, window: &Window, cx: &mut Cx) -> Option<DropDown> {
        let open = self.list_open?;
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut ExpressionsDialog| this.graphs.list_open = None);
        let entity = cx.entity().downgrade();
        match open {
            ListOpen::PitchCurve => {
                let anchor = self.probes.pitch_combo.get()?;
                let graph = self.selected_graph()?;
                let items = ["expressiongraph.pitchcurve.pitd", "expressiongraph.pitchcurve.pito"].map(|k| SharedString::from(self.text(k))).to_vec();
                let selected = usize::from(graph.preferred_pitch_curve.as_deref() == Some(abbr::PITO));
                let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
                    let _ = entity.update(cx, |this, cx| this.graphs.set_pitch_curve(index, cx));
                });
                Some(drop_down::combo_list(window, anchor, items, Some(selected), drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
            }
            ListOpen::Field { node, field } => {
                let (layout, field_layout) = self.field_of(node, field)?;
                let host = self.probes.host.get()?;
                let (x, y) = self.view.to_host((layout.x + field_layout.rect.x, layout.y + field_layout.rect.y));
                let zoom = self.view.zoom;
                let anchor = Bounds {
                    origin: host.origin + point(px(x), px(y)),
                    size: gpui::size(px(field_layout.rect.w * zoom), px(field_layout.rect.h * zoom)),
                };
                let (name, values, items, selected): (String, Vec<String>, Vec<SharedString>, Option<usize>) = match &field_layout.kind {
                    FieldKind::Choice { name, options, selected } => (
                        name.clone(),
                        options.iter().map(|o| o.to_string()).collect(),
                        options.iter().map(|o| SharedString::from(o.to_string())).collect(),
                        options.iter().position(|o| o == selected),
                    ),
                    FieldKind::Expression { name, choices, selected } => (
                        name.clone(),
                        choices.iter().map(|c| c.abbr.clone()).collect(),
                        choices.iter().map(|c| SharedString::from(c.label.clone())).collect(),
                        *selected,
                    ),
                    _ => return None,
                };
                let current = selected.and_then(|i| values.get(i).cloned());
                let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
                    let (name, value) = (name.clone(), values.get(index).cloned());
                    let current = current.clone();
                    let _ = entity.update(cx, |this, cx| {
                        this.graphs.list_open = None;
                        if let Some(value) = value.filter(|v| Some(v) != current.as_ref()) {
                            this.graphs.set_parameter(node, name, value, cx);
                        }
                        cx.notify();
                    });
                });
                Some(drop_down::combo_list(window, anchor, items, selected, drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
            }
        }
    }
}

/// The typed text only sizes the box; the field keeps the value it is committed against.
fn restore_original(field: &mut layout::Field, typed_name: &str, node: &openutau_expression_graph::UGraphNode) {
    if let FieldKind::Number { name, text, .. } | FieldKind::Text { name, text } = &mut field.kind {
        if name == typed_name {
            *text = node.get_string(name).unwrap_or("").to_string();
        }
    }
}

fn semibold_width(window: &Window, text: &str, family: &str) -> f32 {
    if text.contains(['\n', '\r']) {
        return text.split(['\n', '\r']).map(|line| semibold_width(window, line, family)).fold(0.0, f32::max);
    }
    if text.is_empty() {
        return 0.0;
    }
    let font = gpui::Font { weight: FontWeight::SEMIBOLD, ..crate::theme::kerned_font(family.to_string()) };
    let run = gpui::TextRun { len: text.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(SharedString::from(text.to_string()), px(FONT_SIZE), &[run], None);
    f32::from(line.width)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::UTrack;

    #[test]
    fn a_snapshot_keeps_tracks_and_graphs_but_no_parts() {
        let mut project = UProject::default();
        project.tracks.push(UTrack::named("Track2"));
        project.default_expression_graphs = Some([("CLASSIC".to_string(), "g".to_string())].into_iter().collect());

        let snapshot = snapshot(&project);

        assert_eq!(snapshot.tracks.len(), 2);
        assert_eq!(snapshot.default_expression_graphs, project.default_expression_graphs);
        assert!(snapshot.parts.is_empty());
    }
}

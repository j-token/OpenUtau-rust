//! `TrackSettingsDialog` and `TrackSettingsViewModel`: the resampler and wavtool of a classic
//! track, and the expression graph of any track with a renderer. OK applies them.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{div, prelude::*, px, App, Context, SharedString, Window};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;
use openutau_core::ustx::{UProject, UTrack};
use openutau_render::classic::{Resampler, ToolsManager, Wavtool};
use openutau_render::renderers::{self, CLASSIC};

use super::drop_down::{self, DropDown};
use super::widgets::{button, combo_box, label, text_line_height, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const WIDTH: f32 = 320.0;
const MARGIN: f32 = 8.0;
const COLUMN_GAP: f32 = 8.0;
const OK_MARGIN_TOP: f32 = 8.0;
/// The `Margin="0,4"` of the Button and ComboBox styles.
const CONTROL_MARGIN_Y: f32 = 4.0;
const CONTROL_ROW: f32 = CONTROL_HEIGHT + 2.0 * CONTROL_MARGIN_Y;

/// A graph the track can use; `id` is none for the renderer's default.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphChoice {
    pub id: Option<String>,
    pub label: String,
}

/// What OK applies: the graph choice, and for a classic track its resampler and wavtool.
pub struct TrackSettingsResult {
    pub graph: Option<GraphChoice>,
    pub tools: Option<(String, String)>,
}

pub type OnFinish = Box<dyn FnOnce(TrackSettingsResult, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Combo {
    Resampler,
    Wavtool,
    Graph,
}

pub struct TrackSettingsDialog {
    look: Look,
    renderer: Option<String>,
    resamplers: Vec<Arc<dyn Resampler>>,
    resampler: Option<usize>,
    wavtools: Vec<Arc<dyn Wavtool>>,
    wavtool: Option<usize>,
    graphs: Vec<GraphChoice>,
    graph: usize,
    popup: Option<Combo>,
    probes: [BoundsCell; 3],
    on_finish: Option<OnFinish>,
}

fn expression_graph_slot(renderer: &str) -> String {
    renderers::get_or_create(renderer).map_or_else(|| renderer.to_string(), |r| r.expression_graph_slot())
}

/// The renderer's default first, labelled with the graph it stands for, then every graph made
/// for the renderer. The Worldline-R variants share Worldline-R's graphs.
pub fn graph_choices(project: &UProject, renderer: &str, default_label: &str, none_label: &str) -> Vec<GraphChoice> {
    let slot = expression_graph_slot(renderer);
    let library = openutau_expression_graph::project_graphs(project);
    let in_slot = |renderer: &Option<String>| renderer.as_deref().is_some_and(|r| expression_graph_slot(r) == slot);
    let default_id = project.default_expression_graphs.as_ref().and_then(|defaults| defaults.get(&slot));
    let default_graph = library.iter().find(|g| Some(&g.id) == default_id && in_slot(&g.renderer));
    let default_name = default_graph.map_or(none_label, |g| g.name.as_deref().unwrap_or(&g.id));
    let mut choices = vec![GraphChoice { id: None, label: format!("{default_label} ({default_name})") }];
    choices.extend(
        library
            .iter()
            .filter(|g| in_slot(&g.renderer))
            .map(|g| GraphChoice { id: Some(g.id.clone()), label: g.name.clone().unwrap_or_else(|| g.id.clone()) }),
    );
    choices
}

/// The track's tool, else the renderer's default from the preferences, else the built-in one.
fn tool_name(track_setting: Option<&str>, defaults: &std::collections::HashMap<String, String>, renderer: &str) -> String {
    match track_setting.filter(|name| !name.is_empty()) {
        Some(name) => name.to_string(),
        None => defaults.get(renderer).cloned().unwrap_or_default(),
    }
}

/// `TrackHeader.TrackSettingsButtonClicked`: only for a track whose singer is found.
pub fn open(owner: &Window, cx: &mut App, look: Look, project: &UProject, track: &UTrack, on_finish: OnFinish) {
    if !track.singer_found() {
        return;
    }
    let tools = ToolsManager::inst();
    tools.initialize();
    let renderer = track.renderer_settings.renderer.clone().filter(|r| !r.is_empty());
    let mut dialog = TrackSettingsDialog {
        look,
        renderer: renderer.clone(),
        resamplers: Vec::new(),
        resampler: None,
        wavtools: Vec::new(),
        wavtool: None,
        graphs: Vec::new(),
        graph: 0,
        popup: None,
        probes: Default::default(),
        on_finish: Some(on_finish),
    };
    if let Some(renderer) = &renderer {
        let settings = &track.renderer_settings;
        let (resampler_name, wavtool_name) = {
            let prefs = preferences::get();
            (
                tool_name(settings.resampler.as_deref(), &prefs.default_resamplers, renderer),
                tool_name(settings.wavtool.as_deref(), &prefs.default_wavtools, renderer),
            )
        };
        dialog.resamplers = tools.resamplers();
        let resampler = tools.get_resampler(Some(&resampler_name));
        dialog.resampler = dialog.resamplers.iter().position(|r| r.name() == resampler.name());
        dialog.wavtools = tools.wavtools();
        let wavtool = tools.get_wavtool(Some(&wavtool_name));
        dialog.wavtool = dialog.wavtools.iter().position(|w| w.name() == wavtool.name());
        resampler.check_permissions();
        wavtool.check_permissions();
        let default_label = look.get("tracks.expressiongraph.default");
        dialog.graphs = graph_choices(project, renderer, default_label, look.get("tracks.expressiongraph.none"));
        dialog.graph = dialog.graphs.iter().position(|c| c.id.is_some() && c.id == track.expression_graph).unwrap_or(0);
    }
    let height = dialog.content_height();
    let options = DialogOptions {
        title: look.get("dialogs.tracksettings.caption"),
        size: (WIDTH, height),
        resizable: false,
        placement: Placement::CenterOwner,
    };
    super::open_dialog(owner, cx, options, move |_, _| dialog);
}

impl TrackSettingsDialog {
    fn has_renderer(&self) -> bool {
        self.renderer.is_some()
    }

    /// `NeedsResampler` and `NeedsWavtool`.
    fn needs_tools(&self) -> bool {
        self.renderer.as_deref() == Some(CLASSIC)
    }

    fn label_height(&self, key: &'static str) -> f32 {
        text_line_height(self.look.get(key), FONT_SIZE)
    }

    /// `SizeToContent="Height"`.
    fn content_height(&self) -> f32 {
        let mut height = 2.0 * MARGIN + OK_MARGIN_TOP + CONTROL_HEIGHT;
        if !self.has_renderer() {
            height += self.label_height("warning.renderer");
        }
        if self.needs_tools() {
            height += self.label_height("prefs.rendering.resampler") + self.label_height("prefs.rendering.wavtool") + 4.0 * CONTROL_ROW;
        }
        if self.has_renderer() {
            height += self.label_height("tracks.expressiongraph") + CONTROL_ROW;
        }
        height
    }

    fn select(&mut self, combo: Combo, index: usize) {
        match combo {
            Combo::Resampler => {
                self.resampler = Some(index);
                self.resamplers[index].check_permissions();
            }
            Combo::Wavtool => {
                self.wavtool = Some(index);
                self.wavtools[index].check_permissions();
            }
            Combo::Graph => self.graph = index,
        }
        self.popup = None;
    }

    fn set_default(&self, combo: Combo) {
        let Some(renderer) = self.renderer.clone() else {
            return;
        };
        {
            let mut prefs = preferences::get_mut();
            match combo {
                Combo::Resampler => {
                    let Some(resampler) = self.resampler.map(|i| &self.resamplers[i]) else {
                        return;
                    };
                    prefs.default_resamplers.insert(renderer, resampler.name().to_string());
                }
                Combo::Wavtool => {
                    let Some(wavtool) = self.wavtool.map(|i| &self.wavtools[i]) else {
                        return;
                    };
                    prefs.default_wavtools.insert(renderer, wavtool.name().to_string());
                }
                Combo::Graph => return,
            }
        }
        preferences::save();
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tools = self.needs_tools().then(|| {
            let resampler = self.resampler.map_or_else(String::new, |i| self.resamplers[i].name().to_string());
            let wavtool = self.wavtool.map_or_else(String::new, |i| self.wavtools[i].name().to_string());
            (resampler, wavtool)
        });
        let result = TrackSettingsResult { graph: self.graphs.get(self.graph).cloned(), tools };
        if let Some(on_finish) = self.on_finish.take() {
            on_finish(result, cx);
        }
        super::close(window);
    }

    fn combo_items(&self, combo: Combo) -> (Vec<SharedString>, Option<usize>) {
        match combo {
            Combo::Resampler => (self.resamplers.iter().map(|r| SharedString::from(r.name().to_string())).collect(), self.resampler),
            Combo::Wavtool => (self.wavtools.iter().map(|w| SharedString::from(w.name().to_string())).collect(), self.wavtool),
            Combo::Graph => (self.graphs.iter().map(|g| SharedString::from(g.label.clone())).collect(), Some(self.graph)),
        }
    }

    fn render_combo(&self, combo: Combo, cx: &mut Context<Self>) -> impl IntoElement {
        let (items, selected) = self.combo_items(combo);
        let text = selected.and_then(|i| items.get(i)).map_or_else(String::new, |s| s.to_string());
        let on_click: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
            this.popup = if this.popup == Some(combo) { None } else { Some(combo) };
            cx.notify();
        }));
        let id = match combo {
            Combo::Resampler => "resampler",
            Combo::Wavtool => "wavtool",
            Combo::Graph => "graph",
        };
        combo_box(id, &text, true, &self.look, self.probes[combo as usize].clone(), on_click).w_full().my(px(CONTROL_MARGIN_Y))
    }

    /// The Location and Set As Default buttons under a tool's combo box.
    fn render_tool_buttons(&self, combo: Combo, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        let folder = if combo == Combo::Resampler { PathManager::inst().resamplers_path() } else { PathManager::inst().wavtools_path() };
        let on_location: ClickHandler = Box::new(move |_, _, _| {
            if let Err(e) = super::singers::shell::open_folder(&folder) {
                log::error!("Failed to open {}: {e}", folder.display());
            }
        });
        let on_default: ClickHandler = Box::new(cx.listener(move |this, _, _, _| this.set_default(combo)));
        let id = combo as usize;
        div()
            .flex()
            .gap(px(COLUMN_GAP))
            .py(px(CONTROL_MARGIN_Y))
            .child(button(format!("location-{id}"), look.get("dialogs.tracksettings.location"), true, look, on_location).flex_1())
            .child(button(format!("set-default-{id}"), look.get("dialogs.tracksettings.setasdefault"), true, look, on_default).flex_1())
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        let combo = self.popup?;
        let bounds = self.probes[combo as usize].get()?;
        let (items, selected) = self.combo_items(combo);
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.select(combo, index);
                cx.notify();
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.popup = None);
        Some(drop_down::combo_list(window, bounds, items, selected, drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }
}

impl Render for TrackSettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let theme = look.theme;
        let mut panel = div().flex().flex_col().m(px(MARGIN));
        if !self.has_renderer() {
            panel = panel.child(label(look.get("warning.renderer"), FONT_SIZE, theme.foreground));
        }
        if self.needs_tools() {
            panel = panel
                .child(label(look.get("prefs.rendering.resampler"), FONT_SIZE, theme.foreground))
                .child(self.render_combo(Combo::Resampler, cx))
                .child(self.render_tool_buttons(Combo::Resampler, cx))
                .child(label(look.get("prefs.rendering.wavtool"), FONT_SIZE, theme.foreground))
                .child(self.render_combo(Combo::Wavtool, cx))
                .child(self.render_tool_buttons(Combo::Wavtool, cx));
        }
        if self.has_renderer() {
            panel = panel
                .child(label(look.get("tracks.expressiongraph"), FONT_SIZE, theme.foreground))
                .child(self.render_combo(Combo::Graph, cx));
        }
        let on_ok: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.finish(window, cx)));
        panel = panel.child(button("ok", look.get("button.ok"), true, &look, on_ok).mt(px(OK_MARGIN_TOP)));
        div()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.popup.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_expression_graph::{graphs_to_value, UExpressionGraph};

    fn graph(id: &str, name: Option<&str>, renderer: &str) -> UExpressionGraph {
        UExpressionGraph { id: id.into(), name: name.map(Into::into), renderer: Some(renderer.into()), ..Default::default() }
    }

    #[test]
    fn graph_choices_list_the_default_then_the_renderers_graphs() {
        let mut project = UProject::default();
        let graphs = [graph("a", Some("Soft"), CLASSIC), graph("b", None, CLASSIC), graph("c", Some("Other"), "DIFFSINGER")];
        project.expression_graphs = Some(graphs_to_value(&graphs));
        project.default_expression_graphs = Some([(CLASSIC.to_string(), "a".to_string())].into_iter().collect());

        let choices = graph_choices(&project, CLASSIC, "Renderer default", "none");

        let labels: Vec<_> = choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Renderer default (Soft)", "Soft", "b"]);
        assert_eq!(choices[0].id, None);
        assert_eq!(choices[2].id.as_deref(), Some("b"));
    }

    #[test]
    fn graph_choices_without_a_default_say_none() {
        let project = UProject::default();

        let choices = graph_choices(&project, CLASSIC, "Renderer default", "none");

        assert_eq!(choices, [GraphChoice { id: None, label: "Renderer default (none)".into() }]);
    }

    #[test]
    fn tool_name_prefers_the_tracks_then_the_renderers_default() {
        let defaults = std::collections::HashMap::from([(CLASSIC.to_string(), "moresampler.exe".to_string())]);

        assert_eq!(tool_name(Some("tn_fnds.exe"), &defaults, CLASSIC), "tn_fnds.exe");
        assert_eq!(tool_name(Some(""), &defaults, CLASSIC), "moresampler.exe");
        assert_eq!(tool_name(None, &defaults, "DIFFSINGER"), "");
    }
}

//! `DawIntegrationDialog` and `DawIntegrationViewModel`: the plugins the discovery directory
//! advertises, connecting to them, and the floating how-to-use guide with the one-click
//! bridge install. Closing the dialog leaves the connections running.

use std::sync::Arc;

use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui::{div, prelude::*, px, rgb, rgba, App, Context, FocusHandle, FontWeight, KeyDownEvent, Rgba, ScrollHandle, SharedString, Window};
use openutau_daw::bridge_installer::{self, DawBridgeFormat, DawBridgeInstallResult};
use openutau_daw::manager::{DawConnectionState, DawManager, HandlerId};
use openutau_daw::messages::DawError;
use openutau_daw::server_finder::{DawServer, DawServerFinder};

use super::message_box;
use super::widgets::{baseline_shift, button, label, scroll_indicator, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE};
use super::{data_grid, DialogOptions, Placement};
use crate::theme::UiFont;

const SIZE: (f32, f32) = (680.0, 480.0);
const MARGIN: f32 = 10.0;
const HEADER_BOTTOM: f32 = 8.0;
const GUIDE_BUTTON_LEFT: f32 = 8.0;
const STATUS_TOP: f32 = 8.0;
const BUTTONS_TOP: f32 = 10.0;
const BUTTON_SPACING: f32 = 10.0;
const PORT_COLUMN_WIDTH: f32 = 70.0;
const GRID_BORDER: f32 = 1.0;
/// Measured on the original: buttons in a horizontal `StackPanel` sit 4 px inside it, above
/// and below.
const STACKED_BUTTON_MARGIN_Y: f32 = 4.0;

const GUIDE_BACKDROP: u32 = 0x00000066;
const GUIDE_WIDTH: f32 = 500.0;
const GUIDE_MARGIN: f32 = 24.0;
const GUIDE_MAX_HEIGHT: f32 = 520.0;
const GUIDE_PADDING: f32 = 14.0;
const GUIDE_RADIUS: f32 = 4.0;
const GUIDE_SPACING: f32 = 6.0;
const GUIDE_HEADER_TOP: f32 = 4.0;
const GUIDE_STATE_SPACING: f32 = 16.0;
const GUIDE_INSTALL_SPACING: f32 = 8.0;
const GUIDE_LINKS_TOP: f32 = 6.0;
const GUIDE_BULLET_RIGHT: f32 = 6.0;
const GUIDE_PATHS_LEFT: f32 = 12.0;
const GUIDE_CLOSE_PADDING_X: f32 = 8.0;
const MONOSPACE_FAMILY: &str = "Consolas";

/// What the manager and the worker threads tell the dialog, marshalled to its thread.
enum DialogEvent {
    StateChanged,
    ConnectionsChanged,
    ConnectionLost(String),
    Scanned(Vec<DawServer>),
    Connected(Result<(), DawError>),
    Disconnected,
    InstallProgress(String),
    Installed(DawBridgeFormat, Result<DawBridgeInstallResult, String>),
}

struct ServerRow {
    server: DawServer,
    state: DawConnectionState,
}

pub fn open(owner: &Window, cx: &mut App, look: Look, manager: Arc<DawManager>) {
    let options = DialogOptions { title: look.get("dawintegration.caption"), size: SIZE, resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let (events, mut received) = unbounded::<DialogEvent>();
        let handlers = subscribe(&manager, &events);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = received.next().await {
                let handled = this.update_in(cx, |this: &mut DawIntegrationDialog, window, cx| {
                    this.handle(event, window, cx);
                    cx.notify();
                });
                if handled.is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut dialog = DawIntegrationDialog {
            look,
            focus,
            manager,
            handlers,
            events,
            servers: Vec::new(),
            selected: None,
            status: String::new(),
            is_busy: false,
            connected_count: 0,
            vst3_installed: false,
            clap_installed: false,
            install_status: String::new(),
            guide_open: false,
            guide_auto_shown: false,
            guide_scroll: ScrollHandle::new(),
        };
        dialog.refresh_install_state();
        dialog.show_state();
        dialog.refresh();
        dialog
    });
}

/// The manager raises its events on transport and reconnect threads.
fn subscribe(manager: &DawManager, events: &UnboundedSender<DialogEvent>) -> Vec<HandlerId> {
    let state = events.clone();
    let connections = events.clone();
    let lost = events.clone();
    vec![
        manager.on_state_changed(move |_| {
            let _ = state.unbounded_send(DialogEvent::StateChanged);
        }),
        manager.on_connections_changed(move |_| {
            let _ = connections.unbounded_send(DialogEvent::ConnectionsChanged);
        }),
        manager.on_connection_lost(move |reason| {
            let _ = lost.unbounded_send(DialogEvent::ConnectionLost(reason.to_string()));
        }),
    ]
}

fn os_display_name() -> &'static str {
    if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

fn guide_paths_key() -> &'static str {
    if cfg!(windows) {
        "dawintegration.guide.paths.win"
    } else if cfg!(target_os = "macos") {
        "dawintegration.guide.paths.mac"
    } else {
        "dawintegration.guide.paths.linux"
    }
}

/// `MessageBox.Translate` of a `<translate:key>` marker, or the English message.
fn error_text(error: &DawError, look: &Look) -> String {
    if let DawError::Customizable { message, translation_key } = error {
        let key = translation_key.trim_start_matches("<translate:").trim_end_matches('>');
        return look.strings.try_get(key).map_or_else(|| message.clone(), str::to_string);
    }
    error.to_string()
}

pub struct DawIntegrationDialog {
    look: Look,
    focus: FocusHandle,
    manager: Arc<DawManager>,
    handlers: Vec<HandlerId>,
    events: UnboundedSender<DialogEvent>,
    servers: Vec<ServerRow>,
    selected: Option<usize>,
    status: String,
    is_busy: bool,
    connected_count: usize,
    vst3_installed: bool,
    clap_installed: bool,
    install_status: String,
    guide_open: bool,
    guide_auto_shown: bool,
    guide_scroll: ScrollHandle,
}

impl Drop for DawIntegrationDialog {
    /// The manager outlives the dialog, so a leaked handler would keep sending to it.
    fn drop(&mut self) {
        for id in self.handlers.drain(..) {
            self.manager.remove_handler(id);
        }
    }
}

impl DawIntegrationDialog {
    fn handle(&mut self, event: DialogEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            DialogEvent::StateChanged => self.show_state(),
            DialogEvent::ConnectionsChanged => self.apply_connection_states(),
            DialogEvent::ConnectionLost(reason) => {
                log::warn!("DAW: connection lost: {reason}");
                self.status = self.look.get("dawintegration.lost").replace("{0}", &reason);
            }
            DialogEvent::Scanned(found) => self.apply_scan(found),
            DialogEvent::Connected(result) => {
                self.is_busy = false;
                if let Err(e) = result {
                    log::error!("DAW: connect failed. {e}");
                    let text = error_text(&e, &self.look);
                    self.status = text.clone();
                    message_box::show_error(window, cx, self.look, &anyhow::Error::new(e), &text);
                }
            }
            DialogEvent::Disconnected => self.is_busy = false,
            DialogEvent::InstallProgress(text) => self.install_status = text,
            DialogEvent::Installed(format, result) => {
                self.is_busy = false;
                self.refresh_install_state();
                self.install_status = self.install_result_text(format, result);
            }
        }
    }

    fn install_result_text(&self, format: DawBridgeFormat, result: Result<DawBridgeInstallResult, String>) -> String {
        let look = self.look;
        match result {
            Ok(result) => {
                log::info!(
                    "DAW bridge: {format:?} installed to {} (elevated={}, fellBack={})",
                    result.target_directory.display(),
                    result.elevated,
                    result.fell_back
                );
                let target = result.target_directory.display().to_string();
                if !result.fell_back {
                    return look.get("dawintegration.guide.install.done").replace("{0}", &target);
                }
                let error = result.elevation_error.unwrap_or_default();
                let key = if error == "declined" { "dawintegration.guide.install.fallback" } else { "dawintegration.guide.install.elevfail" };
                look.strings.get(key).replace("{0}", &error).replace("{1}", &target)
            }
            Err(message) => {
                log::error!("DAW bridge: {format:?} install failed. {message}");
                look.get("dawintegration.guide.install.failed").replace("{0}", &message)
            }
        }
    }

    /// `RefreshAsync`: the scan probes every advertised port, so it runs off this thread.
    fn refresh(&mut self) {
        let events = self.events.clone();
        std::thread::spawn(move || {
            let found = DawServerFinder::new(DawServerFinder::default_directory()).scan(true);
            let _ = events.unbounded_send(DialogEvent::Scanned(found));
        });
    }

    fn apply_scan(&mut self, found: Vec<DawServer>) {
        let selected_port = self.selected_server().map(|row| row.server.port());
        self.servers = found.into_iter().map(|server| ServerRow { server, state: DawConnectionState::Disconnected }).collect();
        self.apply_connection_states();
        self.selected = self
            .servers
            .iter()
            .position(|row| Some(row.server.port()) == selected_port)
            .or_else(|| self.servers.iter().position(|row| row.server.is_compatible));
        self.refresh_install_state();
        if self.servers.is_empty() && self.connected_count == 0 {
            let key = if self.install_detected() { "dawintegration.none.installed" } else { "dawintegration.none" };
            self.status = self.look.get(key).to_string();
        }
        self.maybe_show_guide();
    }

    /// The first refresh with nothing installed and nothing discovered is where first-time
    /// users land: the guide opens once, never against their will.
    fn maybe_show_guide(&mut self) {
        if self.guide_auto_shown {
            return;
        }
        if self.servers.is_empty() && self.connected_count == 0 && !self.install_detected() {
            self.guide_auto_shown = true;
            self.guide_open = true;
        }
    }

    fn apply_connection_states(&mut self) {
        let infos = self.manager.connections();
        self.connected_count = infos.iter().filter(|info| info.state == DawConnectionState::Connected).count();
        for row in &mut self.servers {
            row.state = infos
                .iter()
                .find(|info| info.port == row.server.port())
                .map_or(DawConnectionState::Disconnected, |info| info.state);
        }
        self.show_state();
    }

    fn show_state(&mut self) {
        let look = self.look;
        let connected_count = || look.get("dawintegration.connected.count").replace("{0}", &self.connected_count.to_string());
        self.status = match self.manager.state() {
            DawConnectionState::Connected => connected_count(),
            DawConnectionState::Connecting => look.get("dawintegration.connecting").to_string(),
            DawConnectionState::Reconnecting => look.get("dawintegration.reconnecting").replace("{0}", &self.manager.server_name()),
            DawConnectionState::Disconnected if self.connected_count > 0 => connected_count(),
            DawConnectionState::Disconnected => look.get("dawintegration.disconnected").to_string(),
        };
    }

    fn refresh_install_state(&mut self) {
        self.vst3_installed = bridge_installer::find_installed(DawBridgeFormat::Vst3).is_some();
        self.clap_installed = bridge_installer::find_installed(DawBridgeFormat::Clap).is_some();
    }

    fn install_detected(&self) -> bool {
        self.vst3_installed || self.clap_installed
    }

    fn selected_server(&self) -> Option<&ServerRow> {
        self.selected.and_then(|index| self.servers.get(index))
    }

    fn connect_enabled(&self) -> bool {
        !self.is_busy && self.selected_server().is_some_and(|row| row.state == DawConnectionState::Disconnected && row.server.is_compatible)
    }

    /// Judged from the manager, not the discovery list: a reconnecting connection is still
    /// teardown-able, and a selected but unconnected entry must not block the others.
    fn disconnect_enabled(&self) -> bool {
        !self.is_busy && self.manager.connections().iter().any(|info| info.state != DawConnectionState::Disconnected)
    }

    /// `ConnectAsync`: the manager blocks on document jobs this window's owner runs, so the
    /// handshake runs on its own thread.
    fn connect(&mut self) {
        let Some(row) = self.selected_server() else {
            return;
        };
        if self.is_busy {
            return;
        }
        if !row.server.is_compatible {
            self.status = self.look.get("dawintegration.incompatible").to_string();
            return;
        }
        let server = row.server.clone();
        self.is_busy = true;
        let manager = self.manager.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let _ = events.unbounded_send(DialogEvent::Connected(manager.connect(&server)));
        });
    }

    /// `DisconnectAsync`: only a port the manager holds is targeted; otherwise all go.
    fn disconnect(&mut self) {
        if self.is_busy {
            return;
        }
        let port = self.selected_server().filter(|row| row.state != DawConnectionState::Disconnected).map(|row| row.server.port());
        self.is_busy = true;
        let manager = self.manager.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            match port {
                Some(port) => manager.disconnect(port),
                None => manager.disconnect_all(),
            }
            let _ = events.unbounded_send(DialogEvent::Disconnected);
        });
    }

    /// `InstallAsync`: fetch the release zip, locate the bundle, copy it where DAWs look.
    fn install(&mut self, format: DawBridgeFormat) {
        if self.is_busy {
            return;
        }
        self.is_busy = true;
        let look = self.look;
        self.install_status = look.get("dawintegration.guide.install.preparing").to_string();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let progress_events = events.clone();
            let progress = move |percent: i32| {
                let text = look.get("dawintegration.guide.install.downloading").replace("{0}", &percent.to_string());
                let _ = progress_events.unbounded_send(DialogEvent::InstallProgress(text));
            };
            let result = bridge_installer::fetch_package(Some(&progress))
                .and_then(|root| {
                    let _ = events.unbounded_send(DialogEvent::InstallProgress(look.get("dawintegration.guide.install.extracting").to_string()));
                    bridge_installer::locate_bundle(&root, format)
                        .ok_or_else(|| DawError::InvalidOperation("Bundle not found in the downloaded package.".into()))
                })
                .and_then(|bundle| bridge_installer::install(format, &bundle))
                .map_err(|e| e.to_string());
            let _ = events.unbounded_send(DialogEvent::Installed(format, result));
        });
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "escape" {
            return;
        }
        if self.guide_open {
            self.guide_open = false;
            cx.notify();
        } else {
            super::close(window);
        }
    }

    /// The Fluent `SystemControlBackgroundAltHighBrush` of the guide card.
    fn alt_high(&self) -> Rgba {
        if self.look.theme.is_dark_mode {
            rgb(0x000000)
        } else {
            rgb(0xFFFFFF)
        }
    }

    fn render_grid(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let headers = [
            look.get("dawintegration.col.name"),
            look.get("dawintegration.col.port"),
            look.get("dawintegration.col.apiversion"),
            look.get("dawintegration.col.compatibility"),
            look.get("dawintegration.col.state"),
        ];
        let rows: Vec<Vec<String>> = self
            .servers
            .iter()
            .map(|row| {
                let compatibility = if row.server.is_compatible { "dawintegration.compatible" } else { "dawintegration.incompatible" };
                let state = match row.state {
                    DawConnectionState::Connected => "dawintegration.state.connected",
                    DawConnectionState::Connecting => "dawintegration.state.connecting",
                    DawConnectionState::Reconnecting => "dawintegration.state.reconnecting",
                    DawConnectionState::Disconnected => "dawintegration.state.free",
                };
                vec![
                    row.server.name(),
                    row.server.port().to_string(),
                    row.server.info.api_version.clone(),
                    look.get(compatibility).to_string(),
                    look.get(state).to_string(),
                ]
            })
            .collect();
        let mut widths = data_grid::auto_widths(window, &look, &headers, &rows);
        widths[1] = PORT_COLUMN_WIDTH;
        let grid_width = f32::from(window.viewport_size().width) - 2.0 * MARGIN - 2.0 * GRID_BORDER;
        let fixed: f32 = widths[1..].iter().sum();
        widths[0] = (grid_width - fixed).max(0.0).floor();

        let focused = self.focus.is_focused(window);
        let hover = data_grid::hover_background(&look);
        let mut body = div().id("servers").flex_1().min_h_0().overflow_y_scroll().flex().flex_col();
        for (index, texts) in rows.into_iter().enumerate() {
            let selected = self.selected == Some(index);
            let mut row = div()
                .id(("server", index))
                .flex_none()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = Some(index);
                    cx.notify();
                }))
                .child(data_grid::cells(texts, &widths, data_grid::DEFAULT_ROW_HEIGHT, &look));
            row = if selected { row.bg(data_grid::selected_background(&look, focused)) } else { row.hover(move |style| style.bg(hover)) };
            body = body.child(row);
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .border(px(GRID_BORDER))
            .border_color(data_grid::border_color(&look))
            .child(data_grid::header_row(&headers, &widths, &look))
            .child(data_grid::header_separator(&look))
            .child(body)
    }

    fn render_guide(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let text = |key: &'static str| wrapped(look.get(key), theme.foreground);
        let header = |key: &'static str| wrapped(look.get(key), theme.foreground).font_weight(FontWeight::BOLD).mt(px(GUIDE_HEADER_TOP));
        let bullet = |key: &'static str| {
            div()
                .flex()
                .child(label("•", FONT_SIZE, theme.foreground).mr(px(GUIDE_BULLET_RIGHT)))
                .child(wrapped(look.get(key), theme.foreground).flex_1().min_w_0())
        };
        let installed_text = |installed: bool| look.get(if installed { "dawintegration.guide.installed.ok" } else { "dawintegration.guide.installed.no" });
        let state = |name: &'static str, installed: bool| {
            div().flex().gap(px(4.0)).child(label(name, FONT_SIZE, theme.foreground)).child(label(installed_text(installed), FONT_SIZE, theme.foreground))
        };
        let vst3_text = look.get(if self.vst3_installed { "dawintegration.guide.install.vst3.reinstall" } else { "dawintegration.guide.install.vst3" });
        let clap_text = look.get(if self.clap_installed { "dawintegration.guide.install.clap.reinstall" } else { "dawintegration.guide.install.clap" });
        let install_vst3: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.install(DawBridgeFormat::Vst3);
            cx.notify();
        }));
        let install_clap: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.install(DawBridgeFormat::Clap);
            cx.notify();
        }));
        let link = |id: &'static str, label_text: &str, url: String| -> gpui::Stateful<gpui::Div> {
            button(id, label_text, true, &look, Box::new(move |_, _, cx| cx.open_url(&url)))
        };
        let download_text = look.get("dawintegration.guide.download").replace("{0}", os_display_name());
        let close: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.guide_open = false;
            cx.notify();
        }));

        let content = div()
            .flex()
            .flex_col()
            .gap(px(GUIDE_SPACING))
            .child(text("dawintegration.guide.what"))
            .child(header("dawintegration.guide.install.header"))
            .child(div().flex().gap(px(GUIDE_STATE_SPACING)).child(state("VST3:", self.vst3_installed)).child(state("CLAP:", self.clap_installed)))
            .child(
                div()
                    .flex()
                    .gap(px(GUIDE_INSTALL_SPACING))
                    .py(px(STACKED_BUTTON_MARGIN_Y))
                    .child(button("install-vst3", vst3_text, !self.is_busy, &look, install_vst3))
                    .child(button("install-clap", clap_text, !self.is_busy, &look, install_clap)),
            )
            .child(wrapped(&self.install_status, theme.foreground))
            .child(header("dawintegration.guide.caps.header"))
            .children(["dawintegration.guide.caps.1", "dawintegration.guide.caps.2", "dawintegration.guide.caps.3", "dawintegration.guide.caps.4"].map(bullet))
            .child(header("dawintegration.guide.scope.header"))
            .children(["dawintegration.guide.scope.1", "dawintegration.guide.scope.2", "dawintegration.guide.scope.3"].map(bullet))
            .child(header("dawintegration.guide.steps.header"))
            .child(text("dawintegration.guide.step1"))
            .child(wrapped(look.strings.get(guide_paths_key()), theme.foreground).ml(px(GUIDE_PATHS_LEFT)).ui_font(MONOSPACE_FAMILY))
            .child(text("dawintegration.guide.step2"))
            .child(text("dawintegration.guide.step3"))
            .child(
                div()
                    .mt(px(GUIDE_LINKS_TOP))
                    .py(px(STACKED_BUTTON_MARGIN_Y))
                    .flex()
                    .gap(px(GUIDE_INSTALL_SPACING))
                    .child(link("manual", look.get("dawintegration.guide.manual"), bridge_installer::MANUAL_URL.into()))
                    .child(link("manual-zh", look.get("dawintegration.guide.manual.zh"), bridge_installer::MANUAL_ZH_URL.into()))
                    .child(link("releases", look.get("dawintegration.guide.releases"), bridge_installer::RELEASES_URL.into()))
                    .child(link("download", &download_text, bridge_installer::download_url())),
            );
        let title_row = div()
            .flex_none()
            .flex()
            .items_center()
            .child(div().flex_1().child(label(look.get("dawintegration.guide.caption"), FONT_SIZE, theme.foreground).font_weight(FontWeight::BOLD)))
            .child(
                div()
                    .id("close-guide")
                    .ml(px(GUIDE_INSTALL_SPACING))
                    .h(px(CONTROL_HEIGHT))
                    .px(px(GUIDE_CLOSE_PADDING_X))
                    .flex()
                    .items_center()
                    .hover(|style| style.bg(theme.button_background_pointer_over))
                    .on_click(close)
                    .child(label("×", FONT_SIZE, theme.foreground)),
            );
        let card = div()
            .w(px(GUIDE_WIDTH))
            .max_h_full()
            .flex()
            .flex_col()
            .p(px(GUIDE_PADDING))
            .rounded(px(GUIDE_RADIUS))
            .border_1()
            .border_color(data_grid::border_color(&look))
            .bg(self.alt_high())
            .child(
                div()
                    .max_h(px(GUIDE_MAX_HEIGHT))
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(title_row)
                    .child(
                        div()
                            .relative()
                            .mt(px(GUIDE_SPACING))
                            .min_h_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("guide-scroll")
                                    .track_scroll(&self.guide_scroll)
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .child(content),
                            )
                            .child(scroll_indicator(self.guide_scroll.clone())),
                    ),
            );
        div()
            .id("guide-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(GUIDE_BACKDROP))
            .occlude()
            .flex()
            .justify_center()
            .p(px(GUIDE_MARGIN))
            .child(card)
    }
}

/// A `TextBlock` with `TextWrapping="Wrap"`; an empty one still takes a line.
fn wrapped(text: &str, color: Rgba) -> gpui::Div {
    let line_height = crate::theme::line_height(FONT_SIZE).round();
    div()
        .relative()
        .top(px(baseline_shift(text)))
        .min_h(px(line_height))
        .text_size(px(FONT_SIZE))
        .line_height(px(line_height))
        .text_color(color)
        .child(SharedString::from(text.to_string()))
}

impl Render for DawIntegrationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let toggle_guide: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.guide_open = !this.guide_open;
            cx.notify();
        }));
        let header = div()
            .flex_none()
            .mb(px(HEADER_BOTTOM))
            .flex()
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(CONTROL_HEIGHT))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(wrapped(look.get("dawintegration.hint"), theme.foreground)),
            )
            .child(button("guide", look.get("dawintegration.guide.caption"), true, &look, toggle_guide).ml(px(GUIDE_BUTTON_LEFT)));
        let refresh: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.refresh();
            cx.notify();
        }));
        let connect: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.connect();
            cx.notify();
        }));
        let disconnect: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.disconnect();
            cx.notify();
        }));
        let buttons = div()
            .flex_none()
            .mt(px(BUTTONS_TOP))
            .py(px(STACKED_BUTTON_MARGIN_Y))
            .flex()
            .justify_end()
            .gap(px(BUTTON_SPACING))
            .child(button("refresh", look.get("dawintegration.refresh"), !self.is_busy, &look, refresh))
            .child(button("connect", look.get("dawintegration.connect"), self.connect_enabled(), &look, connect))
            .child(button("disconnect", look.get("dawintegration.disconnect"), self.disconnect_enabled(), &look, disconnect));
        let content = div()
            .size_full()
            .p(px(MARGIN))
            .flex()
            .flex_col()
            .child(header)
            .child(self.render_grid(window, cx))
            .child(div().flex_none().mt(px(STATUS_TOP)).child(wrapped(&self.status, theme.foreground)))
            .child(buttons);
        let mut root = div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.on_key_down(event, window, cx)))
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .child(content);
        if self.guide_open {
            root = root.child(self.render_guide(cx));
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_customizable_error_without_a_translation_shows_its_english_message() {
        let look = Look { theme: crate::theme::Theme::for_theme_name("Light"), strings: crate::i18n::Strings::for_preferences("en-US"), family: "Segoe UI" };
        let error = DawError::Customizable { message: "Save first.".into(), translation_key: "<translate:no.such.key>".into() };

        assert_eq!(error_text(&error, &look), "Save first.");
    }

    #[test]
    fn a_customizable_error_shows_its_translation() {
        let look = Look { theme: crate::theme::Theme::for_theme_name("Light"), strings: crate::i18n::Strings::for_preferences("en-US"), family: "Segoe UI" };
        let error = DawError::Customizable { message: "x".into(), translation_key: "<translate:dawintegration.unsavedproject>".into() };

        assert!(error_text(&error, &look).starts_with("The project has not been saved yet."));
    }
}

//! `DeveloperWindow` and `DeveloperViewModel`: this session's log with a text filter and a
//! lowest level, and the Packages menu for writing JavaScript phonemizers.

use std::cell::RefCell;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use gpui::{
    canvas, div, list, prelude::*, px, size, App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle, KeyDownEvent,
    ListAlignment, ListState, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Task, TitlebarOptions, UTF16Selection, Window,
    WindowBounds, WindowHandle, WindowOptions,
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use openutau_core::util::path_manager::PathManager;
use openutau_doc::Notification;

use super::drop_down::{self, DropDown};
use super::singers::{shell, Notify};
use super::text_box::{TextBox, TextBoxKey};
use super::type_in::{self, TypeInOptions};
use super::widgets::{
    baseline_shift, bounds_probe, button, combo_box, list_scroll_indicator, text_tip, text_width, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE,
};
use crate::logging::{self, Level, LogEvent, SinkChange};
use crate::theme::{font_size, with_opacity, UiFont};
use crate::views::menus::{self, MenuEntry, MenuItem, PopupKind, PopupStyle, MENU_HEIGHT};
use crate::window_layout;

const MARGIN: f32 = 10.0;
const SPACING: f32 = 10.0;
const FILTER_WIDTH: f32 = 240.0;
/// The `ListBoxItem` padding of Styles.axaml; this window lets the items grow past one line.
const ITEM_PADDING: f32 = 4.0;
const LIST_BACKGROUND: u32 = 0x404040;
/// Fluent's ListLow and ListAccentMedium, for a row under the pointer and a selected one.
const ROW_HOVER_OPACITY: f32 = 0x19 as f32 / 255.0;
const ROW_SELECTED_HOVER_OPACITY: f32 = 0.8;
/// The Fluent `ComboBox` around its selected item: both borders, the 4 px left padding and the
/// 32 px glyph column, at least `ComboBoxThemeMinWidth`.
const COMBO_CHROME: f32 = 36.0;
const COMBO_MIN_WIDTH: f32 = 64.0;
/// Editors often save in several steps, such as a temp file then a rename, so the packages
/// reload once the changes settle.
const RELOAD_DELAY: Duration = Duration::from_millis(300);
/// The XAML's design size, for a platform that has no default window size.
const FALLBACK_SIZE: (f32, f32) = (800.0, 450.0);

const MENU_LIVE_RELOAD: usize = 0;
const MENU_OPEN_LOCATION: usize = 1;
const MENU_CREATE_PHONEMIZER: usize = 2;

thread_local! {
    static OPEN: RefCell<Option<WindowHandle<DeveloperWindow>>> = const { RefCell::new(None) };
}

/// `OnMenuDeveloperWindow` and `ShowToolWindow`: the one window, restored and brought to the
/// front when it is already open. It has no owner and the size Windows gives a new window.
pub fn open(cx: &mut App, look: Look, notify: Notify) {
    let existing = OPEN.with(|open| *open.borrow());
    if let Some(handle) = existing {
        let activated = handle.update(cx, |_, window, _| {
            if let Some(native) = window_layout::native_window(window) {
                window_layout::show_normal(native);
            }
            window.activate_window();
        });
        if activated.is_ok() {
            return;
        }
    }
    let placement = window_layout::default_placement();
    let client = placement.map_or(FALLBACK_SIZE, |(_, (width, height))| (width as f32, height as f32));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(client.0), px(client.1)), cx))),
        titlebar: Some(TitlebarOptions { title: Some("Developer".into()), ..Default::default() }),
        ..Default::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        if let Some(native) = window_layout::native_window(window) {
            window_layout::set_dark_title_bar(native, look.theme.is_dark_mode);
            if let Some((position, client)) = placement {
                window_layout::place(native, position, client);
            }
        }
        cx.new(|cx| DeveloperWindow::new(look, notify, window, cx))
    });
    match opened {
        Ok(handle) => OPEN.with(|open| *open.borrow_mut() = Some(handle)),
        Err(e) => log::error!("Failed to open the developer window: {e:#}"),
    }
}

struct LiveReload {
    _watcher: RecommendedWatcher,
    _reload: Task<()>,
}

pub struct DeveloperWindow {
    look: Look,
    notify: Notify,
    focus: FocusHandle,
    /// The sink's events that pass the filters, in the sink's order.
    shown: Vec<Arc<LogEvent>>,
    list: ListState,
    selected: Option<Arc<LogEvent>>,
    filter: TextBox,
    filter_probe: BoundsCell,
    lowest: Level,
    combo_probe: BoundsCell,
    combo_open: bool,
    menu_open: bool,
    menu_highlighted: Option<usize>,
    live_reload: bool,
    watcher: Option<LiveReload>,
    _sink_changes: Task<()>,
}

impl Drop for DeveloperWindow {
    /// `OnClosed`: `Detach`.
    fn drop(&mut self) {
        logging::detach();
    }
}

impl DeveloperWindow {
    fn new(look: Look, notify: Notify, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let (sender, mut changes) = futures::channel::mpsc::unbounded();
        let events = logging::attach(sender);
        let sink_changes = cx.spawn(async move |this, cx| {
            while let Some(change) = changes.next().await {
                let applied = this.update(cx, |this: &mut DeveloperWindow, cx| {
                    this.apply(change);
                    cx.notify();
                });
                if applied.is_err() {
                    break;
                }
            }
        });
        let shown: Vec<Arc<LogEvent>> = events;
        let list = ListState::new(shown.len(), ListAlignment::Top, px(200.0));
        DeveloperWindow {
            look,
            notify,
            focus,
            shown,
            list,
            selected: None,
            filter: TextBox::with_placeholder(look.get("debug.filter")),
            filter_probe: BoundsCell::default(),
            lowest: Level::Verbose,
            combo_probe: BoundsCell::default(),
            combo_open: false,
            menu_open: false,
            menu_highlighted: None,
            live_reload: false,
            watcher: None,
            _sink_changes: sink_changes,
        }
    }

    fn matches(&self, event: &LogEvent) -> bool {
        event.matches(self.lowest, &self.filter.text)
    }

    /// `OnSinkChanged`: one new event goes in where the sink put it; anything else refilters.
    fn apply(&mut self, change: SinkChange) {
        match change {
            SinkChange::Added { event, at_top } => {
                if !self.matches(&event) {
                    return;
                }
                let index = if at_top { 0 } else { self.shown.len() };
                self.shown.insert(index, event);
                self.list.splice(index..index, 1);
            }
            SinkChange::Reset => self.refilter(),
        }
    }

    fn refilter(&mut self) {
        let events = logging::events();
        self.shown = events.into_iter().filter(|event| self.matches(event)).collect();
        self.list.reset(self.shown.len());
    }

    fn close_popups(&mut self) {
        self.menu_open = false;
        self.menu_highlighted = None;
        self.combo_open = false;
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && (self.menu_open || self.combo_open) {
            self.close_popups();
            cx.notify();
            return;
        }
        if !self.filter.focused {
            return;
        }
        let key = self.filter.key(event, cx);
        if key == TextBoxKey::Edited {
            self.refilter();
        }
        if key != TextBoxKey::Ignored {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn menu_entries(&self) -> Vec<MenuEntry> {
        let look = self.look;
        let mut live_reload = MenuItem::new(look.get("debug.livereload"));
        live_reload.checked = self.live_reload.then_some(true);
        live_reload.tooltip = Some(look.get("debug.livereload.tooltip").into());
        let items = [live_reload, MenuItem::new(look.get("debug.packages.openlocation")), MenuItem::new(look.get("debug.packages.createphonemizer"))];
        items.into_iter().map(MenuEntry::Item).collect()
    }

    fn on_menu_click(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popups();
        match index {
            MENU_LIVE_RELOAD => self.set_live_reload(!self.live_reload, cx),
            MENU_OPEN_LOCATION => self.open_packages_location(cx),
            MENU_CREATE_PHONEMIZER => self.create_phonemizer(window, cx),
            _ => {}
        }
        cx.notify();
    }

    /// `SetWatching`.
    fn set_live_reload(&mut self, on: bool, cx: &mut Context<Self>) {
        self.live_reload = on;
        self.watcher = None;
        if !on {
            return;
        }
        let path = PathManager::inst().dependency_path();
        match watch(&path, self.notify.clone(), cx) {
            Ok(watcher) => {
                self.watcher = Some(watcher);
                log::info!("Live reload: watching {}", path.display());
            }
            Err(e) => log::error!("Failed to watch {}\n{e:#}", path.display()),
        }
    }

    /// `OnMenuOpenPackagesLocation`.
    fn open_packages_location(&self, cx: &mut App) {
        let path = PathManager::inst().dependency_path();
        if let Err(e) = std::fs::create_dir_all(&path).and_then(|_| shell::open_folder(&path)) {
            (self.notify)(Notification::error_with(e.to_string(), &e), cx);
        }
    }

    /// `OnMenuCreatePhonemizer`.
    fn create_phonemizer(&self, window: &mut Window, cx: &mut Context<Self>) {
        let look = self.look;
        let title = look.get("debug.packages.createphonemizer").trim_end_matches('.');
        let options = TypeInOptions { title, text: "my_phonemizer", prompt: Some(look.get("debug.packages.createphonemizer.prompt")), height: None };
        let notify = self.notify.clone();
        type_in::open(
            window,
            cx,
            look,
            options,
            Box::new(move |id, _, cx| match openutau_js::create_package(id.trim()) {
                Ok(dir) => {
                    log::info!("Created package {}", dir.display());
                    notify(Notification::PackagesChanged, cx);
                    if let Err(e) = shell::open_folder(&dir) {
                        notify(Notification::error_with(e.to_string(), &e), cx);
                    }
                }
                Err(e) => notify(Notification::error_with(e.to_string(), format!("{e:#}")), cx),
            }),
        );
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        if !self.combo_open {
            return None;
        }
        let bounds = self.combo_probe.get()?;
        let items: Vec<SharedString> = Level::ALL.iter().map(|level| SharedString::from(level.name())).collect();
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.combo_open = false;
                this.lowest = Level::ALL[index];
                this.refilter();
                cx.notify();
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.combo_open = false);
        let selected = Level::ALL.iter().position(|level| *level == self.lowest);
        Some(drop_down::combo_list(window, bounds, items, selected, drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }

    fn render_menu_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.look.theme;
        let header = MenuItem::new(self.look.get("debug.packages"));
        let width = menus::menu_bar_item_bounds(window, std::slice::from_ref(&header), self.look.family)[0].1;
        let mut cell = div()
            .id("menu-packages")
            .w(px(width))
            .h(px(MENU_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(font_size::UI))
            .child(header.header)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let open = !this.menu_open;
                    this.close_popups();
                    this.filter.focused = false;
                    this.menu_open = open;
                    cx.notify();
                }),
            );
        cell = if self.menu_open { cell.bg(theme.background_pointer_over) } else { cell.hover(move |style| style.bg(theme.background_pointer_over)) };
        div().flex_none().h(px(MENU_HEIGHT)).flex().child(cell)
    }

    fn render_menu_popup(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.menu_open {
            return None;
        }
        let entries = self.menu_entries();
        let layout = menus::popup_layout(window, &entries, self.look.family, PopupKind::Menu);
        let style = PopupStyle { theme: self.look.theme, family: self.look.family };
        let popup = menus::render_popup(
            &entries,
            &layout,
            &style,
            self.menu_highlighted,
            |this: &mut Self, index, _, cx| {
                if this.menu_highlighted != Some(index) {
                    this.menu_highlighted = Some(index);
                    cx.notify();
                }
            },
            |this: &mut Self, index, window, cx| this.on_menu_click(index, window, cx),
            cx,
        );
        Some(div().absolute().left_0().top(px(MENU_HEIGHT)).child(popup))
    }

    fn render_log(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let rows = list(self.list.clone(), move |index, _, cx| {
            let this = entity.read(cx);
            let Some(event) = this.shown.get(index).cloned() else {
                return div().into_any_element();
            };
            let look = this.look;
            let is_selected = this.selected.as_ref().is_some_and(|selected| Arc::ptr_eq(selected, &event));
            let text = event.display_text();
            let line_height = crate::theme::line_height(FONT_SIZE).round();
            let hover = if is_selected { with_opacity(look.theme.system_accent, ROW_SELECTED_HOVER_OPACITY) } else { look.base(ROW_HOVER_OPACITY) };
            let mut row = div()
                .id(("log-event", index))
                .p(px(ITEM_PADDING))
                .hover(move |style| style.bg(hover))
                .child(
                    div()
                        .relative()
                        .top(px(baseline_shift(&text)))
                        .text_size(px(FONT_SIZE))
                        .line_height(px(line_height))
                        .text_color(crate::theme::white())
                        .child(text),
                );
            if is_selected {
                row = row.bg(look.list_selected());
            }
            let entity = entity.clone();
            row.on_click(move |_, _, cx| {
                entity.update(cx, |this, cx| {
                    this.selected = Some(event.clone());
                    cx.notify();
                })
            })
            .into_any_element()
        })
        .size_full();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .bg(gpui::rgb(LIST_BACKGROUND))
            .child(rows)
            .child(list_scroll_indicator(self.list.clone()))
    }

    fn render_filters(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let mut filter = div()
            .id("filter")
            .relative()
            .flex_none()
            .w(px(FILTER_WIDTH))
            .child(self.filter.render(window, &look))
            .child(bounds_probe(self.filter_probe.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.close_popups();
                    let left = this.filter_probe.get().map_or(0.0, |bounds| f32::from(bounds.origin.x));
                    let look = this.look;
                    this.filter.click(f32::from(event.position.x) - left, window, &look);
                    cx.notify();
                }),
            );
        if self.filter.focused {
            let entity = cx.entity();
            let focus = self.focus.clone();
            filter = filter.child(
                canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                    .absolute()
                    .size_full(),
            );
        }

        let level = self.lowest.name();
        let combo_width = (text_width(window, level, FONT_SIZE, look.family).ceil() + COMBO_CHROME).max(COMBO_MIN_WIDTH);
        let toggle_combo: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            let open = !this.combo_open;
            this.close_popups();
            this.combo_open = open;
            cx.notify();
        }));
        let combo = combo_box("level", level, true, &look, self.combo_probe.clone(), toggle_combo)
            .w(px(combo_width))
            .tooltip(text_tip(look.theme, look.family, look.get("debug.filter.level")));
        div().flex().gap(px(SPACING)).child(filter).child(combo)
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let copy: ClickHandler = Box::new(|_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(logging::copy_text())));
        let reverse: ClickHandler = Box::new(|_, _, _| logging::reverse_order());
        let clear: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.selected = None;
            logging::clear();
            cx.notify();
        }));
        div()
            .flex()
            .gap(px(SPACING))
            .child(button("copy-log", look.get("debug.copylog"), true, &look, copy))
            .child(button("reverse-log", look.get("debug.reverselogorder"), true, &look, reverse))
            .child(button("clear-log", look.get("debug.clear"), true, &look, clear))
    }
}

/// Watches the Dependencies folder and its subfolders, and sends `PackagesChanged` once the
/// changes settle.
fn watch(path: &Path, notify: Notify, cx: &mut Context<DeveloperWindow>) -> anyhow::Result<LiveReload> {
    std::fs::create_dir_all(path)?;
    let (sender, mut changes) = futures::channel::mpsc::unbounded();
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let Ok(event) = result else {
            return;
        };
        if matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)) {
            if let Some(changed) = event.paths.into_iter().next() {
                let _ = sender.unbounded_send(changed);
            }
        }
    })?;
    watcher.watch(path, RecursiveMode::Recursive)?;
    let reload = cx.spawn(async move |_, cx| {
        while let Some(mut changed) = changes.next().await {
            loop {
                cx.background_executor().timer(RELOAD_DELAY).await;
                let mut settled = true;
                while let Ok(later) = changes.try_recv() {
                    changed = later;
                    settled = false;
                }
                if settled {
                    break;
                }
            }
            log::info!("Reloading packages after a change to {}", changed.display());
            let _ = cx.update(|cx| notify(Notification::PackagesChanged, cx));
        }
    });
    Ok(LiveReload { _watcher: watcher, _reload: reload })
}

impl EntityInputHandler for DeveloperWindow {
    fn text_for_range(&mut self, range: Range<usize>, adjusted_range: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.filter.text_for_range_utf16(range, adjusted_range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.filter.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.filter.marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.filter.unmark_text();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.filter.replace_text_in_range(range, text);
        self.refilter();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.filter.replace_and_mark_text_in_range(range, new_text, new_selected_range);
        self.refilter();
        cx.notify();
    }

    fn bounds_for_range(&mut self, range_utf16: Range<usize>, element_bounds: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(self.filter.bounds_for_range_utf16(range_utf16, element_bounds, window, &self.look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for DeveloperWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let theme = self.look.theme;
        let bottom_row = div()
            .flex_none()
            .mt(px(MARGIN))
            .h(px(CONTROL_HEIGHT))
            .flex()
            .justify_between()
            .child(self.render_filters(window, cx))
            .child(self.render_buttons(cx));
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_popups();
                    this.filter.focused = false;
                    cx.notify();
                }),
            )
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(self.look.family)
            .text_size(px(FONT_SIZE))
            .child(self.render_menu_bar(window, cx))
            .child(div().flex_1().min_h_0().p(px(MARGIN)).flex().flex_col().child(self.render_log(cx)).child(bottom_row))
            .children(self.render_menu_popup(window, cx))
    }
}

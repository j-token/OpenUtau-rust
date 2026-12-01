//! The main page of MainWindow.axaml: menu bar, playback panel, tracks view and the
//! pointer and wheel handlers of MainWindow.axaml.cs.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use futures::StreamExt;
use gpui::{
    anchored, canvas, deferred, div, point, prelude::*, px, size, App, Bounds, Context, FocusHandle, KeyDownEvent,
    ImageSource, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, RenderImage, ScrollDelta,
    ScrollWheelEvent, Task, Window, WindowBounds, WindowHandle, WindowOptions,
};
use openutau_core::ustx::{PartId, UPart, UProject};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;
use openutau_doc::commands::{BpmCommand, RenamePartCommand, TempoChangeCommand, TimeSigChangeCommand, TrackTextCommand};
use openutau_doc::{DocManager, Notification, UCommand};

use crate::document::{self, has_range_selection, TrackMixCommand};
use crate::file_dialog;
use crate::i18n::Strings;
use crate::playback::{self, Playback, PlayPosChange};
use crate::smooth::{is_wheel_step, ValueGlide, ZoomGlide};
use crate::tracks_edit;
use crate::state::{
    clamp, view_constants as vc, window_title, PlaybackState, Point, Size, TracksViewModel,
};
use crate::theme::{font_size, line_height, ui_font_family, Theme};
use crate::views::chrome::{
    self, playback_layout, HeaderGeometry, HeaderPart, Hit, MainLayout, ScrollGeometry, ScrollPart, ScrollRange,
};
use crate::views::menus::{
    self, MainMenuState, MenuCommand, MenuEntry, PopupKind, PopupStyle, TrackAction, ITEM_HEIGHT, MENU_HEIGHT,
};
use crate::views::dialogs::message_box::{self, MessageBoxButtons, MessageBoxResult};
use crate::views::dialogs::remap_time_axis;
use crate::views::dialogs::type_in::{self, TypeInOptions};
use crate::views::dialogs::widgets::Look;
use crate::views::avatars::AvatarCache;
use crate::views::paint::{self, DrawList, Layer, Rect, SceneInput, TracksArea};
use crate::views::piano_roll::PianoRoll;

/// Windows reports a wheel notch as this many lines; Avalonia reports it as 1.
const LINES_PER_NOTCH: f32 = 3.0;
const PIXELS_PER_NOTCH: f32 = 120.0;

struct Popup {
    kind: PopupKind,
    entries: Vec<MenuEntry>,
    x: f32,
    y: f32,
    highlighted: Option<usize>,
}

enum Drag {
    Thumb { horizontal: bool, start: f32, start_value: f64 },
    /// The box stays hidden until the pointer first moves, as `Begin` does not update it.
    Selection { start: (f32, f32), selection_box: Option<Rect> },
    Pan { last: (f32, f32) },
    PlayPos,
    /// A right button press on the timeline: a range selection once it moves
    /// [`RANGE_SELECT_THRESHOLD`] pixels, else the timeline menu on release.
    Range { start_x: f32, dragged: bool },
    /// A volume or pan `Slider` of a track header. `grab_offset` is where the thumb was grabbed,
    /// from its center: a press on the thumb drags it from there, a press beside it moves it to
    /// the pointer first.
    Fader { track_no: usize, fader: Fader, grab_offset: f32 },
    /// `PartMoveEditState`; points are local to the parts canvas.
    PartMove { part_id: PartId, start: Point, x_offset: f64 },
    /// `PartResizeEditState` of `parts`, by the edge of `part_id`.
    PartResize { part_id: PartId, parts: Vec<PartId>, from_start: bool },
    /// `PartFadeInState` and `PartFadeOutState`.
    PartFade { part_id: PartId, fade_out: bool },
}

#[derive(Clone, Copy)]
enum Fader {
    Volume,
    Pan,
}

impl Fader {
    /// The `Minimum` and `Maximum` of the slider.
    fn range(self) -> (f64, f64) {
        match self {
            Fader::Volume => (-24.0, 12.0),
            Fader::Pan => (-100.0, 100.0),
        }
    }

    fn rect(self, geometry: &HeaderGeometry) -> Rect {
        match self {
            Fader::Volume => geometry.volume,
            Fader::Pan => geometry.pan,
        }
    }

    /// The value with the thumb's center at `x`, as the slider's `MoveToPoint` takes it.
    fn value_at(self, rect: Rect, x: f32) -> f64 {
        let fraction = ((x - rect.x - FADER_THUMB_WIDTH / 2.0) / (rect.w - FADER_THUMB_WIDTH)).clamp(0.0, 1.0) as f64;
        let (min, max) = self.range();
        min + fraction * (max - min)
    }

    fn thumb_center(self, rect: Rect, value: f64) -> f32 {
        let (min, max) = self.range();
        let fraction = ((value - min) / (max - min)).clamp(0.0, 1.0) as f32;
        rect.x + FADER_THUMB_WIDTH / 2.0 + fraction * (rect.w - FADER_THUMB_WIDTH)
    }
}

const FADER_THUMB_WIDTH: f32 = 16.0;

const RANGE_SELECT_THRESHOLD: f32 = 5.0;

pub struct MainWindow {
    strings: Strings,
    theme: Theme,
    family: &'static str,
    doc: DocManager,
    vm: TracksViewModel,
    playback: PlaybackState,
    focus: FocusHandle,
    title: String,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    menu_bar_open: Option<usize>,
    popups: Vec<Popup>,
    cache_size: Option<String>,
    avatars: AvatarCache,
    /// `DocManager.PartsClipboard`.
    parts_clipboard: Vec<UPart>,
    drag: Option<Drag>,
    h_glide: ValueGlide,
    v_glide: ValueGlide,
    height_glide: ValueGlide,
    zoom_glide: ZoomGlide,
    piano_roll: Option<WindowHandle<PianoRoll>>,
    transport: Playback,
    /// How many play position changes there were, and the last, for the piano roll to follow.
    play_pos_changes: (u64, Option<PlayPosChange>),
    /// Set once the user chose to close despite unsaved changes.
    force_close: bool,
    _phonemizer_results: Task<()>,
    _playback_timer: Task<()>,
}

/// What to do once `AskIfSaveAndContinue` lets the action go on.
type Continuation = Box<dyn FnOnce(&mut MainWindow, &mut Context<MainWindow>)>;

/// The audio export menu items: per-track files or the mixdown, of the project or the range.
#[derive(Clone, Copy)]
enum AudioExport {
    Tracks,
    Mixdown,
    TracksRange,
    MixdownRange,
}

impl MainWindow {
    pub fn new(project: Option<UProject>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (strings, theme) = {
            let prefs = preferences::get();
            (Strings::for_preferences(&prefs.language), Theme::for_theme_name(&prefs.theme_name))
        };
        let family = ui_font_family(&strings);

        let (wake_sender, mut wakes) = futures::channel::mpsc::unbounded::<()>();
        let mut doc = document::new_doc_manager(Arc::new(move || {
            let _ = wake_sender.unbounded_send(());
        }));
        let mut transport = Playback::attach(&mut doc);
        match project {
            Some(project) => {
                doc.load_project(project);
                preferences::add_recent_file_if_enabled(&doc.project().file_path);
            }
            None => doc.new_project(),
        }
        transport.sync(&mut doc);
        let phonemizer_results = cx.spawn(async move |this, cx| {
            while wakes.next().await.is_some() {
                let updated = this.update(cx, |this, cx| {
                    if this.doc.pump() {
                        this.sync_playback();
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        let playback_timer = cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(playback::UPDATE_INTERVAL).await;
            let updated = this.update_in(cx, |this, window, cx| {
                let repaint = this.transport.tick(&mut this.doc);
                if this.sync_playback() || repaint {
                    cx.notify();
                }
                this.show_error_dialogs(window, cx);
            });
            if updated.is_err() {
                break;
            }
        });

        let vm = TracksViewModel::new(&doc);
        let focus = cx.focus_handle();
        window.focus(&focus);
        let main_window = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            main_window.update(cx, |this, cx| this.on_should_close(window, cx)).unwrap_or(true)
        });
        MainWindow {
            strings,
            theme,
            family,
            doc,
            vm,
            playback: PlaybackState { is_playing: false, loop_playback: false, metronome: false },
            focus,
            title: String::new(),
            hover: None,
            pressed: None,
            menu_bar_open: None,
            popups: Vec::new(),
            cache_size: None,
            avatars: AvatarCache::default(),
            parts_clipboard: Vec::new(),
            drag: None,
            h_glide: ValueGlide::default(),
            v_glide: ValueGlide::default(),
            height_glide: ValueGlide::default(),
            zoom_glide: ZoomGlide::default(),
            piano_roll: None,
            transport,
            play_pos_changes: (0, None),
            force_close: false,
            _phonemizer_results: phonemizer_results,
            _playback_timer: playback_timer,
        }
    }

    pub fn playback(&self) -> &Playback {
        &self.transport
    }

    /// `MessageBox.ShowError` for render and export failures.
    fn show_error_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for dialog in self.transport.take_error_dialogs() {
            if dialog.missing_tool {
                let text = self.strings.get("dialogs.noresampler.message");
                let title = self.strings.get("dialogs.noresampler.caption");
                message_box::show(window, cx, self.look(), text, title, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
                continue;
            }
            let text = dialog.text(|key| self.strings.try_get(key));
            let title_version = crate::state::app_version();
            let assembly_version = title_version.trim_start_matches("OpenUtau v");
            let details = dialog.details(assembly_version);
            let title = self.strings.get("errors.caption");
            message_box::show(window, cx, self.look(), &text, title, MessageBoxButtons::OkCopy, Some(&details), Box::new(|_, _| {}));
        }
    }

    /// Space in either window.
    pub fn play_or_pause(&mut self) {
        self.transport.play_or_pause(&mut self.doc);
        self.sync_playback();
    }

    /// Alt+Space in the piano roll: plays the selected notes.
    pub fn play_or_pause_range(&mut self, tick: i32, end_tick: i32) {
        self.transport.play_or_pause_range(&mut self.doc, tick, end_tick, -1);
        self.sync_playback();
    }

    /// `MainWindow.Save` from the piano roll's Ctrl+S.
    pub fn save_project(&mut self, cx: &mut Context<Self>) {
        if document::project_saved(&self.doc) {
            self.save(None);
        } else {
            self.save_as(cx, None);
        }
    }

    /// `PlaybackViewModel.MovePlayPos` from the piano roll's keys.
    pub fn move_play_pos_tick(&mut self, tick: i32) {
        self.transport.move_play_pos(&mut self.doc, tick);
        self.sync_playback();
    }

    /// Executes what the playback subscription owes and lets the tracks view follow the play
    /// position (`TracksViewModel` on `SetPlayPosTickNotification`). Returns whether it moved.
    fn sync_playback(&mut self) -> bool {
        let Some(change) = self.transport.sync(&mut self.doc) else {
            return false;
        };
        self.vm.set_play_pos(&self.doc, change.tick, change.waiting_rendering);
        self.play_pos_changes = (self.play_pos_changes.0 + 1, Some(change));
        let (auto_scroll, marker_margin, lock_start_time) = {
            let prefs = preferences::get();
            (prefs.playback_auto_scroll, prefs.play_pos_marker_margin, prefs.lock_start_time)
        };
        if !change.pause || lock_start_time == 1 {
            if let Some(offset) = playback::auto_scroll_tick_offset(&self.vm, self.doc.project(), auto_scroll, marker_margin) {
                self.set_tick_offset(offset);
            }
        }
        true
    }

    pub fn doc(&self) -> &DocManager {
        &self.doc
    }

    pub fn play_pos_changes(&self) -> (u64, Option<PlayPosChange>) {
        self.play_pos_changes
    }

    /// Edits from another window that need the whole document, as the batch edits and the
    /// notes clipboard do.
    pub fn edit_doc<R>(&mut self, edit: impl FnOnce(&mut DocManager) -> R) -> R {
        let result = edit(&mut self.doc);
        self.after_edit();
        result
    }

    /// Edits from another window: an undo group stays open across several pointer moves.
    pub fn start_undo_group(&mut self, name_key: &str) {
        self.doc.start_undo_group(Some(name_key), false);
    }

    pub fn execute(&mut self, command: Box<dyn UCommand>) {
        self.doc.execute(command);
        self.after_edit();
    }

    pub fn end_undo_group(&mut self) {
        self.doc.end_undo_group();
        self.after_edit();
    }

    pub fn undo(&mut self) {
        self.doc.undo();
        self.after_edit();
    }

    pub fn redo(&mut self) {
        self.doc.redo();
        self.after_edit();
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn family(&self) -> &'static str {
        self.family
    }

    pub fn strings(&self) -> &Strings {
        &self.strings
    }

    /// `PartsCanvasDoubleTapped` with `DetachPianoRoll`: shows the piano roll window with the
    /// part, centred on the tick under the pointer. Deferred because the piano roll reads this
    /// view while it renders, which it cannot during this view's update.
    fn open_piano_roll(&mut self, part_id: PartId, tick: i32, cx: &mut Context<Self>) {
        let main = cx.entity();
        let existing = self.piano_roll;
        cx.defer(move |cx| {
            if let Some(handle) = existing {
                let shown = handle.update(cx, |piano_roll, window, cx| {
                    piano_roll.load_part(part_id, tick, cx);
                    window.activate_window();
                    cx.notify();
                });
                if shown.is_ok() {
                    return;
                }
            }
            let bounds = Bounds::centered(None, size(px(1200.0), px(650.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(300.0), px(200.0))),
                ..Default::default()
            };
            match cx.open_window(options, |window, cx| cx.new(|cx| PianoRoll::new(&main, part_id, tick, window, cx))) {
                Ok(handle) => main.update(cx, |this, _| this.piano_roll = Some(handle)),
                Err(e) => log::error!("Failed to open the piano roll: {e:#}"),
            }
        });
    }

    fn layout(window: &Window) -> MainLayout {
        let size = window.viewport_size();
        MainLayout { width: f32::from(size.width), height: f32::from(size.height) }
    }

    fn h_range(&self) -> ScrollRange {
        ScrollRange {
            value: self.vm.tick_offset,
            max: self.vm.h_scroll_bar_max(self.doc.project()),
            viewport: self.vm.viewport_ticks(),
        }
    }

    fn v_range(&self) -> ScrollRange {
        ScrollRange {
            value: self.vm.track_offset,
            max: self.vm.v_scroll_bar_max(self.doc.project()),
            viewport: self.vm.viewport_tracks(),
        }
    }

    fn set_tick_offset(&mut self, value: f64) {
        let value = clamp(value, 0.0, self.vm.h_scroll_bar_max(self.doc.project()));
        self.vm.set_tick_offset(&self.doc, value);
        self.h_glide.set_applied(self.vm.tick_offset);
    }

    fn set_track_offset(&mut self, value: f64) {
        let value = clamp(value, 0.0, self.vm.v_scroll_bar_max(self.doc.project()));
        self.vm.set_track_offset(value);
        self.v_glide.set_applied(self.vm.track_offset);
    }

    fn set_track_height(&mut self, value: f64) {
        self.vm.set_track_height(&self.doc, value);
        self.height_glide.set_applied(self.vm.track_height);
    }

    fn animate(&self, delta: f64) -> bool {
        is_wheel_step(delta) && !preferences::get().reduce_animations
    }

    fn h_scroll_by(&mut self, amount: f64, animate: bool) {
        let max = self.vm.h_scroll_bar_max(self.doc.project());
        if let Some(value) = self.h_glide.by(self.vm.tick_offset, amount, 0.0, max, animate) {
            self.set_tick_offset(value);
        }
    }

    fn v_scroll_by(&mut self, amount: f64, animate: bool) {
        let max = self.vm.v_scroll_bar_max(self.doc.project());
        if let Some(value) = self.v_glide.by(self.vm.track_offset, amount, 0.0, max, animate) {
            self.set_track_offset(value);
        }
    }

    fn x_zoom_by(&mut self, anchor: (f64, f64), delta: f64, animate: bool) {
        for step in self.zoom_glide.by(anchor, delta, animate) {
            self.vm.on_x_zoomed(&self.doc, Point::new(anchor.0, anchor.1), step);
        }
        self.h_glide.cancel();
    }

    fn track_height_by(&mut self, amount: f64, animate: bool) {
        let target = self.height_glide.by(self.vm.track_height, amount, vc::TRACK_HEIGHT_MIN, vc::TRACK_HEIGHT_MAX, animate);
        if let Some(value) = target {
            self.set_track_height(value);
        }
    }

    fn step_glides(&mut self) -> bool {
        let now = Instant::now();
        let h_max = self.vm.h_scroll_bar_max(self.doc.project());
        if let Some(value) = self.h_glide.step(now, self.vm.tick_offset, 0.0, h_max) {
            self.set_tick_offset(value);
        }
        let v_max = self.vm.v_scroll_bar_max(self.doc.project());
        if let Some(value) = self.v_glide.step(now, self.vm.track_offset, 0.0, v_max) {
            self.set_track_offset(value);
        }
        let height = self.height_glide.step(now, self.vm.track_height, vc::TRACK_HEIGHT_MIN, vc::TRACK_HEIGHT_MAX);
        if let Some(value) = height {
            self.set_track_height(value);
        }
        if let Some(step) = self.zoom_glide.step(now) {
            let anchor = self.zoom_glide.anchor;
            self.vm.on_x_zoomed(&self.doc, Point::new(anchor.0, anchor.1), step);
        }
        self.h_glide.is_active() || self.v_glide.is_active() || self.height_glide.is_active() || self.zoom_glide.is_active()
    }

    fn part_at(&self, parts: Rect, x: f32, y: f32) -> Option<&UPart> {
        let (cx, cy) = (x - parts.x, y - parts.y);
        self.doc.project().parts.iter().rev().find(|part| paint::part_rect(&self.vm, part).contains(cx, cy))
    }

    fn hit_test(&self, layout: &MainLayout, x: f32, y: f32) -> Option<Hit> {
        use playback_layout as pl;
        for index in 0..pl::BUTTON_COUNT {
            if pl::button(index).contains(x, y) {
                return Some(Hit::PlaybackButton(index));
            }
        }
        if pl::TIME_SIGNATURE.contains(x, y) {
            return Some(Hit::TimeSignature);
        }
        if pl::BPM.contains(x, y) {
            return Some(Hit::Bpm);
        }
        if let Some(part) = ScrollGeometry::new(layout.h_scroll(), true, self.h_range()).hit(x, y) {
            return Some(Hit::HScroll(part));
        }
        if let Some(part) = ScrollGeometry::new(layout.v_scroll(), false, self.v_range()).hit(x, y) {
            return Some(Hit::VScroll(part));
        }
        if layout.view_scaler().contains(x, y) {
            return Some(Hit::ViewScaler);
        }
        if layout.timeline().contains(x, y) {
            return Some(Hit::Timeline);
        }
        if layout.parts().contains(x, y) {
            return Some(Hit::Parts);
        }
        let headers = layout.headers();
        if !headers.contains(x, y) {
            return None;
        }
        let track_no = self.vm.point_to_track_no(Point::new(0.0, (y - headers.y) as f64));
        let track_count = self.doc.project().tracks.len();
        if track_no >= 0 && (track_no as usize) < track_count {
            let track_no = track_no as usize;
            let top = chrome::header_top(&self.vm, headers, track_no);
            let part = HeaderGeometry::new(top, self.vm.track_height).hit(x, y);
            return Some(Hit::TrackHeader(track_no, part));
        }
        chrome::track_adder_button(&self.vm, headers, track_count).contains(x, y).then_some(Hit::TrackAdder)
    }

    fn close_menus(&mut self) {
        self.menu_bar_open = None;
        self.popups.clear();
    }

    fn main_menu_items(&self) -> Vec<menus::MenuItem> {
        let undo = self.strings.get("menu.edit.undo");
        let redo = self.strings.get("menu.edit.redo");
        let (can_undo, undo_key) = self.doc.undo_state();
        let (can_redo, redo_key) = self.doc.redo_state();
        let state = MainMenuState {
            can_undo,
            can_redo,
            undo_text: match undo_key {
                Some(key) => format!("{undo}: {}", self.strings.get(key)),
                None => undo.to_string(),
            },
            redo_text: match redo_key {
                Some(key) => format!("{redo}:  {}", self.strings.get(key)),
                None => redo.to_string(),
            },
            has_range_selection: has_range_selection(&self.doc),
            project_page: true,
            recent_files: preferences::get().recent_files.clone(),
            templates: Vec::new(),
            cache_size: self.cache_size.clone(),
        };
        menus::main_menu(&self.strings, &state)
    }

    /// `OnMainMenuOpened`'s `RefreshCacheSize`: the header alone until the size is measured.
    fn refresh_cache_size(&mut self, cx: &mut Context<Self>) {
        self.cache_size = None;
        let measure = cx.background_spawn(async { PathManager::inst().get_cache_size() });
        cx.spawn(async move |this, cx| {
            let size = measure.await;
            let _ = this.update(cx, |this, cx| {
                this.cache_size = Some(size);
                let Some(index) = this.menu_bar_open else {
                    return;
                };
                let entries = this.main_menu_items()[index].children.clone();
                if let Some(popup) = this.popups.first_mut() {
                    popup.entries = entries;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_menu_bar_item(&mut self, index: usize, window: &Window) {
        let items = self.main_menu_items();
        let bounds = menus::menu_bar_item_bounds(window, &items, self.family);
        self.menu_bar_open = Some(index);
        let entries = items[index].children.clone();
        self.popups = vec![Popup { kind: PopupKind::Menu, entries, x: bounds[index].0, y: MENU_HEIGHT, highlighted: None }];
    }

    fn open_context_menu(&mut self, entries: Vec<MenuEntry>, x: f32, y: f32) {
        self.menu_bar_open = None;
        self.popups = if entries.is_empty() {
            Vec::new()
        } else {
            vec![Popup { kind: PopupKind::Context, entries, x, y, highlighted: None }]
        };
    }

    fn on_popup_hover(&mut self, level: usize, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if level >= self.popups.len() || self.popups[level].highlighted == Some(index) {
            return;
        }
        self.popups.truncate(level + 1);
        let popup = &mut self.popups[level];
        popup.highlighted = Some(index);
        if let MenuEntry::Item(item) = &popup.entries[index] {
            if item.has_sub_menu() && item.enabled {
                let layout = menus::popup_layout(window, &popup.entries, self.family, popup.kind);
                let item_y = popup.y + 1.0 + entry_offset(&popup.entries, index);
                let child = Popup {
                    kind: popup.kind,
                    entries: item.children.clone(),
                    x: popup.x + layout.width,
                    y: item_y - 1.0,
                    highlighted: None,
                };
                self.popups.push(child);
            }
        }
        cx.notify();
    }

    fn on_popup_click(&mut self, level: usize, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(MenuEntry::Item(item)) = self.popups.get(level).and_then(|p| p.entries.get(index)) else {
            return;
        };
        if !item.enabled || item.has_sub_menu() {
            return;
        }
        let command = item.command;
        self.close_menus();
        self.run_command(command, window, cx);
        cx.notify();
    }

    fn run_command(&mut self, command: MenuCommand, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            MenuCommand::New => self.continue_unless_cancelled(
                window,
                cx,
                Box::new(|this, cx| {
                    this.doc.new_project();
                    this.on_project_loaded();
                    cx.notify();
                }),
            ),
            MenuCommand::Open => self.continue_unless_cancelled(window, cx, Box::new(|this, cx| this.open(cx))),
            MenuCommand::OpenRecent(index) => {
                let Some(file) = preferences::get().recent_files.get(index).cloned() else {
                    return;
                };
                self.continue_unless_cancelled(
                    window,
                    cx,
                    Box::new(move |this, cx| {
                        this.load_file(Path::new(&file));
                        cx.notify();
                    }),
                );
            }
            MenuCommand::Save if document::project_saved(&self.doc) => self.save(None),
            MenuCommand::Save | MenuCommand::SaveAs => self.save_as(cx, None),
            MenuCommand::Undo => {
                self.doc.undo();
                self.after_edit();
            }
            MenuCommand::Redo => {
                self.doc.redo();
                self.after_edit();
            }
            MenuCommand::FullScreen => window.toggle_fullscreen(),
            MenuCommand::ExportWav => self.export_wav_beside_project(window, cx),
            MenuCommand::ExportWavTo => self.export_audio(AudioExport::Tracks, window, cx),
            MenuCommand::ExportMixdown => self.export_audio(AudioExport::Mixdown, window, cx),
            MenuCommand::ExportWavRangeTo => self.export_audio(AudioExport::TracksRange, window, cx),
            MenuCommand::ExportMixdownRange => self.export_audio(AudioExport::MixdownRange, window, cx),
            MenuCommand::ClearCache => {
                let clearing = self.strings.get("progress.clearingcache").to_string();
                let cleared = self.strings.get("progress.cachecleared").to_string();
                self.transport.clear_cache(&self.doc, clearing, cleared);
            }
            MenuCommand::Preferences => self.open_preferences(window, cx),
            MenuCommand::Singers => self.open_singers(window, cx),
            MenuCommand::InstallSinger => self.install_singer(window, cx),
            MenuCommand::Expressions => self.open_expressions(None, window, cx),
            MenuCommand::SaveTemplate => self.save_template(window, cx),
            MenuCommand::RemapTimeAxis => self.remap_time_axis(window, cx),
            MenuCommand::TimelineDelTempo(position) => {
                let command = TempoChangeCommand::delete(self.doc.project(), position);
                self.execute_in_group("command.project.tempo", Box::new(command));
            }
            MenuCommand::TimelineDelTimeSig(bar) => {
                let command = TimeSigChangeCommand::delete(self.doc.project(), bar);
                self.execute_in_group("command.project.timesignature", Box::new(command));
            }
            MenuCommand::TimelineAddTempo(tick) => {
                let bpm = self.doc.project().tempos[0].bpm.to_string();
                self.type_in("BPM", &bpm, window, cx, move |this, text| {
                    if let Ok(bpm) = text.trim().parse::<f64>() {
                        this.execute_in_group("command.project.tempo", Box::new(TempoChangeCommand::add(tick, bpm)));
                    }
                });
            }
            MenuCommand::PartDelete => {
                tracks_edit::delete_selected_parts(&mut self.doc, &mut self.vm);
                self.after_edit();
            }
            MenuCommand::PartRename(part_id) => {
                let Some(name) = self.doc.project().part(part_id).map(|p| p.name().to_string()) else {
                    return;
                };
                let title = self.strings.get("context.part.rename").to_string();
                self.type_in(&title, &name.clone(), window, cx, move |this, text| {
                    if !text.trim().is_empty() && text != name {
                        let command = RenamePartCommand::new(this.doc.project(), part_id, text);
                        this.execute_in_group("command.part.edit", Box::new(command));
                    }
                });
            }
            MenuCommand::Track(track_no, action) => self.run_track_action(track_no, action, window, cx),
            other => log::info!("{other:?} is not implemented"),
        }
    }

    /// The commands of the track header and its mute and solo menus.
    fn run_track_action(&mut self, track_no: usize, action: TrackAction, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.doc.project();
        let mix = match action {
            TrackAction::ToggleMute => Some(TrackMixCommand::toggle_mute(project, track_no)),
            TrackAction::MuteOnly => Some(TrackMixCommand::mute_only(project, track_no)),
            TrackAction::MuteAllOthers => Some(TrackMixCommand::mute_all_others(project, track_no)),
            TrackAction::UnmuteAll => Some(TrackMixCommand::unmute_all(project)),
            TrackAction::SoloOnly => Some(TrackMixCommand::toggle_solo(project, track_no)),
            TrackAction::SoloAdditionally => Some(TrackMixCommand::solo_additionally(project, track_no)),
            TrackAction::UnsoloAll => Some(TrackMixCommand::unsolo_all(project)),
            _ => None,
        };
        if let Some(command) = mix {
            self.execute_in_group("command.track.setting", Box::new(command));
            return;
        }
        match action {
            TrackAction::Remove => tracks_edit::remove_track(&mut self.doc, track_no),
            TrackAction::MoveUp => tracks_edit::move_track(&mut self.doc, track_no, true),
            TrackAction::MoveDown => tracks_edit::move_track(&mut self.doc, track_no, false),
            TrackAction::Duplicate => tracks_edit::duplicate_track(&mut self.doc, track_no, true),
            TrackAction::DuplicateSettings => tracks_edit::duplicate_track(&mut self.doc, track_no, false),
            TrackAction::Rename => {
                let Some(name) = project.tracks.get(track_no).map(|t| t.track_name.clone()) else {
                    return;
                };
                let title = self.strings.get("tracks.rename").to_string();
                self.type_in(&title, &name.clone(), window, cx, move |this, text| {
                    if !text.trim().is_empty() && text != name {
                        let command = TrackTextCommand::rename(this.doc.project(), track_no, text);
                        this.execute_in_group("command.track.setting", Box::new(command));
                    }
                });
                return;
            }
            _ => return,
        }
        self.after_edit();
    }

    /// A `TypeInDialog` whose `onFinish` edits this window.
    fn type_in(
        &mut self,
        title: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_finish: impl FnOnce(&mut Self, String) + 'static,
    ) {
        let main_window = cx.entity().downgrade();
        let options = TypeInOptions { title, text, prompt: None, height: None };
        type_in::open(
            window,
            cx,
            self.look(),
            options,
            Box::new(move |text, _, cx| {
                let _ = main_window.update(cx, |this, cx| {
                    on_finish(this, text.to_string());
                    cx.notify();
                });
            }),
        );
    }

    fn execute_in_group(&mut self, name_key: &str, command: Box<dyn UCommand>) {
        self.doc.start_undo_group(Some(name_key), false);
        self.doc.execute(command);
        self.doc.end_undo_group();
        self.after_edit();
    }

    /// Views that the original refreshes from command notifications.
    fn after_edit(&mut self) {
        self.vm.update_highlight(&self.doc);
        self.sync_playback();
    }

    fn on_project_loaded(&mut self) {
        let bounds = self.vm.bounds;
        self.vm = TracksViewModel::new(&self.doc);
        self.vm.set_bounds(&self.doc, bounds);
        self.h_glide = ValueGlide::default();
        self.v_glide = ValueGlide::default();
        self.height_glide = ValueGlide::default();
        self.zoom_glide = ZoomGlide::default();
        self.sync_playback();
    }

    pub fn look(&self) -> Look {
        Look { theme: self.theme, strings: self.strings, family: self.family }
    }

    /// `ExpressionsDialog.Open` for the project, or for the track `track_no` (the piano roll's
    /// expressions button).
    pub fn open_expressions(&mut self, track_no: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::dialogs::expressions_dialog::{self, ExpressionsActions, TrackExpressions};
        if expressions_dialog::activate(track_no, cx) {
            return;
        }
        let (mut feed, listener) = expressions_dialog::doc_feed();
        let subscription = self.doc.subscribe(listener);
        let subscriber_window = cx.entity().downgrade();
        feed.set_unsubscribe(Box::new(move |cx| {
            cx.defer(move |cx| {
                let _ = subscriber_window.update(cx, |this, _| this.doc.unsubscribe(subscription));
            });
        }));
        let project = self.doc.project();
        let descriptors = project.expressions.values().cloned().collect();
        let track = track_no.and_then(|no| project.tracks.get(no)).map(|t| TrackExpressions {
            track_no: track_no.unwrap_or(0),
            name: t.track_name.clone(),
            descriptors: t.track_expressions.clone(),
        });
        let color_name = track_no.and_then(|no| project.tracks.get(no)).map_or("Blue".to_string(), |t| t.track_color.clone());
        let selected_background = crate::theme::track_color_by_name(&color_name).accent_light_semi();
        let apply_window = cx.entity().downgrade();
        let apply = std::rc::Rc::new(move |descriptors, track: Option<(usize, Vec<_>)>, cx: &mut gpui::App| {
            use openutau_doc::commands::ConfigureExpressionsCommand;
            let _ = apply_window.update(cx, |this, cx| {
                let (key, command) = match track {
                    Some((no, track_descriptors)) => (
                        "command.track.exp",
                        ConfigureExpressionsCommand::with_track(this.doc.project(), descriptors, no, track_descriptors),
                    ),
                    None => ("command.project.exp", ConfigureExpressionsCommand::new(this.doc.project(), descriptors)),
                };
                this.execute_in_group(key, Box::new(command));
                cx.notify();
            });
        });
        let suggestions_window = cx.entity().downgrade();
        let suggestions = std::rc::Rc::new(move |cx: &mut gpui::App| {
            suggestions_window
                .read_with(cx, |this, _| {
                    this.doc
                        .project()
                        .tracks
                        .iter()
                        .filter_map(|track| {
                            let renderer = openutau_render::renderers::renderer_for(track)?;
                            Some(renderer.suggested_expressions(track.singer_ref.as_ref(), &track.renderer_settings))
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        let actions = ExpressionsActions { apply, suggestions };
        expressions_dialog::open(window, cx, self.look(), descriptors, track, selected_background, actions, feed);
    }

    /// `PianoRoll.EditLyrics` for a part's notes or its `selected` ones, for the piano roll's
    /// Edit Lyrics menu item.
    pub fn edit_lyrics(&mut self, part_id: openutau_core::ustx::PartId, selected: &[openutau_core::ustx::NoteId], window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::dialogs::lyrics_dialog::{self, WithDoc};
        let Some(part) = self.doc.project().part(part_id) else {
            return;
        };
        let Some(voice) = part.as_voice() else {
            return;
        };
        let color_name = self.doc.project().tracks.get(part.track_no()).map_or("Blue".to_string(), |t| t.track_color.clone());
        let accent = crate::theme::track_color_by_name(&color_name).accent;
        let main_window = cx.entity().downgrade();
        let with_doc: WithDoc = std::rc::Rc::new(move |cx, edit| {
            let _ = main_window.update(cx, |this, cx| {
                edit(&mut this.doc);
                this.after_edit();
                cx.notify();
            });
        });
        lyrics_dialog::edit_lyrics(window, cx, self.look(), accent, part_id, voice, selected, with_doc);
    }

    /// `OnMenuInstallSinger`, starting in the folder a singer was last opened from.
    fn install_singer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = std::path::PathBuf::from(preferences::get().recent_open_singer_directory.clone());
        let title = self.strings.get("menu.tools.singer.install");
        let pick = crate::file_dialog::open_file(window, title, Some(&directory), &crate::file_dialog::ARCHIVE_FILES);
        cx.spawn_in(window, async move |this, cx| {
            let Some(file) = pick.await else {
                return;
            };
            if let Some(dir) = file.parent() {
                preferences::get_mut().recent_open_singer_directory = dir.to_string_lossy().into_owned();
                preferences::save();
            }
            let _ = this.update_in(cx, |this, window, cx| this.install_singer_file(file, window, cx));
        })
        .detach();
    }

    fn install_singer_file(&mut self, file: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = file.to_string_lossy().into_owned();
        let installed = if name.ends_with(openutau_vogen::singer::FILE_EXT) {
            openutau_vogen::singer::install(&file).map(|_| self.doc.notify(Notification::SingersChanged))
        } else if name.ends_with(".oudep") {
            Err(anyhow::anyhow!("Dependency packages are not supported yet"))
        } else {
            crate::views::dialogs::singer_setup::open(window, cx, self.look(), file, self.doc.sender())
        };
        if let Err(e) = installed {
            log::error!("Failed to install singer {name}: {e:#}");
            let message = format!("{}: {name}", self.strings.get("errors.failed.installsinger"));
            crate::views::dialogs::message_box::show_error(window, cx, self.look(), &e, &message);
        }
    }

    /// `TrackHeader.TrackSettingsButtonClicked` and `TrackSettingsViewModel.Finish`.
    fn open_track_settings(&mut self, track_no: usize, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::dialogs::track_settings::{self, TrackSettingsResult};
        let project = self.doc.project();
        let Some(track) = project.tracks.get(track_no) else {
            return;
        };
        let main_window = cx.entity().downgrade();
        let on_finish = Box::new(move |result: TrackSettingsResult, cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                let Some(track) = this.doc.project().tracks.get(track_no) else {
                    return;
                };
                if let Some(graph) = result.graph.filter(|g| g.id != track.expression_graph) {
                    openutau_expression_graph::apply_edit(&mut this.doc, |draft| draft.track_overrides[track_no] = graph.id);
                }
                if let Some((resampler, wavtool)) = result.tools {
                    let mut settings = this.doc.project().tracks[track_no].renderer_settings.clone();
                    settings.resampler = Some(resampler);
                    settings.wavtool = Some(wavtool);
                    let command = openutau_doc::commands::TrackChangeRenderSettingCommand::new(this.doc.project(), track_no, settings);
                    this.execute_in_group("command.track.setting", Box::new(command));
                }
                this.after_edit();
                cx.notify();
            });
        });
        track_settings::open(window, cx, self.look(), project, track, on_finish);
    }

    /// `OnMenuSingers`. The dialog's notifications reach the document as the C# commands do.
    pub fn open_singers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let main_window = cx.entity().downgrade();
        // Deferred: the dialog notifies while it is built, inside this window's update.
        let notify = std::rc::Rc::new(move |notification: openutau_doc::Notification, cx: &mut gpui::App| {
            let main_window = main_window.clone();
            cx.defer(move |cx| {
                let _ = main_window.update(cx, |this, cx| {
                    this.doc.notify(notification);
                    cx.notify();
                });
            });
        });
        let player = cx.entity().downgrade();
        let play_file = std::rc::Rc::new(move |file: String, cx: &mut gpui::App| {
            let _ = player.read_with(cx, |this, _| this.transport.play_file(std::path::Path::new(&file)));
        });
        crate::views::dialogs::singers::open(window, cx, self.look(), notify, play_file);
    }

    /// `OnMenuPreferences`. Language and theme changes apply to the main window at once.
    fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let main_window = cx.entity().downgrade();
        let on_changed = std::rc::Rc::new(move |cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                let prefs = preferences::get();
                this.strings = Strings::for_preferences(&prefs.language);
                this.theme = Theme::for_theme_name(&prefs.theme_name);
                drop(prefs);
                cx.notify();
            });
        });
        let main_window = cx.entity().downgrade();
        let on_singers_refreshed = std::rc::Rc::new(move |cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                this.doc.notify(openutau_doc::Notification::SingersRefreshed { singer: None });
                cx.notify();
            });
        });
        let audio = self.preferences_audio_actions(cx);
        crate::views::dialogs::preferences::open(window, cx, self.look(), on_changed, on_singers_refreshed, audio);
    }

    fn preferences_audio_actions(&self, cx: &mut Context<Self>) -> crate::views::dialogs::preferences::AudioActions {
        use std::rc::Rc;
        let main_window = cx.entity().downgrade();
        let with_transport = move |cx: &mut gpui::App, call: &dyn Fn(&mut Self)| {
            let _ = main_window.update(cx, |this, cx| {
                call(this);
                cx.notify();
            });
        };
        let select = with_transport.clone();
        let test = with_transport.clone();
        let metronome = with_transport;
        crate::views::dialogs::preferences::AudioActions {
            output_devices: self.transport.output_devices(),
            device_number: self.transport.device_number(),
            select_device: Rc::new(move |device, cx| {
                select(cx, &|this| {
                    if let Err(error) = this.transport.select_device(device) {
                        let message = format!("Failed to select device {}", device.name);
                        this.doc.notify(openutau_doc::Notification::error_with(message, format!("{error:?}")));
                    }
                })
            }),
            play_test_sound: Rc::new(move |cx| test(cx, &|this| this.transport.play_test_sound())),
            play_metronome_click: Rc::new(move |cx| metronome(cx, &|this| this.transport.play_metronome_click())),
        }
    }

    /// The BPM button: `PlaybackViewModel.SetBpm` with what was typed, when it is a number.
    fn edit_bpm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bpm = self.doc.project().tempos[0].bpm;
        let main_window = cx.entity().downgrade();
        let options = TypeInOptions { title: "BPM", text: &bpm.to_string(), prompt: None, height: None };
        type_in::open(
            window,
            cx,
            self.look(),
            options,
            Box::new(move |text, _, cx| {
                let Ok(new_bpm) = text.trim().parse::<f64>() else {
                    return;
                };
                let _ = main_window.update(cx, |this, cx| {
                    if new_bpm == this.doc.project().tempos[0].bpm {
                        return;
                    }
                    let command = BpmCommand::new(this.doc.project(), new_bpm);
                    this.execute_in_group("command.project.tempo", Box::new(command));
                    cx.notify();
                });
            }),
        );
    }

    /// `OnMenuSaveTemplate`: the project's expressions saved as `<name>.ustx` in Templates.
    fn save_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let template = self.doc.project().clone_as_template();
        let options = TypeInOptions { title: self.strings.get("menu.file.savetemplate"), text: "default", prompt: None, height: None };
        type_in::open(
            window,
            cx,
            self.look(),
            options,
            Box::new(move |name, _, _| {
                let Some(stem) = Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                    return;
                };
                let path = PathManager::inst().templates_path().join(format!("{stem}.ustx"));
                let mut template = template;
                if let Err(e) = openutau_core::format::ustx::save(&path, &mut template) {
                    log::error!("Failed to save the template {}: {e:#}", path.display());
                }
            }),
        );
    }

    /// `OnMenuRemapTimeAxis`: one tempo for the whole project, keeping every note where it
    /// sounds.
    fn remap_time_axis(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bpm = self.doc.project().tempos[0].bpm.to_string();
        let main_window = cx.entity().downgrade();
        let options = TypeInOptions {
            title: self.strings.get("menu.project.remaptimeaxis"),
            text: &bpm,
            prompt: Some(self.strings.get("dialogs.remaptimeaxis.message")),
            height: Some(200.0),
        };
        type_in::open(
            window,
            cx,
            self.look(),
            options,
            Box::new(move |text, _, cx| {
                let Ok(new_bpm) = text.trim().parse::<f64>() else {
                    return;
                };
                let _ = main_window.update(cx, |this, cx| {
                    this.doc.start_undo_group(Some("command.project.tempo"), false);
                    let old_time_axis = this.doc.project().time_axis.clone();
                    let command = BpmCommand::new(this.doc.project(), new_bpm);
                    this.doc.execute(Box::new(command));
                    let later_tempos: Vec<i32> = this.doc.project().tempos.iter().skip(1).map(|t| t.position).collect();
                    for position in later_tempos {
                        let command = TempoChangeCommand::delete(this.doc.project(), position);
                        this.doc.execute(Box::new(command));
                    }
                    remap_time_axis::remap_time_axis(&mut this.doc, &old_time_axis);
                    this.doc.end_undo_group();
                    this.after_edit();
                    cx.notify();
                });
            }),
        );
    }

    /// `OnMenuExportWav`: per-track files in an Export folder beside the saved project.
    fn export_wav_beside_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file_path = PathBuf::from(&self.doc.project().file_path);
        if file_path.as_os_str().is_empty() {
            let caption = self.strings.get("dialogs.export.caption");
            let message = self.strings.get("dialogs.export.savefirst");
            message_box::show(window, cx, self.look(), message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            return;
        }
        let name = file_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let directory = file_path.parent().map(Path::to_path_buf).unwrap_or_default();
        let path = directory.join("Export").join(format!("{name}.wav"));
        self.transport.export_tracks(&self.doc, path, 0, -1);
    }

    /// The export handlers that ask for a file with `FilePicker.SaveFileAboutProject`: starting in
    /// the last project folder, named after the project.
    fn export_audio(&mut self, export: AudioExport, window: &Window, cx: &mut Context<Self>) {
        let (start_tick, end_tick, title_key) = match export {
            AudioExport::Tracks => (0, -1, "menu.file.exportwavto"),
            AudioExport::Mixdown => (0, -1, "menu.file.exportmixdown"),
            AudioExport::TracksRange => (self.doc.range_start_tick, self.doc.range_end_tick, "menu.file.exportwavrangeto"),
            AudioExport::MixdownRange => (self.doc.range_start_tick, self.doc.range_end_tick, "menu.file.exportmixdownrange"),
        };
        if end_tick != -1 && end_tick <= start_tick {
            return;
        }
        let directory = PathBuf::from(&preferences::get().recent_open_project_directory);
        let project_path = Path::new(&self.doc.project().file_path);
        let suggested = project_path.file_stem().map(|s| s.to_string_lossy().into_owned());
        let title = self.strings.get(title_key);
        let path = file_dialog::save_file(window, &title, Some(&directory), suggested.as_deref(), &file_dialog::WAV);
        cx.spawn(async move |this, cx| {
            let Some(path) = path.await else {
                return;
            };
            let path = if path.extension().is_some() { path } else { path.with_extension("wav") };
            if let Some(dir) = path.parent() {
                preferences::get_mut().recent_open_project_directory = dir.to_string_lossy().into_owned();
                preferences::save();
            }
            let _ = this.update(cx, |this, _| match export {
                AudioExport::Tracks | AudioExport::TracksRange => this.transport.export_tracks(&this.doc, path, start_tick, end_tick),
                AudioExport::Mixdown | AudioExport::MixdownRange => {
                    this.transport.export_mixdown(&this.doc, path, start_tick, end_tick)
                }
            });
        })
        .detach();
    }

    fn load_file(&mut self, path: &Path) {
        match document::read_project(path) {
            Ok(project) => {
                self.doc.load_project(project);
                self.on_project_loaded();
                preferences::add_recent_file_if_enabled(&self.doc.project().file_path);
            }
            Err(e) => log::error!("Failed to open {}: {e:#}", path.display()),
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: None };
        let paths = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            if let Some(dir) = path.parent() {
                preferences::get_mut().recent_open_project_directory = dir.to_string_lossy().into_owned();
                preferences::save();
            }
            let _ = this.update(cx, |this, cx| {
                this.load_file(&path);
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, path: Option<&Path>) {
        let target = path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        match self.doc.save_project(&target) {
            Ok(()) => preferences::add_recent_file_if_enabled(&self.doc.project().file_path),
            Err(e) => log::error!("Failed to save {target}: {e:#}"),
        }
    }

    /// `SaveAs`, then `then` whether or not a file was chosen, as `AskIfSaveAndContinue` goes on.
    fn save_as(&mut self, cx: &mut Context<Self>, then: Option<Continuation>) {
        let current = PathBuf::from(&self.doc.project().file_path);
        let directory = current.parent().map(Path::to_path_buf).unwrap_or_default();
        let suggested = current.file_name().map(|n| n.to_string_lossy().into_owned());
        let path = cx.prompt_for_new_path(&directory, suggested.as_deref());
        cx.spawn(async move |this, cx| {
            let chosen = match path.await {
                Ok(Ok(Some(path))) => Some(if path.extension().is_some() { path } else { path.with_extension("ustx") }),
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(path) = chosen {
                    this.save(Some(&path));
                }
                if let Some(then) = then {
                    then(this, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `AskIfSaveAndContinue`: with unsaved changes, Yes saves and goes on, No goes on, and
    /// Cancel or closing the box stops.
    fn continue_unless_cancelled(&mut self, window: &mut Window, cx: &mut Context<Self>, then: Continuation) {
        if self.doc.changes_saved() {
            then(self, cx);
            return;
        }
        let main_window = cx.entity().downgrade();
        let message = self.strings.get("dialogs.exitsave.message");
        let caption = self.strings.get("dialogs.exitsave.caption");
        let on_result = Box::new(move |result, cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| match result {
                MessageBoxResult::Yes if document::project_saved(&this.doc) => {
                    this.save(None);
                    then(this, cx);
                }
                MessageBoxResult::Yes => this.save_as(cx, Some(then)),
                MessageBoxResult::No => then(this, cx),
                _ => {}
            });
        });
        message_box::show(window, cx, self.look(), message, caption, MessageBoxButtons::YesNoCancel, None, on_result);
    }

    /// `WindowClosing`: asks about unsaved changes first, then closes the piano roll too.
    fn on_should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.force_close || self.doc.changes_saved() {
            self.on_closing(window);
            return true;
        }
        let main_window = window.window_handle();
        self.continue_unless_cancelled(
            window,
            cx,
            Box::new(move |this, cx| {
                this.force_close = true;
                if let Some(piano_roll) = this.piano_roll.take() {
                    let _ = piano_roll.update(cx, |_, window, _| window.remove_window());
                }
                let _ = main_window.update(cx, |_, window, _| {
                    this.on_closing(window);
                    window.remove_window();
                });
            }),
        );
        false
    }

    /// The closing half of `WindowClosing`. The window position is stored in logical pixels
    /// (Avalonia stores device pixels): GPUI offers no display scale before a window opens.
    fn on_closing(&mut self, window: &Window) {
        if preferences::get().clear_cache_on_quit {
            log::info!("Clearing cache...");
            PathManager::inst().clear_cache();
            log::info!("Cache cleared.");
        }
        self.transport.stop_playback();
        let (state, bounds) = match window.window_bounds() {
            WindowBounds::Windowed(bounds) => (0, bounds),
            WindowBounds::Maximized(bounds) => (2, bounds),
            WindowBounds::Fullscreen(bounds) => (3, bounds),
        };
        {
            let mut prefs = preferences::get_mut();
            prefs.main_window_size.set(
                f64::from(f32::from(bounds.size.width)),
                f64::from(f32::from(bounds.size.height)),
                f32::from(bounds.origin.x).round() as i32,
                f32::from(bounds.origin.y).round() as i32,
                state,
            );
            prefs.recovery_path.clear();
        }
        preferences::save();
    }

    /// `MainWindow`'s constructor and `MainWindowViewModel.Width`/`Height`: the size, position and
    /// maximized state saved at the last close.
    pub fn initial_bounds(cx: &App) -> WindowBounds {
        let saved = preferences::get().main_window_size.clone();
        let size = size(px(saved.width as f32), px(saved.height as f32));
        let bounds = match saved.try_get_position() {
            Some((x, y)) => Bounds::new(point(px(x as f32), px(y as f32)), size),
            None => Bounds::centered(None, size, cx),
        };
        if saved.state == 2 {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }
    }

    /// The timeline menu opens on release, as Avalonia's context menu does, for the tick pressed.
    fn open_timeline_menu(&mut self, layout: &MainLayout, pressed_x: f32, (x, y): (f32, f32)) {
        let point = Point::new((pressed_x - layout.timeline().x) as f64, 0.0);
        let tick = self.vm.point_to_tick(point);
        let line_tick = self.vm.point_to_line_tick(self.doc.project(), point);
        let entries = menus::timeline_context_menu(&self.strings, self.doc.project(), tick, self.vm.tick_width, line_tick);
        self.open_context_menu(entries, x, y);
    }

    /// `UpdateRangeSelection`: from the left of the start line to the right of the current one.
    fn update_range_selection(&mut self, layout: &MainLayout, start_x: f32, x: f32) {
        let timeline_x = layout.timeline().x;
        let line_tick_at = |x: f32| self.vm.point_to_line_tick(self.doc.project(), Point::new((x - timeline_x) as f64, 0.0));
        let (start_left, start_right) = line_tick_at(start_x);
        let (end_left, end_right) = line_tick_at(x);
        self.set_range_selection(start_left.min(end_left), start_right.max(end_right));
    }

    fn set_range_selection(&mut self, start_tick: i32, end_tick: i32) {
        self.doc.notify(Notification::SetRangeSelection { start_tick, end_tick });
        self.vm.update_highlight(&self.doc);
    }

    fn move_play_pos(&mut self, layout: &MainLayout, x: f32) {
        let timeline = layout.timeline();
        let (left, _) = self.vm.point_to_line_tick(self.doc.project(), Point::new((x - timeline.x) as f64, 0.0));
        self.transport.move_play_pos(&mut self.doc, left);
        self.sync_playback();
    }

    /// `PartSelectionEditState.Update`: the box snaps outwards to tick lines and whole tracks.
    /// Returns the box in parts canvas coordinates.
    fn update_selection(&mut self, parts: Rect, start: (f32, f32), current: (f32, f32)) -> Rect {
        let to_local = |(x, y): (f32, f32)| Point::new((x - parts.x) as f64, (y - parts.y) as f64);
        let (start, current) = (to_local(start), to_local(current));
        let (start_tick, tick) = (self.vm.point_to_tick(start), self.vm.point_to_tick(current));
        let (start_track, track) = (self.vm.point_to_track_no(start), self.vm.point_to_track_no(current));

        let project = self.doc.project();
        let (x0, _) = self.vm.tick_to_line_tick(project, tick.min(start_tick));
        let (_, x1) = self.vm.tick_to_line_tick(project, tick.max(start_tick));
        let y0 = track.min(start_track);
        let y1 = track.max(start_track) + 1;
        self.vm.temp_select_parts(project, x0, x1, y0, y1);

        let left_top = self.vm.tick_track_to_point(x0, y0);
        let width = (x1 - x0) as f64 * self.vm.tick_width + 1.0;
        let height = (y1 - y0) as f64 * self.vm.track_height;
        Rect::new(left_top.x as f32, left_top.y as f32, width as f32, height as f32)
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        if !self.popups.is_empty() {
            self.close_menus();
            cx.notify();
            return;
        }
        let layout = Self::layout(window);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let hit = self.hit_test(&layout, x, y);
        if event.button == MouseButton::Left && hit == Some(Hit::Bpm) {
            self.edit_bpm(window, cx);
            return;
        }
        if let (MouseButton::Left, Some(Hit::TrackHeader(track_no, HeaderPart::Settings))) = (event.button, hit) {
            self.open_track_settings(track_no, window, cx);
            return;
        }
        if event.button == MouseButton::Left && event.click_count == 2 && hit == Some(Hit::Parts) {
            let parts = layout.parts();
            let voice_part = self.part_at(parts, x, y).filter(|p| p.as_voice().is_some()).map(UPart::id);
            if let Some(part_id) = voice_part {
                let tick = self.vm.point_to_tick(Point::new((x - parts.x) as f64, (y - parts.y) as f64));
                self.open_piano_roll(part_id, tick, cx);
                cx.notify();
                return;
            }
        }
        match event.button {
            MouseButton::Left => self.on_left_down(&layout, hit, (x, y), event.click_count, event.modifiers),
            MouseButton::Right => self.on_right_down(&layout, hit, x, y),
            MouseButton::Middle if matches!(hit, Some(Hit::Parts)) => self.drag = Some(Drag::Pan { last: (x, y) }),
            _ => {}
        }
        cx.notify();
    }

    fn on_left_down(&mut self, layout: &MainLayout, hit: Option<Hit>, (x, y): (f32, f32), click_count: usize, modifiers: gpui::Modifiers) {
        self.pressed = hit;
        match hit {
            Some(Hit::PlaybackButton(index)) => {
                match index {
                    0 => self.transport.seek_start(&mut self.doc),
                    1 => self.transport.play_or_pause(&mut self.doc),
                    2 => self.transport.pause(),
                    3 => self.transport.seek_end(&mut self.doc),
                    4 => self.transport.toggle_loop_playback(),
                    5 => self.transport.toggle_metronome(&self.doc),
                    _ => {}
                }
                self.sync_playback();
            }
            Some(Hit::HScroll(part)) => self.on_scroll_bar_down(true, part, x),
            Some(Hit::VScroll(part)) => self.on_scroll_bar_down(false, part, y),
            Some(Hit::Timeline) => {
                self.move_play_pos(layout, x);
                if click_count == 2 {
                    self.set_range_selection(0, 0);
                }
                self.drag = Some(Drag::PlayPos);
            }
            Some(Hit::Parts) => {
                if modifiers.control && !modifiers.shift && !modifiers.alt {
                    self.drag = Some(Drag::Selection { start: (x, y), selection_box: None });
                } else {
                    self.begin_part_edit(layout, x, y);
                }
            }
            Some(Hit::TrackHeader(track_no, part @ (HeaderPart::Volume | HeaderPart::Pan))) => {
                let fader = if part == HeaderPart::Volume { Fader::Volume } else { Fader::Pan };
                if self.fader_enabled(track_no) {
                    let rect = self.fader_rect(layout, track_no, fader);
                    let track = &self.doc.project().tracks[track_no];
                    let value = match fader {
                        Fader::Volume => track.volume,
                        Fader::Pan => track.pan,
                    };
                    let offset = x - fader.thumb_center(rect, value);
                    let grab_offset = if offset.abs() <= FADER_THUMB_WIDTH / 2.0 { offset } else { 0.0 };
                    self.drag = Some(Drag::Fader { track_no, fader, grab_offset });
                    self.set_fader(track_no, fader, fader.value_at(rect, x - grab_offset));
                }
            }
            Some(Hit::TrackHeader(track_no, part)) => self.on_header_down(track_no, part, modifiers),
            Some(Hit::TrackAdder) => {
                tracks_edit::add_track(&mut self.doc);
                self.after_edit();
            }
            _ => {}
        }
    }

    fn on_scroll_bar_down(&mut self, horizontal: bool, part: ScrollPart, position: f32) {
        let (range, small) = if horizontal {
            (self.h_range(), self.vm.small_change_x())
        } else {
            (self.v_range(), self.vm.small_change_y())
        };
        let amount = match part {
            ScrollPart::LineUp => -small,
            ScrollPart::LineDown => small,
            ScrollPart::PageUp => -range.viewport,
            ScrollPart::PageDown => range.viewport,
            ScrollPart::Thumb => {
                self.drag = Some(Drag::Thumb { horizontal, start: position, start_value: range.value });
                return;
            }
        };
        if horizontal {
            self.h_scroll_by(amount, false);
        } else {
            self.v_scroll_by(amount, false);
        }
    }

    /// `TrackHeader.HeaderPointerPressed` and the toggle buttons.
    fn on_header_down(&mut self, track_no: usize, part: HeaderPart, modifiers: gpui::Modifiers) {
        match part {
            HeaderPart::Mute => {
                let command = TrackMixCommand::toggle_mute(self.doc.project(), track_no);
                self.execute_in_group("command.track.setting", Box::new(command));
            }
            HeaderPart::Solo => {
                let command = TrackMixCommand::toggle_solo(self.doc.project(), track_no);
                self.execute_in_group("command.track.setting", Box::new(command));
            }
            _ if modifiers.shift => self.vm.select_tracks_until(self.doc.project(), track_no),
            _ if modifiers.control => self.vm.toggle_select_track(track_no),
            _ => self.vm.select_track(track_no),
        }
    }

    /// The left button branch of `PartsCanvasPointerPressed` after the selection box: a fade
    /// handle, a resize edge or the body of the part under the pointer, or a new part on an
    /// empty spot. Each edit is one undo group, ended on release.
    fn begin_part_edit(&mut self, layout: &MainLayout, x: f32, y: f32) {
        let parts = layout.parts();
        let point = Point::new((x - parts.x) as f64, (y - parts.y) as f64);
        let Some(part) = self.part_at(parts, x, y) else {
            self.vm.deselect_parts();
            if let Some(part_id) = tracks_edit::maybe_add_part(&mut self.doc, &self.vm, point) {
                self.begin_part_move(part_id, point);
            }
            return;
        };
        let part_id = part.id();
        let rect = paint::part_rect(&self.vm, part);
        let (px, py) = (point.x as f32, point.y as f32);
        let (mut fade_in, mut fade_out) = (false, false);
        if let Some(wave) = part.as_wave().filter(|_| py < rect.y + 6.0) {
            let tick_width = self.vm.tick_width as f32;
            let fade_in_x = rect.x + wave.fadein as f32 * tick_width;
            fade_in = fade_in_x < px && px < fade_in_x + 6.0;
            let fade_out_x = rect.x + rect.w - wave.fadeout as f32 * tick_width;
            fade_out = fade_out_x - 6.0 < px && px < fade_out_x;
        }
        let margin = vc::RESIZE_MARGIN as f32;
        let skip = px < rect.x + margin;
        let trim = px > rect.x + rect.w - margin;
        if fade_in || fade_out {
            let key = if fade_out { "command.part.fadeout" } else { "command.part.fadein" };
            self.doc.start_undo_group(Some(key), false);
            self.drag = Some(Drag::PartFade { part_id, fade_out });
            tracks_edit::fade_part(&mut self.doc, &self.vm, part_id, fade_out, point);
        } else if skip || trim {
            let parts = tracks_edit::begin_resize(&self.doc, &mut self.vm, part_id);
            self.doc.start_undo_group(Some("command.part.edit"), false);
            tracks_edit::resize_parts(&mut self.doc, &self.vm, part_id, &parts, skip, point);
            self.drag = Some(Drag::PartResize { part_id, parts, from_start: skip });
        } else {
            self.begin_part_move(part_id, point);
        }
        self.after_edit();
    }

    fn begin_part_move(&mut self, part_id: PartId, point: Point) {
        if !self.vm.selected_parts.contains(&part_id) {
            self.vm.deselect_parts();
            self.vm.select_part(part_id);
        }
        let position = self.doc.project().part(part_id).map_or(0, UPart::position);
        let x_offset = point.x - self.vm.tick_track_to_point(position, 0).x;
        self.doc.start_undo_group(Some("command.part.move"), false);
        self.drag = Some(Drag::PartMove { part_id, start: point, x_offset });
    }

    /// `IsEnabled="{Binding !Muted}"` of the faders.
    fn fader_enabled(&self, track_no: usize) -> bool {
        self.doc.project().tracks.get(track_no).is_some_and(|t| !t.muted)
    }

    fn fader_rect(&self, layout: &MainLayout, track_no: usize, fader: Fader) -> Rect {
        let top = chrome::header_top(&self.vm, layout.headers(), track_no);
        fader.rect(&HeaderGeometry::new(top, self.vm.track_height))
    }

    /// The `Volume` and `Pan` setters of `TrackHeaderViewModel`: written straight into the
    /// track, outside the undo history, and passed on to playback.
    fn set_fader(&mut self, track_no: usize, fader: Fader, value: f64) {
        let Some(track) = self.doc.project_mut().tracks.get_mut(track_no) else {
            return;
        };
        let notification = match fader {
            Fader::Volume => {
                track.volume = value;
                Notification::VolumeChange { track_no, volume: if track.muted { -24.0 } else { value } }
            }
            Fader::Pan => {
                track.pan = value;
                Notification::PanChange { track_no, pan: value }
            }
        };
        self.doc.notify(notification);
    }

    fn on_right_down(&mut self, layout: &MainLayout, hit: Option<Hit>, x: f32, y: f32) {
        match hit {
            Some(Hit::Timeline) => self.drag = Some(Drag::Range { start_x: x, dragged: false }),
            Some(Hit::TrackHeader(track_no, part)) => {
                let entries = match part {
                    HeaderPart::Volume | HeaderPart::Pan => {
                        if self.fader_enabled(track_no) {
                            let fader = if part == HeaderPart::Volume { Fader::Volume } else { Fader::Pan };
                            self.set_fader(track_no, fader, 0.0);
                        }
                        return;
                    }
                    // Their own flyouts open on a right click; this port has none of them yet.
                    HeaderPart::Singer | HeaderPart::Phonemizer | HeaderPart::Renderer => return,
                    HeaderPart::Mute => menus::mute_context_menu(&self.strings, track_no),
                    HeaderPart::Solo => menus::solo_context_menu(&self.strings, track_no),
                    _ => menus::track_context_menu(&self.strings, track_no),
                };
                self.open_context_menu(entries, x, y);
            }
            Some(Hit::Parts) => {
                let Some(part) = self.part_at(layout.parts(), x, y) else {
                    self.vm.deselect_parts();
                    return;
                };
                let entries = menus::parts_context_menu(&self.strings, self.doc.project(), part);
                let id = part.id();
                if !self.vm.is_part_selected(id) {
                    self.vm.deselect_parts();
                    self.vm.select_part(id);
                }
                self.open_context_menu(entries, x, y);
            }
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let layout = Self::layout(window);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        match &mut self.drag {
            Some(Drag::Thumb { horizontal, start, start_value }) => {
                let (horizontal, start, start_value) = (*horizontal, *start, *start_value);
                if horizontal {
                    let geometry = ScrollGeometry::new(layout.h_scroll(), true, self.h_range());
                    let per_pixel = geometry.value_per_pixel(self.h_range());
                    self.h_glide.cancel();
                    self.set_tick_offset(start_value + (x - start) as f64 * per_pixel);
                } else {
                    let geometry = ScrollGeometry::new(layout.v_scroll(), false, self.v_range());
                    let per_pixel = geometry.value_per_pixel(self.v_range());
                    self.v_glide.cancel();
                    self.set_track_offset(start_value + (y - start) as f64 * per_pixel);
                }
            }
            Some(Drag::Selection { start, .. }) => {
                let start = *start;
                let rect = self.update_selection(layout.parts(), start, (x, y));
                self.drag = Some(Drag::Selection { start, selection_box: Some(rect) });
            }
            Some(Drag::Pan { last }) => {
                let (dx, dy) = (x - last.0, y - last.1);
                *last = (x, y);
                self.h_glide.cancel();
                self.v_glide.cancel();
                self.set_tick_offset(self.vm.tick_offset - dx as f64 / self.vm.tick_width);
                self.set_track_offset(self.vm.track_offset - dy as f64 / self.vm.track_height);
            }
            Some(Drag::PlayPos) => self.move_play_pos(&layout, x),
            Some(Drag::Range { start_x, dragged }) => {
                if (x - *start_x).abs() >= RANGE_SELECT_THRESHOLD {
                    *dragged = true;
                    let start_x = *start_x;
                    self.update_range_selection(&layout, start_x, x);
                }
            }
            Some(Drag::Fader { track_no, fader, grab_offset }) => {
                let (track_no, fader, grab_offset) = (*track_no, *fader, *grab_offset);
                let rect = self.fader_rect(&layout, track_no, fader);
                self.set_fader(track_no, fader, fader.value_at(rect, x - grab_offset));
            }
            Some(Drag::PartMove { part_id, start, x_offset }) => {
                let (part_id, start, x_offset) = (*part_id, *start, *x_offset);
                let point = Self::parts_point(&layout, x, y);
                tracks_edit::move_parts(&mut self.doc, &self.vm, part_id, start, point, x_offset);
                self.after_edit();
            }
            Some(Drag::PartResize { part_id, parts, from_start }) => {
                let (part_id, parts, from_start) = (*part_id, parts.clone(), *from_start);
                let point = Self::parts_point(&layout, x, y);
                tracks_edit::resize_parts(&mut self.doc, &self.vm, part_id, &parts, from_start, point);
                self.after_edit();
            }
            Some(Drag::PartFade { part_id, fade_out }) => {
                let (part_id, fade_out) = (*part_id, *fade_out);
                let point = Self::parts_point(&layout, x, y);
                tracks_edit::fade_part(&mut self.doc, &self.vm, part_id, fade_out, point);
                self.after_edit();
            }
            None => {}
        }
        let hover = if self.drag.is_some() { self.pressed } else { self.hit_test(&layout, x, y) };
        if hover != self.hover || self.drag.is_some() {
            self.hover = hover;
            cx.notify();
        }
    }

    fn parts_point(layout: &MainLayout, x: f32, y: f32) -> Point {
        let parts = layout.parts();
        Point::new((x - parts.x) as f64, (y - parts.y) as f64)
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.drag {
            Some(Drag::Selection { .. }) => self.vm.commit_temp_select_parts(),
            Some(Drag::PartMove { .. } | Drag::PartResize { .. } | Drag::PartFade { .. }) if event.button == MouseButton::Left => {
                self.doc.end_undo_group();
                self.after_edit();
            }
            Some(Drag::Range { start_x, dragged }) if event.button == MouseButton::Right => {
                let layout = Self::layout(window);
                let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
                if (x - start_x).abs() >= RANGE_SELECT_THRESHOLD {
                    self.update_range_selection(&layout, start_x, x);
                } else if !dragged {
                    self.open_timeline_menu(&layout, start_x, (x, y));
                }
            }
            _ => {}
        }
        self.drag = None;
        self.pressed = None;
        cx.notify();
    }

    fn on_scroll_wheel(&mut self, event: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let layout = Self::layout(window);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let (mut dx, mut dy) = match event.delta {
            ScrollDelta::Lines(lines) => (lines.x / LINES_PER_NOTCH, lines.y / LINES_PER_NOTCH),
            ScrollDelta::Pixels(pixels) => (f32::from(pixels.x) / PIXELS_PER_NOTCH, f32::from(pixels.y) / PIXELS_PER_NOTCH),
        };
        // gpui turns Shift+wheel into a horizontal delta; Avalonia keeps it vertical and the
        // handlers swap it themselves.
        if event.modifiers.shift && dy == 0.0 {
            dy = dx;
            dx = 0.0;
        }
        let (dx, dy) = (dx as f64, dy as f64);
        let m = event.modifiers;
        let none = !m.shift && !m.control && !m.alt && !m.platform;
        match self.hit_test(&layout, x, y) {
            Some(Hit::Bpm) => {
                // `OnEditBpmScroll`: the tempo stays as it is during playback.
                if !self.transport.is_playing() {
                    let bpm = handle_bpm_scroll(self.doc.project().tempos[0].bpm, dy, m);
                    if bpm != self.doc.project().tempos[0].bpm {
                        let command = BpmCommand::new(self.doc.project(), bpm);
                        self.execute_in_group("command.project.tempo", Box::new(command));
                    }
                }
            }
            Some(Hit::HScroll(_)) => self.h_scroll_by(-self.vm.small_change_x() * dy, self.animate(dy)),
            Some(Hit::VScroll(_)) => self.v_scroll_by(-self.vm.small_change_y() * dy, self.animate(dy)),
            Some(Hit::Timeline) => self.timeline_wheel(&layout, x, y, dy),
            Some(Hit::ViewScaler) => self.track_height_by(dy.signum() * vc::TRACK_HEIGHT_DELTA, self.animate(dy)),
            Some(Hit::Parts | Hit::TrackHeader(..) | Hit::TrackAdder) | None if layout.headers().contains(x, y) || layout.parts().contains(x, y) => {
                if none || (m.shift && !m.control && !m.alt) {
                    let (dx, dy) = if m.shift { (dy, dx) } else { (dx, dy) };
                    if dx != 0.0 {
                        self.h_scroll_by(-self.vm.small_change_x() * dx, self.animate(dx));
                    }
                    if dy != 0.0 {
                        self.v_scroll_by(-self.vm.small_change_y() * dy, self.animate(dy));
                    }
                } else if m.alt && !m.control && !m.shift {
                    self.track_height_by(dy.signum() * vc::TRACK_HEIGHT_DELTA, self.animate(dy));
                } else if m.control && !m.alt && !m.shift {
                    self.timeline_wheel(&layout, x, y, dy);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// `TimelinePointerWheelChanged`: the anchor is the pointer as a fraction of the timeline.
    fn timeline_wheel(&mut self, layout: &MainLayout, x: f32, y: f32, dy: f64) {
        let timeline = layout.timeline();
        let anchor = (((x - timeline.x) / timeline.w) as f64, ((y - timeline.y) / timeline.h) as f64);
        self.x_zoom_by(anchor, 0.1 * dy, self.animate(dy));
    }

    /// `MainWindow.OnKeyDown` for the commands the document layer provides.
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = event.keystroke.modifiers;
        let ctrl_only = m.control && !m.shift && !m.alt;
        let ctrl_shift = m.control && m.shift && !m.alt;
        let no_modifiers = !m.control && !m.shift && !m.alt && !m.platform;
        if no_modifiers && self.popups.is_empty() && self.editor_hotkey(&event.keystroke.key) {
            cx.notify();
            return;
        }
        let shift_only = m.shift && !m.control && !m.alt && !m.platform;
        if self.popups.is_empty() && self.parts_hotkey(&event.keystroke.key, ctrl_only, shift_only) {
            self.after_edit();
            cx.notify();
            return;
        }
        let command = match event.keystroke.key.as_str() {
            "escape" if !self.popups.is_empty() => {
                self.close_menus();
                cx.notify();
                return;
            }
            "f11" => MenuCommand::FullScreen,
            "z" if ctrl_only => MenuCommand::Undo,
            "y" if ctrl_only => MenuCommand::Redo,
            "z" if ctrl_shift => MenuCommand::Redo,
            "n" if ctrl_only => MenuCommand::New,
            "o" if ctrl_only => MenuCommand::Open,
            "s" if ctrl_only => MenuCommand::Save,
            "s" if ctrl_shift => MenuCommand::SaveAs,
            _ => return,
        };
        self.close_menus();
        self.run_command(command, window, cx);
        cx.notify();
    }

    /// The part and track keys of `MainWindow.EditorHotkey`. Returns whether the key was handled.
    fn parts_hotkey(&mut self, key: &str, ctrl_only: bool, shift_only: bool) -> bool {
        let project = self.doc.project();
        let first_selected_track = self.vm.selected_parts.first().and_then(|&id| project.part(id)).map(UPart::track_no);
        match key {
            "a" if ctrl_only => self.vm.select_all_parts(self.doc.project()),
            "c" if ctrl_only => tracks_edit::copy_parts(&self.doc, &self.vm, &mut self.parts_clipboard),
            "x" if ctrl_only => tracks_edit::cut_parts(&mut self.doc, &mut self.vm, &mut self.parts_clipboard),
            "v" if ctrl_only => tracks_edit::paste_parts(&mut self.doc, &mut self.vm, &self.parts_clipboard),
            "s" if shift_only => {
                if let Some(track_no) = first_selected_track {
                    let command = TrackMixCommand::toggle_solo(self.doc.project(), track_no);
                    self.execute_in_group("command.track.setting", Box::new(command));
                }
            }
            "m" if shift_only => {
                if let Some(track_no) = first_selected_track {
                    let command = TrackMixCommand::toggle_mute(self.doc.project(), track_no);
                    self.execute_in_group("command.track.setting", Box::new(command));
                }
            }
            _ => return false,
        }
        true
    }

    /// The unmodified keys of `MainWindow.EditorHotkey`. Returns whether the key was handled.
    fn editor_hotkey(&mut self, key: &str) -> bool {
        match key {
            "delete" => {
                tracks_edit::delete_selected_parts(&mut self.doc, &mut self.vm);
                self.after_edit();
                return true;
            }
            "space" => self.transport.play_or_pause(&mut self.doc),
            "home" => self.transport.move_play_pos(&mut self.doc, 0),
            "end" => {
                if let Some(end_tick) = self.doc.project().parts.iter().map(UPart::end).max() {
                    self.transport.move_play_pos(&mut self.doc, end_tick);
                }
            }
            _ => return false,
        }
        self.sync_playback();
        true
    }

    fn tracks_scene(&self, layout: &MainLayout, window: &Window) -> DrawList {
        let area = layout.tracks_area();
        let selection_box = match self.drag {
            Some(Drag::Selection { selection_box, .. }) => selection_box,
            _ => None,
        };
        let family = self.family;
        let bar_number_width = |text: &str| menus::measure_text(window, text, font_size::TICK, family);
        let phrase_blocks = self.transport.phrase_blocks();
        // `PartControl` reads `Preferences.Default` on each render, so a change applies at once.
        let render_status_in_track_bar = preferences::get().render_status_in_track_bar;
        paint::tracks_scene(&SceneInput {
            doc: &self.doc,
            vm: &self.vm,
            theme: &self.theme,
            render_status_in_track_bar,
            phrase_blocks: &phrase_blocks,
            playback: &self.playback,
            area: TracksArea { width: area.w, height: area.h },
            selection_box,
            bar_number_width: &bar_number_width,
        })
    }

    /// The chrome, then the avatar images that go over it, then the track badges over those.
    fn chrome_scene(&self, layout: &MainLayout, window: &Window) -> (DrawList, Vec<(Rect, Arc<RenderImage>)>, DrawList) {
        let family = self.family;
        let measure = |text: &str, size: f32| menus::measure_text(window, text, size, family);
        let mut list = DrawList::default();

        let mut bars = Layer::default();
        chrome::playback_panel(
            &mut bars,
            &chrome::PlaybackInput {
                doc: &self.doc,
                playback: &self.playback,
                theme: &self.theme,
                hover: self.hover,
                pressed: self.pressed,
                measure: &measure,
            },
        );
        let scroll_hover = |hit: Option<Hit>, horizontal: bool| match hit {
            Some(Hit::HScroll(part)) if horizontal => Some(part),
            Some(Hit::VScroll(part)) if !horizontal => Some(part),
            _ => None,
        };
        let h = ScrollGeometry::new(layout.h_scroll(), true, self.h_range());
        chrome::themed_scroll_bar(&mut bars, &h, scroll_hover(self.hover, true), &self.theme);
        let v = ScrollGeometry::new(layout.v_scroll(), false, self.v_range());
        chrome::themed_scroll_bar(&mut bars, &v, scroll_hover(self.hover, false), &self.theme);
        chrome::view_scaler(&mut bars, layout.view_scaler(), &self.vm, &self.theme);
        list.layers.push(bars);

        let headers = layout.headers();
        let use_track_color = preferences::get().use_track_color;
        let mut header_layer = Layer::clipped(headers);
        if self.vm.play_pos_waiting_rendering {
            let text = self.strings.get("progress.waitingrendering");
            let text_width = measure(text, 15.0);
            playback::paint_waiting_rendering(&mut list, layout.tracks_area(), text, text_width, &self.theme);
        }
        playback::paint_status_bar(&mut list, layout.width, layout.height, &self.transport.status(), &self.theme);

        let header_input = chrome::HeaderInput {
            project: self.doc.project(),
            vm: &self.vm,
            theme: &self.theme,
            strings: &self.strings,
            headers,
            hover: self.hover,
            pressed: self.pressed,
            measure: &measure,
            use_track_color,
        };
        chrome::track_headers(&mut header_layer, &header_input);
        list.layers.push(header_layer);

        let tracks = &self.doc.project().tracks;
        let avatars = chrome::avatar_rects(&header_input)
            .into_iter()
            .filter_map(|(track_no, rect)| {
                let singer = tracks.get(track_no)?.singer_ref.as_ref()?;
                Some((rect, self.avatars.get(singer)?))
            })
            .collect();
        let mut badges = Layer::clipped(headers);
        chrome::track_badges(&mut badges, &header_input);
        (list, avatars, DrawList { layers: vec![badges] })
    }

    fn render_menu_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.main_menu_items();
        let bounds = menus::menu_bar_item_bounds(window, &items, self.family);
        let theme = self.theme;
        let mut bar = div().absolute().top_0().left_0().h(px(MENU_HEIGHT)).flex().flex_row();
        for (index, (item, (_, width))) in items.iter().zip(bounds).enumerate() {
            let open = self.menu_bar_open == Some(index);
            let color = if item.enabled { theme.foreground } else { theme.foreground_disabled };
            let mut cell = div()
                .id(("menu-bar", index))
                .w(px(width))
                .h(px(MENU_HEIGHT))
                .flex()
                .items_center()
                .justify_center()
                .text_color(color)
                .child(item.header.clone())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if this.menu_bar_open == Some(index) {
                            this.close_menus();
                        } else {
                            if this.menu_bar_open.is_none() {
                                this.refresh_cache_size(cx);
                            }
                            this.open_menu_bar_item(index, window);
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, window, cx| {
                    if this.menu_bar_open.is_some_and(|open| open != index) {
                        this.open_menu_bar_item(index, window);
                        cx.notify();
                    }
                }));
            if open {
                cell = cell.bg(theme.background_pointer_over);
            } else if item.enabled {
                cell = cell.hover(move |style| style.bg(theme.background_pointer_over));
            }
            bar = bar.child(cell);
        }
        bar
    }

    fn render_popups(&self, window: &Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let style = PopupStyle { theme: self.theme, family: self.family };
        self.popups
            .iter()
            .enumerate()
            .map(|(level, popup)| {
                let layout = menus::popup_layout(window, &popup.entries, self.family, popup.kind);
                let element = menus::render_popup(
                    &popup.entries,
                    &layout,
                    &style,
                    popup.highlighted,
                    move |this: &mut Self, index, window, cx| this.on_popup_hover(level, index, window, cx),
                    move |this: &mut Self, index, window, cx| this.on_popup_click(level, index, window, cx),
                    cx,
                );
                deferred(anchored().position(point(px(popup.x), px(popup.y))).child(element))
                    .with_priority(level + 1)
                    .into_any_element()
            })
            .collect()
    }
}

/// `HandleBpmScroll`: one BPM a notch, twice that with Shift, a tenth with Ctrl or else a
/// hundredth with Alt, rounded to two decimals. The multipliers are `float`, as in C#.
fn handle_bpm_scroll(bpm: f64, delta_y: f64, modifiers: gpui::Modifiers) -> f64 {
    let mut multiplier = 1f32;
    if modifiers.shift {
        multiplier *= 2.0;
    }
    if modifiers.control {
        multiplier *= 0.1;
    } else if modifiers.alt {
        multiplier *= 0.01;
    }
    let step = f64::from(multiplier) * delta_y.signum();
    let bpm = if delta_y == 0.0 { bpm } else { bpm + step };
    (bpm * 100.0).round_ties_even() / 100.0
}

fn entry_offset(entries: &[MenuEntry], index: usize) -> f32 {
    entries[..index]
        .iter()
        .map(|entry| match entry {
            MenuEntry::Item(_) => ITEM_HEIGHT,
            MenuEntry::Separator => 1.0,
        })
        .sum()
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = Self::layout(window);
        let parts = layout.parts();
        self.vm.set_bounds(&self.doc, Size { width: parts.w as f64, height: parts.h as f64 });
        if self.step_glides() {
            window.request_animation_frame();
        }
        self.playback = self.transport.view_state();
        let title = window_title(&self.doc);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }

        let tracks_origin = point(px(layout.tracks_area().x), px(layout.tracks_area().y));
        let tracks = self.tracks_scene(&layout, window);
        let (chrome_list, avatars, badges) = self.chrome_scene(&layout, window);
        let headers = layout.headers();
        let avatar_column = div()
            .absolute()
            .left(px(headers.x))
            .top(px(headers.y))
            .w(px(headers.w))
            .h(px(headers.h))
            .overflow_hidden()
            .children(avatars.into_iter().map(|(rect, image)| {
                gpui::img(ImageSource::Render(image))
                    .absolute()
                    .left(px(rect.x - headers.x))
                    .top(px(rect.y - headers.y))
                    .w(px(rect.w))
                    .h(px(rect.h))
            }));
        let family = self.family;
        let theme = self.theme;
        let menu_bar = self.render_menu_bar(window, cx);
        let popups = self.render_popups(window, cx);

        div()
            .id("main-window")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(family)
            .text_size(px(font_size::UI))
            .line_height(px(line_height(font_size::UI)))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, cx| {
                        paint::paint(tracks, tracks_origin, family, window, cx);
                        paint::paint(chrome_list, point(px(0.0), px(0.0)), family, window, cx);
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(avatar_column)
            .child(
                canvas(|_, _, _| {}, move |_, _, window, cx| paint::paint(badges, point(px(0.0), px(0.0)), family, window, cx))
                    .absolute()
                    .size_full(),
            )
            .child(menu_bar)
            .children(popups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_notch_changes_the_bpm_by_one() {
        assert_eq!(handle_bpm_scroll(120.0, 1.0, gpui::Modifiers::default()), 121.0);
        assert_eq!(handle_bpm_scroll(120.0, -1.0, gpui::Modifiers::default()), 119.0);
    }

    #[test]
    fn modifiers_scale_the_bpm_step() {
        let shift = gpui::Modifiers { shift: true, ..Default::default() };
        let control = gpui::Modifiers { control: true, ..Default::default() };
        let alt = gpui::Modifiers { alt: true, ..Default::default() };

        assert_eq!(handle_bpm_scroll(120.0, 1.0, shift), 122.0);
        assert_eq!(handle_bpm_scroll(120.0, 1.0, control), 120.1);
        assert_eq!(handle_bpm_scroll(120.0, -1.0, alt), 119.99);
    }

    #[test]
    fn the_fader_value_follows_the_thumb_center() {
        let rect = Rect::new(100.0, 0.0, 116.0, 18.0);

        assert_eq!(Fader::Volume.value_at(rect, 108.0), -24.0);
        assert_eq!(Fader::Volume.value_at(rect, 158.0), -6.0);
        assert_eq!(Fader::Pan.value_at(rect, 300.0), 100.0);
    }

    #[test]
    fn the_thumb_center_is_where_its_value_would_be_read() {
        let rect = Rect::new(100.0, 0.0, 116.0, 18.0);

        assert_eq!(Fader::Volume.thumb_center(rect, -24.0), 108.0);
        assert_eq!(Fader::Volume.thumb_center(rect, -6.0), 158.0);
        assert_eq!(Fader::Pan.thumb_center(rect, 0.0), 158.0);
    }
}

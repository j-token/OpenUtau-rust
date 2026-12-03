//! The main page of MainWindow.axaml: menu bar, playback panel, tracks view and the
//! pointer and wheel handlers of MainWindow.axaml.cs.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use futures::StreamExt;
use gpui::{
    anchored, canvas, deferred, div, point, prelude::*, px, size, AnyWindowHandle, App, Bounds, Context, CursorStyle, ElementInputHandler,
    EntityInputHandler, FocusHandle, Subscription, ImageSource, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, RenderImage, ScrollDelta, ScrollWheelEvent, Task, UTF16Selection, Window, WindowBounds,
    WindowHandle, WindowOptions,
};
use openutau_core::ustx::{PartId, SingerRef, UPart, UProject};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;
use openutau_doc::commands::{
    BpmCommand, RenamePartCommand, SetTrackNoCommand, TempoChangeCommand, TimeSigChangeCommand, TrackTextCommand,
};
use openutau_daw::manager::{DawManager, DawManagerOptions, DocJob, DocumentThread};
use openutau_doc::{DocManager, Notification, UCommand};

use crate::document::{self, has_range_selection, TrackMixCommand};
use crate::file_dialog;
use crate::part_pitch;
use crate::i18n::Strings;
use crate::playback::{self, Playback, PlayPosChange};
use crate::smooth::{is_wheel_step, ValueGlide, ZoomGlide};
use crate::tracks_edit;
use crate::window_layout::{self, WindowLayout};
use crate::state::{
    clamp, view_constants as vc, window_title, PlaybackState, Point, Size, TracksViewModel,
};
use crate::theme::{font_size, line_height, ui_font_family, Theme, UiFont};
use crate::views::chrome::{
    self, playback_layout, HeaderGeometry, HeaderPart, Hit, MainLayout, ScrollGeometry, ScrollPart, ScrollRange,
};
use crate::views::menus::{
    self, MainMenuState, MenuCommand, MenuEntry, PopupKind, PopupStyle, SingerTileAction, TrackAction,
    MENU_HEIGHT,
};
use crate::views::dialogs::message_box::{self, MessageBoxButtons, MessageBoxResult};
use crate::views::dialogs::remap_time_axis;
use crate::views::dialogs::text_box::{TextBox, TextBoxKey};
use crate::views::dialogs::type_in::{self, TypeInOptions};
use crate::views::dialogs::widgets::Look;
use crate::views::avatars::AvatarCache;
use crate::views::singer_flyout::{self, FlyoutEvent, FlyoutStyle, FooterButton, SingerFlyout};
use crate::views::paint::{self, DrawList, Layer, Rect, SceneInput, TracksArea};
use crate::views::piano_roll::PianoRoll;

mod welcome;
use welcome::WelcomePage;

/// Windows reports a wheel notch as this many lines; Avalonia reports it as 1.
const LINES_PER_NOTCH: f32 = 3.0;
const PIXELS_PER_NOTCH: f32 = 120.0;
const AUTOSAVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// `DocManager.MainScheduler` for the DAW bridge: its jobs run on this window's thread, which
/// owns the document.
struct UiDocumentThread(futures::channel::mpsc::UnboundedSender<DocJob>);

impl DocumentThread for UiDocumentThread {
    fn post(&self, job: DocJob) {
        let _ = self.0.unbounded_send(job);
    }
}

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
    /// A volume or pan `Slider` of a track header, set from the pointer while it moves.
    Fader { track_no: usize, fader: Fader },
    /// `PartMoveEditState`; points are local to the parts canvas.
    PartMove { part_id: PartId, start: Point, x_offset: f64 },
    /// `PartResizeEditState` of `parts`, by the edge of `part_id`.
    PartResize { part_id: PartId, parts: Vec<PartId>, from_start: bool },
    /// `PartFadeInState` and `PartFadeOutState`.
    PartFade { part_id: PartId, fade_out: bool },
    /// `PianoRollViewportDragState`: scrolls the piano roll by the pointer's travel.
    PianoRollViewport { start_x: f32, start_tick_offset: f64 },
    /// The move handle of a track header. The `TrackMover` line shows from the first move;
    /// `pointer_y` is local to the header column.
    TrackMove { track_no: usize, pointer_y: Option<f32> },
}

/// The view of the piano roll, as `PianoRollViewportChangedEvent` tells the tracks view.
#[derive(Clone, Copy, PartialEq)]
struct PianoRollView {
    part_id: PartId,
    /// Part-local ticks.
    tick_offset: f64,
    viewport_ticks: f64,
}

/// The `VolumeTextBox` or `PanTextBox` of a track header while it is shown.
struct FaderEdit {
    track_no: usize,
    fader: Fader,
    text: TextBox,
}

/// Where a pointer is on a part, in the order `PartsCanvasPointerPressed` tests them.
#[derive(Clone, Copy, PartialEq)]
enum PartSpot {
    FadeIn,
    FadeOut,
    Skip,
    Trim,
    Body,
}

/// `ViewConstants.cursorSizeAll`: GPUI has no move cursor on Windows.
const CURSOR_SIZE_ALL: CursorStyle = CursorStyle::Arrow;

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

    /// The value the slider's `MoveToPoint` takes from the pointer at `x`, wherever the press
    /// landed, on the thumb or beside it.
    fn value_at(self, rect: Rect, x: f32) -> f64 {
        let travel = rect.w - FADER_POINTER_THUMB_LENGTH;
        let fraction = ((x - rect.x - FADER_POINTER_THUMB_LENGTH / 2.0) / travel).clamp(0.0, 1.0) as f64;
        let (min, max) = self.range();
        min + fraction * (max - min)
    }
}

/// The thumb length `MoveToPoint` maps the pointer with, measured on the original: dragging a
/// volume fader by 4 px moves it by 2.8 dB, so the pointer travels 4 px less than the 16 px wide
/// thumb is drawn across.
const FADER_POINTER_THUMB_LENGTH: f32 = 20.0;

/// The phonemizer and renderer menus, `Placement="BottomEdgeAlignedLeft" HorizontalOffset="-3"`.
const BUTTON_MENU_OFFSET_X: f32 = -3.0;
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
    /// `RefreshTemplates`: the `.ustx` files of the templates folder when the menu opened.
    templates: Vec<PathBuf>,
    /// The `Carousel`'s first page while it shows; `None` once a project opens (`Page = 1`).
    welcome: Option<WelcomePage>,
    avatars: AvatarCache,
    singer_flyout: Option<SingerFlyout>,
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
    piano_roll_view: Option<PianoRollView>,
    piano_roll_view_hovered: bool,
    _piano_roll_observer: Option<Subscription>,
    fader_edit: Option<FaderEdit>,
    /// The cursor `PartsCanvasPointerMoved` sets while nothing is dragged.
    hover_cursor: Option<CursorStyle>,
    /// The theme the window captions were last given, to follow a theme change.
    dark_title_bars: Option<bool>,
    /// `DawManager.Inst`, created when the DAW integration dialog first opens.
    daw: Option<Arc<DawManager>>,
    daw_document_jobs: futures::channel::mpsc::UnboundedSender<DocJob>,
    _daw_document_jobs: Task<()>,
    _phonemizer_results: Task<()>,
    _playback_timer: Task<()>,
    _autosave_timer: Task<()>,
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
        // `InitProject` offers the recovery before opening the project given on the command line.
        let project = project.filter(|_| welcome::pending_recovery().is_none());
        let welcome = project.is_none().then(WelcomePage::load);
        match project {
            Some(project) => {
                doc.load_project(project);
                doc.notify(Notification::VoiceColorRemapping { track_no: -1, validate: true });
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
        let (daw_document_jobs, mut jobs) = futures::channel::mpsc::unbounded::<DocJob>();
        let daw_jobs_runner = cx.spawn(async move |this, cx| {
            while let Some(job) = jobs.next().await {
                let ran = this.update(cx, |this, cx| {
                    job(&mut this.doc);
                    this.doc.pump();
                    this.sync_playback();
                    cx.notify();
                });
                if ran.is_err() {
                    break;
                }
            }
        });
        let playback_timer = cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(playback::UPDATE_INTERVAL).await;
            let updated = this.update_in(cx, |this, window, cx| {
                let repaint = this.transport.tick(&mut this.doc);
                let audio_loaded = crate::wave::apply_loaded_audio(this.doc.project_mut());
                if this.sync_playback() || repaint || audio_loaded {
                    cx.notify();
                }
                this.show_error_dialogs(window, cx);
                this.handle_voice_color_remappings(window, cx);
            });
            if updated.is_err() {
                break;
            }
        });
        let autosave_timer = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(AUTOSAVE_INTERVAL).await;
            let updated = this.update(cx, |this, cx| {
                let result = this.doc.auto_save();
                if !result.is_empty() {
                    let info = this.strings.get(&result).to_string();
                    this.doc.notify(Notification::ProgressBar { progress: 0.0, info });
                    cx.notify();
                }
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
            templates: Vec::new(),
            welcome,
            avatars: AvatarCache::default(),
            singer_flyout: None,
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
            piano_roll_view: None,
            piano_roll_view_hovered: false,
            _piano_roll_observer: None,
            fader_edit: None,
            hover_cursor: None,
            dark_title_bars: None,
            daw: None,
            daw_document_jobs,
            _daw_document_jobs: daw_jobs_runner,
            _phonemizer_results: phonemizer_results,
            _playback_timer: playback_timer,
            _autosave_timer: autosave_timer,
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
                Ok(handle) => main.update(cx, |this, cx| this.watch_piano_roll(handle, cx)),
                Err(e) => log::error!("Failed to open the piano roll: {e:#}"),
            }
        });
    }

    /// Follows the piano roll's view for its indicator over the parts, as the original does
    /// through `PianoRollViewportChangedEvent`.
    fn watch_piano_roll(&mut self, handle: WindowHandle<PianoRoll>, cx: &mut Context<Self>) {
        self.piano_roll = Some(handle);
        self.dark_title_bars = None;
        cx.notify();
        let Ok(entity) = handle.entity(cx) else {
            return;
        };
        self._piano_roll_observer = Some(cx.observe(&entity, |this, entity, cx| {
            let piano_roll = entity.read(cx);
            let viewport_ticks = piano_roll.vm.viewport_ticks();
            let view = (viewport_ticks > 0.0).then_some(PianoRollView {
                part_id: piano_roll.vm.part_id,
                tick_offset: piano_roll.vm.tick_offset,
                viewport_ticks,
            });
            if view != this.piano_roll_view {
                this.piano_roll_view = view;
                cx.notify();
            }
        }));
    }

    /// Gives the main window's and the piano roll's captions the app theme's light or dark.
    fn sync_title_bars(&mut self, window: &Window, cx: &mut Context<Self>) {
        let dark = self.theme.is_dark_mode;
        if self.dark_title_bars == Some(dark) {
            return;
        }
        self.dark_title_bars = Some(dark);
        if let Some(main) = window_layout::native_window(window) {
            window_layout::set_dark_title_bar(main, dark);
        }
        if let Some(handle) = self.piano_roll {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| {
                    if let Some(piano_roll) = window_layout::native_window(window) {
                        window_layout::set_dark_title_bar(piano_roll, dark);
                    }
                });
            });
        }
    }

    /// `PartsCanvas.PianoRollViewportRect`, local to the parts canvas: the piano roll's view
    /// on the row of its part, which can reach past the part.
    fn piano_roll_viewport_rect(&self) -> Option<Rect> {
        const INSET: f64 = 1.0;
        let view = self.piano_roll_view?;
        let part = self.doc.project().part(view.part_id).and_then(UPart::as_voice)?;
        let vm = &self.vm;
        let left = (part.position as f64 + view.tick_offset - vm.tick_offset) * vm.tick_width;
        let width = view.viewport_ticks * vm.tick_width;
        let top = (part.track_no as f64 - vm.track_offset) * vm.track_height;
        if width <= 1.0 {
            return None;
        }
        let height = (vm.track_height - 2.0 * INSET).max(0.0);
        Some(Rect::new(left as f32, (top + INSET) as f32, width as f32, height as f32))
    }

    /// `HitPianoRollViewportHandle`, with the point local to the parts canvas.
    fn hits_piano_roll_grip(&self, x: f32, y: f32) -> bool {
        let Some(grip) = self.piano_roll_viewport_rect().and_then(piano_roll_grip) else {
            return false;
        };
        let inflated = Rect::new(grip.x - 6.0, grip.y - 8.0, grip.w + 12.0, grip.h + 16.0);
        self.piano_roll.is_some() && inflated.contains(x, y)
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
            project_page: self.welcome.is_none(),
            recent_files: preferences::get().recent_files.clone(),
            templates: self.templates.iter().map(|path| template_name(path)).collect(),
            cache_size: self.cache_size.clone(),
        };
        menus::main_menu(&self.strings, &state)
    }

    fn refresh_templates(&mut self) {
        let folder = PathManager::inst().templates_path();
        if let Err(e) = std::fs::create_dir_all(&folder) {
            log::error!("Failed to create {}: {e}", folder.display());
        }
        let entries = std::fs::read_dir(&folder).into_iter().flatten().flatten();
        self.templates = entries
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ustx")))
            .collect();
        self.templates.sort();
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

    /// `ShowSingerFlyout`, below the singer button.
    fn open_singer_flyout(&mut self, layout: &MainLayout, track_no: usize) {
        let Some(button) = self.header_geometry(layout, track_no).singer else {
            return;
        };
        let current = self.doc.project().tracks.get(track_no).and_then(|t| t.singer_ref.clone());
        let placeholder = self.strings.get("tracks.searchsinger");
        self.close_menus();
        self.singer_flyout = Some(SingerFlyout::new(track_no, current, button.x, button.y, button.y + button.h, placeholder));
    }

    fn on_flyout_event(&mut self, event: FlyoutEvent, window: &mut Window, cx: &mut Context<Self>) {
        let look = self.look();
        let Some(flyout) = self.singer_flyout.as_mut() else {
            return;
        };
        let tile_singer = |flyout: &SingerFlyout, index: usize| flyout.visible_tiles().0.get(index).map(|t| t.singer.clone());
        if !self.popups.is_empty() && !matches!(event, FlyoutEvent::TileHover(..) | FlyoutEvent::Grabber(_)) {
            self.close_menus();
            cx.notify();
            return;
        }
        match event {
            FlyoutEvent::TilePressed(index) => flyout.pressed_tile = Some(index),
            FlyoutEvent::TileReleased(index) => {
                let pressed = flyout.pressed_tile.take();
                if pressed == Some(index) {
                    if let Some(singer) = tile_singer(flyout, index) {
                        self.select_singer(Some(singer));
                    }
                }
            }
            FlyoutEvent::TileContext(index, x, y) => {
                if let Some(singer) = tile_singer(flyout, index).filter(|s| s.found()) {
                    let is_recent = preferences::get().recent_singers.contains(&singer.id());
                    let entries = menus::singer_tile_menu(&self.strings, index, is_recent);
                    self.popups = vec![Popup { kind: PopupKind::Context, entries, x, y, highlighted: None }];
                }
            }
            FlyoutEvent::TileHover(index, hovered) => {
                if hovered {
                    flyout.hovered_tile = Some(index);
                } else if flyout.hovered_tile == Some(index) {
                    flyout.hovered_tile = None;
                }
            }
            FlyoutEvent::Star(index) => {
                if let Some(singer) = tile_singer(flyout, index) {
                    let favourite = preferences::get().favorite_singers.contains(&singer.id());
                    tracks_edit::set_favourite(&singer.id(), !favourite);
                }
            }
            FlyoutEvent::Chip(singer_type) => flyout.toggle_type_filter(singer_type),
            FlyoutEvent::Footer(button) => self.on_flyout_footer(button, window, cx),
            FlyoutEvent::Grabber(depth) => flyout.set_grabber(depth),
            FlyoutEvent::Wheel(delta) => {
                let layout = flyout.layout(window, self.family, &self.strings);
                let count = flyout.visible_tiles().0.len();
                let target = flyout.scroll_x + delta;
                flyout.scroll_to(target, &layout, count);
            }
            FlyoutEvent::SearchClick(x) => flyout.search.click(x, window, &look),
        }
        cx.notify();
    }

    fn on_flyout_footer(&mut self, button: FooterButton, window: &mut Window, cx: &mut Context<Self>) {
        match button {
            FooterButton::Install => {
                self.singer_flyout = None;
                self.install_singer(window, cx);
            }
            FooterButton::OpenSingers | FooterButton::OpenAdditionalSingers => {
                self.singer_flyout = None;
                let path = if button == FooterButton::OpenSingers {
                    PathManager::inst().singers_path()
                } else {
                    PathBuf::from(preferences::get().additional_singer_path.clone())
                };
                if let Err(e) = singer_flyout::open_folder(&path) {
                    log::error!("Failed to open {}: {e}", path.display());
                }
            }
            FooterButton::Clear => self.select_singer(None),
            FooterButton::Refresh => {
                openutau_classic::singer_manager::SingerManager::inst().search_all_singers();
                self.doc.notify(Notification::SingersRefreshed { singer: None });
                if let Some(flyout) = self.singer_flyout.as_mut() {
                    flyout.rebuild();
                }
            }
        }
    }

    /// `SelectSingerCommand` from the flyout, which closes first.
    fn select_singer(&mut self, singer: Option<openutau_core::ustx::SingerRef>) {
        let Some(flyout) = self.singer_flyout.take() else {
            return;
        };
        if tracks_edit::select_singer(&mut self.doc, flyout.track_no, singer) {
            self.after_edit();
        }
    }

    /// `SingerFlyoutViewModel.EditSearchTerms`: closes the flyout and asks for the tile's terms.
    fn edit_flyout_search_terms(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(singer) = self.singer_flyout.as_ref().and_then(|flyout| flyout.visible_tiles().0.get(index).map(|t| t.singer.clone())) else {
            return;
        };
        self.singer_flyout = None;
        cx.notify();
        let main_window = cx.entity().downgrade();
        crate::views::dialogs::singers::show_search_terms_dialog(window, cx, self.look(), singer.clone(), move |_, cx| {
            let _ = main_window.update(cx, |this, cx| {
                this.doc.notify(openutau_doc::Notification::SingersRefreshed { singer: Some(singer) });
                cx.notify();
            });
        });
    }

    fn run_singer_tile_action(&mut self, action: SingerTileAction, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(singer) = self.singer_flyout.as_ref().and_then(|flyout| flyout.visible_tiles().0.get(index).map(|t| t.singer.clone())) else {
            return;
        };
        match action {
            SingerTileAction::OpenLocation => {
                self.singer_flyout = None;
                if let Err(e) = singer_flyout::open_folder(Path::new(&singer.location())) {
                    log::error!("Failed to open {}: {e}", singer.location());
                }
            }
            SingerTileAction::EditSearchTerms => self.edit_flyout_search_terms(index, window, cx),
            SingerTileAction::RemoveFromRecent => {
                preferences::get_mut().recent_singers.retain(|id| *id != singer.id());
                preferences::save();
                if let Some(flyout) = self.singer_flyout.as_mut() {
                    flyout.rebuild();
                }
            }
        }
    }

    /// The search box's keys while the flyout is open: Enter picks the first match and Escape
    /// clears the search, then closes the flyout. Returns whether the flyout took the key.
    fn flyout_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(flyout) = self.singer_flyout.as_mut() else {
            return false;
        };
        match event.keystroke.key.as_str() {
            "enter" => {
                let first = flyout.visible_tiles().0.first().map(|t| t.singer.clone());
                if let Some(singer) = first {
                    self.select_singer(Some(singer));
                }
            }
            "escape" if !flyout.search.text.is_empty() => {
                flyout.search.text.clear();
                flyout.search.select_all();
                flyout.scroll_x = 0.0;
            }
            "escape" => self.singer_flyout = None,
            _ => {
                if flyout.search.key(event, cx) == TextBoxKey::Edited {
                    flyout.scroll_x = 0.0;
                }
            }
        }
        true
    }

    fn render_singer_flyout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let look = self.look();
        let flyout = self.singer_flyout.as_mut()?;
        let layout = flyout.layout(window, self.family, &self.strings);
        let count = flyout.visible_tiles().0.len();
        if flyout.step_hover_scroll(&layout, count) {
            window.request_animation_frame();
        }
        let flyout = self.singer_flyout.as_ref()?;
        let style = FlyoutStyle { theme: self.theme, look: &look, family: self.family, strings: &self.strings };
        let avatars = &self.avatars;
        let element = singer_flyout::render(
            flyout,
            &layout,
            &style,
            |singer| avatars.get(singer),
            window,
            |this: &mut Self, event, window, cx| this.on_flyout_event(event, window, cx),
            cx,
        );
        let entity = cx.entity();
        let focus = self.focus.clone();
        let input = canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
            .absolute()
            .size_full();
        Some(deferred(anchored().position(layout.bounds.origin).child(div().child(element).child(input))).into_any_element())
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
                let (offset_x, offset_y) = popup.kind.submenu_offset();
                let child = Popup {
                    kind: popup.kind,
                    entries: item.children.clone(),
                    x: popup.x + layout.width + offset_x,
                    y: item_y + offset_y,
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
            MenuCommand::New => {
                let window_handle = window.window_handle();
                self.continue_unless_cancelled(
                    window,
                    cx,
                    Box::new(move |this, cx| {
                        this.new_project(window_handle, cx);
                        cx.notify();
                    }),
                );
            }
            MenuCommand::Open => {
                let window_handle = window.window_handle();
                self.continue_unless_cancelled(window, cx, Box::new(move |this, cx| this.open(window_handle, cx)))
            }
            MenuCommand::OpenTemplate(index) => {
                let Some(file) = self.templates.get(index).cloned() else {
                    return;
                };
                let window_handle = window.window_handle();
                self.continue_unless_cancelled(
                    window,
                    cx,
                    Box::new(move |this, cx| {
                        this.open_template(&file, window_handle, cx);
                        cx.notify();
                    }),
                );
            }
            MenuCommand::OpenRecent(index) => {
                let Some(file) = preferences::get().recent_files.get(index).cloned() else {
                    return;
                };
                let window_handle = window.window_handle();
                self.continue_unless_cancelled(
                    window,
                    cx,
                    Box::new(move |this, cx| {
                        this.open_recent(Path::new(&file), window_handle, cx);
                        cx.notify();
                    }),
                );
            }
            MenuCommand::OpenProjectLocation => self.open_project_location(window, cx),
            MenuCommand::Save if document::project_saved(&self.doc) => self.save(None),
            MenuCommand::Save | MenuCommand::SaveAs => self.save_as(cx, None),
            MenuCommand::ImportTracks => self.import_tracks_from_picker(window, cx),
            MenuCommand::ImportAudio => self.import_audio_from_picker(window, cx),
            MenuCommand::ExportUst => self.export_ust_beside_project(window, cx),
            MenuCommand::ExportUstTo => self.export_ust_to(window, cx),
            MenuCommand::ExportMidi => self.export_midi(window, cx),
            MenuCommand::ExportDs => self.export_ds(window, cx),
            MenuCommand::Undo => {
                self.doc.undo();
                self.after_edit();
            }
            MenuCommand::Redo => {
                self.doc.redo();
                self.after_edit();
            }
            MenuCommand::FullScreen => window.toggle_fullscreen(),
            MenuCommand::Layout(layout) => self.apply_window_layout(layout, window, cx),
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
            MenuCommand::Wiki => cx.open_url("https://github.com/stakira/OpenUtau/wiki/Getting-Started"),
            MenuCommand::ReportIssue => cx.open_url("https://github.com/stakira/OpenUtau/issues"),
            MenuCommand::LogsLocation => {
                if let Err(e) = singer_flyout::open_folder(&PathManager::inst().logs_path()) {
                    log::error!("Failed to open the logs folder: {e}");
                }
            }
            MenuCommand::CheckUpdate => crate::views::dialogs::updater::open(window, cx, self.look()),
            MenuCommand::PhoneticAssistant => crate::views::dialogs::phonetic_assistant::open(window, cx, self.look()),
            MenuCommand::InstallWavtoolResampler => self.install_wavtool_resampler(window, cx),
            MenuCommand::Preferences => self.open_preferences(window, cx),
            MenuCommand::Singers => self.open_singers(window, cx),
            MenuCommand::Packages => self.open_packages(window, cx),
            MenuCommand::DawIntegration => self.open_daw_integration(window, cx),
            MenuCommand::DeveloperWindow => {
                let notify = Self::deferred_notify(cx);
                crate::views::dialogs::developer_window::open(cx, self.look(), notify);
            }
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
            MenuCommand::PartGotoFile(part_id) => {
                let Some(file) = self.doc.project().part(part_id).and_then(UPart::as_wave).map(|w| w.file_path.clone()) else {
                    return;
                };
                if let Err(e) = goto_file(Path::new(&file)) {
                    log::error!("Failed to show {file}: {e}");
                }
            }
            MenuCommand::PartReplaceAudio(part_id) => self.replace_audio(part_id, window, cx),
            MenuCommand::PartTranscribe(part_id) => self.transcribe_part(part_id, window, cx),
            MenuCommand::PartMerge(part_id) => match tracks_edit::merge_selected_parts(&mut self.doc, &mut self.vm, part_id) {
                tracks_edit::MergeOutcome::Merged => self.after_edit(),
                tracks_edit::MergeOutcome::SelectionOnSeveralTracks => {
                    let message = self.strings.get("dialogs.merge.multitracks");
                    let caption = self.strings.get("dialogs.merge.caption");
                    message_box::show(window, cx, self.look(), message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
                }
                tracks_edit::MergeOutcome::Nothing => {}
            },
            MenuCommand::PartSplit(part_id) => self.split_part(part_id, window, cx),
            MenuCommand::PartApplyPitch(target, source) => self.apply_pitch_from(target, source, window, cx),
            MenuCommand::Track(track_no, action) => self.run_track_action(track_no, action, window, cx),
            MenuCommand::TimelineAddTimeSig(bar) => self.add_time_signature(bar, window, cx),
            MenuCommand::TrackPhonemizer(track_no, index) => {
                if let Some(factory) = openutau_core::api::all_factories().get(index) {
                    tracks_edit::select_phonemizer(&mut self.doc, track_no, factory);
                    self.after_edit();
                }
            }
            MenuCommand::TrackRenderer(track_no, index) => {
                tracks_edit::select_renderer(&mut self.doc, track_no, index);
                self.after_edit();
            }
            MenuCommand::SingerTile(action, index) => self.run_singer_tile_action(action, index, window, cx),
            other => log::info!("{other:?} is not implemented"),
        }
    }

    /// Tools > Layout: places this window and the piano roll, out of full screen first as
    /// `WindowState = WindowState.Normal` is.
    fn apply_window_layout(&mut self, layout: WindowLayout, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = window_layout::native_window(window) else {
            return;
        };
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        let piano_roll = self.piano_roll.and_then(|handle| {
            handle
                .update(cx, |_, window, _| {
                    if window.is_fullscreen() {
                        window.toggle_fullscreen();
                    }
                    window_layout::native_window(window)
                })
                .ok()
                .flatten()
        });
        // Placed on the next turn of the loop: a resize sent while this window is being
        // updated reaches GPUI with the window borrowed and is dropped, leaving the old layout.
        cx.spawn(async move |_, _| window_layout::apply(layout, main, piano_roll)).detach();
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
            TrackAction::TrackColor => {
                self.select_track_color(track_no, window, cx);
                return;
            }
            TrackAction::VoiceColorRemapping => {
                self.on_voice_color_remapping(track_no as i32, false, window, cx);
                return;
            }
            TrackAction::MixFx => {
                self.open_mix_fx(track_no, window, cx);
                return;
            }
            _ => return,
        }
        self.after_edit();
    }

    /// `TrackHeaderViewModel.SelectTrackColor`.
    fn select_track_color(&mut self, track_no: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(color) = self.doc.project().tracks.get(track_no).map(|t| t.track_color.clone()) else {
            return;
        };
        let current_color = color.clone();
        let main_window = cx.entity().downgrade();
        let on_finish = Box::new(move |name: &'static str, cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                if name != color {
                    let command = TrackTextCommand::change_color(this.doc.project(), track_no, name);
                    this.execute_in_group("command.track.setting", Box::new(command));
                }
                cx.notify();
            });
        });
        crate::views::dialogs::track_color::open(window, cx, self.look(), &current_color, on_finish);
    }

    /// `TrackHeader.OnMixFxClicked`: the rack edits the track's effects in place, and the
    /// playing mix follows them.
    fn open_mix_fx(&mut self, track_no: usize, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::dialogs::mix_fx::{self, MixFxActions};
        let Some(track) = self.doc.project().tracks.get(track_no) else {
            return;
        };
        let (name, fx) = (track.track_name.clone(), track.mix_fx.clone());
        let main_window = cx.entity().downgrade();
        let set = std::rc::Rc::new(move |fx: Option<openutau_core::ustx::UMixFx>, cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                this.transport.set_track_mix_fx(track_no, fx.clone());
                if let Some(track) = this.doc.project_mut().tracks.get_mut(track_no) {
                    track.mix_fx = fx;
                }
                cx.notify();
            });
        });
        mix_fx::open(window, cx, self.look(), track_no, &name, fx, MixFxActions { set });
    }

    /// `TrackHeaderViewModel.VoiceColorRemapping` as `MainWindow` handles it when the user asks.
    fn remap_voice_colors(&mut self, track_no: usize, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::dialogs::voice_color_mapping::{self, ColorMapping};
        let project = self.doc.project();
        let Some(track) = project.tracks.get(track_no).filter(|t| t.singer_found()) else {
            return;
        };
        let Some(options) = track.voice_color_exp.as_ref().map(|exp| exp.option_list().to_vec()) else {
            return;
        };
        let caption = self.strings.get("errors.caption");
        if options.is_empty() {
            let message = self.strings.get("dialogs.voicecolorremapping.error");
            message_box::show(window, cx, self.look(), message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            return;
        }
        if !voice_color_mapping::track_has_notes(project, track_no) {
            let message = self.strings.get("lyrics.nonote");
            message_box::show(window, cx, self.look(), message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            return;
        }
        let main_window = cx.entity().downgrade();
        let on_finish = Box::new(move |mappings: Vec<ColorMapping>, cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                voice_color_mapping::remap_voice_colors(&mut this.doc, track_no, &mappings);
                this.after_edit();
                cx.notify();
            });
        });
        let (old_colors, track_name) = (track.voice_color_names.clone(), track.track_name.clone());
        voice_color_mapping::open(window, cx, self.look(), &old_colors, &options, &track_name, on_finish);
    }

    /// `MainWindow.OnEditTimeSignature`: the first time signature, which `SetTimeSignature`
    /// changes only to a valid one.
    fn edit_time_signature(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.doc.project().time_signatures[0];
        let main_window = cx.entity().downgrade();
        let on_ok = Box::new(move |beat_per_bar: i32, beat_unit: i32, cx: &mut gpui::App| {
            if beat_per_bar <= 1 || ![2, 4, 8, 16].contains(&beat_unit) {
                return;
            }
            let _ = main_window.update(cx, |this, cx| {
                let command = openutau_doc::commands::TimeSignatureCommand::new(this.doc.project(), beat_per_bar, beat_unit);
                this.execute_in_group("command.project.timesignature", Box::new(command));
                cx.notify();
            });
        });
        crate::views::dialogs::time_signature::open(window, cx, self.look(), first.beat_per_bar, first.beat_unit, on_ok);
    }

    /// `MainWindow.AddTimeSigChange`.
    fn add_time_signature(&mut self, bar: i32, window: &mut Window, cx: &mut Context<Self>) {
        let time_sig = self.doc.project().time_axis.time_signature_at_bar(bar);
        let main_window = cx.entity().downgrade();
        let on_ok = Box::new(move |beat_per_bar: i32, beat_unit: i32, cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                let command = TimeSigChangeCommand::add(bar, beat_per_bar, beat_unit);
                this.execute_in_group("command.project.timesignature", Box::new(command));
                cx.notify();
            });
        });
        crate::views::dialogs::time_signature::open(window, cx, self.look(), time_sig.beat_per_bar, time_sig.beat_unit, on_ok);
    }

    /// `NotesViewModel.PasteSelectedParams`, for the piano roll's Paste Parameters item and Alt+V.
    pub fn paste_selected_params(
        &mut self,
        part_id: PartId,
        selected: Vec<openutau_core::ustx::NoteId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::views::dialogs::paste_params::{self, PasteParameter};
        let has_copied_notes = self.doc.notes_clipboard.as_ref().is_some_and(|notes| !notes.is_empty());
        if !has_copied_notes || selected.is_empty() {
            return;
        }
        let main_window = cx.entity().downgrade();
        let on_finish = Box::new(move |params: Vec<PasteParameter>, cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                paste_params::paste_selected_params(&mut this.doc, part_id, &selected, &params);
                this.after_edit();
                cx.notify();
            });
        });
        paste_params::open(window, cx, self.look(), self.doc.project(), on_finish);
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
        self.welcome = None;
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
        let track_color = *crate::theme::track_color_by_name(&color_name);
        let graph_project = crate::views::dialogs::graph_editor::snapshot(project);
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
        let graph_actions = self.graph_actions(cx);
        expressions_dialog::open(window, cx, self.look(), descriptors, track, track_color, actions, (graph_actions, graph_project), feed);
    }

    /// `ExpressionGraphEdits.Apply`, undo, redo and `ExpressionGraphFile.ImportInto` for the graph
    /// editor, each answering with the project after it.
    fn graph_actions(&self, cx: &mut Context<Self>) -> crate::views::dialogs::graph_editor::GraphActions {
        use crate::views::dialogs::graph_editor::{snapshot, GraphActions};
        use openutau_expression_graph::{Draft, ExpressionGraphFile, SetExpressionGraphsCommand};
        let window = cx.entity().downgrade();
        let edit_window = window.clone();
        let edit = std::rc::Rc::new(move |change: Box<dyn FnOnce(&mut Draft)>, cx: &mut gpui::App| {
            edit_window
                .update(cx, |this, cx| {
                    let mut draft = Draft::new(this.doc.project());
                    change(&mut draft);
                    let command = SetExpressionGraphsCommand::new(this.doc.project(), draft.to_state());
                    this.execute_in_group("command.expressiongraph.edit", Box::new(command));
                    cx.notify();
                    snapshot(this.doc.project())
                })
                .ok()
        });
        let undo_window = window.clone();
        let undo = std::rc::Rc::new(move |cx: &mut gpui::App| {
            undo_window
                .update(cx, |this, cx| {
                    this.undo();
                    cx.notify();
                    snapshot(this.doc.project())
                })
                .ok()
        });
        let redo_window = window.clone();
        let redo = std::rc::Rc::new(move |cx: &mut gpui::App| {
            redo_window
                .update(cx, |this, cx| {
                    this.redo();
                    cx.notify();
                    snapshot(this.doc.project())
                })
                .ok()
        });
        let import = std::rc::Rc::new(move |path: &std::path::Path, cx: &mut gpui::App| {
            window
                .update(cx, |this, cx| {
                    let file = ExpressionGraphFile::load(path)?;
                    let result = file.import_into(&mut this.doc);
                    this.after_edit();
                    cx.notify();
                    Ok((result, snapshot(this.doc.project())))
                })
                .ok()
        });
        GraphActions { edit, undo, redo, import }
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

    /// `MainWindow.Transcribe`: the notes of a wave part on a new track, with the pitch when asked.
    fn transcribe_part(&mut self, part_id: PartId, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::dialogs::transcribe::{self, Transcription};
        if self.defer_until_wave_loaded(part_id, window, cx, move |this, window, cx| this.transcribe_part(part_id, window, cx)) {
            return;
        }
        let Some(wave) = self.doc.project().part(part_id).and_then(UPart::as_wave).cloned() else {
            return;
        };
        let entity = cx.entity().downgrade();
        let wave_for_pitch = wave.clone();
        let on_done = Box::new(move |transcription: Transcription, cx: &mut gpui::App| {
            let _ = entity.update(cx, |this, cx| {
                this.add_transcription(&wave_for_pitch, transcription);
                cx.notify();
            });
        });
        let name = wave.name.clone();
        transcribe::transcribe(window, cx, self.look(), self.doc.project(), &wave, &name, on_done);
    }

    /// Runs `retry` once the wave part's samples arrive from the loader, returning whether it
    /// waits. The original reads `UWavePart.Samples` at once and fails while they still load;
    /// waiting gives what the loaded part would.
    fn defer_until_wave_loaded(
        &mut self,
        part_id: PartId,
        window: &mut Window,
        cx: &mut Context<Self>,
        retry: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> bool {
        let audio_loading = move |this: &Self| {
            this.doc.project().part(part_id).and_then(UPart::as_wave).is_some_and(|wave| wave.samples.is_none() && !wave.missing)
        };
        if !audio_loading(self) {
            return false;
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(playback::UPDATE_INTERVAL).await;
                match this.update(cx, |this, _| audio_loading(this)) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(_) => return,
                }
            }
            let _ = this.update_in(cx, |this, window, cx| retry(this, window, cx));
        })
        .detach();
        true
    }

    fn add_transcription(&mut self, wave: &openutau_core::ustx::UWavePart, transcription: crate::views::dialogs::transcribe::Transcription) {
        let mut voice_part = transcription.voice_part;
        let project = self.doc.project();
        let mut track = openutau_core::ustx::UTrack::new_for(&project.tracks);
        track.track_no = project.tracks.len();
        voice_part.track_no = track.track_no;
        let voice_id = voice_part.id;
        let time_axis = &project.time_axis;
        let offset_ms = time_axis.tick_pos_to_ms_pos(wave.position as f64)
            - time_axis.tick_pos_to_ms_pos(voice_part.position as f64)
            - wave.skip_ms(time_axis);
        self.doc.start_undo_group(Some("command.part.transcribe"), false);
        self.doc.execute(Box::new(openutau_doc::commands::AddTrackCommand::new(track)));
        self.doc.execute(Box::new(openutau_doc::commands::AddPartCommand::new(UPart::Voice(voice_part))));
        if let Some(pitch) = transcription.pitch {
            let project = self.doc.project();
            let edit = project.part(voice_id).and_then(UPart::as_voice).and_then(|voice| pitch.apply_to_part(project, voice, offset_ms));
            if let Some(edit) = edit {
                let old = edit.old_xs.zip(edit.old_ys);
                let command = openutau_doc::commands::MergedSetCurveCommand::new(
                    voice_id,
                    openutau_core::ustx::abbr::PITD,
                    old,
                    Some((edit.new_xs, edit.new_ys)),
                    false,
                );
                self.doc.execute(Box::new(command));
            }
        }
        self.doc.end_undo_group();
        self.after_edit();
    }

    /// `OnMenuInstallWavtoolResampler`.
    fn install_wavtool_resampler(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.strings.get("menu.tools.wavtoolresampler.install");
        let pick = crate::file_dialog::open_file(window, title, None, &crate::file_dialog::EXE);
        cx.spawn_in(window, async move |this, cx| {
            let Some(file) = pick.await.filter(|file| file.to_string_lossy().ends_with(".exe")) else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                crate::views::dialogs::exe_setup::open(window, cx, this.look(), file, this.doc.sender())
            });
        })
        .detach();
    }

    fn install_singer_file(&mut self, file: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = file.to_string_lossy().into_owned();
        let installed = if name.ends_with(openutau_vogen::singer::FILE_EXT) {
            openutau_vogen::singer::install(&file).map(|_| self.doc.notify(Notification::SingersChanged))
        } else if name.ends_with(".oudep") {
            crate::views::dialogs::package_manager::install(&file, &self.doc.sender())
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

    /// `OpenSingersWindowAsync`: the loading window shows until the dialog, which reads every
    /// singer as it is built, is ready.
    pub fn open_singers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(loading) = crate::views::loading::open(window, cx, self.look()) else {
            self.open_singers_dialog(window, cx);
            return;
        };
        let owner = window.window_handle();
        let main_window = cx.entity().downgrade();
        // The build blocks this thread, so it waits until the loading window has drawn. Frame
        // callbacks run before that frame is drawn, hence the second one.
        let _ = loading.update(cx, |_, loading_window, _| {
            loading_window.on_next_frame(move |loading_window, _| {
                loading_window.refresh();
                loading_window.on_next_frame(move |_, cx| {
                    cx.defer(move |cx| {
                        crate::views::loading::close(loading, cx);
                        let _ = owner.update(cx, |_, window, cx| {
                            let _ = main_window.update(cx, |this, cx| this.open_singers_dialog(window, cx));
                        });
                    });
                });
            });
        });
    }

    /// The dialog's notifications reach the document as the C# commands do.
    fn open_singers_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let editor = cx.entity().downgrade();
        let saved_project_file = std::rc::Rc::new(move |cx: &gpui::App| {
            editor
                .read_with(cx, |this, _| {
                    let project = this.doc.project();
                    project.saved.then(|| project.file_path.clone())
                })
                .ok()
                .flatten()
        });
        let initial_singer = self.track_singer_for_singers_dialog();
        crate::views::dialogs::singers::open(window, cx, self.look(), initial_singer, notify, play_file, saved_project_file);
    }

    /// The found singer of the first selected part's track, else of the first track.
    fn track_singer_for_singers_dialog(&self) -> Option<SingerRef> {
        let project = self.doc.project();
        let found_singer = |track_no: usize| project.tracks.get(track_no).and_then(|track| track.singer_ref.clone()).filter(|singer| singer.found());
        let selected_track = self.vm.selected_parts.first().and_then(|&id| project.part(id)).map(UPart::track_no);
        selected_track.and_then(found_singer).or_else(|| found_singer(0))
    }

    /// `OnMenuPackages`.
    /// `OnMenuDawIntegration`.
    fn open_daw_integration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let planner = self.transport.planner();
        let jobs = self.daw_document_jobs.clone();
        let manager = self
            .daw
            .get_or_insert_with(|| DawManager::new(Arc::new(UiDocumentThread(jobs)), planner, DawManagerOptions::default()))
            .clone();
        crate::views::dialogs::daw_integration::open(window, cx, self.look(), manager);
    }

    /// Lets a dialog send a notification to the document, once the dialog's update is done.
    fn deferred_notify(cx: &mut Context<Self>) -> crate::views::dialogs::singers::Notify {
        let main_window = cx.entity().downgrade();
        std::rc::Rc::new(move |notification: openutau_doc::Notification, cx: &mut gpui::App| {
            let main_window = main_window.clone();
            cx.defer(move |cx| {
                let _ = main_window.update(cx, |this, cx| {
                    this.doc.notify(notification);
                    cx.notify();
                });
            });
        })
    }

    fn open_packages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let notify = Self::deferred_notify(cx);
        crate::views::dialogs::package_manager::open(window, cx, self.look(), notify);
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
        type_in::open_from_main_menu(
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
        type_in::open_from_main_menu(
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

    /// `WarnToSave`, then `Export/<project name>.<extension>` beside the saved project.
    fn export_path_beside_project(&mut self, extension: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<PathBuf> {
        let file_path = PathBuf::from(&self.doc.project().file_path);
        if file_path.as_os_str().is_empty() {
            let caption = self.strings.get("dialogs.export.caption");
            let message = self.strings.get("dialogs.export.savefirst");
            message_box::show(window, cx, self.look(), message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            return None;
        }
        let name = file_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let directory = file_path.parent().map(Path::to_path_buf).unwrap_or_default();
        Some(directory.join("Export").join(format!("{name}.{extension}")))
    }

    /// `OnMenuExportWav`: per-track files in an Export folder beside the saved project.
    fn export_wav_beside_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.export_path_beside_project("wav", window, cx) {
            self.transport.export_tracks(&self.doc, path, 0, -1);
        }
    }

    /// `OnMenuExportUst`.
    fn export_ust_beside_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.export_path_beside_project("ust", window, cx) {
            self.export_ust_parts(&path);
        }
    }

    /// `OnMenuExportUstTo`.
    fn export_ust_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self.save_file_about_project("menu.file.exportustto", &file_dialog::UST, window);
        cx.spawn(async move |this, cx| {
            let Some(path) = pick.await else {
                return;
            };
            let _ = this.update(cx, |this, _| this.export_ust_parts(&path.with_extension("ust")));
        })
        .detach();
    }

    /// One UST per voice part, each announced on the progress bar.
    fn export_ust_parts(&mut self, path: &Path) {
        let cache_dir = PathManager::inst().cache_path.to_string_lossy().into_owned();
        match openutau_formats::ust::export_parts(self.doc.project(), path, &cache_dir) {
            Ok(written) => {
                for file in written {
                    self.doc.notify(Notification::ProgressBar { progress: 0.0, info: format!("{}.", file.display()) });
                }
            }
            Err(e) => log::error!("Failed to export {}: {e:#}", path.display()),
        }
    }

    /// `OnMenuExportMidi`.
    fn export_midi(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self.save_file_about_project("menu.file.exportmidi", &file_dialog::MIDI, window);
        cx.spawn(async move |this, cx| {
            let Some(path) = pick.await else {
                return;
            };
            let path = if path.extension().is_some() { path } else { path.with_extension("mid") };
            let _ = this.update(cx, |this, _| {
                if let Err(e) = openutau_formats::midi::save(&path, this.doc.project()) {
                    log::error!("Failed to export {}: {e:#}", path.display());
                }
            });
        })
        .detach();
    }

    /// `FilePicker.SaveFileAboutProject`: starts in the last project folder, named after the
    /// project, and remembers the folder chosen.
    fn save_file_about_project(
        &self,
        title_key: &str,
        file_type: &file_dialog::FileType,
        window: &Window,
    ) -> impl std::future::Future<Output = Option<PathBuf>> + 'static {
        let directory = PathBuf::from(&preferences::get().recent_open_project_directory);
        let suggested = Path::new(&self.doc.project().file_path).file_stem().map(|s| s.to_string_lossy().into_owned());
        let pick = file_dialog::save_file(window, self.strings.get(title_key), Some(&directory), suggested.as_deref(), file_type);
        async move {
            let path = pick.await?;
            remember_project_directory(&path);
            Some(path)
        }
    }

    /// `OnMenuImportTracks`.
    fn import_tracks_from_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use file_dialog::{MIDI, MUSICXML, PROJECT_FILES, SVP, UFDATA, UST, USTX, VSQX};
        let types = [&PROJECT_FILES, &USTX, &VSQX, &UST, &MIDI, &UFDATA, &MUSICXML, &SVP];
        let pick = self.open_files_about_project("menu.file.importtracks", &types, window);
        cx.spawn_in(window, async move |this, cx| {
            let files = pick.await;
            if files.is_empty() {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| this.import_project_files(&files, window, cx));
        })
        .detach();
    }

    /// `OnMenuImportAudio`.
    fn import_audio_from_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self.open_files_about_project("menu.file.importaudio", &[&file_dialog::AUDIO_FILES], window);
        cx.spawn_in(window, async move |this, cx| {
            let files = pick.await;
            let _ = this.update_in(cx, |this, window, cx| this.import_audio_files(&files, window, cx));
        })
        .detach();
    }

    fn open_files_about_project(
        &self,
        title_key: &str,
        types: &[&file_dialog::FileType],
        window: &Window,
    ) -> impl std::future::Future<Output = Vec<PathBuf>> + 'static {
        let directory = PathBuf::from(&preferences::get().recent_open_project_directory);
        let pick = file_dialog::open_files(window, self.strings.get(title_key), Some(&directory), types);
        async move {
            let files = pick.await;
            if let Some(first) = files.first() {
                remember_project_directory(first);
            }
            files
        }
    }

    /// The body of `OnMenuImportTracks` after the picker: tempo is imported into a project
    /// without parts, otherwise the user is asked.
    fn import_project_files(&mut self, files: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let loaded = match document::read_projects(files) {
            Ok(loaded) if !loaded.is_empty() => loaded,
            Ok(_) => return,
            Err(e) => {
                log::error!("Failed to import files: {e:#}");
                let message = self.strings.get("errors.failed.importfiles").to_string();
                message_box::show_error(window, cx, self.look(), &e, &message);
                return;
            }
        };
        let new_project = self.doc.project().parts.is_empty();
        if new_project || loaded[0].tempos.is_empty() {
            self.finish_import(loaded, new_project, window, cx);
            return;
        }
        let tempos: Vec<String> =
            loaded[0].tempos.iter().map(|t| format!("position: {}, tempo: {}", t.position, t.bpm)).collect();
        let message = format!("{}\n{}", self.strings.get("dialogs.importtracks.importtempo"), tempos.join("\n"));
        let caption = self.strings.get("dialogs.importtracks.caption");
        let main_window = cx.entity().downgrade();
        let handle = window.window_handle();
        let on_result = Box::new(move |result: MessageBoxResult, cx: &mut gpui::App| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = main_window.update(cx, |this, cx| this.finish_import(loaded, result == MessageBoxResult::Yes, window, cx));
            });
        });
        message_box::show(window, cx, self.look(), &message, caption, MessageBoxButtons::YesNo, None, on_result);
    }

    fn finish_import(&mut self, loaded: Vec<UProject>, import_tempo: bool, window: &mut Window, cx: &mut Context<Self>) {
        document::import_tracks(&mut self.doc, loaded, import_tempo);
        self.on_project_loaded();
        self.validate_tracks_voice_color(window, cx);
        cx.notify();
    }

    fn import_audio_files(&mut self, files: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        for file in files {
            if let Err(e) = document::import_audio(&mut self.doc, file) {
                log::error!("Failed to import audio {}: {e:#}", file.display());
                let message = self.strings.get("errors.failed.importaudio").to_string();
                message_box::show_error(window, cx, self.look(), &e, &message);
            }
        }
        self.after_edit();
        cx.notify();
    }

    /// `ValidateTracksVoiceColor`: for each track, a remapping dialog when its voice colors no
    /// longer match its singer, then the imported vocal modes. The original shows them one
    /// after another; here they open together.
    fn validate_tracks_voice_color(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for track_no in 0..self.doc.project().tracks.len() {
            self.validate_track_voice_color(track_no, window, cx);
            self.remap_imported_vocal_modes(track_no, window, cx);
        }
    }

    /// `MainWindow.OnNext` on a `VoiceColorRemappingNotification`.
    fn on_voice_color_remapping(&mut self, track_no: i32, validate: bool, window: &mut Window, cx: &mut Context<Self>) {
        let track_count = self.doc.project().tracks.len();
        let Some(track_no) = usize::try_from(track_no).ok().filter(|&no| no < track_count) else {
            self.validate_tracks_voice_color(window, cx);
            return;
        };
        if validate {
            self.validate_track_voice_color(track_no, window, cx);
        } else {
            self.remap_voice_colors(track_no, window, cx);
        }
        self.remap_imported_vocal_modes(track_no, window, cx);
    }

    fn handle_voice_color_remappings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (track_no, validate) in self.transport.take_voice_color_remappings() {
            self.on_voice_color_remapping(track_no, validate, window, cx);
        }
    }

    /// `UTrack.ValidateVoiceColor`, asking to remap when the colors changed and the track has notes.
    fn validate_track_voice_color(&mut self, track_no: usize, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::dialogs::voice_color_mapping::{self, ColorMapping};
        let Some(track) = self.doc.project_mut().tracks.get_mut(track_no) else {
            return;
        };
        let (changed, old_colors, new_colors) = track.validate_voice_color();
        let track_name = track.track_name.clone();
        if !changed || !voice_color_mapping::track_has_notes(self.doc.project(), track_no) {
            return;
        }
        let main_window = cx.entity().downgrade();
        let on_finish = Box::new(move |mappings: Vec<ColorMapping>, cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                voice_color_mapping::remap_voice_colors(&mut this.doc, track_no, &mappings);
                this.after_edit();
                cx.notify();
            });
        });
        voice_color_mapping::open(window, cx, self.look(), &old_colors, &new_colors, &track_name, on_finish);
    }

    /// `RemapImportedVocalModesAsync`: offers to copy the curves of vocal modes imported from
    /// another editor onto the voice color curves of a DiffSinger singer.
    fn remap_imported_vocal_modes(&mut self, track_no: usize, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::dialogs::voice_color_mapping::{self, ColorMapping};
        use openutau_core::ustx::USingerType;
        let project = self.doc.project();
        let Some(track) = project.tracks.get(track_no) else {
            return;
        };
        let Some(singer) = track.singer_ref.clone().filter(|s| s.singer_type() == USingerType::DiffSinger) else {
            return;
        };
        singer.ensure_loaded();
        if !singer.loaded() {
            return;
        }
        let colors: Vec<String> = singer.subbanks().iter().map(|s| s.color.clone()).collect();
        if colors.is_empty() {
            return;
        }
        let modes = tracks_edit::imported_vocal_modes(project, track_no);
        if modes.is_empty() {
            return;
        }
        let old_modes: Vec<String> = std::iter::once(String::new()).chain(modes.iter().cloned()).collect();
        let track_name = track.track_name.clone();
        let new_colors = colors.clone();
        let main_window = cx.entity().downgrade();
        let on_finish = Box::new(move |mappings: Vec<ColorMapping>, cx: &mut gpui::App| {
            let _ = main_window.update(cx, |this, cx| {
                let pairs: Vec<(usize, usize)> = mappings.iter().map(|m| (m.old_index, m.selected_index)).collect();
                tracks_edit::copy_vocal_modes_to_voice_colors(this.doc.project_mut(), track_no, &modes, &colors, &pairs);
                this.after_edit();
                cx.notify();
            });
        });
        voice_color_mapping::open(window, cx, self.look(), &old_modes, &new_colors, &track_name, on_finish);
    }

    /// `MainWindow.ReplaceAudio`.
    fn replace_audio(&mut self, part_id: PartId, window: &mut Window, cx: &mut Context<Self>) {
        let directory = PathBuf::from(&preferences::get().recent_open_project_directory);
        let title = self.strings.get("context.part.replaceaudio");
        let pick = file_dialog::open_file(window, title, Some(&directory), &file_dialog::AUDIO_FILES);
        cx.spawn_in(window, async move |this, cx| {
            let Some(file) = pick.await else {
                return;
            };
            remember_project_directory(&file);
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(e) = tracks_edit::replace_audio(&mut this.doc, part_id, &file) {
                    log::error!("Failed to import audio {}: {e:#}", file.display());
                    let message = this.strings.get("errors.failed.importaudio").to_string();
                    message_box::show_error(window, cx, this.look(), &e, &message);
                }
                this.after_edit();
                cx.notify();
            });
        })
        .detach();
    }

    /// `MainWindow.SplitPart` at the playhead, asking first when notes cross it.
    fn split_part(&mut self, part_id: PartId, window: &mut Window, cx: &mut Context<Self>) {
        let tick = self.doc.play_pos_tick;
        let Some(part) = self.doc.project().part(part_id).and_then(UPart::as_voice) else {
            return;
        };
        if part.position >= tick || part.end() <= tick {
            return;
        }
        if !tracks_edit::notes_in_the_way(part, tick) {
            tracks_edit::split_part(&mut self.doc, part_id, tick, false);
            self.after_edit();
            return;
        }
        let message = self.strings.get("dialogs.splitpart.intheway");
        let caption = self.strings.get("dialogs.splitpart.caption");
        let main_window = cx.entity().downgrade();
        let on_result = Box::new(move |result: MessageBoxResult, cx: &mut gpui::App| {
            if result == MessageBoxResult::No {
                return;
            }
            let _ = main_window.update(cx, |this, cx| {
                tracks_edit::split_part(&mut this.doc, part_id, tick, true);
                this.after_edit();
                cx.notify();
            });
        });
        message_box::show(window, cx, self.look(), message, caption, MessageBoxButtons::YesNo, None, on_result);
    }

    /// `MainWindow.ApplyPitchFrom`: RMVPE pitch of the wave part's audio under the voice part,
    /// written to its PITD curve. The original shows a cancellable progress box meanwhile.
    fn apply_pitch_from(&mut self, target: PartId, source: PartId, window: &mut Window, cx: &mut Context<Self>) {
        use openutau_ml::analysis::rmvpe::RmvpeTranscriber;
        let caption = self.strings.get("errors.caption").to_string();
        let show = |this: &Self, message: &str, window: &mut Window, cx: &mut Context<Self>| {
            message_box::show(window, cx, this.look(), message, &caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
        };
        if !RmvpeTranscriber::is_installed() {
            show(self, self.strings.get("dialogs.transcribe.rmvpe.notfound"), window, cx);
            return;
        }
        if self.defer_until_wave_loaded(source, window, cx, move |this, window, cx| this.apply_pitch_from(target, source, window, cx)) {
            return;
        }
        let project = self.doc.project();
        let (Some(voice), Some(wave)) =
            (project.part(target).and_then(UPart::as_voice), project.part(source).and_then(UPart::as_wave))
        else {
            return;
        };
        if !project.expressions.contains_key(openutau_core::ustx::abbr::PITD) {
            show(self, &format!("Expression '{}' not found.", openutau_core::ustx::abbr::PITD), window, cx);
            return;
        }
        if voice.notes.is_empty() {
            show(self, self.strings.get("lyrics.nonote"), window, cx);
            return;
        }
        let Some(pitch_window) = part_pitch::pitch_window(project, voice, wave) else {
            show(self, self.strings.get("context.part.nopitchregion"), window, cx);
            return;
        };
        let wave = wave.clone();
        let inference = cx.background_spawn(async move {
            RmvpeTranscriber::new()?.infer(&wave, pitch_window.file_start_ms, pitch_window.file_end_ms)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = inference.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let source_result = match result {
                    Ok(Some(source_result)) => source_result,
                    Ok(None) => return,
                    Err(e) => {
                        log::error!("Failed to extract pitch: {e:#}");
                        message_box::show_error(window, cx, this.look(), &e, "");
                        return;
                    }
                };
                let frame_ms = source_result.time_step_seconds * 1000.0;
                let midi_pitch = part_pitch::target_pitch(&pitch_window, frame_ms, &source_result.midi_pitch);
                if midi_pitch.iter().all(|p| p.is_nan()) {
                    let message = this.strings.get("context.part.nopitchdetected").to_string();
                    let caption = this.strings.get("errors.caption");
                    message_box::show(window, cx, this.look(), &message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
                    return;
                }
                let target_result = openutau_ml::analysis::rmvpe::RmvpeResult {
                    time_step_seconds: source_result.time_step_seconds,
                    midi_pitch,
                };
                let project = this.doc.project();
                let Some(voice) = project.part(target).and_then(UPart::as_voice) else {
                    return;
                };
                let Some(edit) = target_result.apply_to_part(project, voice, 0.0) else {
                    return;
                };
                let old = edit.old_xs.zip(edit.old_ys);
                let command = openutau_doc::commands::MergedSetCurveCommand::new(
                    target,
                    openutau_core::ustx::abbr::PITD,
                    old,
                    Some((edit.new_xs, edit.new_ys)),
                    false,
                );
                this.execute_in_group("context.part.applypitch", Box::new(command));
                cx.notify();
            });
        })
        .detach();
    }

    /// `OnDrop`: project and audio files are imported together; otherwise the first installer
    /// file is installed.
    fn on_drop(&mut self, files: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        const PROJECT_EXTS: [&str; 8] = ["ustx", "ust", "vsqx", "ufdata", "musicxml", "mid", "midi", "svp"];
        const ARCHIVE_EXTS: [&str; 3] = ["zip", "rar", "uar"];
        const AUDIO_EXTS: [&str; 5] = ["mp3", "wav", "ogg", "flac", "m4a"];
        let vogen_ext = openutau_vogen::singer::FILE_EXT.trim_start_matches('.');
        let extension = |file: &PathBuf| file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let is_supported = |ext: &str| {
            PROJECT_EXTS.contains(&ext)
                || ARCHIVE_EXTS.contains(&ext)
                || AUDIO_EXTS.contains(&ext)
                || ["dll", "exe", "oudep", vogen_ext].contains(&ext)
        };
        let Some(first) = files.first() else {
            return;
        };
        let supported: Vec<PathBuf> = files.iter().filter(|f| is_supported(&extension(f))).cloned().collect();
        let Some(first_supported) = supported.first() else {
            let message = format!(
                "{}{}",
                self.strings.get("dialogs.unsupportedfile.message"),
                first.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()
            );
            let caption = self.strings.get("dialogs.unsupportedfile.caption");
            message_box::show(window, cx, self.look(), &message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            return;
        };
        let first_ext = extension(first_supported);
        if PROJECT_EXTS.contains(&first_ext.as_str()) || AUDIO_EXTS.contains(&first_ext.as_str()) {
            self.welcome = None;
            let projects: Vec<PathBuf> = supported.iter().filter(|f| PROJECT_EXTS.contains(&extension(f).as_str())).cloned().collect();
            let audio: Vec<PathBuf> = supported.iter().filter(|f| AUDIO_EXTS.contains(&extension(f).as_str())).cloned().collect();
            if !projects.is_empty() {
                self.import_project_files(&projects, window, cx);
            }
            self.import_audio_files(&audio, window, cx);
            return;
        }
        let file = first_supported.clone();
        match first_ext.as_str() {
            "exe" => crate::views::dialogs::exe_setup::open(window, cx, self.look(), file, self.doc.sender()),
            "dll" => crate::views::dialogs::phonemizer_installer::confirm_and_install(window, cx, self.look(), file, self.doc.sender()),
            "oudep" => crate::views::dialogs::package_manager::confirm_and_install(window, cx, self.look(), file, self.doc.sender()),
            _ => self.install_singer_file(file, window, cx),
        }
    }

    /// `OnMenuOpenProjectLocation`: only for a saved project whose file exists.
    fn open_project_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.doc.project();
        let file_path = PathBuf::from(&project.file_path);
        if !project.saved || !file_path.is_absolute() || !file_path.is_file() {
            let caption = self.strings.get("errors.caption");
            let message = self.strings.get("dialogs.export.savefirst");
            message_box::show(window, cx, self.look(), message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            return;
        }
        let Some(directory) = file_path.parent().filter(|d| d.is_dir()) else {
            log::error!("Failed to get project location from {}.", file_path.display());
            return;
        };
        if let Err(e) = singer_flyout::open_folder(directory) {
            log::error!("Failed to open project location: {e}");
            let message = format!("{}: project location", self.strings.get("errors.failed.openlocation"));
            message_box::show_error(window, cx, self.look(), &e.into(), &message);
        }
    }

    /// `OnMenuExportDsTo`: only once every voice part is rendered.
    fn export_ds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use openutau_diffsinger::script;
        if !script::all_parts_rendered(self.doc.project(), &PathManager::inst().cache_path) {
            let message = self.strings.get("dialogs.exportds.notrendered");
            let caption = self.strings.get("errors.caption");
            message_box::show(window, cx, self.look(), message, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            return;
        }
        let main_window = cx.entity().downgrade();
        let main_handle = window.window_handle();
        let on_confirm = Box::new(move |options: script::DsScriptExportOptions, _: &mut Window, cx: &mut gpui::App| {
            // After the dialog has closed, so the file dialog belongs to the main window.
            cx.defer(move |cx| {
                let _ = main_handle.update(cx, |_, window, cx| {
                    let _ = main_window.update(cx, |this, cx| this.export_ds_to(options, window, cx));
                });
            });
        });
        crate::views::dialogs::ds_script_export::open(window, cx, self.look(), on_confirm);
    }

    /// The rest of `OnMenuExportDsTo` once `DsScriptExportDialog` is confirmed.
    fn export_ds_to(&mut self, options: openutau_diffsinger::script::DsScriptExportOptions, window: &mut Window, cx: &mut Context<Self>) {
        use openutau_diffsinger::script;
        let pick = self.save_file_about_project("menu.file.exportds", &file_dialog::DS, window);
        cx.spawn(async move |this, cx| {
            let Some(path) = pick.await else {
                return;
            };
            let _ = this.update(cx, |this, _| {
                let project = this.doc.project();
                let mut written = Vec::new();
                for (i, part) in project.parts.iter().enumerate() {
                    let UPart::Voice(voice) = part else {
                        continue;
                    };
                    let save_path = openutau_formats::ust::part_save_path(project, &path, &voice.name, i)
                        .map(|p| p.with_extension("ds"))
                        .and_then(|p| script::save_part(project, voice, &p, &options).map(|_| p));
                    match save_path {
                        Ok(p) => written.push(p),
                        Err(e) => log::error!("Failed to export {}: {e:#}", path.display()),
                    }
                }
                for file in written {
                    this.doc.notify(Notification::ProgressBar { progress: 0.0, info: format!("{}.", file.display()) });
                }
            });
        })
        .detach();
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
            remember_project_directory(&path);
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
        if let Err(e) = self.try_load_file(path) {
            log::error!("Failed to open {}: {e:#}", path.display());
        }
    }

    fn try_load_file(&mut self, path: &Path) -> anyhow::Result<()> {
        self.try_load_files(&[path.to_path_buf()])
    }

    fn try_load_files(&mut self, files: &[PathBuf]) -> anyhow::Result<()> {
        let project = document::read_project(files)?;
        self.doc.load_project(project);
        self.on_project_loaded();
        self.doc.notify(Notification::VoiceColorRemapping { track_no: -1, validate: true });
        preferences::add_recent_file_if_enabled(&self.doc.project().file_path);
        Ok(())
    }

    /// `MainWindowViewModel.OpenRecent`: on failure the welcome page stays.
    fn open_recent(&mut self, path: &Path, window: AnyWindowHandle, cx: &mut Context<Self>) {
        if let Err(e) = self.try_load_file(path) {
            log::error!("Failed to open recent {}: {e:#}", path.display());
            let message = format!("{}: recent project", self.strings.get("errors.failed.openfile"));
            self.show_error_later(window, cx, e, message);
        }
    }

    /// `MainWindowViewModel.OpenTemplate`: the template opens as a new, unsaved project.
    fn open_template(&mut self, path: &Path, window: AnyWindowHandle, cx: &mut Context<Self>) {
        if let Err(e) = self.load_as_new_project(path) {
            log::error!("Failed to open template {}: {e:#}", path.display());
            let message = format!("{}: project template", self.strings.get("errors.failed.openfile"));
            self.show_error_later(window, cx, e, message);
        }
    }

    /// `MainWindowViewModel.NewProject`: templates/default.ustx when there is one, else an
    /// empty project.
    fn new_project(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        let default_template = PathManager::inst().templates_path().join("default.ustx");
        if default_template.is_file() {
            match self.load_as_new_project(&default_template) {
                Ok(()) => return,
                Err(e) => {
                    log::error!("Failed to load default template: {e:#}");
                    let message = format!("{}: default template", self.strings.get("errors.failed.load"));
                    self.show_error_later(window, cx, e, message);
                }
            }
        }
        self.doc.new_project();
        self.on_project_loaded();
    }

    fn load_as_new_project(&mut self, path: &Path) -> anyhow::Result<()> {
        self.try_load_file(path)?;
        let project = self.doc.project_mut();
        project.saved = false;
        project.file_path.clear();
        Ok(())
    }

    /// Deferred: without an unsaved-changes prompt the caller runs while the window is updating.
    fn show_error_later(&self, window: AnyWindowHandle, cx: &mut Context<Self>, error: anyhow::Error, message: String) {
        let look = self.look();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| message_box::show_error(window, cx, look, &error, &message));
        });
    }

    /// `Open`, deferred as it runs while the window is updating and the picker needs it.
    fn open(&mut self, window: AnyWindowHandle, cx: &mut Context<Self>) {
        let main_window = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = main_window.update(cx, |this, cx| this.open_picked_files(window, cx));
            });
        });
    }

    /// The picked files load as one project, as several UST files make one.
    fn open_picked_files(&mut self, window: &Window, cx: &mut Context<Self>) {
        use file_dialog::{MIDI, MUSICXML, PROJECT_FILES, SVP, UFDATA, UST, USTX, VSQX};
        let types = [&PROJECT_FILES, &USTX, &VSQX, &UST, &MIDI, &UFDATA, &MUSICXML, &SVP];
        let pick = self.open_files_about_project("menu.file.open", &types, window);
        let window = window.window_handle();
        cx.spawn(async move |this, cx| {
            let files = pick.await;
            if files.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if let Err(e) = this.try_load_files(&files) {
                    let names = files.iter().map(|file| file.display().to_string()).collect::<Vec<_>>().join("\n");
                    log::error!("Failed to open files {names}: {e:#}");
                    let message = format!("{}:\n{names}", this.strings.get("errors.failed.openfile"));
                    this.show_error_later(window, cx, e, message);
                }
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

    pub fn set_range_selection(&mut self, start_tick: i32, end_tick: i32) {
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
        if !self.popups.is_empty() || self.singer_flyout.is_some() {
            self.close_menus();
            self.singer_flyout = None;
            cx.notify();
            return;
        }
        let layout = Self::layout(window);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        if let Some(edit) = &self.fader_edit {
            if self.fader_edit_rect(&layout, edit).contains(x, y) {
                return;
            }
            // `VolumeOrPanTextBoxLostFocus` commits.
            self.finish_fader_edit(true);
        }
        let hit = self.hit_test(&layout, x, y);
        if event.button == MouseButton::Left && hit == Some(Hit::Bpm) {
            self.edit_bpm(window, cx);
            return;
        }
        if event.button == MouseButton::Left && hit == Some(Hit::TimeSignature) {
            self.edit_time_signature(window, cx);
            return;
        }
        if let (MouseButton::Left, Some(Hit::TrackHeader(track_no, HeaderPart::Settings))) = (event.button, hit) {
            self.open_track_settings(track_no, window, cx);
            return;
        }
        if let (MouseButton::Left, Some(Hit::TrackHeader(track_no, HeaderPart::Fx))) = (event.button, hit) {
            self.open_mix_fx(track_no, window, cx);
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
                let parts = layout.parts();
                if modifiers.control && !modifiers.shift && !modifiers.alt {
                    self.drag = Some(Drag::Selection { start: (x, y), selection_box: None });
                } else if let Some(view) = self.piano_roll_view.filter(|_| self.hits_piano_roll_grip(x - parts.x, y - parts.y)) {
                    self.drag = Some(Drag::PianoRollViewport { start_x: x, start_tick_offset: view.tick_offset });
                } else {
                    self.begin_part_edit(layout, x, y);
                }
            }
            Some(Hit::TrackHeader(track_no, part @ (HeaderPart::Volume | HeaderPart::Pan))) => {
                let fader = if part == HeaderPart::Volume { Fader::Volume } else { Fader::Pan };
                if self.fader_enabled(track_no) {
                    let rect = self.fader_rect(layout, track_no, fader);
                    self.drag = Some(Drag::Fader { track_no, fader });
                    self.set_fader(track_no, fader, fader.value_at(rect, x));
                }
            }
            Some(Hit::TrackHeader(track_no, part @ (HeaderPart::VolumeValue | HeaderPart::PanValue))) if click_count == 2 => {
                let fader = if part == HeaderPart::VolumeValue { Fader::Volume } else { Fader::Pan };
                self.begin_fader_edit(track_no, fader);
            }
            Some(Hit::TrackHeader(track_no, HeaderPart::MoveHandle)) => {
                self.on_header_down(track_no, HeaderPart::MoveHandle, modifiers);
                self.drag = Some(Drag::TrackMove { track_no, pointer_y: None });
            }
            Some(Hit::TrackHeader(track_no, HeaderPart::Singer)) => self.open_singer_flyout(layout, track_no),
            Some(Hit::TrackHeader(track_no, HeaderPart::Phonemizer)) => {
                let recent = preferences::get().recent_phonemizers.clone();
                let entries = menus::phonemizer_menu(&self.strings, &self.doc.project().tracks[track_no], &recent);
                if let Some(button) = self.header_geometry(layout, track_no).phonemizer {
                    self.open_context_menu(entries, button.x + BUTTON_MENU_OFFSET_X, button.y + button.h);
                }
            }
            Some(Hit::TrackHeader(track_no, HeaderPart::Renderer)) => {
                let entries = menus::renderer_menu(&self.doc.project().tracks[track_no]);
                if let Some(button) = self.header_geometry(layout, track_no).renderer {
                    self.open_context_menu(entries, button.x + BUTTON_MENU_OFFSET_X, button.y + button.h);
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
        let Some((part_id, spot)) = self.part_spot(parts, x, y) else {
            self.vm.deselect_parts();
            if let Some(part_id) = tracks_edit::maybe_add_part(&mut self.doc, &self.vm, point) {
                self.begin_part_move(part_id, point);
            }
            return;
        };
        match spot {
            PartSpot::FadeIn | PartSpot::FadeOut => {
                let fade_out = spot == PartSpot::FadeOut;
                let key = if fade_out { "command.part.fadeout" } else { "command.part.fadein" };
                self.doc.start_undo_group(Some(key), false);
                self.drag = Some(Drag::PartFade { part_id, fade_out });
                tracks_edit::fade_part(&mut self.doc, &self.vm, part_id, fade_out, point);
            }
            PartSpot::Skip | PartSpot::Trim => {
                let from_start = spot == PartSpot::Skip;
                let parts = tracks_edit::begin_resize(&self.doc, &mut self.vm, part_id);
                self.doc.start_undo_group(Some("command.part.edit"), false);
                tracks_edit::resize_parts(&mut self.doc, &self.vm, part_id, &parts, from_start, point);
                self.drag = Some(Drag::PartResize { part_id, parts, from_start });
            }
            PartSpot::Body => self.begin_part_move(part_id, point),
        }
        self.after_edit();
    }

    /// The part under the pointer and which of its handles: the fade handles along the top
    /// 6 px of a wave part, the resize margins at both ends, else the body.
    fn part_spot(&self, parts: Rect, x: f32, y: f32) -> Option<(PartId, PartSpot)> {
        let part = self.part_at(parts, x, y)?;
        let rect = paint::part_rect(&self.vm, part);
        let (px, py) = (x - parts.x, y - parts.y);
        if let Some(wave) = part.as_wave().filter(|_| py < rect.y + 6.0) {
            let tick_width = self.vm.tick_width as f32;
            let fade_in_x = rect.x + wave.fadein as f32 * tick_width;
            if fade_in_x < px && px < fade_in_x + 6.0 {
                return Some((part.id(), PartSpot::FadeIn));
            }
            let fade_out_x = rect.x + rect.w - wave.fadeout as f32 * tick_width;
            if fade_out_x - 6.0 < px && px < fade_out_x {
                return Some((part.id(), PartSpot::FadeOut));
            }
        }
        let margin = vc::RESIZE_MARGIN as f32;
        let spot = if px < rect.x + margin {
            PartSpot::Skip
        } else if px > rect.x + rect.w - margin {
            PartSpot::Trim
        } else {
            PartSpot::Body
        };
        Some((part.id(), spot))
    }

    /// The cursor of `PartsCanvasPointerMoved`: a grab hand on the piano roll view's grip, a
    /// hand on a fade handle, the west-east arrows on a resize margin.
    fn parts_hover_cursor(&self, parts: Rect, x: f32, y: f32) -> Option<CursorStyle> {
        if self.hits_piano_roll_grip(x - parts.x, y - parts.y) {
            return Some(CursorStyle::OpenHand);
        }
        match self.part_spot(parts, x, y)?.1 {
            PartSpot::FadeIn | PartSpot::FadeOut => Some(CursorStyle::PointingHand),
            PartSpot::Skip | PartSpot::Trim => Some(CursorStyle::ResizeLeftRight),
            PartSpot::Body => None,
        }
    }

    /// The window's `Cursor`: what the edit under way set when it began, else the hover cursor.
    fn cursor_style(&self) -> CursorStyle {
        match &self.drag {
            Some(Drag::Selection { .. }) => CursorStyle::Crosshair,
            Some(Drag::PianoRollViewport { .. }) => CursorStyle::ClosedHand,
            Some(Drag::PartMove { .. }) => CURSOR_SIZE_ALL,
            Some(Drag::PartResize { .. } | Drag::PartFade { .. }) => CursorStyle::ResizeLeftRight,
            Some(Drag::Pan { .. }) => CursorStyle::PointingHand,
            Some(Drag::TrackMove { pointer_y: Some(_), .. }) => CursorStyle::ResizeUpDown,
            Some(_) => CursorStyle::Arrow,
            None => self.hover_cursor.unwrap_or(CursorStyle::Arrow),
        }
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

    fn header_geometry(&self, layout: &MainLayout, track_no: usize) -> HeaderGeometry {
        let top = chrome::header_top(&self.vm, layout.headers(), track_no);
        HeaderGeometry::new(top, self.vm.track_height)
    }

    fn fader_rect(&self, layout: &MainLayout, track_no: usize, fader: Fader) -> Rect {
        fader.rect(&self.header_geometry(layout, track_no))
    }

    /// The `Volume` and `Pan` setters of `TrackHeaderViewModel`: written straight into the
    /// track, outside the undo history, and passed on to playback.
    fn set_fader(&mut self, track_no: usize, fader: Fader, value: f64) {
        // `VolumeOrPanSliderValueChanged` hides the header's text boxes without committing.
        if self.fader_edit.as_ref().is_some_and(|edit| edit.track_no == track_no) {
            self.fader_edit = None;
        }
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

    /// `ActivateVolumeOrPanTextBox`: the value as `{0:0.0}` or `{0:0}`, all selected.
    fn begin_fader_edit(&mut self, track_no: usize, fader: Fader) {
        let Some(track) = self.doc.project().tracks.get(track_no) else {
            return;
        };
        let value = match fader {
            Fader::Volume => format!("{:.1}", track.volume),
            Fader::Pan => format!("{:.0}", track.pan),
        };
        let mut text = TextBox::new(&value);
        text.focused = true;
        text.select_all();
        self.fader_edit = Some(FaderEdit { track_no, fader, text });
    }

    /// `FinishVolumeOrPanInput`: a number commits, clamped to the slider's range.
    fn finish_fader_edit(&mut self, commit: bool) {
        let Some(edit) = self.fader_edit.take() else {
            return;
        };
        if !commit {
            return;
        }
        if let Ok(value) = edit.text.text.trim().parse::<f64>() {
            let (min, max) = edit.fader.range();
            self.set_fader(edit.track_no, edit.fader, value.clamp(min, max));
        }
    }

    fn fader_edit_rect(&self, layout: &MainLayout, edit: &FaderEdit) -> Rect {
        let geometry = self.header_geometry(layout, edit.track_no);
        match edit.fader {
            Fader::Volume => geometry.volume_value,
            Fader::Pan => geometry.pan_value,
        }
    }

    /// The text box over the value it edits, unpadded and in the value's font. Its own
    /// `BorderThickness="0"` does not reach the template border that the Fluent `:focus` style
    /// sets, so the focused box still shows the 2 px accent outline, with the text inside it.
    fn paint_fader_edit(&self, layer: &mut Layer, layout: &MainLayout, window: &Window) {
        let Some(edit) = &self.fader_edit else {
            return;
        };
        let rect = self.fader_edit_rect(layout, edit);
        let size = font_size::FADER_VALUE;
        let measure = |text: &str| menus::measure_text(window, text, size, self.family);
        let theme = &self.theme;
        layer.rect(rect, theme.background);
        let text = &edit.text.text;
        let selection = edit.text.selection_utf16();
        let start = byte_offset_of_utf16(text, selection.range.start);
        let end = byte_offset_of_utf16(text, selection.range.end);
        const FOCUS_BORDER: f32 = 2.0;
        let content = Rect::new(rect.x + FOCUS_BORDER, rect.y + FOCUS_BORDER, rect.w - 2.0 * FOCUS_BORDER, rect.h - 2.0 * FOCUS_BORDER);
        let text_top = rect.y + (rect.h - line_height(size)) / 2.0;
        layer.text(content.x, text_top, text.clone(), size, theme.foreground);
        if start != end {
            let x = content.x + measure(&text[..start]);
            let selected = Rect::new(x, content.y, measure(&text[start..end]), content.h);
            layer.rect(selected, theme.system_accent);
            layer.text(x, text_top, text[start..end].to_string(), size, crate::theme::white());
        } else {
            let caret = if selection.reversed { start } else { end };
            let x = (content.x + measure(&text[..caret])).round();
            layer.rect(Rect::new(x, content.y, 1.0, content.h), theme.foreground);
        }
        layer.bordered(rect, gpui::transparent_black().into(), 3.0, FOCUS_BORDER, theme.system_accent);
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
                    HeaderPart::Singer => {
                        self.open_singer_flyout(layout, track_no);
                        return;
                    }
                    // `ContextRequested` is handled without opening anything.
                    HeaderPart::Phonemizer | HeaderPart::Renderer => return,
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
            Some(Drag::Fader { track_no, fader }) => {
                let (track_no, fader) = (*track_no, *fader);
                let rect = self.fader_rect(&layout, track_no, fader);
                self.set_fader(track_no, fader, fader.value_at(rect, x));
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
            Some(Drag::PianoRollViewport { start_x, start_tick_offset }) => {
                let tick_offset = *start_tick_offset + (x - *start_x) as f64 / self.vm.tick_width;
                if let Some(handle) = self.piano_roll {
                    let project = self.doc.project();
                    let _ = handle.update(cx, |piano_roll, _, cx| {
                        piano_roll.vm.set_tick_offset(project, tick_offset);
                        cx.notify();
                    });
                }
            }
            Some(Drag::TrackMove { pointer_y, .. }) => *pointer_y = Some(y - layout.headers().y),
            None => {
                let parts = layout.parts();
                let in_parts = parts.contains(x, y) && self.popups.is_empty() && self.singer_flyout.is_none();
                let viewport_hovered = in_parts
                    && self.piano_roll_viewport_rect().is_some_and(|viewport| viewport.contains(x - parts.x, y - parts.y));
                let cursor = if in_parts { self.parts_hover_cursor(parts, x, y) } else { None };
                if viewport_hovered != self.piano_roll_view_hovered || cursor != self.hover_cursor {
                    self.piano_roll_view_hovered = viewport_hovered;
                    self.hover_cursor = cursor;
                    cx.notify();
                }
            }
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
            Some(Drag::TrackMove { track_no, .. }) if event.button == MouseButton::Left => {
                let layout = Self::layout(window);
                let pointer_y = f32::from(event.position.y) - layout.headers().y;
                self.drop_track(track_no, pointer_y as f64);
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
        if self.drag.is_some() {
            self.hover_cursor = None;
        }
        self.drag = None;
        self.pressed = None;
        cx.notify();
    }

    /// `MoveHandleReleased`: the track goes to the row nearest the pointer, counting from its
    /// own row's centre. `pointer_y` is local to the header column.
    fn drop_track(&mut self, track_no: usize, pointer_y: f64) {
        let track_count = self.doc.project().tracks.len();
        let track_height = self.vm.track_height;
        if track_count == 0 || track_height <= 0.0 {
            return;
        }
        let size_hidden = self.vm.track_offset * track_height;
        let top = track_no as f64 * track_height - size_hidden;
        let is_above_center = top + track_height / 2.0 > pointer_y;
        let below_offset = if is_above_center { 0.0 } else { track_height };
        let position = ((size_hidden + pointer_y - below_offset) / track_height).round();
        let index = position.clamp(0.0, (track_count - 1) as f64) as usize;
        if index == track_no {
            return;
        }
        self.execute_in_group("command.track.order", Box::new(SetTrackNoCommand::new(track_no, index)));
        // `SelectedTracks` holds the tracks themselves, so the selection moves with them.
        for selected in self.vm.selected_tracks.iter_mut() {
            *selected = match *selected {
                s if s == track_no => index,
                s if track_no < s && s <= index => s - 1,
                s if index <= s && s < track_no => s + 1,
                s => s,
            };
        }
    }

    /// `MoveHandleMoved`: where the `TrackMover` line goes, on the row boundary nearest the
    /// pointer, local to the header column.
    fn track_mover_y(&self, pointer_y: f32) -> f32 {
        let track_height = self.vm.track_height;
        let max_height = self.doc.project().tracks.len() as f64 * track_height;
        let offset = self.vm.track_offset * track_height;
        let left_over = offset % track_height;
        let position = ((pointer_y as f64 + left_over) / track_height).round() * track_height;
        (position - left_over).clamp(-left_over, (max_height - offset).max(-left_over)) as f32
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
        if let Some(edit) = self.fader_edit.as_mut() {
            match event.keystroke.key.as_str() {
                "enter" => self.finish_fader_edit(true),
                "escape" => self.finish_fader_edit(false),
                _ => {
                    edit.text.key(event, cx);
                }
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.popups.is_empty() && self.flyout_key(event, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let m = event.keystroke.modifiers;
        let ctrl_only = m.control && !m.shift && !m.alt;
        let ctrl_shift = m.control && m.shift && !m.alt;
        let no_modifiers = !m.control && !m.shift && !m.alt && !m.platform;
        // `EditorHotkey` runs only on the editor page.
        let editor_keys = self.popups.is_empty() && self.welcome.is_none();
        if no_modifiers && editor_keys && self.editor_hotkey(&event.keystroke.key) {
            cx.notify();
            return;
        }
        let shift_only = m.shift && !m.control && !m.alt && !m.platform;
        if editor_keys && self.parts_hotkey(&event.keystroke.key, ctrl_only, shift_only) {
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
            "n" if ctrl_only => MenuCommand::New,
            "o" if ctrl_only => MenuCommand::Open,
            _ if self.welcome.is_some() => return,
            "z" if ctrl_only => MenuCommand::Undo,
            "y" if ctrl_only => MenuCommand::Redo,
            "z" if ctrl_shift => MenuCommand::Redo,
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
        let tracks_area = TracksArea { width: area.w, height: area.h };
        let mut list = paint::tracks_scene(&SceneInput {
            doc: &self.doc,
            vm: &self.vm,
            theme: &self.theme,
            render_status_in_track_bar,
            phrase_blocks: &phrase_blocks,
            playback: &self.playback,
            area: tracks_area,
            selection_box,
            bar_number_width: &bar_number_width,
        });
        if let Some(viewport) = self.piano_roll_viewport_rect() {
            let parts_area = tracks_area.parts();
            let mut layer = Layer::clipped(parts_area);
            let viewport = Rect::new(viewport.x + parts_area.x, viewport.y + parts_area.y, viewport.w, viewport.h);
            paint_piano_roll_viewport(&mut layer, viewport, self.piano_roll_view_hovered);
            // Under the inset shadow, the last layer, as the indicator is a child of the parts canvas.
            let at = list.layers.len().saturating_sub(1);
            list.layers.insert(at, layer);
        }
        list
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
            // The original's flyout lays a light dismiss overlay over the window, so the button
            // under the pointer is no longer pointed at.
            hover: if self.singer_flyout.is_some() { None } else { self.hover },
            pressed: self.pressed,
            measure: &measure,
            use_track_color,
        };
        chrome::track_headers(&mut header_layer, &header_input);
        self.paint_fader_edit(&mut header_layer, layout, window);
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
        if let Some(Drag::TrackMove { pointer_y: Some(pointer_y), .. }) = self.drag {
            // `TrackMover`: a 3 px line in the accent color across the header column.
            let y = headers.y + self.track_mover_y(pointer_y);
            badges.rect(Rect::new(headers.x, y - 1.5, headers.w, 3.0), self.theme.system_accent);
        }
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
                                this.refresh_templates();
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
            } else {
                // `MenuFlyoutItemBackgroundDisabled`, as on the welcome page's File, Edit and Project.
                cell = cell.bg(theme.palette.background_disabled);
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

fn byte_offset_of_utf16(text: &str, offset_utf16: usize) -> usize {
    let mut counted = 0;
    for (index, c) in text.char_indices() {
        if counted >= offset_utf16 {
            return index;
        }
        counted += c.len_utf16();
    }
    text.len()
}

const GRIP_DOT: f32 = 2.0;
const GRIP_GAP: f32 = 3.0;

/// `PianoRollViewportIndicator.GripRect`: a 3 by 3 grid of dots in the middle of the view,
/// when it fits.
fn piano_roll_grip(viewport: Rect) -> Option<Rect> {
    let side = 3.0 * GRIP_DOT + 2.0 * GRIP_GAP;
    if viewport.w < side + 6.0 || viewport.h < side + 6.0 {
        return None;
    }
    let x = (viewport.x + viewport.w / 2.0 - side / 2.0).round();
    let y = (viewport.y + viewport.h / 2.0 - side / 2.0).round();
    Some(Rect::new(x, y, side, side))
}

/// `PianoRollViewportIndicator.Render`: a 4 px dark outline, then a white 2 px border over a
/// faint fill, both centred on the view's edge with a corner radius of 3, and the grip dots
/// while the pointer is over the view.
fn paint_piano_roll_viewport(layer: &mut Layer, viewport: Rect, hovered: bool) {
    let outset = |by: f32| Rect::new(viewport.x - by, viewport.y - by, viewport.w + 2.0 * by, viewport.h + 2.0 * by);
    layer.bordered(outset(2.0), gpui::Rgba::default(), 5.0, 4.0, crate::theme::argb(90, 0, 0, 0));
    layer.bordered(outset(1.0), crate::theme::argb(28, 255, 255, 255), 4.0, 2.0, crate::theme::white());
    let Some(grip) = piano_roll_grip(viewport).filter(|_| hovered) else {
        return;
    };
    for column in 0..3 {
        for row in 0..3 {
            let x = grip.x + column as f32 * (GRIP_DOT + GRIP_GAP);
            let y = grip.y + row as f32 * (GRIP_DOT + GRIP_GAP);
            layer.rounded(Rect::new(x, y, GRIP_DOT, GRIP_DOT), crate::theme::white(), gpui::Corners::all(GRIP_DOT / 2.0));
        }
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

/// `OS.GotoFile`: the file selected in the system file browser.
fn goto_file(file: &Path) -> std::io::Result<()> {
    if cfg!(target_os = "windows") {
        std::process::Command::new("explorer.exe").arg(format!("/select,{}", file.display())).spawn().map(|_| ())
    } else {
        singer_flyout::open_folder(file.parent().unwrap_or(file))
    }
}

/// `Preferences.RecentOpenProjectDirectory`, where the project file pickers start next time.
/// `Path.GetRelativePath(TemplatesPath, file)` for a file directly in the templates folder.
fn template_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn remember_project_directory(file: &Path) {
    if let Some(dir) = file.parent() {
        preferences::get_mut().recent_open_project_directory = dir.to_string_lossy().into_owned();
        preferences::save();
    }
}

fn entry_offset(entries: &[MenuEntry], index: usize) -> f32 {
    entries[..index].iter().map(MenuEntry::height).sum()
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_title_bars(window, cx);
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
                // The square image keeps its size; the border clips what the row cannot hold.
                div()
                    .absolute()
                    .left(px(rect.x - headers.x))
                    .top(px(rect.y - headers.y))
                    .w(px(rect.w))
                    .h(px(rect.h))
                    .overflow_hidden()
                    .child(gpui::img(ImageSource::Render(image)).w(px(rect.w)).h(px(rect.w)))
            }));
        let family = self.family;
        let theme = self.theme;
        let menu_bar = self.render_menu_bar(window, cx);
        let singer_flyout = self.render_singer_flyout(window, cx);
        let popups = self.render_popups(window, cx);
        let fader_input = self.fader_edit.is_some().then(|| {
            let entity = cx.entity();
            let focus = self.focus.clone();
            canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                .absolute()
                .size_full()
        });

        div()
            .id("main-window")
            .track_focus(&self.focus)
            .cursor(self.cursor_style())
            .size_full()
            .relative()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(family)
            .text_size(px(font_size::UI))
            .line_height(px(line_height(font_size::UI)))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| this.on_drop(paths.paths(), window, cx)))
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
            .children(fader_input)
            .children(self.welcome.as_ref().map(|page| self.render_welcome(page, window, cx)))
            .child(menu_bar)
            .children(singer_flyout)
            .children(popups)
    }
}

impl MainWindow {
    /// The box typed text goes to: a track header's value box, else the singer flyout's search.
    fn input_box(&self) -> Option<&TextBox> {
        match (&self.fader_edit, &self.singer_flyout) {
            (Some(edit), _) => Some(&edit.text),
            (None, Some(flyout)) => Some(&flyout.search),
            (None, None) => None,
        }
    }

    fn input_box_mut(&mut self) -> Option<&mut TextBox> {
        match (&mut self.fader_edit, &mut self.singer_flyout) {
            (Some(edit), _) => Some(&mut edit.text),
            (None, Some(flyout)) => Some(&mut flyout.search),
            (None, None) => None,
        }
    }
}

/// Typed text and input method composition for the text box that is open: a track header's
/// value box or the singer flyout's search box.
impl EntityInputHandler for MainWindow {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        Some(self.input_box()?.text_for_range_utf16(range, adjusted_range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.input_box()?.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.input_box()?.marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text_box) = self.input_box_mut() {
            text_box.unmark_text();
            cx.notify();
        }
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text_box) = self.input_box_mut() {
            text_box.replace_text_in_range(range, text);
            if let Some(flyout) = self.singer_flyout.as_mut().filter(|_| self.fader_edit.is_none()) {
                flyout.scroll_x = 0.0;
            }
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text_box) = self.input_box_mut() {
            text_box.replace_and_mark_text_in_range(range, new_text, new_selected_range);
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let look = self.look();
        Some(self.input_box()?.bounds_for_range_utf16(range_utf16, element_bounds, window, &look))
    }

    fn character_index_for_point(&mut self, _: gpui::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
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
    fn the_fader_value_follows_the_pointer_over_the_track_less_ten_pixels_each_side() {
        let rect = Rect::new(100.0, 0.0, 116.0, 18.0);

        assert_eq!(Fader::Volume.value_at(rect, 110.0), -24.0);
        assert_eq!(Fader::Volume.value_at(rect, 158.0), -6.0);
        assert_eq!(Fader::Volume.value_at(rect, 206.0), 12.0);
        assert_eq!(Fader::Pan.value_at(rect, 300.0), 100.0);
    }
}

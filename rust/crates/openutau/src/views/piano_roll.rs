//! The detached piano roll: `PianoRollDetachedWindow` around `PianoRoll.axaml`, with the
//! `NotesViewModel` geometry and the `TrackBackground`, `TickBackground` and `NotesCanvas`
//! drawing. The document stays in the main window, which this view reads and observes.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openutau_render::RenderPhrase;

use gpui::{
    canvas, div, point, prelude::*, px, Context, Entity, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ScrollDelta, ScrollWheelEvent, WeakEntity, Window,
};
use openutau_core::ustx::{
    CurveSelection, NoteId, PartId, PitchPoint, UExpressionDescriptor, UExpressionType, UNote, UPart, UProject, UVoicePart,
};
use openutau_core::util::{music_math, note_presets, preferences};
use openutau_doc::commands::{
    AddNoteCommand, ChangeNoteLyricCommand, ChangePhonemeAliasCommand, KeyCommand, MoveNoteCommand, PasteCurveCommand, PhonemeDelta, PitchPointCommand, RemoveNoteCommand,
    ResizeNoteCommand,
    VibratoField, VibratoFieldCommand,
};
use openutau_doc::UCommand;

use crate::document::{has_range_selection, TrackMixCommand};
use crate::i18n::Strings;
use crate::state::{clamp, Point};
use crate::theme::{font_size, line_height, Theme};
use crate::views::chrome::{self, ScrollGeometry, ScrollPart, ScrollRange};
use crate::views::main_window::MainWindow;
use crate::views::menus;
use crate::views::lyric_box::{self, LyricBox, LyricKey, LyricTarget};
use crate::views::note_edit::{self, NoteEdit};
use crate::views::note_selection::NoteSelection;
use crate::views::notes_menu::{self, ContextItem, MenuAction};
use crate::views::{curve_edit, exp_edit, phoneme_edit, phonemes, pitch, pitch_draw, playback_note, portrait, split, vibrato, waveform};
use crate::views::{expressions, note_properties};
use crate::views::paint::{self, DrawList, DrawOp, Layer, Rect, TickGrid};
use crate::views::piano_roll_toolbar::{self, ToolbarButton, ToolbarItem, ToolbarState};

pub mod constants {
    pub const TICK_WIDTH_MAX: f64 = 640.0 / 480.0;
    pub const TICK_WIDTH_MIN: f64 = 4.0 / 480.0;
    pub const TICK_WIDTH_DEFAULT: f64 = 128.0 / 480.0;
    pub const MIN_TICKLINE_WIDTH: f64 = 12.0;
    pub const NOTE_HEIGHT_MAX: f64 = 128.0;
    pub const NOTE_HEIGHT_MIN: f64 = 8.0;
    pub const NOTE_HEIGHT_DEFAULT: f64 = 22.0;
    pub const MAX_TONE: i32 = 12 * 11;
    /// `TickCount` while no part is loaded, which is when the new window first gets its size.
    pub const UNLOADED_TICK_COUNT: i32 = 480 * 4;
    /// `NotesViewModel` starts with the view on these rows from the top.
    pub const TRACK_OFFSET_DEFAULT: f64 = (4 * 12 + 6) as f64;
}

use constants as pc;

/// The rows and columns of the PianoRoll.axaml grid: columns 60,*,24,Auto and rows
/// 24,24,24,*,Auto,150,4, with the expressions and note properties shown.
#[derive(Clone, Copy, Debug)]
pub struct PianoRollLayout {
    pub width: f32,
    pub height: f32,
    pub show_note_params: bool,
}

const KEYBOARD_WIDTH: f32 = 60.0;
const SIDE_WIDTH: f32 = 24.0;
/// Measured on the original: the `NotePropertiesControl` column.
const NOTE_PROPERTIES_WIDTH: f32 = 400.0;
const ROW: f32 = 24.0;
const SPLITTER_HEIGHT: f32 = 10.0;
const EXPRESSIONS_HEIGHT: f32 = 150.0;
const PROGRESS_HEIGHT: f32 = 4.0;
const PHONEME_HEIGHT: f32 = 60.0;
/// `ViewConstants.PianoRollTickWidthShowDetails`.
const TICK_WIDTH_SHOW_DETAILS: f64 = 64.0 / 480.0;
/// The `Rectangle` filled with `TrackAccentColor` left of the avatar, over rows 1 and 2.
const TRACK_ACCENT_WIDTH: f32 = 12.0;

impl PianoRollLayout {
    fn center_width(&self) -> f32 {
        let note_properties_width = if self.show_note_params { NOTE_PROPERTIES_WIDTH } else { 0.0 };
        (self.width - KEYBOARD_WIDTH - SIDE_WIDTH - note_properties_width).max(0.0)
    }

    fn notes_height(&self) -> f32 {
        (self.height - 3.0 * ROW - SPLITTER_HEIGHT - EXPRESSIONS_HEIGHT - PROGRESS_HEIGHT).max(60.0)
    }

    pub fn h_scroll(&self) -> Rect {
        Rect::new(KEYBOARD_WIDTH, ROW + 4.0, self.center_width(), ROW - 8.0)
    }

    pub fn timeline(&self) -> Rect {
        Rect::new(KEYBOARD_WIDTH, 2.0 * ROW, self.center_width(), ROW)
    }

    /// The `ViewScaler` in the side column of the timeline row.
    pub fn view_scaler(&self) -> Rect {
        Rect::new(KEYBOARD_WIDTH + self.center_width(), 2.0 * ROW, SIDE_WIDTH, ROW)
    }

    pub fn notes(&self) -> Rect {
        Rect::new(KEYBOARD_WIDTH, 3.0 * ROW, self.center_width(), self.notes_height())
    }

    pub fn keyboard(&self) -> Rect {
        Rect::new(0.0, 3.0 * ROW, KEYBOARD_WIDTH, self.notes_height())
    }

    pub fn v_scroll(&self) -> Rect {
        let notes = self.notes();
        Rect::new(notes.x + notes.w + 4.0, notes.y, SIDE_WIDTH - 8.0, notes.h)
    }

    pub fn expressions(&self) -> Rect {
        let notes = self.notes();
        Rect::new(KEYBOARD_WIDTH, notes.y + notes.h + SPLITTER_HEIGHT, self.center_width(), EXPRESSIONS_HEIGHT)
    }

    pub fn note_params_column(&self) -> Rect {
        Rect::new(KEYBOARD_WIDTH + self.center_width(), 0.0, SIDE_WIDTH, self.height)
    }

    pub fn note_properties(&self) -> Rect {
        let x = KEYBOARD_WIDTH + self.center_width() + SIDE_WIDTH;
        Rect::new(x, 0.0, NOTE_PROPERTIES_WIDTH, self.height - PROGRESS_HEIGHT)
    }
}

/// The geometry part of `NotesViewModel`. Ticks are relative to the open part.
pub struct NotesViewModel {
    pub part_id: PartId,
    pub bounds: (f64, f64),
    pub tick_width: f64,
    pub track_height: f64,
    pub tick_offset: f64,
    pub track_offset: f64,
    pub snap_div: i32,
    pub is_snap_on: bool,
    /// The `SnapDivMenu` choice: a division, or -2 and -3 for the automatic straight and
    /// triplet snap.
    pub user_snap_div: i32,
    /// The tick the part was opened at, centred once the view has its size.
    pending_center_tick: Option<i32>,
}

impl NotesViewModel {
    pub fn new(part_id: PartId, tick: i32) -> Self {
        NotesViewModel {
            part_id,
            bounds: (0.0, 0.0),
            tick_width: pc::TICK_WIDTH_DEFAULT,
            track_height: pc::NOTE_HEIGHT_DEFAULT,
            tick_offset: 0.0,
            track_offset: pc::TRACK_OFFSET_DEFAULT,
            snap_div: 4,
            is_snap_on: true,
            user_snap_div: -2,
            pending_center_tick: Some(tick),
        }
    }

    pub fn part<'a>(&self, project: &'a UProject) -> Option<&'a UVoicePart> {
        project.parts.iter().find(|p| p.id() == self.part_id).and_then(UPart::as_voice)
    }

    pub fn viewport_ticks(&self) -> f64 {
        self.bounds.0 / self.tick_width.max(crate::state::view_constants::TICK_WIDTH_MIN)
    }

    pub fn viewport_tracks(&self) -> f64 {
        self.bounds.1 / self.track_height
    }

    /// `TickCount`: to the end of the last voice part on the open part's track.
    fn tick_count(&self, project: &UProject, part: &UVoicePart) -> i32 {
        project
            .parts
            .iter()
            .filter_map(UPart::as_voice)
            .filter(|p| p.track_no == part.track_no)
            .map(UVoicePart::end)
            .max()
            .unwrap_or(part.end())
    }

    pub fn h_scroll_min(&self, part: &UVoicePart) -> f64 {
        -(part.position as f64)
    }

    pub fn h_scroll_max(&self, project: &UProject, part: &UVoicePart) -> f64 {
        let min = self.h_scroll_min(part);
        min.max((self.tick_count(project, part) - part.position) as f64 - self.viewport_ticks())
    }

    pub fn v_scroll_max(&self) -> f64 {
        (pc::MAX_TONE as f64 - self.viewport_tracks()).max(0.0)
    }

    fn clamp_tick_offset(&self, project: &UProject, part: &UVoicePart, tick_offset: f64) -> f64 {
        clamp(tick_offset, self.h_scroll_min(part), self.h_scroll_max(project, part))
    }

    /// The notes canvas was laid out: `Bounds` re-zooms both axes by 0.
    pub fn set_bounds(&mut self, project: &UProject, bounds: (f64, f64)) {
        if self.bounds == bounds {
            return;
        }
        self.bounds = bounds;
        self.on_x_zoomed(project, Point::default(), 0.0);
        self.on_y_zoomed(Point::default(), 0.0);
        if let Some(tick) = self.pending_center_tick.take() {
            self.center_on(project, tick);
        }
    }

    /// `LoadPartNotification` in an open window: the zoom stays as it is.
    pub fn load_part(&mut self, project: &UProject, part_id: PartId, tick: i32) {
        self.part_id = part_id;
        if self.pending_center_tick.is_some() {
            self.pending_center_tick = Some(tick);
        } else {
            self.center_on(project, tick);
        }
    }

    /// `LoadPartNotification`: centred on the tick, but within the part where it can be.
    fn center_on(&mut self, project: &UProject, tick: i32) {
        let Some(part) = self.part(project) else {
            return;
        };
        let tick_offset = (tick - part.position) as f64 - self.bounds.0 / self.tick_width / 2.0;
        let tick_offset = clamp(tick_offset, 0.0, (part.duration as f64 - self.viewport_ticks()).max(0.0));
        self.tick_offset = self.clamp_tick_offset(project, part, tick_offset);
    }

    pub fn on_x_zoomed(&mut self, project: &UProject, position: Point, delta: f64) {
        let Some(part) = self.part(project) else {
            return;
        };
        let recenter = !(self.tick_offset == self.h_scroll_min(part) && position.x < 0.1);
        let center = self.tick_offset + position.x * self.viewport_ticks();
        let tick_width = (self.tick_width * (1.0 + delta * 2.0)).clamp(pc::TICK_WIDTH_MIN, pc::TICK_WIDTH_MAX);
        let tick_count = match self.pending_center_tick {
            Some(_) => pc::UNLOADED_TICK_COUNT,
            None => self.tick_count(project, part).max(1),
        };
        self.tick_width = tick_width.max(self.bounds.0 / tick_count as f64);
        self.update_snap_div(project);
        let tick_offset = if recenter { center - position.x * self.viewport_ticks() } else { self.tick_offset };
        self.tick_offset = self.clamp_tick_offset(project, part, tick_offset);
    }

    pub fn on_y_zoomed(&mut self, position: Point, delta: f64) {
        let center = self.track_offset + position.y * self.viewport_tracks();
        let track_height = (self.track_height * (1.0 + delta * 2.0)).clamp(pc::NOTE_HEIGHT_MIN, pc::NOTE_HEIGHT_MAX);
        self.track_height = track_height.max(self.bounds.1 / pc::MAX_TONE as f64);
        let track_offset = center - position.y * self.viewport_tracks();
        self.track_offset = clamp(track_offset, 0.0, self.v_scroll_max());
    }

    /// `UpdateSnapDiv`.
    fn update_snap_div(&mut self, project: &UProject) {
        if self.user_snap_div > 0 {
            self.snap_div = self.user_snap_div;
            return;
        }
        let triplet = self.user_snap_div % 3 == 0;
        let (_, div) = music_math::get_snap_unit(project.resolution(), pc::MIN_TICKLINE_WIDTH / self.tick_width, triplet);
        self.snap_div = div;
    }

    /// `SnapDivText`: a chosen division as is, an automatic one in parentheses.
    pub fn snap_div_text(&self) -> String {
        if self.user_snap_div > 0 {
            format!("1/{}", self.snap_div)
        } else {
            format!("(1/{})", self.snap_div)
        }
    }

    pub fn set_tick_offset(&mut self, project: &UProject, tick_offset: f64) {
        if let Some(part) = self.part(project) {
            self.tick_offset = self.clamp_tick_offset(project, part, tick_offset);
        }
    }

    pub fn set_track_offset(&mut self, track_offset: f64) {
        self.track_offset = clamp(track_offset, 0.0, self.v_scroll_max());
    }

    /// `TickToneToPoint`.
    pub fn tick_tone_to_point(&self, tick: f64, tone: f64) -> (f64, f64) {
        (
            (tick - self.tick_offset) * self.tick_width,
            ((pc::MAX_TONE - 1) as f64 - tone - self.track_offset) * self.track_height,
        )
    }

    /// `TickBackground.SnapTicks`: the absolute ticks of the lines from the bar at the view's
    /// left through the bar after its right edge.
    fn snap_ticks(&self, project: &UProject, origin: i32) -> Vec<i32> {
        if self.tick_width <= 0.0 || self.snap_div <= 0 {
            return vec![];
        }
        let mut snap_unit = project.resolution() * 4 / self.snap_div;
        while (snap_unit as f64) * self.tick_width < pc::MIN_TICKLINE_WIDTH {
            snap_unit *= 2;
        }
        let min_line_tick = pc::MIN_TICKLINE_WIDTH / self.tick_width;
        let left_tick = self.tick_offset + origin as f64;
        let right_tick = left_tick + self.bounds.0 / self.tick_width;
        let time_axis = &project.time_axis;
        let (mut bar, _, _) = time_axis.tick_pos_to_bar_beat(left_tick.floor().max(0.0) as i32);
        let mut bar_tick = time_axis.bar_beat_to_tick_pos(bar, 0);
        let mut ticks = vec![];
        while (bar_tick as f64) <= right_tick {
            ticks.push(bar_tick);
            let time_sig = time_axis.time_signature_at_bar(bar);
            let next_bar_tick = time_axis.bar_beat_to_tick_pos(bar + 1, 0);
            let ticks_per_beat = project.resolution() * 4 * time_sig.beat_per_bar / time_sig.beat_unit;
            let ticks_per_line = crate::state::ticks_per_line(ticks_per_beat, snap_unit, min_line_tick, next_bar_tick - bar_tick);
            if next_bar_tick as f64 > left_tick {
                ticks.extend((bar_tick + ticks_per_line..next_bar_tick).step_by(ticks_per_line as usize));
            }
            bar_tick = next_bar_tick;
            bar += 1;
        }
        ticks.push(bar_tick);
        ticks
    }

    /// `TickToLineTick`: the snap lines around a tick of the open part, clamped to the lines
    /// in view.
    pub fn tick_to_line_tick(&self, project: &UProject, origin: i32, tick: i32) -> (i32, i32) {
        let snap_ticks = self.snap_ticks(project, origin);
        if snap_ticks.is_empty() {
            return (0, project.resolution());
        }
        if snap_ticks.len() <= 2 {
            return (tick, tick);
        }
        let index = match snap_ticks.binary_search(&(tick + origin)) {
            Ok(index) => index as i64,
            Err(insert_at) => insert_at as i64 - 1,
        };
        let index = index.clamp(0, snap_ticks.len() as i64 - 2) as usize;
        (snap_ticks[index] - origin, snap_ticks[index + 1] - origin)
    }

    /// `GetScrollValueDelta` for `PlaybackAutoScroll` 1 (stationary cursor) or 2 (page).
    pub fn auto_scroll_delta(&self, play_pos_x: f64, auto_scroll: i32, marker_margin: f64) -> f64 {
        let width = self.bounds.0;
        let ticks_per_pixel = if width != 0.0 { self.viewport_ticks() / width } else { 0.0 };
        let delta_pixels = if auto_scroll == 2 {
            let left_margin = (1.0 - marker_margin) * width;
            if play_pos_x > width {
                width - left_margin
            } else if play_pos_x < 0.0 {
                play_pos_x - left_margin
            } else {
                0.0
            }
        } else {
            let right_margin = marker_margin * width;
            if play_pos_x > right_margin {
                play_pos_x - right_margin
            } else if play_pos_x < 0.0 {
                play_pos_x
            } else {
                0.0
            }
        };
        delta_pixels * ticks_per_pixel
    }

    /// `ScrollIntoView`: the auto-scroll moves the view to a note out of it, and the view keeps
    /// 4 tones of margin around it.
    pub fn scroll_into_view(&mut self, project: &UProject, note: &UNote) {
        if (note.position as f64) < self.tick_offset || note.right_bound() as f64 > self.tick_offset + self.viewport_ticks() {
            let (auto_scroll, margin) = {
                let prefs = preferences::get();
                (prefs.playback_auto_scroll, prefs.play_pos_marker_margin)
            };
            let x = self.tick_tone_to_point(note.position as f64, 0.0).0;
            let offset = self.tick_offset + self.auto_scroll_delta(x, auto_scroll, margin);
            self.set_tick_offset(project, offset);
        }
        const TONE_MARGIN: f64 = 4.0;
        let note_offset = (pc::MAX_TONE - note.tone - 1) as f64;
        if note_offset < self.track_offset + TONE_MARGIN {
            self.track_offset = (note_offset - TONE_MARGIN).max(0.0);
        } else if note_offset > self.track_offset + self.viewport_tracks() - TONE_MARGIN {
            self.track_offset = (note_offset + TONE_MARGIN - self.viewport_tracks()).min(self.v_scroll_max());
        }
    }

    /// `FocusNote`: the note at the centre of the view.
    pub fn focus_note(&mut self, project: &UProject, note: &UNote) {
        self.set_tick_offset(project, note.position as f64 + note.duration as f64 * 0.5 - self.viewport_ticks() * 0.5);
        self.track_offset = clamp((pc::MAX_TONE - note.tone + 2) as f64 - self.viewport_tracks() * 0.5, 0.0, self.v_scroll_max());
    }
}

pub struct PianoRoll {
    main: WeakEntity<MainWindow>,
    pub vm: NotesViewModel,
    focus: FocusHandle,
    title: String,
    drag: Option<Drag>,
    /// `CurveViewModel.CurveToolIndex`.
    curve_tool: usize,
    selection: Vec<NoteId>,
    panel_note: RefCell<Option<UNote>>,
    lyric_box: Option<LyricBox>,
    /// `NoteEditState.ctrlHeld` and `altHeld`, from the last pointer event.
    ctrl_held: bool,
    alt_held: bool,
    /// The open `SnapDivMenu`, `KeyMenu` or notes context menu, with its open submenus.
    popups: Vec<MenuPopup>,
    /// `CurveViewModel.selection`.
    curve_selection: CurveSelection,
    /// The play position in absolute ticks, as of the last change that was not waiting for
    /// rendering, and the count of changes seen.
    play_pos_tick: i32,
    play_pos_changes_seen: u64,
    waveform: RefCell<waveform::WaveformEnvelope>,
    final_pitch_cache: RefCell<Option<((PartId, u64), Vec<Arc<RenderPhrase>>)>>,
    singer_images: portrait::SingerImages,
    playback_note: playback_note::PlaybackHighlight,
    highlight_last_frame: Instant,
    highlight_timer: Option<gpui::Task<()>>,
    highlight_timer_running: bool,
    /// The pointer in window coordinates, where the value tip follows it.
    value_tip_pointer: (f32, f32),
    /// `NoteSelectionViewModel.IsReversed`: the selection's head is its first note.
    selection_reversed: bool,
    /// The open part's phoneme whose text box is under the pointer.
    mouseover_phoneme: Option<usize>,
    alias_error_tip: Option<String>,
    /// The top menu header whose submenu is open.
    bar_menu: Option<usize>,
    /// `keyboardSplitState`: the split S started, following the pointer until S is released.
    keyboard_split: Option<split::SplitState>,
    /// `splitKeyHeld`: S auto-repeats while held, and only the first press splits.
    split_key_held: bool,
}

struct MenuPopup {
    items: Vec<ContextItem>,
    x: f32,
    y: f32,
    highlighted: Option<usize>,
    kind: menus::PopupKind,
}

impl MenuPopup {
    fn context(items: Vec<ContextItem>, x: f32, y: f32) -> Self {
        MenuPopup { items, x, y, highlighted: None, kind: menus::PopupKind::Context }
    }

    fn entries(&self) -> Vec<menus::MenuEntry> {
        self.items.iter().map(ContextItem::entry).collect()
    }
}

enum Drag {
    Thumb { horizontal: bool, start: f32, start_value: f64 },
    Pan { last: (f32, f32) },
    /// The note edit states hold an undo group open until the button is released.
    Draw { note_id: Option<NoteId> },
    Move(note_edit::MoveState),
    Resize(note_edit::ResizeState),
    Erase { right: bool },
    /// Points are relative to the notes canvas.
    Select { start: (f64, f64), current: (f64, f64), temp: Vec<NoteId> },
    PanelSlider(note_properties::SliderHit),
    PitchPoint(pitch::PitchPointEdit),
    Vibrato(vibrato::VibratoHit),
    Split(split::SplitState),
    /// Points are relative to the expression canvas.
    Exp(exp_edit::ExpEdit),
    PitchDraw(pitch_draw::DrawPitch),
    PitchSmoothen { overwrite: bool },
    PitchReset { last: (f64, f64) },
    /// Stays after the release while an S-curve or sine is being adjusted.
    PitchCurve(pitch_draw::PitchCurve),
    /// Points are relative to the expression canvas.
    CurveSelect(curve_edit::CurveSelect),
    CurveTransform(curve_edit::CurveTransform),
    /// Points are relative to the phoneme band.
    Phoneme(phoneme_edit::PhonemeEdit),
    PhonemeReset,
}

impl Drag {
    fn holds_undo_group(&self) -> bool {
        matches!(
            self,
            Drag::Draw { .. }
                | Drag::Move(_)
                | Drag::Resize(_)
                | Drag::Erase { .. }
                | Drag::PanelSlider(_)
                | Drag::PitchPoint(_)
                | Drag::Vibrato(_)
                | Drag::Split(_)
                | Drag::Exp(_)
                | Drag::PitchDraw(_)
                | Drag::PitchSmoothen { .. }
                | Drag::PitchReset { .. }
                | Drag::PitchCurve(_)
                | Drag::CurveTransform(_)
                | Drag::Phoneme(_)
                | Drag::PhonemeReset
        )
    }
}

impl PianoRoll {
    pub fn new(main: &Entity<MainWindow>, part_id: PartId, tick: i32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(main, |this, main, cx| {
            let tick = this.play_pos_tick;
            this.follow_play_pos(&main, cx);
            let show_effects = {
                let prefs = preferences::get();
                prefs.show_playback_note_highlight || prefs.show_playback_note_bounce
            };
            if this.play_pos_tick != tick && show_effects {
                this.update_playback_highlight(true, cx);
            }
            cx.notify();
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus);
        let (play_pos_tick, play_pos_changes_seen) = {
            let main = main.read(cx);
            (main.doc().play_pos_tick, main.play_pos_changes().0)
        };
        PianoRoll {
            main: main.downgrade(),
            vm: NotesViewModel::new(part_id, tick),
            focus,
            title: String::new(),
            drag: None,
            curve_tool: 1,
            selection: vec![],
            panel_note: RefCell::new(None),
            lyric_box: None,
            ctrl_held: false,
            alt_held: false,
            popups: Vec::new(),
            curve_selection: CurveSelection::default(),
            play_pos_tick,
            play_pos_changes_seen,
            waveform: RefCell::default(),
            final_pitch_cache: RefCell::default(),
            singer_images: portrait::SingerImages::default(),
            playback_note: playback_note::PlaybackHighlight::default(),
            highlight_last_frame: Instant::now(),
            highlight_timer: None,
            highlight_timer_running: false,
            value_tip_pointer: (0.0, 0.0),
            selection_reversed: false,
            mouseover_phoneme: None,
            alias_error_tip: None,
            bar_menu: None,
            keyboard_split: None,
            split_key_held: false,
        }
    }

    /// `SetPlayPosTickNotification`: `SetPlayPos`, then `MaybeAutoScroll` unless it pauses.
    fn follow_play_pos(&mut self, main: &Entity<MainWindow>, cx: &mut Context<Self>) {
        let main = main.read(cx);
        let (count, change) = main.play_pos_changes();
        if count == self.play_pos_changes_seen {
            return;
        }
        self.play_pos_changes_seen = count;
        let Some(change) = change else {
            return;
        };
        if !change.waiting_rendering {
            self.play_pos_tick = change.tick;
        }
        let (auto_scroll, marker_margin, lock_start_time) = {
            let prefs = preferences::get();
            (prefs.playback_auto_scroll, prefs.play_pos_marker_margin, prefs.lock_start_time)
        };
        if auto_scroll == 0 || (change.pause && lock_start_time != 1) {
            return;
        }
        let project = main.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let play_pos_x = self.play_pos_x(part);
        let delta = self.vm.auto_scroll_delta(play_pos_x, auto_scroll, marker_margin);
        self.vm.set_tick_offset(project, self.vm.tick_offset + delta);
    }

    /// `UpdatePlaybackHighlight`: steps the animation and keeps a 30 fps timer while it runs.
    /// Returns whether it still runs.
    fn update_playback_highlight(&mut self, seek: bool, cx: &mut Context<Self>) -> bool {
        let Some(main) = self.main.upgrade() else {
            return false;
        };
        let (show_highlight, show_bounce) = {
            let prefs = preferences::get();
            (prefs.show_playback_note_highlight, prefs.show_playback_note_bounce)
        };
        let now = Instant::now();
        let dt = now.duration_since(self.highlight_last_frame).as_secs_f32();
        self.highlight_last_frame = now;
        let main = main.read(cx);
        let target = if (!show_highlight && !show_bounce) || !main.playback().is_playing() {
            None
        } else if seek || self.playback_note.active().is_none() {
            let project = main.doc().project();
            self.vm.part(project).and_then(|part| playback_note::find_note_at_tick(project, part, self.play_pos_tick - part.position))
        } else {
            self.playback_note.active()
        };
        let (changed, running) = self.playback_note.step(target, dt, show_highlight, show_bounce);
        if running && !self.highlight_timer_running {
            self.highlight_timer_running = true;
            self.highlight_timer = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_millis(playback_note::FRAME_MS)).await;
                let running = this.update(cx, |this, cx| this.update_playback_highlight(false, cx)).unwrap_or(false);
                if !running {
                    _ = this.update(cx, |this, _| this.highlight_timer_running = false);
                    break;
                }
            }));
        }
        if changed {
            cx.notify();
        }
        running
    }

    /// `PhonemeCanvasPointerMoved` without an edit: the phoneme text box under the pointer is
    /// outlined, and an erroneous one shows the first line of its error in the value tip.
    fn update_alias_hover(&mut self, (x, y): (f32, f32), window: &Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else {
            return;
        };
        let main = main.read(cx);
        let project = main.doc().project();
        let band = Self::phoneme_band(window);
        let hit = if preferences::get().show_phoneme && band.contains(x, y) {
            self.alias_at(main, ((x - band.x) as f64, (y - band.y) as f64), window)
        } else {
            None
        };
        let error_tip = hit.and_then(|index| {
            let phoneme = self.vm.part(project)?.phonemes.get(index)?;
            let message = phoneme.error_message.as_deref().filter(|_| phoneme.error)?;
            let brief = message.lines().next().unwrap_or_default();
            Some(format!("{brief}\n({})", main.strings().get("phoneme.show.error")))
        });
        if hit != self.mouseover_phoneme || error_tip != self.alias_error_tip {
            self.mouseover_phoneme = hit;
            self.alias_error_tip = error_tip;
            cx.notify();
        }
    }

    /// The `PhonemeCanvas`: the 60 px band at the bottom of the notes canvas.
    fn phoneme_band(window: &Window) -> Rect {
        let notes = Self::layout(window).notes();
        Rect::new(notes.x, notes.y + notes.h - PHONEME_HEIGHT, notes.w, PHONEME_HEIGHT)
    }

    /// `HitTestAlias`, at a point relative to the phoneme band.
    fn alias_at(&self, main: &MainWindow, point: (f64, f64), window: &Window) -> Option<usize> {
        let project = main.doc().project();
        let family = main.family();
        let measure = |text: &str, _bold: bool| menus::measure_text(window, text, phonemes::TEXT_SIZE, family);
        phonemes::hit_alias(&self.vm, project, self.vm.part(project)?, point, &measure)
    }

    /// The `ValueTip` text of the edit in progress, `None` for the edits that hide it.
    fn value_tip_text(&self, project: &UProject, strings: &Strings) -> Option<String> {
        if self.drag.is_none() {
            return self.alias_error_tip.clone();
        }
        let part = self.vm.part(project)?;
        if let Some(Drag::Phoneme(edit)) = &self.drag {
            return edit.value_tip(strings, project, part);
        }
        let note = |id: NoteId| part.notes.iter().find(|n| n.id == id);
        let duration = |id: NoteId| note(id).map_or_else(String::new, |n| n.duration.to_string());
        match self.drag.as_ref()? {
            Drag::Draw { note_id } => Some(note_id.map(duration).unwrap_or_default()),
            Drag::Resize(state) => Some(duration(state.note_id)),
            Drag::Split(state) => Some(duration(state.note_id)),
            Drag::PitchPoint(edit) => {
                let point = note(edit.note_id).and_then(|n| n.pitch.data.get(edit.index));
                Some(point.map_or_else(String::new, |p| format!("{:.1}ms, {:.0}cent", p.x, p.y * 10.0)))
            }
            Drag::Vibrato(hit) => {
                let vibrato = &note(hit.note_id)?.vibrato;
                match hit.handle {
                    vibrato::VibratoHandle::Toggle => None,
                    vibrato::VibratoHandle::Start => Some(format!("{:.0}%", vibrato.length())),
                    vibrato::VibratoHandle::FadeIn => Some(format!("{:.0}%", vibrato.fade_in())),
                    vibrato::VibratoHandle::FadeOut => Some(format!("{:.0}%", vibrato.fade_out())),
                    vibrato::VibratoHandle::Depth => Some(format!("{:.1}", vibrato.depth())),
                    vibrato::VibratoHandle::Period => Some(format!("{:.1}ms", vibrato.period())),
                    vibrato::VibratoHandle::Shift { .. } => Some(format!("{:.0}%", vibrato.shift())),
                }
            }
            Drag::PitchCurve(curve) => Some(curve.value_tip()),
            Drag::CurveTransform(transform) => Some(transform.value_tip.clone().unwrap_or_default()),
            _ => None,
        }
    }

    /// `PlayPosX`.
    fn play_pos_x(&self, part: &UVoicePart) -> f64 {
        self.vm.tick_tone_to_point((self.play_pos_tick - part.position) as f64, 0.0).0
    }

    /// Opens another part in this window, as a later double click does.
    pub fn load_part(&mut self, part_id: PartId, tick: i32, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else {
            return;
        };
        self.vm.load_part(main.read(cx).doc().project(), part_id, tick);
        self.selection.clear();
    }

    fn layout(window: &Window) -> PianoRollLayout {
        let size = window.viewport_size();
        PianoRollLayout { width: f32::from(size.width), height: f32::from(size.height), show_note_params: preferences::get().show_note_params }
    }

    fn h_range(&self, project: &UProject) -> Option<(ScrollRange, f64)> {
        let part = self.vm.part(project)?;
        let min = self.vm.h_scroll_min(part);
        let max = self.vm.h_scroll_max(project, part);
        Some((ScrollRange { value: self.vm.tick_offset - min, max: max - min, viewport: self.vm.viewport_ticks() }, min))
    }

    fn v_range(&self) -> ScrollRange {
        ScrollRange { value: self.vm.track_offset, max: self.vm.v_scroll_max(), viewport: self.vm.viewport_tracks() }
    }

    fn on_toolbar_click(&mut self, item: &ToolbarItem, project: &UProject, strings: &crate::i18n::Strings) {
        match item.button {
            ToolbarButton::Snap => self.vm.is_snap_on = !self.vm.is_snap_on,
            ToolbarButton::SnapDiv => {
                let mut items = vec![
                    ContextItem::new(strings.get("pianoroll.toggle.snap.auto"), Some(MenuAction::SnapDiv(-2))),
                    ContextItem::new(strings.get("pianoroll.toggle.snap.autotriplet"), Some(MenuAction::SnapDiv(-3))),
                ];
                for div in music_math::get_snap_divs(project.resolution()) {
                    items.push(ContextItem::new(format!("1/{div}"), Some(MenuAction::SnapDiv(div))));
                }
                self.open_toolbar_popup(item, items);
            }
            ToolbarButton::Key => {
                let items = music_math::KEYS_IN_OCTAVE
                    .iter()
                    .enumerate()
                    .map(|(index, key)| ContextItem::new(format!("1={}", key.0), Some(MenuAction::Key(index as i32))))
                    .collect();
                self.open_toolbar_popup(item, items);
            }
            _ => {
                piano_roll_toolbar::toggle(item.button, &mut preferences::get_mut());
                preferences::save();
            }
        }
    }

    /// A `ContextMenu` placed `BottomEdgeAlignedLeft` under its toolbar button.
    fn open_toolbar_popup(&mut self, button: &ToolbarItem, items: Vec<ContextItem>) {
        self.bar_menu = None;
        self.popups = vec![MenuPopup::context(items, button.rect.x, button.rect.y + button.rect.h)];
    }

    /// Opens the submenu of the top menu header at `index`, under the header, or runs the
    /// headers that have none.
    fn open_bar_menu(&mut self, index: usize, header_x: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else {
            return;
        };
        let items = {
            let main_window = main.read(cx);
            let strings = main_window.strings();
            let (can_undo, undo_key) = main_window.doc().undo_state();
            let (can_redo, redo_key) = main_window.doc().redo_state();
            let (undo, redo) = (strings.get("menu.edit.undo"), strings.get("menu.edit.redo"));
            let state = notes_menu::MenuBarState {
                can_undo,
                can_redo,
                undo_text: undo_key.map_or_else(|| undo.to_string(), |key| format!("{undo}: {}", strings.get(&key))),
                // `SetUndoState` puts two spaces after the redo colon.
                redo_text: redo_key.map_or_else(|| redo.to_string(), |key| format!("{redo}:  {}", strings.get(&key))),
            };
            notes_menu::menu_bar_items(strings, index, &state, &preferences::get())
        };
        let Some(items) = items else {
            self.popups.clear();
            self.bar_menu = None;
            let action = if index == 3 { MenuAction::EditLyrics } else { MenuAction::Dialog(notes_menu::PendingDialog::NoteDefaults) };
            self.run_menu_action(&main, action, window, cx);
            cx.notify();
            return;
        };
        self.bar_menu = Some(index);
        self.popups = vec![MenuPopup { items, x: header_x, y: MENU_BAR_MARGIN + MENU_BAR_HEIGHT, highlighted: None, kind: menus::PopupKind::Menu }];
        cx.notify();
    }

    fn close_popups(&mut self) {
        self.popups.clear();
        self.bar_menu = None;
    }

    fn on_popup_hover(&mut self, level: usize, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.popups.get(level).is_none_or(|popup| popup.highlighted == Some(index) || popup.items[index].separator) {
            return;
        }
        self.popups.truncate(level + 1);
        let popup = &mut self.popups[level];
        popup.highlighted = Some(index);
        let children = popup.items[index].children.clone();
        if !children.is_empty() && popup.items[index].enabled {
            let family = self.main.upgrade().map_or("", |main| main.read(cx).family());
            let layout = menus::popup_layout(window, &popup.entries(), family, popup.kind);
            let above: f32 = popup.items[..index].iter().map(|item| if item.separator { menus::SEPARATOR_HEIGHT } else { menus::ITEM_HEIGHT }).sum();
            let (x, y) = (popup.x + layout.width, popup.y + above);
            let kind = popup.kind;
            self.popups.push(MenuPopup { items: children, x, y, highlighted: None, kind });
        }
        cx.notify();
    }

    /// The menu's keyboard navigation: the arrows move through the innermost menu and in and
    /// out of submenus, and Enter runs the item, as `OnSnapDivKeyDown` and `OnKeyKeyDown` do.
    fn on_popup_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let level = self.popups.len() - 1;
        let popup = &mut self.popups[level];
        let count = popup.items.len();
        if count == 0 {
            return;
        }
        let current = popup.highlighted;
        let step = |from: usize, forward: bool| {
            let mut index = from;
            for _ in 0..count {
                index = if forward { (index + 1) % count } else { (index + count - 1) % count };
                if !popup.items[index].separator {
                    break;
                }
            }
            index
        };
        match key {
            "down" => popup.highlighted = Some(current.map_or(0, |i| step(i, true))),
            "up" => popup.highlighted = Some(current.map_or(count - 1, |i| step(i, false))),
            "enter" | "right" => {
                let Some(index) = current else {
                    return;
                };
                if !popup.items[index].children.is_empty() {
                    popup.highlighted = None;
                    self.on_popup_hover(level, index, window, cx);
                    if let Some(submenu) = self.popups.get_mut(level + 1) {
                        submenu.highlighted = Some(0);
                    }
                } else if key == "enter" {
                    self.on_popup_click(level, index, window, cx);
                }
            }
            "left" if level > 0 => _ = self.popups.pop(),
            "escape" => {
                self.popups.pop();
                if self.popups.is_empty() {
                    self.bar_menu = None;
                }
            }
            _ => {}
        }
    }

    /// Runs the clicked item's command and closes the menu; a submenu's header stays open.
    fn on_popup_click(&mut self, level: usize, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.popups.get(level).and_then(|popup| popup.items.get(index)) else {
            return;
        };
        if !item.children.is_empty() || !item.is_runnable() {
            return;
        }
        let action = item.action.clone();
        self.close_popups();
        if let (Some(action), Some(main)) = (action, self.main.upgrade()) {
            self.run_menu_action(&main, action, window, cx);
        }
        cx.notify();
    }

    fn run_menu_action(&mut self, main: &Entity<MainWindow>, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        let part_id = self.vm.part_id;
        let project = main.read(cx).doc().project();
        let single = |name_key: &'static str, command: Box<dyn UCommand>| {
            move |main: &mut MainWindow| {
                main.start_undo_group(name_key);
                main.execute(command);
                main.end_undo_group();
            }
        };
        match action {
            MenuAction::SnapDiv(div) => {
                self.vm.user_snap_div = div;
                self.vm.update_snap_div(project);
            }
            MenuAction::Key(key) => {
                let edit = single("command.project.key", Box::new(KeyCommand::new(project, key)));
                main.update(cx, |main, _| edit(main));
            }
            MenuAction::PitchShape { note_id, index, shape } => {
                let edit = single("command.pitch.editpoint", Box::new(PitchPointCommand::change_shape(project, part_id, note_id, index, shape)));
                main.update(cx, |main, _| edit(main));
            }
            MenuAction::PitchSnap { note_id } => {
                let edit = single("command.pitch.editpoint", Box::new(PitchPointCommand::toggle_snap(project, part_id, note_id)));
                main.update(cx, |main, _| edit(main));
            }
            MenuAction::PitchDelete { note_id, index } => {
                let edit = single("command.pitch.delete", Box::new(PitchPointCommand::delete(project, part_id, note_id, index)));
                main.update(cx, |main, _| edit(main));
            }
            MenuAction::PitchAdd { note_id, index, x, y } => {
                let point = PitchPoint::new(x, y, note_presets::current().default_pitch_shape());
                let edit = single("command.pitch.add", Box::new(PitchPointCommand::add(part_id, note_id, point, index)));
                main.update(cx, |main, _| edit(main));
            }
            MenuAction::NoteCopy | MenuAction::Cut => {
                let cut = action == MenuAction::Cut;
                if let Some(abbr) = self.selected_curve(project) {
                    let selection = self.curve_selection.clone();
                    let reset = PasteCurveCommand::line(project, part_id, &abbr, selection.start_point, selection.end_point);
                    main.update(cx, |main, _| {
                        main.edit_doc(|doc| doc.curves_clipboard = Some(selection));
                        if cut {
                            single("command.exp.reset", Box::new(reset))(main);
                        }
                    });
                    return;
                }
                let Some(part) = self.vm.part(project) else {
                    return;
                };
                let notes: Vec<UNote> = self.selected_notes(part).into_iter().cloned().collect();
                if !notes.is_empty() {
                    main.update(cx, |main, _| main.edit_doc(|doc| doc.notes_clipboard = Some(notes)));
                    if cut {
                        self.run_menu_action(main, MenuAction::NoteDelete, window, cx);
                    }
                }
            }
            MenuAction::Paste => {
                let has_notes = main.read(cx).doc().notes_clipboard.as_ref().is_some_and(|notes| !notes.is_empty());
                if has_notes {
                    self.paste_notes(main, false, cx);
                } else {
                    self.paste_curve(main, cx);
                }
            }
            MenuAction::PastePlain => self.paste_notes(main, true, cx),
            MenuAction::Undo => main.update(cx, |main, _| main.undo()),
            MenuAction::Redo => main.update(cx, |main, _| main.redo()),
            MenuAction::SelectAll => {
                self.selection = self.vm.part(project).map(|part| part.notes.iter().map(|n| n.id).collect()).unwrap_or_default();
                self.selection_reversed = false;
            }
            MenuAction::Singers => main.update(cx, |main, cx| main.open_singers(window, cx)),
            MenuAction::Pref(toggle) => {
                let mut prefs = preferences::get_mut();
                let value = toggle.value(&mut prefs);
                *value = !*value;
                drop(prefs);
                preferences::save();
            }
            MenuAction::DegreeStyle(style) => {
                preferences::get_mut().degree_style = style;
                preferences::save();
            }
            MenuAction::LockStartTime(mode) => {
                preferences::get_mut().lock_start_time = mode;
                preferences::save();
            }
            MenuAction::PlaybackAutoScroll(mode) => {
                preferences::get_mut().playback_auto_scroll = mode;
                preferences::save();
            }
            MenuAction::FullScreen => window.toggle_fullscreen(),
            MenuAction::EditLyrics => {
                let selection = self.selection.clone();
                main.update(cx, |main, cx| main.edit_lyrics(part_id, &selection, window, cx));
            }
            MenuAction::Dialog(dialog) => log::warn!("The piano roll's {dialog:?} dialog is not ported yet"),
            MenuAction::NoteDelete => {
                if !self.selection.is_empty() {
                    let edit = single("command.note.delete", Box::new(RemoveNoteCommand::new(part_id, std::mem::take(&mut self.selection))));
                    main.update(cx, |main, _| edit(main));
                }
            }
            MenuAction::NoteMerge => {
                let Some(part) = self.vm.part(project) else {
                    return;
                };
                let commands = merge_commands(project, part, &self.selected_notes(part));
                main.update(cx, |main, _| {
                    main.start_undo_group("command.note.edit");
                    for command in commands {
                        main.execute(command);
                    }
                    main.end_undo_group();
                });
            }
            MenuAction::Batch(kind) => {
                let selected = self.vm.part(project).map(|part| self.selected_notes(part).iter().map(|n| n.id).collect::<Vec<_>>()).unwrap_or_default();
                let edit = kind.edit();
                main.update(cx, |main, _| main.edit_doc(|doc| edit.run(doc, part_id, &selected)));
            }
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.value_tip_pointer = (f32::from(event.position.x), f32::from(event.position.y));
        // A press outside the open menu only dismisses it.
        if !self.popups.is_empty() {
            self.close_popups();
            cx.notify();
            return;
        }
        if self.keyboard_split.is_some() {
            return;
        }
        let layout = Self::layout(window);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let Some(main) = self.main.upgrade() else {
            return;
        };
        let selector_column = Rect::new(0.0, layout.expressions().y, KEYBOARD_WIDTH, layout.expressions().h);
        if event.button == MouseButton::Left && preferences::get().show_expressions {
            if let Some(index) = expressions::selector_at(selector_column, x, y) {
                self.select_expression(&main, index, cx);
                return;
            }
        }
        // The adjusting curve holds the pointer: a left press applies it, a right press cancels
        // it, and either goes on as a new press.
        if matches!(&self.drag, Some(Drag::PitchCurve(curve)) if curve.is_adjusting()) {
            self.finish_pitch_curve(&main, event.button == MouseButton::Left, cx);
        }
        if let Some(lyric_box) = &self.lyric_box {
            if lyric_box::bounds(lyric_box, layout.notes()).contains(x, y) {
                if let Some(index) = lyric_box::suggestion_at(lyric_box, layout.notes(), x, y) {
                    self.end_lyric_edit(&main, Some(index), cx);
                    cx.notify();
                }
                return;
            }
            self.lyric_box = None;
        }
        let project = main.read(cx).doc().project();
        if event.button == MouseButton::Middle && layout.notes().contains(x, y) {
            self.drag = Some(Drag::Pan { last: (x, y) });
            return;
        }
        let band = Self::phoneme_band(window);
        let pressed_phonemes = preferences::get().show_phoneme && band.contains(x, y);
        if pressed_phonemes && matches!(event.button, MouseButton::Left | MouseButton::Right) {
            self.on_phoneme_press(&main, event, ((x - band.x) as f64, (y - band.y) as f64), window, cx);
            cx.notify();
            return;
        }
        let exp_area = layout.expressions();
        if exp_area.contains(x, y) && matches!(event.button, MouseButton::Left | MouseButton::Right) && self.drag.is_none() {
            let right = event.button == MouseButton::Right;
            let tool = (0..expressions::CURVE_TOOLS.len()).find(|&i| expressions::curve_tool_rect(exp_area, i).contains(x, y));
            match tool {
                Some(index) if !right => self.curve_tool = index,
                _ => {
                    let point = ((x - exp_area.x) as f64, (y - exp_area.y) as f64);
                    self.begin_exp_edit(&main, exp_area, right, event.modifiers, point, cx);
                }
            }
            cx.notify();
            return;
        }
        let notes = layout.notes();
        if event.button == MouseButton::Right && notes.contains(x, y) && self.drag.is_none() {
            let point = ((x - notes.x) as f64, (y - notes.y) as f64);
            self.begin_right_press(&main, point, event.modifiers, (x, y), cx);
            cx.notify();
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        let show_note_params = preferences::get().show_note_params;
        let items = Self::toolbar_items(main.read(cx), &layout, window, show_note_params);
        // The note properties column covers the toolbar buttons that overflow into it.
        let covered_by_column = |x: f32| show_note_params && x >= layout.note_params_column().x;
        let hit = items
            .iter()
            .find(|item| item.rect.contains(x, y) && (matches!(item.button, ToolbarButton::NoteParams) || !covered_by_column(x)));
        if let Some(item) = hit {
            let main_window = main.read(cx);
            self.on_toolbar_click(item, main_window.doc().project(), main_window.strings());
            cx.notify();
            return;
        }
        if let Some((range, min)) = self.h_range(project) {
            let geometry = ScrollGeometry::new(layout.h_scroll(), true, range);
            if let Some(part) = geometry.hit(x, y) {
                let small = self.vm.viewport_ticks() / 8.0;
                let value = match part {
                    ScrollPart::LineUp => range.value - small,
                    ScrollPart::LineDown => range.value + small,
                    ScrollPart::PageUp => range.value - range.viewport,
                    ScrollPart::PageDown => range.value + range.viewport,
                    ScrollPart::Thumb => {
                        self.drag = Some(Drag::Thumb { horizontal: true, start: x, start_value: range.value });
                        return;
                    }
                };
                self.vm.set_tick_offset(project, value + min);
                cx.notify();
                return;
            }
        }
        let range = self.v_range();
        let geometry = ScrollGeometry::new(layout.v_scroll(), false, range);
        if let Some(part) = geometry.hit(x, y) {
            let small = self.vm.viewport_tracks() / 8.0;
            let value = match part {
                ScrollPart::LineUp => range.value - small,
                ScrollPart::LineDown => range.value + small,
                ScrollPart::PageUp => range.value - range.viewport,
                ScrollPart::PageDown => range.value + range.viewport,
                ScrollPart::Thumb => {
                    self.drag = Some(Drag::Thumb { horizontal: false, start: y, start_value: range.value });
                    return;
                }
            };
            self.vm.set_track_offset(value);
            cx.notify();
            return;
        }
        if show_note_params && layout.note_properties().contains(x, y) {
            self.begin_panel_edit(&main, &layout, x, y, cx);
            cx.notify();
            return;
        }
        let notes = layout.notes();
        if notes.contains(x, y) {
            let point = ((x - notes.x) as f64, (y - notes.y) as f64);
            if event.click_count >= 2 {
                self.on_notes_double_click(&main, point, event.modifiers.modified(), cx);
                cx.notify();
                return;
            }
            self.begin_note_edit(&main, point, event.modifiers, cx);
            cx.notify();
        }
    }

    /// `NotesCanvasDoubleTapped`: ends the edit the first click started, then opens the lyric
    /// box on the note.
    fn on_notes_double_click(&mut self, main: &Entity<MainWindow>, (x, y): (f64, f64), modified: bool, cx: &mut Context<Self>) {
        self.end_note_edit(main, cx);
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        if modified {
            return;
        }
        if let Some(hit) = note_edit::hit_note(&self.vm, part, x, y) {
            self.lyric_box = LyricBox::show(project, part, LyricTarget::Note(hit.note_id));
        }
    }

    /// `PhonemeCanvasPointerPressed`, with `PhonemeCanvasDoubleTapped` on a second click.
    fn on_phoneme_press(&mut self, main: &Entity<MainWindow>, event: &MouseDownEvent, point: (f64, f64), window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_some() {
            return;
        }
        let m = event.modifiers;
        let only = |control: bool, alt: bool| m.control == control && m.alt == alt && !m.shift && !m.platform;
        let left = event.button == MouseButton::Left;
        if only(false, false) {
            let project = main.read(cx).doc().project();
            let other = self.vm.part(project).and_then(|part| phonemes::hit_other_part_phoneme(&self.vm, project, part, point));
            if let Some(other) = other {
                self.open_other_part(main, other, cx);
            }
        }
        if !left {
            self.start_phoneme_edit(main, Drag::PhonemeReset, Some("command.phoneme.reset"), point, window, cx);
            return;
        }
        let alias = self.alias_at(main.read(cx), point, window);
        if event.click_count >= 2 {
            let project = main.read(cx).doc().project();
            if let (Some(index), Some(part)) = (alias, self.vm.part(project)) {
                self.lyric_box = LyricBox::show(project, part, LyricTarget::Phoneme(index));
                return;
            }
        }
        if only(true, false) && alias.is_some() {
            // `GotoOtoNotification` has no receiver in the singers dialog yet, so this only opens it.
            main.update(cx, |main, cx| main.open_singers(window, cx));
            return;
        }
        if only(false, true) {
            let project = main.read(cx).doc().project();
            let error = alias
                .and_then(|index| self.vm.part(project)?.phonemes.get(index))
                .filter(|phoneme| phoneme.error)
                .and_then(|phoneme| phoneme.error_message.clone());
            if let Some(message) = error {
                let look = main.read(cx).look();
                crate::views::dialogs::message_box::show_error(window, cx, look, &anyhow::anyhow!(message), "");
                return;
            }
        }
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let edit = phonemes::hit_phoneme(&self.vm, project, part, point).and_then(|hit| phoneme_edit::PhonemeEdit::begin(part, hit, point.0));
        if let Some(edit) = edit {
            // The attack and release states name no undo group.
            let name_key = match edit.kind {
                phoneme_edit::PhonemeEditKind::Delta(PhonemeDelta::AttackTime | PhonemeDelta::ReleaseTime) => None,
                _ => Some("command.phoneme.edit"),
            };
            self.start_phoneme_edit(main, Drag::Phoneme(edit), name_key, point, window, cx);
        }
    }

    /// `NoteEditState.Begin` and the first `Update` of a phoneme edit.
    fn start_phoneme_edit(
        &mut self,
        main: &Entity<MainWindow>,
        drag: Drag,
        name_key: Option<&str>,
        point: (f64, f64),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        main.update(cx, |main, _| main.edit_doc(|doc| doc.start_undo_group(name_key, false)));
        self.drag = Some(drag);
        self.update_phoneme_edit(main, point, window, cx);
    }

    fn update_phoneme_edit(&mut self, main: &Entity<MainWindow>, point: (f64, f64), window: &Window, cx: &mut Context<Self>) {
        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let command = match &self.drag {
            Some(Drag::Phoneme(edit)) => edit.update(&self.vm, project, part, point.0),
            Some(Drag::PhonemeReset) => {
                let hit = phonemes::hit_phoneme(&self.vm, project, part, point);
                let alias = if hit.is_none() { self.alias_at(main_window, point, window) } else { None };
                phoneme_edit::reset_command(project, part, hit, alias)
            }
            _ => None,
        };
        if let Some(command) = command {
            main.update(cx, |main, cx| {
                main.execute(command);
                cx.notify();
            });
        }
    }

    /// `OpenOtherPart`: opens another part of the track, keeping the view where it is.
    fn open_other_part(&mut self, main: &Entity<MainWindow>, part_id: PartId, cx: &mut Context<Self>) {
        let project = main.read(cx).doc().project();
        let (Some(open), Some(other)) = (self.vm.part(project), project.parts.iter().filter_map(UPart::as_voice).find(|p| p.id == part_id)) else {
            return;
        };
        let view_start = open.position as f64 + self.vm.tick_offset;
        let other_position = other.position as f64;
        self.load_part(part_id, view_start as i32, cx);
        let project = main.read(cx).doc().project();
        self.vm.set_tick_offset(project, view_start - other_position);
    }

    /// `LyricBox.EndEdit(true)`, with the clicked suggestion as the text if there is one.
    fn end_lyric_edit(&mut self, main: &Entity<MainWindow>, suggestion: Option<usize>, cx: &mut Context<Self>) {
        let Some(mut lyric_box) = self.lyric_box.take() else {
            return;
        };
        if let Some(chosen) = suggestion.and_then(|index| lyric_box.suggestions.get(index)) {
            lyric_box.text = chosen.alias.clone();
        }
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let Some(text) = lyric_box.changed_text(part) else {
            return;
        };
        let (name_key, command): (&str, Box<dyn UCommand>) = match lyric_box.target {
            LyricTarget::Note(note_id) => ("command.note.lyric", Box::new(ChangeNoteLyricCommand::single(project, part.id, note_id, text))),
            LyricTarget::Phoneme(index) => {
                let Some(phoneme) = part.phonemes.get(index) else {
                    return;
                };
                let Some(leading_note) = phoneme_edit::leading_note(part, phoneme) else {
                    return;
                };
                let alias = Some(text.to_string());
                ("command.phoneme.edit", Box::new(ChangePhonemeAliasCommand::new(project, part.id, leading_note, phoneme.index, alias)))
            }
        };
        main.update(cx, |main, cx| {
            main.start_undo_group(name_key);
            main.execute(command);
            main.end_undo_group();
            cx.notify();
        });
    }

    /// `Box_KeyDown` while the lyric box is open.
    fn on_lyric_key(&mut self, main: &Entity<MainWindow>, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let project = main.read(cx).doc().project();
        let (Some(part), Some(lyric_box)) = (self.vm.part(project), self.lyric_box.as_mut()) else {
            return;
        };
        let keystroke = &event.keystroke;
        let typed = keystroke.key_char.as_deref().filter(|_| !keystroke.modifiers.control && !keystroke.modifiers.alt);
        match lyric_box.key(project, part, &keystroke.key, keystroke.modifiers.shift, typed) {
            LyricKey::Commit => self.end_lyric_edit(main, None, cx),
            LyricKey::Cancel => self.lyric_box = None,
            LyricKey::Tab { backward } => {
                let target = lyric_box.tab_target(part, backward);
                self.end_lyric_edit(main, None, cx);
                let project = main.read(cx).doc().project();
                if let (Some(target), Some(part)) = (target, self.vm.part(project)) {
                    self.lyric_box = LyricBox::show(project, part, target);
                    if let Some(note) = self.lyric_box.as_ref().and_then(|lyric_box| lyric_box.focus_note(part)) {
                        self.vm.focus_note(project, note);
                    }
                }
            }
            LyricKey::Edited | LyricKey::Ignored => {}
        }
        cx.notify();
    }

    /// `SliderPointerPressed` and `VibratoEnableClicked` of `NotePropertiesControl`.
    fn begin_panel_edit(&mut self, main: &Entity<MainWindow>, layout: &PianoRollLayout, x: f32, y: f32, cx: &mut Context<Self>) {
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        if self.selection.is_empty() {
            return;
        }
        let values = self.panel_values(project, part);
        let Some(hit) = note_properties::hit_test(layout.note_properties(), &values, x, y) else {
            return;
        };
        match hit {
            note_properties::PanelHit::Slider(slider) => {
                main.update(cx, |main, _| main.start_undo_group("command.property.edit"));
                self.drag = Some(Drag::PanelSlider(slider));
                self.apply_panel_slider(main, slider, x, cx);
            }
            note_properties::PanelHit::VibratoToggle => {
                let selected = self.selected_notes(part);
                let commands = note_properties::vibrato_toggle_commands(project, part, &selected, &note_presets::current());
                main.update(cx, |main, cx| {
                    main.start_undo_group("command.vibrato.edit");
                    for command in commands {
                        main.execute(command);
                    }
                    main.end_undo_group();
                    cx.notify();
                });
            }
        }
    }

    /// `SliderPointerMoved`: `SetNoteParams` with the slider's value.
    fn apply_panel_slider(&mut self, main: &Entity<MainWindow>, slider: note_properties::SliderHit, x: f32, cx: &mut Context<Self>) {
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let selected = self.selected_notes(part);
        let value = slider.value_at(x);
        let commands = note_properties::slider_commands(project, part, &selected, slider.tag, value, &note_presets::current());
        main.update(cx, |main, cx| {
            for command in commands {
                main.execute(command);
            }
            cx.notify();
        });
    }

    /// The selected notes in the part's order, as `NoteSelection` keeps them.
    fn selected_notes<'a>(&self, part: &'a UVoicePart) -> Vec<&'a UNote> {
        part.notes.iter().filter(|n| self.selection.contains(&n.id)).collect()
    }

    /// `NotesCanvasRightPointerPressed`: the pitch tools reset the pitch; on a pitch point the
    /// pitch point menu opens, on a note the note menu, and the eraser and pen plus erase.
    fn begin_right_press(
        &mut self,
        main: &Entity<MainWindow>,
        point: (f64, f64),
        modifiers: gpui::Modifiers,
        (menu_x, menu_y): (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let (tool, pen_plus, show_pitch, show_vibrato, lock_pitch, lock_vibrato) = {
            let prefs = preferences::get();
            let tool = prefs.edit_tool.base_tool;
            let pen_plus = tool == PEN_TOOL && prefs.edit_tool.pen_tool_variation == 1;
            (tool, pen_plus, prefs.show_pitch, prefs.show_vibrato, prefs.lock_unselected_notes_pitch, prefs.lock_unselected_notes_vibrato)
        };
        if (5..=9).contains(&tool) {
            self.start_note_edit(main, Drag::PitchReset { last: point }, "command.pitch.reset", point, cx);
            return;
        }
        let ctrl = modifiers.control && !modifiers.shift && !modifiers.alt && !modifiers.platform;
        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        if show_pitch {
            if let Some(hit) = pitch::hit_pitch_point(&self.vm, project, part, &self.selection, lock_pitch, false, point) {
                if let Some(note) = part.notes.iter().find(|n| n.id == hit.note_id) {
                    let items = notes_menu::pitch_point_menu(main_window.strings(), note, &hit);
                    self.popups = vec![MenuPopup::context(items, menu_x, menu_y)];
                }
                return;
            }
        }
        let note_menu_tool = matches!(tool, CURSOR_TOOL | KNIFE_TOOL | PITCH_POINT_TOOL) || (tool == PEN_TOOL && !pen_plus);
        if note_menu_tool || ctrl {
            let note_hit = note_edit::hit_note(&self.vm, part, point.0, point.1).map(|hit| hit.note_id);
            let vibrato_hit =
                show_vibrato && vibrato::hit_vibrato(&self.vm, project, part, &self.selection, lock_vibrato, point).is_some();
            if note_hit.is_none() && !vibrato_hit {
                self.selection.clear();
                return;
            }
            if let Some(note_id) = note_hit.filter(|id| !self.selection.contains(id)) {
                self.selection = vec![note_id];
            }
            if !self.selection.is_empty() {
                let items = notes_menu::note_menu(main_window.strings(), self.selection.len());
                self.popups = vec![MenuPopup::context(items, menu_x, menu_y)];
            }
        } else if tool == ERASER_TOOL || pen_plus {
            self.selection.clear();
            self.start_note_edit(main, Drag::Erase { right: true }, "command.note.delete", point, cx);
        }
    }

    /// `NotesCanvasLeftPointerPressed`.
    fn begin_note_edit(&mut self, main: &Entity<MainWindow>, point: (f64, f64), modifiers: gpui::Modifiers, cx: &mut Context<Self>) {
        let only = |control: bool, shift: bool, alt: bool| {
            modifiers.control == control && modifiers.shift == shift && modifiers.alt == alt && !modifiers.platform
        };
        let ctrl = only(true, false, false);
        let tool = preferences::get().edit_tool.base_tool;
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let resolution = project.resolution();
        if (5..=9).contains(&tool) {
            self.selection.clear();
            if !ctrl {
                let overwrite = preferences::get().edit_tool.overwrite_pitch;
                match tool {
                    pitch_draw::DRAW_PITCH_TOOL => {
                        let drag = Drag::PitchDraw(pitch_draw::DrawPitch::new(point, overwrite));
                        self.start_note_edit(main, drag, "command.pitch.draw", point, cx);
                    }
                    pitch_draw::PITCH_SMOOTHEN_TOOL => {
                        self.start_note_edit(main, Drag::PitchSmoothen { overwrite }, "command.pitch.edit", point, cx);
                    }
                    _ => {
                        if let Some(mode) = pitch_draw::CurveMode::of_tool(tool) {
                            let drag = Drag::PitchCurve(pitch_draw::PitchCurve::new(mode, point, overwrite));
                            self.start_note_edit(main, drag, "command.pitch.draw", point, cx);
                        }
                    }
                }
                return;
            }
        }
        if tool == ERASER_TOOL && !ctrl {
            self.selection.clear();
            self.start_note_edit(main, Drag::Erase { right: false }, "command.note.delete", point, cx);
            return;
        }
        let (show_pitch, show_vibrato, lock_pitch, lock_vibrato) = {
            let prefs = preferences::get();
            (prefs.show_pitch, prefs.show_vibrato, prefs.lock_unselected_notes_pitch, prefs.lock_unselected_notes_vibrato)
        };
        let pitch_point_tool = tool == PITCH_POINT_TOOL && !ctrl;
        if show_pitch {
            let hit = pitch::hit_pitch_point(&self.vm, project, part, &self.selection, lock_pitch, pitch_point_tool, point);
            if let Some(hit) = hit {
                let (edit, add) = pitch::begin_pitch_edit(part, hit, note_presets::current().default_pitch_shape());
                main.update(cx, |main, _| {
                    main.start_undo_group("command.pitch.editpoint");
                    if let Some(add) = add {
                        main.execute(add);
                    }
                });
                self.drag = Some(Drag::PitchPoint(edit));
                self.update_note_edit(main, point, cx);
                return;
            }
        }
        if pitch_point_tool {
            return;
        }
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        if show_vibrato {
            if let Some(hit) = vibrato::hit_vibrato(&self.vm, project, part, &self.selection, lock_vibrato, point) {
                if hit.handle == vibrato::VibratoHandle::Toggle {
                    let default_length = note_presets::current().default_vibrato.vibrato_length;
                    if let Some(command) = vibrato::toggle_command(project, part, hit.note_id, default_length) {
                        main.update(cx, |main, cx| {
                            main.start_undo_group("command.vibrato.edit");
                            main.execute(command);
                            main.end_undo_group();
                            cx.notify();
                        });
                    }
                    return;
                }
                self.start_note_edit(main, Drag::Vibrato(hit), "command.vibrato.edit", point, cx);
                return;
            }
        }
        if let Some(hit) = note_edit::hit_note(&self.vm, part, point.0, point.1) {
            let note_id = hit.note_id;
            if let Some(from) = hit.resize {
                if !self.selection.contains(&note_id) {
                    self.selection.clear();
                }
                let state = note_edit::ResizeState::new(part, note_id, from);
                self.start_note_edit(main, Drag::Resize(state), "command.note.edit", point, cx);
            } else if ctrl {
                match self.selection.iter().position(|&id| id == note_id) {
                    Some(index) => _ = self.selection.remove(index),
                    None => self.selection.push(note_id),
                }
            } else if only(false, true, false) && !self.selection.is_empty() {
                self.selection = note_edit::select_notes_until(part, &self.selection, note_id);
            } else if tool == KNIFE_TOOL {
                self.selection.clear();
                let Some(note) = part.notes.iter().find(|n| n.id == note_id) else {
                    return;
                };
                let mut state = split::SplitState::new(note);
                let part_id = self.vm.part_id;
                let vm = &self.vm;
                main.update(cx, |main, cx| {
                    main.start_undo_group("command.note.split");
                    split::begin_split(main, vm, part_id, &mut state, &note_presets::current(), point);
                    split::update_split(main, vm, part_id, &state, point.0);
                    cx.notify();
                });
                self.drag = Some(Drag::Split(state));
            } else {
                if !self.selection.contains(&note_id) {
                    self.selection = vec![note_id];
                }
                let position = part.notes.iter().find(|n| n.id == note_id).map_or(0, |n| n.position);
                let x_offset = point.0 - self.vm.tick_tone_to_point(position as f64, 0.0).0;
                let duplicate = only(false, false, true);
                let state = note_edit::MoveState { note_id, start: point, x_offset, duplicate_pending: duplicate };
                let name_key = if duplicate { "command.note.duplicate" } else { "command.note.move" };
                self.start_note_edit(main, Drag::Move(state), name_key, point, cx);
            }
            return;
        }
        if tool == CURSOR_TOOL || ctrl {
            if modifiers.modified() && !ctrl {
                self.selection.clear();
                return;
            }
            if !ctrl {
                self.selection.clear();
            }
            self.drag = Some(Drag::Select { start: point, current: point, temp: vec![] });
            return;
        }
        if tool != PEN_TOOL {
            return;
        }
        self.selection.clear();
        let new_note = note_edit::new_note_at(&self.vm, resolution, point.0, point.1);
        let part_id = self.vm.part_id;
        main.update(cx, |main, cx| {
            main.start_undo_group("command.note.add");
            if let Some((tone, position, duration)) = new_note {
                let note = main.doc().project().create_note_at(tone, position, duration);
                let note_id = note.id;
                let command = AddNoteCommand::new(main.doc().project(), part_id, vec![note]);
                main.execute(Box::new(command));
                self.drag = Some(Drag::Draw { note_id: Some(note_id) });
                if let Some(cut) = main.doc().project().parts.iter().find(|p| p.id() == part_id).and_then(UPart::as_voice).and_then(|part| note_edit::note_cut_by(part, note_id)) {
                    execute_note_edit(main, part_id, cut);
                }
            } else {
                self.drag = Some(Drag::Draw { note_id: None });
            }
            cx.notify();
        });
    }

    /// `ExpCanvasPointerPressed`: the edit of the primary expression, begun and updated once
    /// with the press's modifiers.
    fn begin_exp_edit(
        &mut self,
        main: &Entity<MainWindow>,
        area: Rect,
        right: bool,
        modifiers: gpui::Modifiers,
        point: (f64, f64),
        cx: &mut Context<Self>,
    ) {
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let Some(track) = project.tracks.get(part.track_no) else {
            return;
        };
        let descriptor = expressions::primary_abbr(project).and_then(|abbr| track.try_get_exp_descriptor(&project.expressions, abbr));
        let Some(descriptor) = descriptor else {
            return;
        };
        if descriptor.kind == UExpressionType::Curve {
            let tool = self.curve_tool;
            if !right && tool == curve_edit::SELECT_TOOL {
                let snap_curve = preferences::get().default_snap_curve;
                self.drag = Some(Drag::CurveSelect(curve_edit::CurveSelect::new(&self.vm, project.resolution(), snap_curve, point.0)));
                self.update_curve_drag(main, area, point, cx);
                return;
            }
            if let Some(kind) = curve_edit::TransformKind::of_tool(tool).filter(|_| !right) {
                let transform = curve_edit::CurveTransform::new(kind, &self.curve_selection, part, descriptor, point);
                main.update(cx, |main, _| main.start_undo_group("command.exp.edit"));
                self.drag = Some(Drag::CurveTransform(transform));
                self.update_curve_drag(main, area, point, cx);
                return;
            }
            if right && tool == curve_edit::SELECT_TOOL {
                self.curve_selection.clear();
                return;
            }
        }
        self.curve_selection.clear();
        let project = main.read(cx).doc().project();
        let Some(descriptor) = self.primary_descriptor(project) else {
            return;
        };
        let Some(edit) = exp_edit::begin(descriptor, self.curve_tool, right, point) else {
            return;
        };
        let name_key = if edit.reset { "command.exp.reset" } else { "command.exp.edit" };
        main.update(cx, |main, _| main.start_undo_group(name_key));
        self.drag = Some(Drag::Exp(edit));
        let shift = modifiers.shift && !modifiers.control && !modifiers.alt;
        let ctrl_shift = modifiers.shift && modifiers.control && !modifiers.alt;
        self.update_exp_edit(main, area, exp_edit::ExpModifiers { shift, ctrl_shift }, point, cx);
    }

    /// The descriptor of the primary expression on the open part's track.
    fn primary_descriptor<'a>(&self, project: &'a UProject) -> Option<&'a UExpressionDescriptor> {
        let track = project.tracks.get(self.vm.part(project)?.track_no)?;
        expressions::primary_abbr(project).and_then(|abbr| track.try_get_exp_descriptor(&project.expressions, abbr))
    }

    /// `CurveSelectionState.Update` and `CurveTransformState.Update`, which also moves the
    /// selection along with the edited curve.
    fn update_curve_drag(&mut self, main: &Entity<MainWindow>, area: Rect, point: (f64, f64), cx: &mut Context<Self>) {
        let project = main.read(cx).doc().project();
        let resolution = project.resolution();
        let (Some(part), Some(descriptor)) = (self.vm.part(project), self.primary_descriptor(project)) else {
            return;
        };
        let descriptor = descriptor.clone();
        let edited = match &mut self.drag {
            Some(Drag::CurveSelect(state)) => {
                state.update(&self.vm, resolution, part, &descriptor, &mut self.curve_selection, point.0);
                None
            }
            Some(Drag::CurveTransform(transform)) => transform
                .update(&self.vm, resolution, part, &descriptor, area.h as f64, point)
                .map(|command| (command, transform.last_start_tick, transform.last_end_tick)),
            _ => None,
        };
        let Some((command, start_tick, end_tick)) = edited else {
            return;
        };
        main.update(cx, |main, cx| {
            main.execute(command);
            cx.notify();
        });
        let project = main.read(cx).doc().project();
        let curve = self.vm.part(project).and_then(|part| part.curves.iter().find(|c| c.abbr == descriptor.abbr));
        curve_edit::select(&mut self.curve_selection, &descriptor, start_tick, end_tick, curve);
    }

    fn update_exp_edit(
        &mut self,
        main: &Entity<MainWindow>,
        area: Rect,
        modifiers: exp_edit::ExpModifiers,
        point: (f64, f64),
        cx: &mut Context<Self>,
    ) {
        let project = main.read(cx).doc().project();
        let (Some(part), Some(Drag::Exp(edit))) = (self.vm.part(project), self.drag.as_mut()) else {
            return;
        };
        let Some(track) = project.tracks.get(part.track_no) else {
            return;
        };
        let descriptor = expressions::primary_abbr(project).and_then(|abbr| track.try_get_exp_descriptor(&project.expressions, abbr));
        let Some(descriptor) = descriptor else {
            return;
        };
        let ctx = exp_edit::ExpContext {
            vm: &self.vm,
            project,
            part,
            descriptor,
            selection: &self.selection,
            lock_unselected: preferences::get().lock_unselected_notes_expressions,
            height: area.h as f64,
        };
        let commands = exp_edit::update(&ctx, edit, modifiers, point);
        main.update(cx, |main, cx| {
            for command in commands {
                main.execute(command);
            }
            cx.notify();
        });
    }

    /// `NoteEditState.Begin` and the first `Update`.
    fn start_note_edit(&mut self, main: &Entity<MainWindow>, drag: Drag, name_key: &str, point: (f64, f64), cx: &mut Context<Self>) {
        main.update(cx, |main, _| main.start_undo_group(name_key));
        self.drag = Some(drag);
        self.update_note_edit(main, point, cx);
    }

    fn update_note_edit(&mut self, main: &Entity<MainWindow>, (x, y): (f64, f64), cx: &mut Context<Self>) {
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let resolution = project.resolution();
        if let Some(Drag::PitchPoint(edit)) = &self.drag {
            if let Some(command) = pitch::pitch_edit_update(&self.vm, project, part, edit, self.ctrl_held, (x, y)) {
                main.update(cx, |main, cx| {
                    main.execute(command);
                    cx.notify();
                });
            }
            return;
        }
        if let Some(Drag::Vibrato(hit)) = &self.drag {
            let commands = vibrato::drag_commands(&self.vm, project, part, *hit, (x, y));
            main.update(cx, |main, cx| {
                for command in commands {
                    main.execute(command);
                }
                cx.notify();
            });
            return;
        }
        if let Some(Drag::PitchCurve(curve)) = &mut self.drag {
            curve.update(&self.vm, (x, y));
            return;
        }
        let pitch_command: Option<Vec<Box<dyn UCommand>>> = match &mut self.drag {
            Some(Drag::PitchDraw(state)) => Some(pitch_draw::draw_update(&self.vm, project, part, state, (x, y)).into_iter().collect()),
            Some(Drag::PitchSmoothen { overwrite }) => Some(pitch_draw::smoothen_update(&self.vm, project, part, *overwrite, (x, y))),
            Some(Drag::PitchReset { last }) => {
                let command = pitch_draw::reset_update(&self.vm, project, part, *last, (x, y));
                *last = (x, y);
                Some(vec![command])
            }
            _ => None,
        };
        if let Some(commands) = pitch_command {
            main.update(cx, |main, cx| {
                for command in commands {
                    main.execute(command);
                }
                cx.notify();
            });
            return;
        }
        if let Some(Drag::Split(state)) = &self.drag {
            let (vm, part_id) = (&self.vm, self.vm.part_id);
            main.update(cx, |main, cx| {
                split::update_split(main, vm, part_id, state, x);
                cx.notify();
            });
            return;
        }
        let mut edits = match &mut self.drag {
            Some(Drag::Draw { note_id: Some(note_id) }) => {
                note_edit::draw_update(&self.vm, part, resolution, &note_presets::current(), *note_id, x, y)
            }
            Some(Drag::Move(state)) => note_edit::move_update(&self.vm, part, resolution, state, &self.selection, x, y),
            Some(Drag::Resize(state)) => note_edit::resize_update(&self.vm, part, resolution, state, &self.selection, self.alt_held, x),
            Some(Drag::Erase { .. }) => match note_edit::hit_note(&self.vm, part, x, y) {
                Some(hit) => {
                    let command = RemoveNoteCommand::new(self.vm.part_id, vec![hit.note_id]);
                    main.update(cx, |main, cx| {
                        main.execute(Box::new(command));
                        cx.notify();
                    });
                    return;
                }
                None => vec![],
            },
            Some(Drag::Select { start, current, temp }) => {
                *current = (x, y);
                *temp = note_edit::notes_in_box(&self.vm, part, resolution, *start, x, y);
                return;
            }
            _ => return,
        };
        if edits.is_empty() {
            return;
        }
        let part_id = self.vm.part_id;
        if let Some(Drag::Move(state)) = &mut self.drag {
            if state.duplicate_pending {
                state.duplicate_pending = false;
                let copies = duplicate_selection(main, part_id, state, &mut self.selection, cx);
                for edit in &mut edits {
                    if let NoteEdit::Move { note_ids, .. } = edit {
                        *note_ids = note_ids.iter().map(|id| copies.iter().find(|(old, _)| old == id).map_or(*id, |(_, new)| *new)).collect();
                    }
                }
            }
        }
        main.update(cx, |main, cx| {
            for edit in edits {
                execute_note_edit(main, part_id, edit);
            }
            cx.notify();
        });
    }

    fn end_note_edit(&mut self, main: &Entity<MainWindow>, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Select { temp, .. }) => {
                for id in temp {
                    if !self.selection.contains(&id) {
                        self.selection.push(id);
                    }
                }
            }
            Some(drag) if drag.holds_undo_group() => {
                let project = main.read(cx).doc().project();
                let merge = match (&drag, self.vm.part(project)) {
                    (Drag::PitchPoint(edit), Some(part)) => pitch::pitch_edit_end(&self.vm, project, part, edit),
                    _ => None,
                };
                main.update(cx, |main, cx| {
                    if let Some(merge) = merge {
                        main.execute(merge);
                    }
                    main.end_undo_group();
                    cx.notify();
                });
            }
            _ => {}
        }
    }

    /// The note shortcuts of `PianoRollWindow.OnKeyDown`: delete, select all, deselect, undo
    /// and redo.
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else {
            return;
        };
        if !self.popups.is_empty() {
            self.on_popup_key(&event.keystroke.key, window, cx);
            cx.notify();
            return;
        }
        if self.lyric_box.is_some() {
            self.on_lyric_key(&main, event, cx);
            return;
        }
        let m = event.keystroke.modifiers;
        let ctrl_only = m.control && !m.shift && !m.alt;
        let no_modifiers = !m.control && !m.shift && !m.alt;
        match event.keystroke.key.as_str() {
            "enter" if no_modifiers && self.selection.len() == 1 => {
                let project = main.read(cx).doc().project();
                self.lyric_box = self.vm.part(project).and_then(|part| LyricBox::show(project, part, LyricTarget::Note(self.selection[0])));
            }
            "z" if ctrl_only => main.update(cx, |main, cx| {
                main.undo();
                cx.notify();
            }),
            "y" if ctrl_only => main.update(cx, |main, cx| {
                main.redo();
                cx.notify();
            }),
            "z" if m.control && m.shift && !m.alt => main.update(cx, |main, cx| {
                main.redo();
                cx.notify();
            }),
            "a" if ctrl_only => {
                let project = main.read(cx).doc().project();
                self.selection = self.vm.part(project).map(|part| part.notes.iter().map(|n| n.id).collect()).unwrap_or_default();
            }
            "space" if no_modifiers => main.update(cx, |main, cx| {
                main.play_or_pause();
                cx.notify();
            }),
            "space" if m.alt && !m.control && !m.shift => {
                let project = main.read(cx).doc().project();
                let range = self.vm.part(project).and_then(|part| {
                    let mut notes = part.notes.iter().filter(|n| self.selection.contains(&n.id));
                    let first = notes.next()?;
                    let last = notes.last().unwrap_or(first);
                    Some((part.position + first.position, part.position + last.right_bound()))
                });
                if let Some((tick, end_tick)) = range {
                    main.update(cx, |main, cx| {
                        main.play_or_pause_range(tick, end_tick);
                        cx.notify();
                    });
                }
            }
            "escape" if no_modifiers => self.edit_selection(&main, cx, |selection| selection.escape()),
            "delete" | "backspace" if no_modifiers && !self.selection.is_empty() => {
                let command = RemoveNoteCommand::new(self.vm.part_id, std::mem::take(&mut self.selection));
                main.update(cx, |main, cx| {
                    main.start_undo_group("command.note.delete");
                    main.execute(Box::new(command));
                    main.end_undo_group();
                    cx.notify();
                });
            }
            key => {
                if !self.on_shortcut(&main, key, m, window, cx) {
                    return;
                }
            }
        }
        cx.notify();
    }

    /// Runs an edit of the selection as `NoteSelectionViewModel` keeps it, in part order.
    fn edit_selection(&mut self, main: &Entity<MainWindow>, cx: &mut Context<Self>, edit: impl FnOnce(&mut NoteSelection)) {
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let mut selection = NoteSelection::new(part, &self.selection, self.selection_reversed);
        edit(&mut selection);
        self.selection = selection.ids();
        self.selection_reversed = selection.reversed;
    }

    /// The rest of `PianoRoll.OnKeyDown`'s keys: tools, view toggles, navigation and selection,
    /// edits of the selected notes and the play position. Returns whether the key was used.
    fn on_shortcut(&mut self, main: &Entity<MainWindow>, key: &str, m: gpui::Modifiers, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let none = !m.control && !m.shift && !m.alt;
        let ctrl = m.control && !m.shift && !m.alt;
        let shift = m.shift && !m.control && !m.alt;
        let alt = m.alt && !m.control && !m.shift;
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return false;
        };
        let (part_id, part_position, part_end) = (part.id, part.position, part.end());
        let snap_unit = project.resolution() * 4 / self.vm.snap_div.max(1);
        let delta_ticks = if self.vm.is_snap_on { snap_unit } else { 15 };
        let play_pos = self.play_pos_tick;
        let selected: Vec<UNote> = self.selected_notes(part).into_iter().cloned().collect();
        let first_selected = selected.first().map(|n| (n.position, n.right_bound()));
        let last_selected = selected.last().map(|n| n.right_bound());

        let toggle = |button: ToolbarButton| {
            piano_roll_toolbar::toggle(button, &mut preferences::get_mut());
            preferences::save();
        };
        let tool_digit = key.parse::<i32>().ok().filter(|d| (1..=5).contains(d));
        match key {
            _ if none && tool_digit.is_some() => toggle(ToolbarButton::Tool(tool_digit.unwrap() - 1)),
            _ if shift && tool_digit.is_some() => toggle(ToolbarButton::Tool(tool_digit.unwrap() + 4)),
            "r" if none => toggle(ToolbarButton::FinalPitch),
            "t" if none => toggle(ToolbarButton::Tips),
            "u" if none => toggle(ToolbarButton::Vibrato),
            "i" if none => toggle(ToolbarButton::Pitch),
            "o" if none => toggle(ToolbarButton::Phoneme),
            "l" if none => toggle(ToolbarButton::Expressions),
            "w" if none => toggle(ToolbarButton::Waveform),
            "\\" if none => toggle(ToolbarButton::NoteParams),
            "p" if none => self.vm.is_snap_on = !self.vm.is_snap_on,
            "p" if alt => {
                let layout = Self::layout(window);
                let items = Self::toolbar_items(main.read(cx), &layout, window, layout.show_note_params);
                if let Some(item) = items.iter().find(|item| item.button == ToolbarButton::SnapDiv) {
                    let item = *item;
                    self.on_toolbar_click(&item, project, main.read(cx).strings());
                }
            }
            "y" if none => {
                let mut prefs = preferences::get_mut();
                prefs.play_tone = !prefs.play_tone;
                drop(prefs);
                preferences::save();
            }
            "f11" => window.toggle_fullscreen(),
            "u" if ctrl => self.run_menu_action(main, MenuAction::NoteMerge, window, cx),
            "c" if ctrl => self.run_menu_action(main, MenuAction::NoteCopy, window, cx),
            "x" if ctrl => self.run_menu_action(main, MenuAction::Cut, window, cx),
            "v" if ctrl => self.run_menu_action(main, MenuAction::Paste, window, cx),
            "v" if m.control && m.shift && !m.alt => self.run_menu_action(main, MenuAction::PastePlain, window, cx),
            "v" if alt => self.run_menu_action(main, MenuAction::Dialog(notes_menu::PendingDialog::PasteParams), window, cx),
            "f" if ctrl => {
                if !part.notes.is_empty() {
                    self.run_menu_action(main, MenuAction::Dialog(notes_menu::PendingDialog::SearchNote), window, cx);
                }
            }
            "f" if none => {
                if let Some(note) = selected.first() {
                    self.vm.focus_note(project, note);
                }
            }
            "s" if ctrl => main.update(cx, |main, cx| {
                main.save_project(cx);
                cx.notify();
            }),
            "s" | "m" if shift => {
                let command = if key == "s" {
                    TrackMixCommand::toggle_solo(project, part.track_no)
                } else {
                    TrackMixCommand::toggle_mute(project, part.track_no)
                };
                self.execute_one(main, "command.track.setting", Box::new(command), cx);
            }
            "s" if none => return self.split_note_under_pointer(main, window, cx),
            "n" if none => {
                let bounds = menus::menu_bar_item_bounds(window, &menus::piano_roll_menu(main.read(cx).strings()), main.read(cx).family());
                if let Some(&(x, _)) = bounds.get(BATCH_MENU) {
                    self.open_bar_menu(BATCH_MENU, MENU_BAR_MARGIN + x, window, cx);
                    let plugins = self.popups[0].items.len() - 1;
                    self.on_popup_hover(0, plugins, window, cx);
                }
            }
            "pageup" | "pagedown" if none => self.move_to_next_part(main, key == "pagedown", cx),
            "enter" if none && selected.len() > 1 => self.run_menu_action(main, MenuAction::EditLyrics, window, cx),
            _ if alt && key.len() == 1 && key.as_bytes()[0].is_ascii_digit() => {
                let digit = (key.as_bytes()[0] - b'0') as usize;
                let index = if digit == 0 { 9 } else { digit - 1 };
                self.select_expression(main, index, cx);
            }
            "d" if ctrl => self.selection.clear(),
            "up" | "down" if (none || ctrl) && !selected.is_empty() => {
                let step = if ctrl { 12 } else { 1 };
                let delta = if key == "up" { step } else { -step };
                let in_range = selected.iter().all(|n| n.tone + delta > 0 && n.tone + delta < pc::MAX_TONE);
                if in_range {
                    let ids = selected.iter().map(|n| n.id).collect();
                    let command = MoveNoteCommand::new(project, part_id, ids, 0, delta);
                    self.execute_one(main, "command.note.move", Box::new(command), cx);
                }
            }
            "left" | "right" if none => {
                let delta = if key == "right" { 1 } else { -1 };
                let (tick_offset, viewport) = (self.vm.tick_offset, self.vm.viewport_ticks());
                self.edit_selection(main, cx, |selection| selection.move_cursor(delta, tick_offset, viewport));
                self.scroll_head_into_view(main, cx);
            }
            "left" | "right" if shift => {
                let delta = if key == "right" { 1 } else { -1 };
                self.edit_selection(main, cx, |selection| selection.extend(delta));
                self.scroll_head_into_view(main, cx);
            }
            "left" | "right" if ctrl && !selected.is_empty() => {
                let delta = if key == "right" { delta_ticks } else { -delta_ticks };
                let delta = delta.max(-selected[0].position);
                let ids = selected.iter().map(|n| n.id).collect();
                let command = MoveNoteCommand::new(project, part_id, ids, delta, 0);
                self.execute_one(main, "command.note.move", Box::new(command), cx);
            }
            "left" | "right" | "=" | "-" if (alt && (key == "left" || key == "right")) || (none && (key == "=" || key == "-")) => {
                let grow = key == "right" || key == "=";
                let delta = if grow { delta_ticks } else { -delta_ticks };
                let min_ticks = if self.vm.is_snap_on { snap_unit } else { 15 };
                let shortest = selected.iter().map(|n| n.duration).min();
                let too_short = delta < 0 && shortest.is_some_and(|d| d + delta < min_ticks);
                if !selected.is_empty() && !too_short {
                    let ids = selected.iter().map(|n| n.id).collect();
                    let command = ResizeNoteCommand::new(project, part_id, ids, delta);
                    self.execute_one(main, "command.note.edit", Box::new(command), cx);
                }
            }
            "home" | "end" if shift => {
                let target = if key == "home" { part.notes.first() } else { part.notes.last() };
                if let Some(id) = target.map(|n| n.id) {
                    self.edit_selection(main, cx, |selection| selection.extend_to(id));
                }
            }
            "insert" if none => {
                let from = selected.last();
                let tone = from.map_or(12 * 5, |n| n.tone);
                let tick = from.map_or(self.vm.tick_offset as i32, |n| n.right_bound());
                let duration = from.map_or(snap_unit, |n| n.duration);
                let note = project.create_note_at(tone, tick, duration);
                let id = note.id;
                let command = AddNoteCommand::new(project, part_id, vec![note]);
                self.execute_one(main, "command.note.add", Box::new(command), cx);
                self.selection = vec![id];
                self.selection_reversed = false;
            }
            "a" if none => {
                let offset = self.vm.tick_offset - snap_unit as f64;
                self.vm.set_tick_offset(project, offset);
            }
            "d" if none => {
                let offset = self.vm.tick_offset + snap_unit as f64;
                self.vm.set_tick_offset(project, offset);
            }
            "w" if alt => self.vm.set_track_offset((self.vm.track_offset - 2.0).max(0.0)),
            "s" if alt => self.vm.set_track_offset((self.vm.track_offset + 2.0).min(self.vm.v_scroll_max())),
            "e" | "q" if none => {
                let head = if self.selection_reversed { selected.first() } else { selected.last() };
                let anchor = match head {
                    Some(head) => Point::new(
                        (head.position as f64 - self.vm.tick_offset) / self.vm.viewport_ticks(),
                        ((pc::MAX_TONE - 1 - head.tone) as f64 - self.vm.track_offset) / self.vm.viewport_tracks(),
                    ),
                    None if self.vm.tick_offset != 0.0 => Point::new(0.5, 0.5),
                    None => Point::default(),
                };
                self.vm.on_x_zoomed(project, anchor, if key == "e" { 0.1 } else { -0.1 });
            }
            "home" | "end" | "[" | "]" | "f" => {
                let view_end = part_position + (self.vm.tick_offset + self.vm.bounds.0 / self.vm.tick_width) as i32;
                let tick = match key {
                    "home" if none => Some(part_position),
                    "end" if none => Some(part_end),
                    "[" if none => Some(play_pos - snap_unit),
                    "]" if none => Some(play_pos + snap_unit),
                    "[" if ctrl => first_selected.map(|(position, _)| part_position + position),
                    "]" if ctrl => last_selected.map(|end| part_position + end),
                    "[" if shift => Some(part_position + self.vm.tick_offset as i32),
                    "]" if shift => Some(view_end),
                    "f" if alt => first_selected.map(|(position, _)| part_position + position),
                    _ => return false,
                };
                if key == "end" && none {
                    let max = self.h_range(project).map_or(self.vm.tick_offset, |(range, _)| range.max);
                    self.vm.set_tick_offset(project, max);
                }
                if let Some(tick) = tick {
                    main.update(cx, |main, cx| {
                        main.move_play_pos_tick(tick);
                        cx.notify();
                    });
                }
            }
            _ => return false,
        }
        true
    }

    /// `CurveViewModel.IsSelected(PrimaryKey)`: the abbreviation of the selected primary curve.
    fn selected_curve(&self, project: &UProject) -> Option<String> {
        let abbr = expressions::primary_abbr(project)?;
        self.curve_selection.has_value(Some(abbr)).then(|| abbr.to_string())
    }

    /// `PasteNotes` and `PastePlainNotes`: the clipboard's notes from the snap line at or
    /// before the play position, which must be in the part. Plain notes keep only tone,
    /// position, duration and lyric.
    fn paste_notes(&mut self, main: &Entity<MainWindow>, plain: bool, cx: &mut Context<Self>) {
        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let (Some(part), Some(clipboard)) = (self.vm.part(project), main_window.doc().notes_clipboard.as_ref().filter(|notes| !notes.is_empty())) else {
            return;
        };
        let snap_unit = project.resolution() * 4 / self.vm.snap_div.max(1);
        let left = self.play_pos_tick / snap_unit * snap_unit;
        if left < part.position {
            return;
        }
        let offset = left - clipboard.iter().map(|n| n.position).min().unwrap_or(0) - part.position;
        let notes: Vec<UNote> = clipboard
            .iter()
            .map(|source| {
                let note = project.create_note_at(source.tone, source.position + offset, source.duration);
                if plain {
                    UNote { lyric: source.lyric.clone(), ..note }
                } else {
                    UNote { id: note.id, position: note.position, ..source.clone() }
                }
            })
            .collect();
        let ids: Vec<NoteId> = notes.iter().map(|n| n.id).collect();
        let (first_position, first_duration) = (notes[0].position, notes[0].duration);
        let part_position = part.position;
        let command = AddNoteCommand::new(project, part.id, notes);
        self.execute_one(main, "command.note.paste", Box::new(command), cx);
        self.selection = ids;
        self.selection_reversed = false;
        let (tick_offset, viewport) = (self.vm.tick_offset, self.vm.viewport_ticks());
        let out_of_view = (left as f64) < tick_offset || tick_offset + viewport < (first_position + first_duration + part_position) as f64;
        if out_of_view {
            let project = main.read(cx).doc().project();
            self.vm.set_tick_offset(project, first_position as f64 + first_duration as f64 * 0.5 - viewport * 0.5);
        }
    }

    /// `CurveViewModel.Paste`: the copied curve range moved to start at the play position.
    fn paste_curve(&mut self, main: &Entity<MainWindow>, cx: &mut Context<Self>) {
        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let (Some(part), Some(descriptor), Some(paste)) =
            (self.vm.part(project), self.primary_descriptor(project), main_window.doc().curves_clipboard.as_ref())
        else {
            return;
        };
        if !paste.has_value(Some(&descriptor.abbr)) {
            return;
        }
        let Some(abbr) = paste.abbr.clone() else {
            return;
        };
        self.curve_selection.clear();
        let play_pos = (self.play_pos_tick - part.position).max(0);
        let (xs, ys) = paste.selected_range(&descriptor.abbr);
        let diff_tick = play_pos - paste.start_point.0;
        let xs = xs.into_iter().map(|x| x + diff_tick).collect();
        let command = PasteCurveCommand::new(project, part.id, &abbr, xs, ys);
        self.execute_one(main, "command.exp.paste", Box::new(command), cx);
    }

    /// `ScrollIntoView` of the selection's head after a keyboard move.
    fn scroll_head_into_view(&mut self, main: &Entity<MainWindow>, cx: &mut Context<Self>) {
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let selection = NoteSelection::new(part, &self.selection, self.selection_reversed);
        if let Some(head) = selection.head().and_then(|id| part.notes.iter().find(|n| n.id == id)) {
            let head = head.clone();
            self.vm.scroll_into_view(project, &head);
        }
    }

    /// `SplitNoteUnderPointer`: S starts a split of the note under the pointer at the pointer,
    /// which then follows the pointer until S is released.
    fn split_note_under_pointer(&mut self, main: &Entity<MainWindow>, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.split_key_held {
            return true;
        }
        self.split_key_held = true;
        let notes = Self::layout(window).notes();
        let (x, y) = self.value_tip_pointer;
        if self.drag.is_some() || !notes.contains(x, y) {
            return false;
        }
        let point = ((x - notes.x) as f64, (y - notes.y) as f64);
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return false;
        };
        let Some(note) = note_edit::hit_note(&self.vm, part, point.0, point.1).and_then(|hit| part.notes.iter().find(|n| n.id == hit.note_id))
        else {
            return false;
        };
        self.selection.clear();
        let mut state = split::SplitState::new(note);
        let (vm, part_id) = (&self.vm, self.vm.part_id);
        main.update(cx, |main, cx| {
            main.start_undo_group("command.note.split");
            split::begin_split(main, vm, part_id, &mut state, &note_presets::current(), point);
            split::update_split(main, vm, part_id, &state, point.0);
            if state.new_note_id.is_none() {
                main.end_undo_group();
            }
            cx.notify();
        });
        if state.new_note_id.is_some() {
            self.keyboard_split = Some(state);
        }
        true
    }

    /// `ReleaseSplitKey`: S released or the window left, re-arming the key and ending a split.
    fn release_split_key(&mut self, cx: &mut Context<Self>) {
        self.split_key_held = false;
        if self.keyboard_split.take().is_some() {
            if let Some(main) = self.main.upgrade() {
                main.update(cx, |main, cx| {
                    main.end_undo_group();
                    cx.notify();
                });
            }
        }
    }

    /// `MoveToNextPart`: the next or previous voice part under the view's centre, ordered by
    /// track and position, wrapping around.
    fn move_to_next_part(&mut self, main: &Entity<MainWindow>, next: bool, cx: &mut Context<Self>) {
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let tick = (self.vm.tick_offset + self.vm.bounds.0 / self.vm.tick_width / 2.0) as i32 + part.position;
        let mut parts: Vec<&UVoicePart> = project.parts.iter().filter_map(UPart::as_voice).filter(|p| p.position <= tick && tick <= p.end()).collect();
        parts.sort_by_key(|p| (p.track_no, p.position));
        if parts.is_empty() {
            return;
        }
        let index = parts.iter().position(|p| p.id == part.id).map_or(-1, |i| i as i64) + if next { 1 } else { -1 };
        let index = if index >= parts.len() as i64 {
            0
        } else if index < 0 {
            parts.len() - 1
        } else {
            index as usize
        };
        let target = parts[index].id;
        self.load_part(target, tick, cx);
    }

    /// `ExpSelector.SelectExp`, as Alt and a digit or a click on a selector's name select it.
    fn select_expression(&mut self, main: &Entity<MainWindow>, index: usize, cx: &mut Context<Self>) {
        self.curve_selection.clear();
        main.update(cx, |main, cx| {
            main.edit_doc(|doc| expressions::select(doc.project_mut(), index));
            cx.notify();
        });
    }

    fn execute_one(&mut self, main: &Entity<MainWindow>, name_key: &str, command: Box<dyn UCommand>, cx: &mut Context<Self>) {
        main.update(cx, |main, cx| {
            main.start_undo_group(name_key);
            main.execute(command);
            main.end_undo_group();
            cx.notify();
        });
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = event.modifiers;
        self.ctrl_held = m.control && !m.shift && !m.alt;
        self.alt_held = m.alt && !m.control && !m.shift;
        self.value_tip_pointer = (f32::from(event.position.x), f32::from(event.position.y));
        if let (Some(state), Some(main)) = (&self.keyboard_split, self.main.upgrade()) {
            let x = (self.value_tip_pointer.0 - Self::layout(window).notes().x) as f64;
            let (vm, part_id) = (&self.vm, self.vm.part_id);
            main.update(cx, |main, cx| {
                split::update_split(main, vm, part_id, state, x);
                cx.notify();
            });
            return;
        }
        let Some(drag) = &mut self.drag else {
            self.update_alias_hover(self.value_tip_pointer, window, cx);
            return;
        };
        let layout = Self::layout(window);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let Some(main) = self.main.upgrade() else {
            return;
        };
        if let Drag::PanelSlider(slider) = drag {
            let slider = *slider;
            self.apply_panel_slider(&main, slider, x, cx);
            return;
        }
        if let Drag::CurveSelect(_) | Drag::CurveTransform(_) = drag {
            let area = layout.expressions();
            self.update_curve_drag(&main, area, ((x - area.x) as f64, (y - area.y) as f64), cx);
            cx.notify();
            return;
        }
        if let Drag::Phoneme(_) | Drag::PhonemeReset = drag {
            let band = Self::phoneme_band(window);
            self.update_phoneme_edit(&main, ((x - band.x) as f64, (y - band.y) as f64), window, cx);
            cx.notify();
            return;
        }
        if let Drag::Exp(_) = drag {
            let area = layout.expressions();
            let modifiers = exp_edit::move_modifiers(self.curve_tool, m.shift && !m.control && !m.alt);
            self.update_exp_edit(&main, area, modifiers, ((x - area.x) as f64, (y - area.y) as f64), cx);
            return;
        }
        if !matches!(drag, Drag::Pan { .. } | Drag::Thumb { .. }) {
            let notes = layout.notes();
            self.update_note_edit(&main, ((x - notes.x) as f64, (y - notes.y) as f64), cx);
            cx.notify();
            return;
        }
        let project = main.read(cx).doc().project();
        match drag {
            Drag::Pan { last } => {
                let (dx, dy) = (x - last.0, y - last.1);
                *last = (x, y);
                let tick_offset = self.vm.tick_offset - dx as f64 / self.vm.tick_width;
                let track_offset = self.vm.track_offset - dy as f64 / self.vm.track_height;
                self.vm.set_tick_offset(project, tick_offset);
                self.vm.set_track_offset(track_offset);
            }
            Drag::Thumb { horizontal: true, start, start_value } => {
                let (start, start_value) = (*start, *start_value);
                if let Some((range, min)) = self.h_range(project) {
                    let per_pixel = ScrollGeometry::new(layout.h_scroll(), true, range).value_per_pixel(range);
                    self.vm.set_tick_offset(project, start_value + (x - start) as f64 * per_pixel + min);
                }
            }
            Drag::Thumb { horizontal: false, start, start_value } => {
                let (start, start_value) = (*start, *start_value);
                let range = self.v_range();
                let per_pixel = ScrollGeometry::new(layout.v_scroll(), false, range).value_per_pixel(range);
                self.vm.set_track_offset(start_value + (y - start) as f64 * per_pixel);
            }
            _ => {}
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else {
            self.drag = None;
            return;
        };
        // `editState.MouseButton != args.InitialPressMouseButton`: another button's release.
        let right_drag = matches!(&self.drag, Some(Drag::PitchReset { .. } | Drag::Erase { right: true } | Drag::PhonemeReset))
            || matches!(&self.drag, Some(Drag::Exp(edit)) if edit.reset);
        if self.drag.is_some() && event.button != MouseButton::Middle && (event.button == MouseButton::Right) != right_drag {
            return;
        }
        if let Some(Drag::PitchCurve(curve)) = &mut self.drag {
            if curve.is_adjusting() {
                return;
            }
            let notes = Self::layout(window).notes();
            let point = ((f32::from(event.position.x) - notes.x) as f64, (f32::from(event.position.y) - notes.y) as f64);
            curve.update(&self.vm, point);
            // The line applies at once; the S-curve and the sine wait in the adjusting phase,
            // and a click without a drag cancels them.
            if curve.mode == pitch_draw::CurveMode::Line {
                self.finish_pitch_curve(&main, true, cx);
            } else if !curve.transition_to_adjusting(point) {
                self.finish_pitch_curve(&main, false, cx);
            }
            cx.notify();
            return;
        }
        self.end_note_edit(&main, cx);
        cx.notify();
    }

    /// `PitchCurveState.Apply` and `End`, or `Cancel`.
    fn finish_pitch_curve(&mut self, main: &Entity<MainWindow>, apply: bool, cx: &mut Context<Self>) {
        let Some(Drag::PitchCurve(mut curve)) = self.drag.take() else {
            return;
        };
        let project = main.read(cx).doc().project();
        let commands = match self.vm.part(project) {
            Some(part) if apply => curve.apply(&self.vm, project, part),
            _ => vec![],
        };
        main.update(cx, |main, cx| {
            for command in commands {
                main.execute(command);
            }
            main.end_undo_group();
            cx.notify();
        });
    }

    /// `NotesCanvasPointerWheelChanged`: scrolls, Shift scrolls sideways, Ctrl zooms the ticks
    /// and Alt zooms the tones, at the pointer.
    fn on_scroll_wheel(&mut self, event: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let layout = Self::layout(window);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let notes = layout.notes();
        let on_scaler = layout.view_scaler().contains(x, y);
        if !notes.contains(x, y) && !layout.keyboard().contains(x, y) && !layout.timeline().contains(x, y) && !on_scaler {
            return;
        }
        self.lyric_box = None;
        let (mut dx, mut dy) = match event.delta {
            ScrollDelta::Lines(lines) => (lines.x, lines.y),
            ScrollDelta::Pixels(pixels) => (f32::from(pixels.x) / 120.0 * 3.0, f32::from(pixels.y) / 120.0 * 3.0),
        };
        if event.modifiers.shift && dy == 0.0 {
            dy = dx;
            dx = 0.0;
        }
        let notches = (dy / 3.0) as f64;
        let Some(main) = self.main.upgrade() else {
            return;
        };
        let project = main.read(cx).doc().project();
        let m = event.modifiers;
        let anchor = Point::new(((x - notes.x) / notes.w) as f64, ((y - notes.y) / notes.h) as f64);
        if on_scaler {
            // `ViewScalerPointerWheelChanged` zooms about the middle of the view.
            self.vm.on_y_zoomed(Point::new(0.0, 0.5), 0.1 * notches);
        } else if m.control {
            self.vm.on_x_zoomed(project, anchor, 0.1 * notches);
        } else if m.alt {
            self.vm.on_y_zoomed(anchor, 0.1 * notches);
        } else if m.shift || layout.timeline().contains(x, y) {
            let tick_offset = self.vm.tick_offset - self.vm.viewport_ticks() / 8.0 * notches;
            self.vm.set_tick_offset(project, tick_offset);
        } else {
            let _ = dx;
            self.vm.set_track_offset(self.vm.track_offset - self.vm.viewport_tracks() / 8.0 * notches);
        }
        cx.notify();
    }

    /// The open part's `renderPhrases`, built again only when the document changes.
    fn final_pitch_phrases(&self, project: &UProject, main: &MainWindow, part: &UVoicePart) -> Vec<Arc<RenderPhrase>> {
        let key = (part.id, main.doc().revision());
        let mut cache = self.final_pitch_cache.borrow_mut();
        if cache.as_ref().is_none_or(|(cached, _)| *cached != key) {
            let phrases = project.tracks.get(part.track_no).map(|track| openutau_render::phrases_from_part(project, track, part));
            *cache = Some((key, phrases.unwrap_or_default()));
        }
        cache.as_ref().map(|(_, phrases)| phrases.clone()).unwrap_or_default()
    }

    /// `WaveformImage`: a 60 px band 60 px above the bottom of the notes canvas.
    fn waveform_layer(&self, project: &UProject, main: &MainWindow, part: &UVoicePart, notes: Rect, scale: f64) -> Layer {
        let band = Rect::new(notes.x, notes.y + notes.h - 120.0, notes.w, 60.0);
        let mut layer = Layer::clipped(band);
        let width = (band.w as f64 * scale).ceil() as i32;
        let height = (band.h as f64 * scale).round();
        if width <= 0 || height <= 0.0 {
            return layer;
        }
        let offset_px = self.vm.tick_offset * self.vm.tick_width * scale;
        let first_column = offset_px.floor() as i32;
        let playback = main.playback();
        let key = (part.id, main.doc().revision(), playback.waveform_revision());
        let mut envelope = self.waveform.borrow_mut();
        let pixels_per_tick = self.vm.tick_width * scale;
        envelope.update(&project.time_axis, key, part.position as f64, pixels_per_tick, height, first_column, first_column + width + 1, |edges| {
            let track = project.tracks.get(part.track_no)?;
            let phrases: Vec<(u64, f64, f64)> = openutau_render::phrases_from_part(project, track, part)
                .iter()
                .map(|phrase| (phrase.hash, phrase.layout.start_ms, phrase.layout.end_ms))
                .collect();
            // Only phrases whose audio has rendered have a placement.
            let placements = playback.part_placements(part.id, false, &phrases)?;
            waveform::fill_columns(edges, &phrases, &placements)
        });

        let (start, outlines) = envelope.outlines();
        let column0_x = (-offset_px).round() + start as f64;
        for outline in outlines {
            let points = outline
                .iter()
                .map(|&(x, y)| (band.x + ((column0_x + x) / scale) as f32, band.y + (y / scale) as f32))
                .collect();
            layer.ops.push(DrawOp::Polygon { points, color: gpui::rgba(0x7F7F7F7F) });
        }
        layer
    }

    /// The drawing, and how many of its layers go behind the portrait.
    fn scene(&self, project: &UProject, main: &MainWindow, layout: &PianoRollLayout, window: &Window) -> (DrawList, usize) {
        let theme = main.theme();
        let family = main.family();
        let mut list = DrawList::default();
        let Some(part) = self.vm.part(project) else {
            return (list, 0);
        };
        let prefs = preferences::get();
        let measure = |text: &str, size: f32| menus::measure_text(window, text, size, family);

        let mut track_accent = Layer::default();
        if let Some(track) = project.tracks.get(part.track_no) {
            let accent = crate::theme::track_color_by_name(&track.track_color).accent;
            track_accent.rect(Rect::new(0.0, ROW, TRACK_ACCENT_WIDTH, 2.0 * ROW), accent);
        }
        list.layers.push(track_accent);

        let keyboard = layout.keyboard();
        let mut keys = Layer::clipped(keyboard);
        let key_name_width = |text: &str| menus::measure_text(window, text, KEY_NAME_SIZE, family);
        keyboard_background(&mut keys, &self.vm, theme, keyboard, &key_name_width);
        list.layers.push(keys);

        let notes = layout.notes();
        let timeline = layout.timeline();
        let play_pos_x = self.play_pos_x(part);
        // `PlayPos` sits in the timeline canvas, which the backgrounds after it draw over.
        let mut marker = Layer::clipped(timeline);
        let marker_x = timeline.x + play_pos_x.round() as f32;
        marker.ops.push(DrawOp::Polygon {
            points: vec![
                (marker_x - 6.5, timeline.y),
                (marker_x + 6.5, timeline.y),
                (marker_x + 6.5, timeline.y + 3.0),
                (marker_x, timeline.y + 9.0),
                (marker_x - 6.5, timeline.y + 3.0),
            ],
            color: theme.neutral_accent_semi,
        });
        list.layers.push(marker);

        let mut tracks = Layer::clipped(notes);
        notes_track_background(&mut tracks, &self.vm, theme, notes);
        list.layers.push(tracks);

        let ticks_area = Rect::new(timeline.x, timeline.y, timeline.w, timeline.h + notes.h);
        let mut ticks = Layer::clipped(ticks_area);
        let mut tick_ops = Layer::default();
        let bar_number_width = |text: &str| menus::measure_text(window, text, font_size::TICK, family);
        let grid = TickGrid {
            tick_width: self.vm.tick_width,
            left_tick: self.vm.tick_offset + part.position as f64,
            snap_div: self.vm.snap_div,
            width: ticks_area.w,
            height: ticks_area.h,
            show_bar: true,
        };
        paint::tick_grid(&mut tick_ops, project, theme, &grid, &bar_number_width);
        ticks.ops.extend(tick_ops.ops.into_iter().map(|op| translate(op, ticks_area.x, ticks_area.y)));
        list.layers.push(ticks);

        let expressions = layout.expressions();
        let mut exp_ticks = Layer::clipped(expressions);
        let mut exp_ops = Layer::default();
        let exp_grid = TickGrid { width: expressions.w, height: expressions.h, show_bar: false, ..grid };
        paint::tick_grid(&mut exp_ops, project, theme, &exp_grid, &bar_number_width);
        exp_ticks.ops.extend(exp_ops.ops.into_iter().map(|op| translate(op, expressions.x, expressions.y)));
        list.layers.push(exp_ticks);
        let background_layers = list.layers.len();

        if prefs.show_waveform && self.vm.tick_width > TICK_WIDTH_SHOW_DETAILS {
            list.layers.push(self.waveform_layer(project, main, part, notes, window.scale_factor() as f64));
        }

        let mut notes_layer = Layer::clipped(notes);
        let selection: Vec<NoteId> = match &self.drag {
            Some(Drag::Select { temp, .. }) => self.selection.iter().chain(temp).copied().collect(),
            _ => self.selection.clone(),
        };
        let playing = main.playback().is_playing();
        let playback_effects = |note| {
            let highlight = self.playback_note.highlight(note, prefs.show_playback_note_highlight);
            let bounce = self.playback_note.bounce(note, prefs.show_playback_note_bounce, playing, self.vm.track_height);
            (highlight, bounce)
        };
        let phrases = if prefs.show_final_pitch { self.final_pitch_phrases(project, main, part) } else { Vec::new() };
        notes_canvas(&mut notes_layer, &self.vm, project, part, &selection, theme, notes, window, family, &playback_effects, &phrases);
        let doc = main.doc();
        let is_playing = main.playback().is_playing();
        if !is_playing || has_range_selection(doc) {
            let (left, right) = if has_range_selection(doc) {
                (doc.range_start_tick - part.position, doc.range_end_tick - part.position)
            } else {
                let tick = (play_pos_x / self.vm.tick_width + self.vm.tick_offset) as i32;
                self.vm.tick_to_line_tick(project, part.position, tick)
            };
            let x = self.vm.tick_tone_to_point(left as f64, 0.0).0.round() as f32;
            let w = ((right - left) as f64 * self.vm.tick_width).round() as f32;
            notes_layer.rect(Rect::new(notes.x + x, notes.y, w, notes.h), theme.neutral_accent_semi2);
        }
        if is_playing {
            let x = play_pos_x.round() as f32;
            notes_layer.rect(Rect::new(notes.x + x, notes.y, 1.0, notes.h), theme.accent2);
        }
        if let Some(Drag::Select { start, current, .. }) = &self.drag {
            let (x, y, w, h) = note_edit::selection_box(&self.vm, project.resolution(), *start, current.0, current.1);
            let rect = Rect::new(notes.x + x as f32, notes.y + y as f32, w as f32, h as f32);
            notes_layer.ops.push(DrawOp::Quad {
                rect,
                color: theme.tick_line_low,
                radius: gpui::Corners::default(),
                border: Some((2.0, theme.foreground)),
            });
        }
        if let Some(Drag::PitchCurve(curve)) = &self.drag {
            // `PitchPreviewLine`: 2 px thick, with a "4,2" dash array scaled by the thickness.
            for dash in pitch_draw::dashes(&curve.preview(&self.vm), 8.0, 4.0) {
                let points = dash.into_iter().map(|(x, y)| (notes.x + x as f32, notes.y + y as f32)).collect();
                notes_layer.polyline(points, 2.0, theme.accent1);
            }
        }
        list.layers.push(notes_layer);

        if prefs.show_phoneme {
            let mut phoneme_layer = Layer::clipped(notes);
            let phoneme_area = Rect::new(notes.x, notes.y + notes.h - PHONEME_HEIGHT, notes.w, PHONEME_HEIGHT);
            phoneme_shade(&mut phoneme_layer, phoneme_area);
            let measure_alias = |text: &str, _bold: bool| measure(text, phonemes::TEXT_SIZE);
            let mut clipped = Layer::clipped(phoneme_area);
            let mouseover = self.mouseover_phoneme;
            phonemes::paint_phonemes(&mut clipped, &self.vm, project, part, &self.selection, mouseover, theme, phoneme_area, &measure_alias);
            list.layers.push(phoneme_layer);
            list.layers.push(clipped);
        }

        if prefs.show_expressions {
            let mut curves = Layer::clipped(expressions);
            let view = expressions::CurveView { tick_offset: self.vm.tick_offset, tick_width: self.vm.tick_width };
            expressions::paint_curves(&mut curves, expressions, project, part, &view, &self.curve_selection, theme);
            list.layers.push(curves);
            let mut curve_tools = Layer::clipped(expressions);
            expressions::paint_curve_tools(&mut curve_tools, expressions, self.curve_tool, theme);
            list.layers.push(curve_tools);
            let column = Rect::new(0.0, expressions.y, KEYBOARD_WIDTH, expressions.h);
            expressions::paint_selectors(&mut list, column, project, theme, &measure);
        }

        let mut shadows = Layer::default();
        paint::inset_shadow_in(&mut shadows, ticks_area);
        paint::inset_shadow_in(&mut shadows, expressions);
        list.layers.push(shadows);

        let mut bars = Layer::default();
        if let Some((range, _)) = self.h_range(project) {
            chrome::themed_scroll_bar(&mut bars, &ScrollGeometry::new(layout.h_scroll(), true, range), None, theme);
        }
        chrome::themed_scroll_bar(&mut bars, &ScrollGeometry::new(layout.v_scroll(), false, self.v_range()), None, theme);
        let note_heights = (pc::NOTE_HEIGHT_MIN, pc::NOTE_HEIGHT_MAX);
        chrome::scaler_chevrons(&mut bars, layout.view_scaler(), note_heights, self.vm.track_height, theme);
        list.layers.push(bars);

        let state = ToolbarState {
            prefs: &prefs,
            is_snap_on: self.vm.is_snap_on,
            snap_div_text: self.vm.snap_div_text(),
            key_text: format!("1={}", music_math::KEYS_IN_OCTAVE[project.key.rem_euclid(12) as usize].0),
        };
        let mut toolbar = Layer::default();
        let items = Self::toolbar_items(main, layout, window, prefs.show_note_params);
        piano_roll_toolbar::paint_toolbar(&mut toolbar, &items, &state, theme, layout.note_params_column(), &measure);
        list.layers.push(toolbar);
        if prefs.show_note_params {
            let state = note_properties::PanelState { selected_count: self.selection.len(), values: self.panel_values(project, part) };
            note_properties::paint_note_properties(&mut list, layout.note_properties(), &state, theme, main.strings(), &measure);
        }
        if let Some(lyric_box) = &self.lyric_box {
            lyric_box::paint(&mut list, lyric_box, layout.notes(), theme, main.strings(), &measure);
        }
        if let Some(text) = self.value_tip_text(project, main.strings()) {
            // `ValueTipCanvas` spans the timeline to the expressions; the tip goes 21 px below
            // the pointer, or above it near the bottom.
            let canvas_top = timeline.y;
            let canvas_height = expressions.y + expressions.h - canvas_top;
            let (pointer_x, pointer_y) = (self.value_tip_pointer.0, self.value_tip_pointer.1 - canvas_top);
            let mut tip_y = pointer_y + 21.0;
            if tip_y + 21.0 > canvas_height {
                tip_y -= 42.0;
            }
            let lines: Vec<&str> = text.split('\n').collect();
            let text_width = lines.iter().filter(|line| !line.is_empty()).map(|line| measure(line, font_size::UI)).fold(0.0, f32::max);
            let row = line_height(font_size::UI);
            let rect = Rect::new(pointer_x, canvas_top + tip_y, text_width + 6.0, row * lines.len() as f32 + 6.0);
            let mut tip = Layer::default();
            tip.bordered(rect, theme.background, 0.0, 1.0, theme.neutral_accent);
            for (i, line) in lines.iter().enumerate() {
                tip.text(rect.x + 3.0, rect.y + 3.0 + row * i as f32, line.to_string(), font_size::UI, theme.foreground);
            }
            list.layers.push(tip);
        }
        (list, background_layers)
    }

    /// The panel keeps showing a selected note that an undo took out of the part, as the
    /// original does until the selection changes.
    fn panel_values(&self, project: &UProject, part: &UVoicePart) -> note_properties::NoteValues {
        let presets = note_presets::current();
        if self.selection.is_empty() {
            return note_properties::NoteValues::defaults(&presets);
        }
        let mut shown = self.panel_note.borrow_mut();
        if let Some(note) = part.notes.iter().find(|n| self.selection.contains(&n.id)) {
            *shown = Some(note.clone());
        }
        let Some(note) = shown.as_ref() else {
            return note_properties::NoteValues::defaults(&presets);
        };
        let track_phonemizer = project.tracks.get(part.track_no).map_or("", |t| t.phonemizer_id.as_str());
        let phonemizer = note_properties::phonemizer_text(note, track_phonemizer);
        let mut values = note_properties::NoteValues::of_note(note, phonemizer, &presets);
        values.tuning_bold |= self.selected_notes(part).iter().any(|n| n.tuning != 0);
        values
    }

    fn toolbar_items(main: &MainWindow, layout: &PianoRollLayout, window: &Window, show_note_params: bool) -> Vec<ToolbarItem> {
        const MENU_MARGIN: f32 = 2.0;
        const MENU_GAP: f32 = 12.0;
        let menu = menus::piano_roll_menu(main.strings());
        let menu_right = menus::menu_bar_item_bounds(window, &menu, main.family()).last().map_or(0.0, |(x, w)| x + w);
        piano_roll_toolbar::toolbar_items(MENU_MARGIN + menu_right + MENU_GAP, layout.note_params_column(), show_note_params)
    }
}

fn translate(op: DrawOp, dx: f32, dy: f32) -> DrawOp {
    let shift = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);
    match op {
        DrawOp::Quad { rect, color, radius, border } => DrawOp::Quad { rect: shift(rect), color, radius, border },
        DrawOp::Polygon { points, color } => {
            DrawOp::Polygon { points: points.into_iter().map(|(x, y)| (x + dx, y + dy)).collect(), color }
        }
        DrawOp::Text { x, y, text, size, color, bold } => DrawOp::Text { x: x + dx, y: y + dy, text, size, color, bold },
        DrawOp::Svg { rect, path, color } => DrawOp::Svg { rect: shift(rect), path, color },
        DrawOp::Polyline { points, width, color } => {
            DrawOp::Polyline { points: points.into_iter().map(|(x, y)| (x + dx, y + dy)).collect(), width, color }
        }
        DrawOp::HGradient { rect, left, right } => DrawOp::HGradient { rect: shift(rect), left, right },
        DrawOp::Shadow { rect, color, blur, spread } => DrawOp::Shadow { rect: shift(rect), color, blur, spread },
    }
}

/// The rows of `TrackBackground` from `TrackOffset`: the tone of each and its top, as `(int)top`.
fn tone_rows(vm: &NotesViewModel, height: f32) -> impl Iterator<Item = (i32, f32)> + '_ {
    let first = vm.track_offset as i32;
    let first_top = vm.track_height * (first as f64 - vm.track_offset);
    (0..)
        .map(move |i| (first + i, first_top + i as f64 * vm.track_height))
        .take_while(move |(_, top)| *top < height as f64)
        .map(|(track, top)| (pc::MAX_TONE - 1 - track, top as i32 as f32))
}

const KEY_NAME_SIZE: f32 = 12.0;

/// `TrackBackground` with `IsPianoRoll` and `IsKeyboard`; degree names are off by default.
fn keyboard_background(
    layer: &mut Layer,
    vm: &NotesViewModel,
    theme: &Theme,
    area: Rect,
    text_width: &dyn Fn(&str) -> f32,
) {
    if vm.track_height == 0.0 {
        return;
    }
    let palette = &theme.palette;
    let height = vm.track_height as f32;
    for (tone, top) in tone_rows(vm, area.h) {
        let is_black = tone >= 0 && music_math::is_black_key(tone);
        let is_center = music_math::is_center_key(tone);
        let (brush, name_color) = if is_center {
            (palette.center_key, palette.center_key_name)
        } else if is_black {
            (palette.black_key, palette.black_key_name)
        } else {
            (palette.white_key, palette.white_key_name)
        };
        layer.h_gradient(Rect::new(area.x, area.y + top, area.w, height), brush);
        if vm.track_height >= 12.0 {
            let name = music_math::get_tone_name(tone);
            let x = area.x + area.w - 4.0 - text_width(&name).trunc();
            let y = area.y + (top + (height - line_height(KEY_NAME_SIZE)) / 2.0).trunc();
            layer.text(x, y, name, KEY_NAME_SIZE, name_color);
        }
    }
}

/// `TrackBackground` with `IsPianoRoll`: black key rows take the alternate brush.
fn notes_track_background(layer: &mut Layer, vm: &NotesViewModel, theme: &Theme, area: Rect) {
    if vm.track_height == 0.0 {
        return;
    }
    for (tone, top) in tone_rows(vm, area.h) {
        let is_alt = (tone >= 0 && music_math::is_black_key(tone)) ^ theme.is_dark_mode;
        if is_alt {
            layer.rect(Rect::new(area.x, area.y + top, area.w, vm.track_height as f32), theme.track_background_alt);
        }
    }
}

/// The 6 px shadow above the phonemes, `Opacity="0.15"` from transparent to black.
fn phoneme_shade(layer: &mut Layer, phonemes: Rect) {
    for row in 0..6 {
        let alpha = 0.15 * (row as f32 + 0.5) / 6.0;
        let color = gpui::Rgba { r: 0.0, g: 0.0, b: 0.0, a: alpha };
        layer.rect(Rect::new(phonemes.x, phonemes.y - 6.0 + row as f32, phonemes.w, 1.0), color);
    }
}

/// `NotesCanvas.Render` without pitch, vibrato and the playback highlight: ghost notes of
/// the other tracks, the shade outside the open part, the other parts on its track and the
/// open part's notes.
#[allow(clippy::too_many_arguments)]
fn notes_canvas(
    layer: &mut Layer,
    vm: &NotesViewModel,
    project: &UProject,
    part: &UVoicePart,
    selection: &[NoteId],
    theme: &Theme,
    area: Rect,
    window: &Window,
    family: &str,
    playback_effects: &dyn Fn(playback_note::NoteRef) -> (f32, f64),
    final_pitch_phrases: &[Arc<RenderPhrase>],
) {
    let left_tick = vm.tick_offset - 480.0;
    let right_tick = vm.tick_offset + area.w as f64 / vm.tick_width + 480.0;

    for other in project.parts.iter().filter_map(UPart::as_voice) {
        if other.track_no == part.track_no {
            continue;
        }
        let offset = other.position - part.position;
        if (offset + other.duration) as f64 <= left_tick || right_tick <= offset as f64 {
            continue;
        }
        let color = project
            .tracks
            .get(other.track_no)
            .map(|t| crate::theme::track_color_by_name(&t.track_color).accent_light_semi())
            .unwrap_or(theme.neutral_accent_semi);
        for note in &other.notes {
            if (note.left_bound() + offset) as f64 >= right_tick || (note.right_bound() + offset) as f64 <= left_tick {
                continue;
            }
            let height = vm.track_height * 0.5;
            let y_offset = (height * 0.5).floor();
            let (x, y) = vm.tick_tone_to_point((offset + note.position) as f64, note.adjusted_tone() as f64);
            let rect = Rect::new(
                area.x + (x + 1.0) as f32,
                area.y + (y + 1.0 + y_offset).round() as f32,
                (note.duration as f64 * vm.tick_width - 1.0) as f32,
                (height - 2.0).floor() as f32,
            );
            layer.rounded(rect, color, gpui::Corners::all(2.0));
        }
    }

    let outside = if theme.is_dark_mode { 0.35 } else { 0.12 };
    let outside = gpui::Rgba { r: 0.0, g: 0.0, b: 0.0, a: outside };
    let start = vm.tick_tone_to_point(0.0, 0.0).0 as f32;
    let end = vm.tick_tone_to_point(part.duration as f64, 0.0).0 as f32;
    if start > 0.0 {
        layer.rect(Rect::new(area.x, area.y, start, area.h), outside);
    }
    if end < area.w {
        layer.rect(Rect::new(area.x + end, area.y, area.w - end, area.h), outside);
    }

    for other in project.parts.iter().filter_map(UPart::as_voice) {
        if other.track_no != part.track_no || other.id == part.id {
            continue;
        }
        let offset = other.position - part.position;
        for index in 0..other.notes.len() {
            let note = &other.notes[index];
            if (note.left_bound() + offset) as f64 >= right_tick || (note.right_bound() + offset) as f64 <= left_tick {
                continue;
            }
            let effects = playback_effects((other.id, note.id));
            note_body(layer, vm, other, index, offset, theme, area, window, family, OTHER_PART_OPACITY, false, effects);
        }
    }
    for index in 0..part.notes.len() {
        let note = &part.notes[index];
        if note.left_bound() as f64 >= right_tick || note.right_bound() as f64 <= left_tick {
            continue;
        }
        let selected = selection.contains(&note.id);
        let effects = playback_effects((part.id, note.id));
        note_body(layer, vm, part, index, 0, theme, area, window, family, 1.0, selected, effects);
    }
    let (show_pitch, show_vibrato) = {
        let prefs = preferences::get();
        (prefs.show_pitch, prefs.show_vibrato)
    };
    if pitch::pitch_hidden(vm) {
        return;
    }
    let to_canvas = |(x, y): (f64, f64)| (area.x + x as f32, area.y + y as f32);
    for points in final_pitch(vm, part, final_pitch_phrases, (left_tick, right_tick)) {
        layer.polyline(points.into_iter().map(to_canvas).collect(), 1.0, theme.palette.final_pitch);
    }
    for note in &part.notes {
        if note.left_bound() as f64 >= right_tick || note.right_bound() as f64 <= left_tick {
            continue;
        }
        if show_pitch {
            if let Some(bend) = pitch::pitch_bend(vm, project, part, note) {
                pitch_bend(layer, &bend, theme, area);
            }
        }
        if show_pitch || show_vibrato {
            if let Some(curve) = vibrato::vibrato_curve(vm, project, note) {
                layer.polyline(curve.into_iter().map(to_canvas).collect(), 1.0, theme.palette.accent3);
            }
        }
        if show_vibrato && !note.error {
            vibrato_toggle(layer, vm, note, theme, area);
            if let Some(control) = vibrato::vibrato_control(vm, project, note) {
                vibrato_control(layer, &control, vm, theme, area);
            }
        }
    }
}

/// `RenderVibratoToggle`: the zigzag icon, filled while the note has vibrato.
fn vibrato_toggle(layer: &mut Layer, vm: &NotesViewModel, note: &UNote, theme: &Theme, area: Rect) {
    let (cx, cy) = vibrato::toggle_position(vm, note);
    let pen = theme.bar_number;
    let points: Vec<(f32, f32)> =
        vibrato::TOGGLE_ICON.iter().map(|&(x, y)| (area.x + cx as f32 + x, area.y + cy as f32 + y)).collect();
    if note.vibrato.length() != 0.0 {
        layer.ops.push(DrawOp::Polygon { points: points.clone(), color: pen });
    }
    let mut outline = points;
    outline.push(outline[0]);
    layer.polyline(outline, 1.0, pen);
}

/// `RenderVibratoControl`: the envelope with its three handles and the period box, whose
/// right edge is the period handle.
fn vibrato_control(layer: &mut Layer, control: &vibrato::VibratoControl, vm: &NotesViewModel, theme: &Theme, area: Rect) {
    let pen = theme.bar_number;
    let to_canvas = |(x, y): (f64, f64)| (area.x + x as f32, area.y + y as f32);
    let envelope = [control.start, control.fade_in, control.fade_out, control.end];
    layer.polyline(envelope.into_iter().map(to_canvas).collect(), 1.0, pen);
    let outer = 2.0 * pitch::POINT_RADIUS + 1.0;
    for point in [control.start, control.fade_in, control.fade_out] {
        let (x, y) = to_canvas(point);
        layer.ops.push(DrawOp::Quad {
            rect: Rect::new(x - outer / 2.0, y - outer / 2.0, outer, outer),
            color: pen,
            radius: gpui::Corners::all(outer / 2.0),
            border: None,
        });
    }
    let height = (vm.track_height / 3.0) as f32;
    let (left, top) = to_canvas(control.period_start);
    let top = top - height / 2.0 - 0.5;
    let width = (control.period_end.0 - control.period_start.0) as f32;
    layer.ops.push(DrawOp::Quad {
        rect: Rect::new(left - 0.5, top - 0.5, width + 1.0, height + 1.0),
        color: gpui::rgba(0),
        radius: gpui::Corners::all(1.0),
        border: Some((1.0, pen)),
    });
    let handle_x = left + width - 2.0;
    layer.polyline(vec![(handle_x, top), (handle_x, top + height)], 1.0, pen);
}

/// `RenderFinalPitch`: each phrase's pitch curve, sampled every 5 ticks from its leading, half a
/// semitone down so it runs through the middle of the note rows.
fn final_pitch(vm: &NotesViewModel, part: &UVoicePart, phrases: &[Arc<RenderPhrase>], (left_tick, right_tick): (f64, f64)) -> Vec<Vec<(f64, f64)>> {
    phrases
        .iter()
        .filter(|phrase| (phrase.position - part.position) as f64 <= right_tick && (phrase.end - part.position) as f64 >= left_tick)
        .map(|phrase| {
            let pitch_start = phrase.position - phrase.leading - part.position;
            let start = ((left_tick - pitch_start as f64) / 5.0).max(0.0) as usize;
            let end = (((right_tick - pitch_start as f64) / 5.0 + 1.0) as usize).min(phrase.pitches.len());
            (start..end)
                .map(|i| {
                    let tick = pitch_start + i as i32 * 5;
                    vm.tick_tone_to_point(tick as f64, phrase.pitches[i] as f64 / 100.0 - 0.5)
                })
                .collect()
        })
        .collect()
}

/// The 1 px `AccentPen3` curve over its points, each a 5 px circle stroked with the pen.
fn pitch_bend(layer: &mut Layer, bend: &pitch::PitchBend, theme: &Theme, area: Rect) {
    let pen = theme.palette.accent3;
    let to_canvas = |(x, y): (f64, f64)| (area.x + x as f32, area.y + y as f32);
    // The pen centres on the circle's edge, so the stroke reaches half a pixel beyond it.
    let outer = 2.0 * pitch::POINT_RADIUS + 1.0;
    for (index, &point) in bend.points.iter().enumerate() {
        let (x, y) = to_canvas(point);
        let fill = if index == 0 && bend.first_filled { pen } else { gpui::rgba(0) };
        layer.ops.push(DrawOp::Quad {
            rect: Rect::new(x - outer / 2.0, y - outer / 2.0, outer, outer),
            color: fill,
            radius: gpui::Corners::all(outer / 2.0),
            border: Some((1.0, pen)),
        });
    }
    layer.polyline(bend.line.iter().copied().map(to_canvas).collect(), 1.0, pen);
}

/// `EditTools` base tool indices.
const CURSOR_TOOL: i32 = 0;
const PEN_TOOL: i32 = 1;
const ERASER_TOOL: i32 = 2;
const KNIFE_TOOL: i32 = 3;
const PITCH_POINT_TOOL: i32 = 4;

/// The copy `NoteMoveEditState` makes on an Alt+drag's first move: the selection is
/// replaced by copies of its notes, the grabbed note's copy last, and the drag goes on with
/// the copies. Returns each original with its copy.
fn duplicate_selection(
    main: &Entity<MainWindow>,
    part_id: PartId,
    state: &mut note_edit::MoveState,
    selection: &mut Vec<NoteId>,
    cx: &mut Context<PianoRoll>,
) -> Vec<(NoteId, NoteId)> {
    main.update(cx, |main, _| {
        let project = main.doc().project();
        let Some(part) = project.parts.iter().find(|p| p.id() == part_id).and_then(UPart::as_voice) else {
            return vec![];
        };
        let mut originals: Vec<&UNote> = part.notes.iter().filter(|n| selection.contains(&n.id) && n.id != state.note_id).collect();
        originals.extend(part.notes.iter().find(|n| n.id == state.note_id));
        let copies: Vec<UNote> = originals.iter().map(|n| n.duplicate()).collect();
        let pairs: Vec<(NoteId, NoteId)> = originals.iter().zip(&copies).map(|(old, new)| (old.id, new.id)).collect();
        let command = AddNoteCommand::new(project, part_id, copies);
        main.execute(Box::new(command));
        *selection = pairs.iter().map(|&(_, new)| new).collect();
        if let Some(&(_, new)) = pairs.last() {
            state.note_id = new;
        }
        pairs
    })
}

/// `MergeSelectedNotes`: the first note takes the joined lyrics without the slurs, or its own
/// when all are slurs, and reaches the end of the last note; the others go.
fn merge_commands(project: &UProject, part: &UVoicePart, selected: &[&UNote]) -> Vec<Box<dyn UCommand>> {
    let mut notes = selected.to_vec();
    notes.sort_by_key(|n| n.position);
    let (Some(first), Some(last)) = (notes.first().copied(), notes.last().copied()) else {
        return vec![];
    };
    if notes.len() < 2 {
        return vec![];
    }
    let joined: String = notes.iter().map(|n| n.lyric.as_str()).filter(|lyric| !lyric.starts_with('+')).collect();
    let lyric = if joined.is_empty() { first.lyric.clone() } else { joined };
    let others = notes[1..].iter().map(|n| n.id).collect();
    vec![
        Box::new(ChangeNoteLyricCommand::single(project, part.id, first.id, lyric)),
        Box::new(ResizeNoteCommand::new(project, part.id, vec![first.id], last.end() - first.end())),
        Box::new(RemoveNoteCommand::new(part.id, others)),
    ]
}

fn execute_note_edit(main: &mut MainWindow, part_id: PartId, edit: NoteEdit) {
    let project = main.doc().project();
    let command: Box<dyn UCommand> = match edit {
        NoteEdit::Move { note_ids, delta_tick, delta_tone } => {
            Box::new(MoveNoteCommand::new(project, part_id, note_ids, delta_tick, delta_tone))
        }
        NoteEdit::Resize { note_ids, delta_duration } => Box::new(ResizeNoteCommand::new(project, part_id, note_ids, delta_duration)),
        NoteEdit::VibratoLength { note_id, length } => {
            Box::new(VibratoFieldCommand::new(project, part_id, note_id, VibratoField::Length, length))
        }
    };
    main.execute(command);
}

/// How solid the notes of the other parts on the open part's track are.
const OTHER_PART_OPACITY: f32 = 0.6;

/// `RenderNoteBody` for a note that is not highlighted.
#[allow(clippy::too_many_arguments)]
fn note_body(
    layer: &mut Layer,
    vm: &NotesViewModel,
    part: &UVoicePart,
    note_index: usize,
    offset: i32,
    theme: &Theme,
    area: Rect,
    window: &Window,
    family: &str,
    opacity: f32,
    selected: bool,
    (highlight, bounce): (f32, f64),
) {
    let note = &part.notes[note_index];
    let (x, y) = vm.tick_tone_to_point((offset + note.position) as f64, note.adjusted_tone() as f64);
    let (left, top) = (x + 1.0, (y + 1.0).round() - bounce);
    let width = note.duration as f64 * vm.tick_width - 1.0;
    let height = (vm.track_height - 2.0).floor();
    let mut own_phonemes = part.phonemes.iter().filter(|p| p.parent == Some(note_index)).peekable();
    let has_phonemes = own_phonemes.peek().is_some();
    let phoneme_error = own_phonemes.any(|p| p.error);
    let is_extension = note.lyric.starts_with('+') || note.lyric.starts_with('-');
    let has_error = note.error || phoneme_error || (!has_phonemes && !is_extension);
    let accent3_semi = crate::theme::with_opacity(theme.palette.accent3, 0.5);
    let brush = match (selected, has_error) {
        (true, true) => accent3_semi,
        (true, false) => theme.accent2,
        (false, true) => playback_note::blend(theme.neutral_accent_semi, accent3_semi, highlight),
        (false, false) => playback_note::blend(theme.accent1, theme.accent2, highlight),
    };
    let brush = crate::theme::with_opacity(brush, opacity);
    let rect = Rect::new(area.x + left as f32, area.y + top as f32, width as f32, height as f32);
    layer.rounded(rect, brush, gpui::Corners::all(2.0));
    if vm.track_height < 10.0 || note.lyric.is_empty() {
        return;
    }

    let base_height = line_height(12.0) as f64;
    if 12.0 > height {
        return;
    }
    let size = if base_height + 5.0 < height { (12.0 * (height / base_height)) as i32 as f32 } else { 12.0 };
    let measure = |text: &str| menus::measure_text(window, text, size, family) as f64;
    let mut lyric = note.lyric.clone();
    if measure(&lyric) + 5.0 > width {
        lyric = format!("{}..", lyric.chars().next().unwrap_or_default());
        if measure(&lyric) + 5.0 > width {
            return;
        }
    }
    let text_top = (top + (height - line_height(size) as f64) / 2.0).round();
    let white = crate::theme::with_opacity(crate::theme::white(), opacity);
    layer.text(area.x + (left + 5.0) as f32, area.y + text_top as f32, lyric, size, white);
}

impl Render for PianoRoll {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = Self::layout(window);
        let Some(main) = self.main.upgrade() else {
            return div().size_full().into_any_element();
        };
        let main = main.read(cx);
        let project = main.doc().project();
        let theme = *main.theme();
        let family = main.family();
        let notes = layout.notes();
        self.vm.set_bounds(project, (notes.w as f64, notes.h as f64));

        let title = match self.vm.part(project) {
            Some(part) => {
                let track_name = project.tracks.get(part.track_no).map_or("", |t| t.track_name.as_str());
                format!("{track_name} - {}", part.name)
            }
            None => "Piano Roll".to_string(),
        };
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let (show_portrait, show_icon) = {
            let prefs = preferences::get();
            (prefs.show_portrait, prefs.show_icon)
        };
        let singer = self.vm.part(project).and_then(|part| project.tracks.get(part.track_no)).and_then(|track| track.singer_ref.as_ref());
        self.singer_images.update(singer, show_portrait, show_icon);
        let (mut background, behind_portrait) = self.scene(project, main, &layout, window);
        let foreground = DrawList { layers: background.layers.split_off(behind_portrait) };
        // `PortraitImage` sits at the top right of the notes canvas, 100 px from its right edge.
        // Its `Canvas` does not clip, so a tall portrait goes on behind the expressions.
        let portrait = self.singer_images.portrait.as_ref().filter(|_| self.vm.part(project).is_some()).map(|portrait| {
            gpui::img(portrait.image.clone())
                .absolute()
                .left(px(notes.x + notes.w - portrait.width - 100.0))
                .top(px(notes.y))
                .w(px(portrait.width))
                .h(px(portrait.height))
                .opacity(portrait.opacity)
        });
        // A 50 px image filling a 48 px border at the top left, below the track accent.
        let avatar = self.singer_images.avatar.as_ref().map(|avatar| {
            div().absolute().left(px(TRACK_ACCENT_WIDTH)).top(px(ROW)).w(px(48.0)).h(px(48.0)).overflow_hidden().child(
                gpui::img(avatar.clone()).absolute().left(px(-1.0)).top(px(-1.0)).w(px(50.0)).h(px(50.0)).object_fit(gpui::ObjectFit::Cover),
            )
        });
        let menu_items = menus::piano_roll_menu(main.strings());
        let popups: Vec<_> = self
            .popups
            .iter()
            .enumerate()
            .map(|(level, popup)| {
                let style = menus::PopupStyle { theme, family };
                let entries = popup.entries();
                let menu_layout = menus::popup_layout(window, &entries, family, popup.kind);
                let element = menus::render_popup(
                    &entries,
                    &menu_layout,
                    &style,
                    popup.highlighted,
                    move |this: &mut Self, index, window, cx| this.on_popup_hover(level, index, window, cx),
                    move |this: &mut Self, index, window, cx| this.on_popup_click(level, index, window, cx),
                    cx,
                );
                gpui::deferred(gpui::anchored().position(point(px(popup.x), px(popup.y))).child(element)).with_priority(level + 1)
            })
            .collect();

        div()
            .id("piano-roll")
            .track_focus(&self.focus)
            .size_full()
            .bg(theme.background)
            .font_family(family)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(|this: &mut Self, event: &gpui::KeyUpEvent, _, cx| {
                if event.keystroke.key == "s" {
                    this.release_split_key(cx);
                }
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, cx| paint::paint(background, point(px(0.0), px(0.0)), family, window, cx),
                )
                .absolute()
                .size_full(),
            )
            .children(portrait)
            .children(avatar)
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, cx| paint::paint(foreground, point(px(0.0), px(0.0)), family, window, cx),
                )
                .absolute()
                .size_full(),
            )
            .child(render_menu_bar(&menu_items, self.bar_menu, &theme, family, window, cx))
            .children(popups)
            .into_any_element()
    }
}

/// The `Menu` at the left of the toolbar row: 20 high inside the row's 2 px margin.
const MENU_BAR_MARGIN: f32 = 2.0;
const MENU_BAR_HEIGHT: f32 = 20.0;
/// The Batch header, whose last submenu is the `PluginMenu` that N opens.
const BATCH_MENU: usize = 2;

/// The headers open their submenu on a press, and while one is open, hovering another header
/// moves the open submenu to it, as Avalonia's `Menu` does.
fn render_menu_bar(
    items: &[menus::MenuItem],
    open: Option<usize>,
    theme: &Theme,
    family: &str,
    window: &Window,
    cx: &mut Context<PianoRoll>,
) -> impl IntoElement {
    let bounds = menus::menu_bar_item_bounds(window, items, family);
    let mut bar = div()
        .absolute()
        .top(px(MENU_BAR_MARGIN))
        .left(px(MENU_BAR_MARGIN))
        .h(px(MENU_BAR_HEIGHT))
        .flex()
        .flex_row()
        .bg(theme.background)
        .text_size(px(font_size::UI));
    let text_height = line_height(font_size::UI);
    let text_top = ((MENU_BAR_HEIGHT - text_height) / 2.0).round();
    for (index, (item, (x, width))) in items.iter().zip(bounds).enumerate() {
        let header_x = MENU_BAR_MARGIN + x;
        let mut cell = div()
            .id(("piano-roll-menu", index))
            .w(px(width))
            .h(px(MENU_BAR_HEIGHT))
            .pt(px(text_top))
            .line_height(px(text_height))
            .flex()
            .justify_center()
            .text_color(theme.foreground)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus);
                    if this.bar_menu == Some(index) {
                        this.close_popups();
                        cx.notify();
                    } else {
                        this.open_bar_menu(index, header_x, window, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, window, cx| {
                if this.bar_menu.is_some_and(|open| open != index) && index < 3 {
                    this.open_bar_menu(index, header_x, window, cx);
                }
            }))
            .child(item.header.clone());
        if open == Some(index) {
            cell = cell.bg(theme.background_pointer_over);
        }
        bar = bar.child(cell);
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::format::ustx;

    fn project_with_part(position: i32, duration: i32) -> (UProject, PartId) {
        let mut project = ustx::create();
        let part = UVoicePart { position, duration, ..Default::default() };
        let id = part.id;
        project.parts.push(UPart::Voice(part));
        (project, id)
    }

    #[test]
    fn a_new_window_zooms_to_one_bar_before_the_part_loads() {
        let (project, part_id) = project_with_part(3840, 3840);
        let mut vm = NotesViewModel::new(part_id, 5760);

        vm.set_bounds(&project, (716.0, 414.0));

        assert_eq!(vm.tick_width, 716.0 / 1920.0);
        assert_eq!(vm.tick_offset, 960.0);
    }

    #[test]
    fn loading_another_part_keeps_the_zoom() {
        let (mut project, part_id) = project_with_part(3840, 3840);
        let other = UVoicePart { position: 0, duration: 7680, ..Default::default() };
        let other_id = other.id;
        project.parts.push(UPart::Voice(other));
        let mut vm = NotesViewModel::new(part_id, 5760);
        vm.set_bounds(&project, (716.0, 414.0));

        vm.load_part(&project, other_id, 0);

        assert_eq!(vm.part_id, other_id);
        assert_eq!(vm.tick_width, 716.0 / 1920.0);
        assert_eq!(vm.tick_offset, 0.0);
    }

    fn quarter_note_grid(part_id: PartId) -> NotesViewModel {
        let mut vm = NotesViewModel::new(part_id, 0);
        vm.bounds = (960.0, 400.0);
        vm.tick_width = 0.5;
        vm.tick_offset = 0.0;
        vm.snap_div = 4;
        vm
    }

    #[test]
    fn the_play_pos_highlight_spans_the_snap_line_around_the_tick() {
        let (project, part_id) = project_with_part(3840, 3840);
        let vm = quarter_note_grid(part_id);

        assert_eq!(vm.tick_to_line_tick(&project, 3840, 500), (480, 960));
    }

    #[test]
    fn a_tick_left_of_the_view_gets_the_first_line_in_view() {
        let (project, part_id) = project_with_part(3840, 3840);
        let vm = quarter_note_grid(part_id);

        assert_eq!(vm.tick_to_line_tick(&project, 3840, -1000), (0, 480));
    }

    #[test]
    fn the_stationary_cursor_scrolls_by_what_passes_the_marker_margin() {
        let (_, part_id) = project_with_part(0, 3840);
        let vm = quarter_note_grid(part_id);

        assert_eq!(vm.auto_scroll_delta(800.0, 1, 0.75), 160.0);
        assert_eq!(vm.auto_scroll_delta(500.0, 1, 0.75), 0.0);
    }

    #[test]
    fn page_scroll_turns_a_page_when_the_play_pos_leaves_the_view() {
        let (_, part_id) = project_with_part(0, 3840);
        let vm = quarter_note_grid(part_id);

        assert_eq!(vm.auto_scroll_delta(1000.0, 2, 0.75), 1440.0);
    }
}

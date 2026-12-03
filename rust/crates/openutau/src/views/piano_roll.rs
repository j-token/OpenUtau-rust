//! The detached piano roll: `PianoRollDetachedWindow` around `PianoRoll.axaml`, with the
//! `NotesViewModel` geometry and the `TrackBackground`, `TickBackground` and `NotesCanvas`
//! drawing. The document stays in the main window, which this view reads and observes.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use openutau_render::RenderPhrase;

use gpui::{
    canvas, div, point, prelude::*, px, Context, CursorStyle, Entity, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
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
use openutau_classic::plugin::{self, Plugin, PluginRunner};
use openutau_core::util::path_manager::PathManager;
use openutau_formats::ust::UstPluginCodec;

use crate::document::{has_range_selection, TrackMixCommand};
use crate::i18n::Strings;
use crate::state::{clamp, Point};
use crate::theme::{font_size, line_height, Theme, UiFont};
use crate::views::chrome::{self, ScrollGeometry, ScrollPart, ScrollRange};
use crate::views::main_window::MainWindow;
use crate::views::menus;
use crate::views::lyric_box::{self, LyricBox, LyricKey, LyricTarget};
use crate::views::note_edit::{self, NoteEdit};
use crate::views::note_selection::NoteSelection;
use crate::views::notes_menu::{self, ContextItem, MenuAction};
use crate::views::search_bar::{self, SearchBar, SearchKey};
use crate::views::{curve_edit, exp_edit, note_hover, phoneme_edit, phonemes, pitch, pitch_draw, playback_note, portrait, split, vibrato, waveform};
use crate::views::{expressions, note_properties, render_edits};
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

/// The timeline press that holds the pointer: the left button moves the play position, the right
/// one selects a range once it moves [`RANGE_SELECT_THRESHOLD`] pixels.
#[derive(Clone, Copy)]
enum TimelineDrag {
    Seek,
    Range { start_x: f32 },
}

const RANGE_SELECT_THRESHOLD: f32 = 5.0;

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
    search_bar: Option<SearchBar>,
    /// `SearchBar.noteMode`: the mode the next search bar opens in.
    search_note_mode: bool,
    timeline_drag: Option<TimelineDrag>,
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
    hover_glow: note_hover::HoverGlow,
    /// `NotesViewModel.SelectableNote`: the note the pointer would pick, which glows.
    selectable_note: Option<NoteId>,
    hover_last_frame: Instant,
    hover_timer: Option<gpui::Task<()>>,
    hover_timer_running: bool,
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
    /// `Cursor` of the piano roll, the arrow while `None`.
    cursor: Option<CursorStyle>,
    /// The expression selector whose `ComboBox` drop-down is open, and the item under the pointer.
    exp_dropdown: Option<(usize, Option<usize>)>,
    /// `DocManager.Plugins`: the legacy plugins under the plugins folder.
    legacy_plugins: Vec<Plugin>,
    /// Where the pointer last moved over the menu bar.
    menu_bar_pointer: Option<gpui::Point<gpui::Pixels>>,
    /// `KeyboardPlayState`: the tone of the piano key held down.
    keyboard_tone: Option<i32>,
    /// `activeTone` of `NoteDrawEditState` and `NoteMoveEditState` while `PlayTone` sounds it.
    edit_tone: Option<i32>,
    /// The input method's composition for the text boxes.
    ime_marked: Option<String>,
    panel_view: note_properties::PanelView,
    /// The note properties' text box with the keyboard focus.
    panel_edit: Option<note_properties::PanelEdit>,
    /// The note properties' own choices, kept until the selection they were made for changes.
    panel_choices: RefCell<(Vec<NoteId>, note_properties::PanelChoices)>,
    /// The note properties' combo box whose drop-down is open.
    panel_dropdown: Option<note_properties::ComboDropDown>,
    /// The toolbar button under the pointer and its `ToolTip`.
    toolbar_tip: Option<(ToolbarButton, ToolTipState)>,
    toolbar_tip_timer: Option<gpui::Task<()>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ToolTipState {
    /// Until `ShowDelay` has passed.
    Waiting,
    /// Open where the pointer was then.
    Shown(f32, f32),
    /// Closed by a press, until the pointer leaves the button.
    Dismissed,
}

/// Avalonia's `ToolTip.ShowDelay`.
const TOOLTIP_SHOW_DELAY: Duration = Duration::from_millis(400);

/// `ViewConstants`' cursors. `cursorSizeAll` has no Windows cursor in GPUI, so moving notes
/// keeps the arrow.
mod cursors {
    use gpui::CursorStyle;
    pub const CROSS: CursorStyle = CursorStyle::Crosshair;
    pub const HAND: CursorStyle = CursorStyle::PointingHand;
    pub const NO: CursorStyle = CursorStyle::OperationNotAllowed;
    pub const SIZE_ALL: CursorStyle = CursorStyle::Arrow;
    pub const SIZE_NS: CursorStyle = CursorStyle::ResizeUpDown;
    pub const SIZE_WE: CursorStyle = CursorStyle::ResizeLeftRight;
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
    /// The cursor the press that begins this edit sets; `None` keeps the hover cursor.
    fn press_cursor(&self) -> Option<CursorStyle> {
        match self {
            Drag::Pan { .. } => Some(cursors::HAND),
            Drag::Erase { .. } | Drag::PhonemeReset => Some(cursors::NO),
            Drag::Resize(_) => Some(cursors::SIZE_WE),
            Drag::Move(_) => Some(cursors::SIZE_ALL),
            Drag::Select { .. } => Some(cursors::CROSS),
            _ => None,
        }
    }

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
        // `AddHandler(LostFocusEvent, ReleaseSplitKey)`: an undo group never stays open after S
        // can no longer be released here.
        cx.on_focus_out(&focus, window, |this, _, _, cx| this.release_split_key(cx)).detach();
        // `WindowDeactivated`: `LyricBox.EndEdit()` without committing.
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.release_split_key(cx);
                if this.lyric_box.take().is_some() {
                    this.ime_marked = None;
                    cx.notify();
                }
            }
        })
        .detach();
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
            search_bar: None,
            search_note_mode: true,
            timeline_drag: None,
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
            hover_glow: note_hover::HoverGlow::default(),
            selectable_note: None,
            hover_last_frame: Instant::now(),
            hover_timer: None,
            hover_timer_running: false,
            value_tip_pointer: (0.0, 0.0),
            selection_reversed: false,
            mouseover_phoneme: None,
            alias_error_tip: None,
            bar_menu: None,
            keyboard_split: None,
            split_key_held: false,
            cursor: None,
            exp_dropdown: None,
            legacy_plugins: plugin::load_all(&PathManager::inst().plugins_path()),
            menu_bar_pointer: None,
            keyboard_tone: None,
            edit_tone: None,
            ime_marked: None,
            panel_view: note_properties::PanelView::default(),
            panel_edit: None,
            panel_choices: RefCell::new((Vec::new(), note_properties::PanelChoices::new(&note_presets::current()))),
            panel_dropdown: None,
            toolbar_tip: None,
            toolbar_tip_timer: None,
        }
    }

    fn takes_text_input(&self) -> bool {
        self.lyric_box.is_some() || self.search_bar.as_ref().is_some_and(|bar| bar.focused) || self.panel_edit.is_some()
    }

    /// Text from the input handler, typed into the lyric box or the focused search box.
    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else {
            return;
        };
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        if let Some(lyric_box) = self.lyric_box.as_mut() {
            lyric_box.key(project, part, "", false, Some(text));
        } else if let Some(bar) = self.search_bar.as_mut().filter(|bar| bar.focused) {
            bar.key(part, "", false, Some(text));
        } else if let Some(edit) = self.panel_edit.as_mut() {
            edit.text.replace_text_in_range(None, text);
        }
        cx.notify();
    }

    /// `KeyboardPlayState.Begin` and `Update`: the key under the pointer sounds, and moving to
    /// another key ends the last one's tone.
    fn play_keyboard_tone(&mut self, main: &Entity<MainWindow>, keyboard: Rect, y: f32, cx: &mut Context<Self>) {
        let tone = note_edit::point_to_tone(&self.vm, (y - keyboard.y) as f64);
        if self.keyboard_tone == Some(tone) {
            return;
        }
        let playback = main.read(cx).playback();
        if let Some(active) = self.keyboard_tone {
            playback.end_tone(music_math::tone_to_freq(active as f64));
        }
        playback.play_tone(music_math::tone_to_freq(tone as f64));
        self.keyboard_tone = Some(tone);
    }

    /// `KeyboardPlayState.End`.
    fn end_keyboard_tone(&mut self, main: &Entity<MainWindow>, cx: &mut Context<Self>) {
        if let Some(active) = self.keyboard_tone.take() {
            main.read(cx).playback().end_tone(music_math::tone_to_freq(active as f64));
        }
    }

    /// The `Begin` of `NoteDrawEditState` and `NoteMoveEditState` with `PlayTone` on: the
    /// project stops playing and the note's tone sounds.
    fn start_edit_tone(&mut self, main: &Entity<MainWindow>, tone: i32, cx: &mut Context<Self>) {
        if !preferences::get().play_tone {
            return;
        }
        let playback = main.read(cx).playback();
        if playback.is_playing() {
            playback.stop_playback();
        }
        playback.play_tone(music_math::tone_to_freq(tone as f64));
        self.edit_tone = Some(tone);
    }

    /// Their `Update`: the tone follows the row under the pointer.
    fn follow_edit_tone(&mut self, main: &Entity<MainWindow>, tone: i32, cx: &mut Context<Self>) {
        let Some(active) = self.edit_tone.filter(|&active| active != tone) else {
            return;
        };
        let playback = main.read(cx).playback();
        playback.end_tone(music_math::tone_to_freq(active as f64));
        playback.play_tone(music_math::tone_to_freq(tone as f64));
        self.edit_tone = Some(tone);
    }

    /// Their `End`.
    fn end_edit_tone(&mut self, main: &Entity<MainWindow>, cx: &mut Context<Self>) {
        if let Some(active) = self.edit_tone.take() {
            main.read(cx).playback().end_tone(music_math::tone_to_freq(active as f64));
        }
    }

    /// `noteBatchEditCommand` for the edits that read the part's render phrases. The asynchronous
    /// ones run the renderer off the UI thread under `MessageBox.ShowProcessing`, then edit the
    /// part as one undo group.
    fn run_render_batch(&mut self, main: &Entity<MainWindow>, kind: notes_menu::RenderBatch, window: &mut Window, cx: &mut Context<Self>) {
        use notes_menu::RenderBatch;
        use crate::views::dialogs::message_box;

        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let part_id = part.id;
        let selected: Vec<NoteId> = self.selected_notes(part).iter().map(|n| n.id).collect();
        let all_phrases = self.final_pitch_phrases(project, main_window, part);
        if kind == RenderBatch::BakePitch {
            main.update(cx, |main, _| main.edit_doc(|doc| render_edits::bake_pitch(doc, part_id, &selected, &all_phrases)));
            return;
        }
        let look = main_window.look();
        let renderer = project.tracks.get(part.track_no).and_then(openutau_render::renderers::renderer_for);
        let (supported, name_key) = match kind {
            RenderBatch::LoadRenderedPitch => (renderer.is_some_and(|r| r.supports_render_pitch()), "pianoroll.menu.notes.loadrenderedpitch"),
            _ => (renderer.is_some_and(|r| r.supports_real_curve()), "pianoroll.menu.notes.refreshrealcurves"),
        };
        if !supported {
            let (error, message) = match kind {
                RenderBatch::LoadRenderedPitch => {
                    (anyhow::anyhow!("Current renderer doesn't support generating pitch curve"), look.get("errors.editing.autopitch.unsupported"))
                }
                _ => (anyhow::anyhow!("Not supported"), ""),
            };
            message_box::show_error(window, cx, look, &error, message);
            return;
        }
        let pitch_load = render_edits::PitchLoad::of(project, part);
        let phrases = match kind {
            RenderBatch::LoadRenderedPitch => render_edits::phrases_of_notes(part, &selected, &all_phrases),
            _ => all_phrases,
        };

        let name = look.get(name_key);
        let cancellation = openutau_render::CancellationToken::new();
        let on_closed: Box<dyn FnOnce(&mut gpui::App)> = Box::new({
            let cancellation = cancellation.clone();
            move |_| cancellation.cancel()
        });
        let processing = message_box::show_modal(window, cx, look, &format!("{name} - ? / ?"), look.get("pianoroll.menu.batch.running"), on_closed);
        let progress = Arc::new(parking_lot::Mutex::new(None::<(usize, usize)>));
        let task = cx.background_spawn({
            let progress = progress.clone();
            async move {
                let _hold = openutau_core::util::pre_render_hold::hold_pre_render();
                let report = |current, total| *progress.lock() = Some((current, total));
                match kind {
                    RenderBatch::LoadRenderedPitch => render_edits::RenderLoaded::Pitch(pitch_load.run(&phrases, &cancellation, &report)),
                    _ => render_edits::RenderLoaded::RealCurves(render_edits::load_real_curves(
                        pitch_load.part_position,
                        &phrases,
                        &cancellation,
                        &report,
                    )),
                }
            }
        });
        let main = main.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let mut task = task;
            let loaded = loop {
                let tick = cx.background_executor().timer(Duration::from_millis(100));
                match futures::future::select(&mut task, tick).await {
                    futures::future::Either::Left((loaded, _)) => break loaded,
                    futures::future::Either::Right(_) => {
                        if let (Some(handle), Some((current, total))) = (processing, progress.lock().take()) {
                            let _ = cx.update(|_, app| message_box::set_text(&handle, &format!("{name}: {current} / {total}"), app));
                        }
                    }
                }
            };
            let _ = cx.update(|_, app| {
                if let Some(handle) = processing {
                    message_box::close(&handle, app);
                }
                let Some(main) = main.upgrade() else {
                    return;
                };
                main.update(app, |main, cx| {
                    main.edit_doc(|doc| {
                        let Some(part) = doc.project().part(part_id).and_then(UPart::as_voice) else {
                            return;
                        };
                        let commands = loaded.commands(doc.project(), part);
                        if commands.is_empty() {
                            return;
                        }
                        doc.start_undo_group(Some(render_edits::BATCH_NOTE), true);
                        for command in commands {
                            doc.execute(command);
                        }
                        doc.end_undo_group();
                    });
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// `AddBreathNote`: asks for the breath lyric, "br" at first, for the selected notes.
    fn add_breath_note(&mut self, main: &Entity<MainWindow>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::dialogs::{message_box, type_in};

        let main_window = main.read(cx);
        let look = main_window.look();
        let Some(part) = self.vm.part(main_window.doc().project()) else {
            return;
        };
        let part_id = part.id;
        let selected: Vec<NoteId> = self.selected_notes(part).iter().map(|n| n.id).collect();
        if selected.is_empty() {
            let (text, title) = (look.get("lyrics.selectnotes"), look.get("lyrics.caption"));
            message_box::show(window, cx, look, text, title, message_box::MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            return;
        }
        let main = main.downgrade();
        let options = type_in::TypeInOptions { title: look.get("pianoroll.menu.notes.addbreath"), text: "br", prompt: None, height: None };
        type_in::open(
            window,
            cx,
            look,
            options,
            Box::new(move |value, _, cx| {
                if value.trim().is_empty() {
                    return;
                }
                let edit = openutau_doc::editing::AddBreathNote::new(&value);
                if let Some(main) = main.upgrade() {
                    main.update(cx, |main, cx| {
                        main.edit_doc(|doc| openutau_doc::editing::BatchEdit::run(&edit, doc, part_id, &selected));
                        cx.notify();
                    });
                }
            }),
        );
    }

    /// `CommonnotePaste`: the clipboard's commonnote notes, the first at the play position, then
    /// the part grown to hold them. Text that is not JSON fails as the original's macro does.
    fn commonnote_paste(&mut self, main: &Entity<MainWindow>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()).filter(|text| !text.is_empty()) else {
            return;
        };
        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let mut notes = match openutau_formats::commonnote::loads(&text, project) {
            Ok(Some(notes)) if !notes.is_empty() => notes,
            Ok(_) => return,
            Err(error) => {
                let look = main_window.look();
                let message = look.get("errors.failed.runeditingmacro");
                crate::views::dialogs::message_box::show_error(window, cx, look, &error, message);
                return;
            }
        };
        let left = main_window.doc().play_pos_tick;
        if left < part.position {
            return;
        }
        let min_position = notes.iter().map(|note| note.position).min().unwrap_or(0);
        let offset = left - min_position - part.position;
        for note in &mut notes {
            note.position += offset;
        }
        let part_id = part.id;
        let add = AddNoteCommand::new(project, part_id, notes);
        main.update(cx, |main, cx| {
            main.start_undo_group("command.batch.note");
            main.execute(Box::new(add));
            let project = main.doc().project();
            let shortfall = project.part(part_id).and_then(UPart::as_voice).map(|part| part.min_dur_tick(&project.time_axis) - part.duration);
            if let Some(delta) = shortfall.filter(|&delta| delta > 0) {
                main.execute(Box::new(openutau_doc::commands::ResizeVoicePartCommand::new(part_id, delta, false)));
            }
            main.end_undo_group();
            cx.notify();
        });
    }

    fn legacy_plugin_names(&self) -> Vec<String> {
        self.legacy_plugins.iter().map(|plugin| plugin.name.clone()).collect()
    }

    /// `legacyPluginCommand`: runs the plugin on the selection, or on the whole part when none
    /// is selected, off the UI thread, then replaces the notes as one undo group.
    fn run_legacy_plugin(&mut self, main: &Entity<MainWindow>, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plugin) = self.legacy_plugins.get(index).cloned() else {
            return;
        };
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project).filter(|part| !part.notes.is_empty()) else {
            return;
        };
        let selected = self.selected_notes(part);
        let (first, last) = match (selected.first(), selected.last()) {
            (Some(first), Some(last)) => (first.id, last.id),
            _ => (part.notes[0].id, part.notes[part.notes.len() - 1].id),
        };
        let (project, part) = (project.clone(), part.clone());
        let cache_path = PathManager::inst().cache_path.clone();
        let task = cx.background_spawn(async move {
            let replaced = RefCell::new(None);
            let failed = RefCell::new(None);
            let codec = UstPluginCodec { cache_dir: cache_path.to_string_lossy().into_owned() };
            PluginRunner::new(&cache_path, codec, |event| *replaced.borrow_mut() = Some(event), |error| *failed.borrow_mut() = Some(error))
                .execute(&project, &part, Some(first), Some(last), &plugin);
            (replaced.into_inner(), failed.into_inner())
        });
        let main = main.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let (replaced, failed) = task.await;
            let _ = this.update_in(cx, |_, window, cx| {
                let Some(main) = main.upgrade() else {
                    return;
                };
                if let Some(event) = replaced {
                    main.update(cx, |main, _| {
                        let remove_ids = event.to_remove.iter().map(|note| note.id).collect();
                        main.start_undo_group("command.batch.plugin");
                        main.execute(Box::new(RemoveNoteCommand::new(event.part, remove_ids)));
                        let add = AddNoteCommand::new(main.doc().project(), event.part, event.to_add);
                        main.execute(Box::new(add));
                        main.end_undo_group();
                    });
                }
                if let Some(error) = failed {
                    let look = main.read(cx).look();
                    crate::views::dialogs::message_box::show_error(window, cx, look, &error.error, &error.message);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The layout of a selector's expression drop-down.
    fn exp_dropdown_at(&self, selector: usize, main: &MainWindow, window: &Window) -> Option<expressions::Dropdown> {
        let area = Self::layout(window).expressions();
        let column = Rect::new(0.0, area.y, KEYBOARD_WIDTH, area.h);
        let labels = expressions::dropdown_labels(main.doc().project());
        let family = main.family();
        let measure = |text: &str, size: f32| menus::measure_text(window, text, size, family);
        Some(expressions::Dropdown::new(column, selector, &labels, &measure))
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

    /// `SelectableNote` of `NotesCanvasPointerMoved`: the open part's note under the pointer,
    /// for the tools that pick notes or with Ctrl.
    fn selectable_note_at(&self, (x, y): (f32, f32), ctrl: bool, window: &Window, cx: &Context<Self>) -> Option<NoteId> {
        let notes = Self::layout(window).notes();
        let over_phonemes = preferences::get().show_phoneme && Self::phoneme_band(window).contains(x, y);
        if !notes.contains(x, y) || over_phonemes {
            return None;
        }
        let tool = preferences::get().edit_tool.base_tool;
        if !matches!(tool, CURSOR_TOOL | PEN_TOOL | ERASER_TOOL | KNIFE_TOOL) && !ctrl {
            return None;
        }
        let main = self.main.upgrade()?;
        let part = self.vm.part(main.read(cx).doc().project())?;
        note_edit::hit_note(&self.vm, part, (x - notes.x) as f64, (y - notes.y) as f64).map(|hit| hit.note_id)
    }

    /// `NotesCanvas.SetHoveredNote`, running `hoverTimer` while the glow moves.
    fn set_hovered_note(&mut self, note: Option<NoteId>, cx: &mut Context<Self>) {
        let note = note.filter(|_| preferences::get().note_hover_glow);
        if !self.hover_glow.set(note) {
            return;
        }
        self.hover_last_frame = Instant::now();
        if self.hover_timer_running {
            return;
        }
        self.hover_timer_running = true;
        self.hover_timer = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(note_hover::FRAME_MS)).await;
            let running = this
                .update(cx, |this, cx| {
                    let now = Instant::now();
                    let dt = now.duration_since(this.hover_last_frame).as_secs_f32();
                    this.hover_last_frame = now;
                    let (changed, running) = this.hover_glow.step(dt);
                    if changed {
                        cx.notify();
                    }
                    this.hover_timer_running = running;
                    running
                })
                .unwrap_or(false);
            if !running {
                break;
            }
        }));
    }

    /// The cursors `NotesCanvasPointerMoved`, `PhonemeCanvasPointerMoved` and
    /// `ExpCanvasPointerMoved` set without an edit; elsewhere the arrow.
    fn hover_cursor(&self, (x, y): (f32, f32), ctrl: bool, window: &Window, cx: &Context<Self>) -> Option<CursorStyle> {
        let main = self.main.upgrade()?;
        let main = main.read(cx);
        let project = main.doc().project();
        let part = self.vm.part(project)?;
        let band = Self::phoneme_band(window);
        if preferences::get().show_phoneme && band.contains(x, y) {
            let point = ((x - band.x) as f64, (y - band.y) as f64);
            if self.alias_at(main, point, window).is_some() {
                return None;
            }
            let hit = phonemes::hit_phoneme(&self.vm, project, part, point);
            return hit.filter(|hit| hit.handle != phonemes::PhonemeHandle::Body).map(|_| cursors::SIZE_WE);
        }
        let notes = Self::layout(window).notes();
        if !notes.contains(x, y) {
            return None;
        }
        let point = ((x - notes.x) as f64, (y - notes.y) as f64);
        let (tool, show_pitch, show_vibrato, lock_pitch, lock_vibrato) = {
            let prefs = preferences::get();
            let tool = prefs.edit_tool.base_tool;
            (tool, prefs.show_pitch, prefs.show_vibrato, prefs.lock_unselected_notes_pitch, prefs.lock_unselected_notes_vibrato)
        };
        if ((5..=9).contains(&tool) || tool == ERASER_TOOL) && !ctrl {
            return None;
        }
        let pitch_point_tool = tool == PITCH_POINT_TOOL && !ctrl;
        if show_pitch && pitch::hit_pitch_point(&self.vm, project, part, &self.selection, lock_pitch, pitch_point_tool, point).is_some() {
            return Some(cursors::HAND);
        }
        if pitch_point_tool {
            return None;
        }
        if let Some(hit) = vibrato::hit_vibrato(&self.vm, project, part, &self.selection, lock_vibrato, point).filter(|_| show_vibrato) {
            return Some(match hit.handle {
                vibrato::VibratoHandle::Depth => cursors::SIZE_NS,
                vibrato::VibratoHandle::Period => cursors::SIZE_WE,
                _ => cursors::HAND,
            });
        }
        match note_edit::hit_note(&self.vm, part, point.0, point.1) {
            Some(hit) if hit.resize.is_some() => Some(cursors::SIZE_WE),
            None if tool == CURSOR_TOOL || ctrl => Some(cursors::CROSS),
            _ => None,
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
        let project = main.read(cx).doc().project();
        self.vm.load_part(project, part_id, tick);
        self.selection.clear();
        self.hover_glow = note_hover::HoverGlow::default();
        self.selectable_note = None;
        // `SearchNoteViewModel.OnNext` on `LoadPartNotification`.
        if let (Some(bar), Some(part)) = (self.search_bar.as_mut(), self.vm.part(project)) {
            bar.search(part);
            let found = bar.next();
            self.select_search_match(project, found);
        }
    }

    /// `PointToLineTick` on the timeline: the snap lines around the pointer, in project ticks.
    fn timeline_line_ticks(&self, project: &UProject, layout: &PianoRollLayout, x: f32) -> Option<(i32, i32)> {
        let part = self.vm.part(project)?;
        let tick = note_edit::point_to_tick(&self.vm, (x - layout.timeline().x) as f64);
        let (left, right) = self.vm.tick_to_line_tick(project, part.position, tick);
        Some((left + part.position, right + part.position))
    }

    /// `TimelinePointerPressed`, `TimelinePointerMoved` and `TimelinePointerReleased`.
    fn on_timeline_pointer(&mut self, main: &Entity<MainWindow>, layout: &PianoRollLayout, x: f32, released: bool, cx: &mut Context<Self>) {
        let Some(drag) = self.timeline_drag else {
            return;
        };
        let Some((left, right)) = self.timeline_line_ticks(main.read(cx).doc().project(), layout, x) else {
            return;
        };
        match drag {
            TimelineDrag::Seek if !released => main.update(cx, |main, cx| {
                main.move_play_pos_tick(left);
                cx.notify();
            }),
            TimelineDrag::Seek => {}
            TimelineDrag::Range { start_x } => {
                let moved = (x - start_x).abs() >= RANGE_SELECT_THRESHOLD;
                // A release only clears the range when the pointer has not moved.
                let range = if released {
                    (!moved).then_some((0, 0))
                } else if moved {
                    self.timeline_line_ticks(main.read(cx).doc().project(), layout, start_x).map(|(start_left, start_right)| (start_left.min(left), start_right.max(right)))
                } else {
                    None
                };
                if let Some((start, end)) = range {
                    main.update(cx, |main, cx| {
                        main.set_range_selection(start, end);
                        cx.notify();
                    });
                }
            }
        }
        if released {
            self.timeline_drag = None;
        }
    }

    /// `NotesCanvas.OnPointerExited` when the pointer leaves the window, and the search bar's
    /// `:pointerover` styles.
    fn on_pointer_left(&mut self, cx: &mut Context<Self>) {
        self.selectable_note = None;
        self.set_hovered_note(None, cx);
        if let Some(bar) = self.search_bar.as_mut().filter(|bar| bar.hovered.is_some()) {
            bar.hovered = None;
            cx.notify();
        }
    }

    /// `NotesViewModel.SelectNote` and `FocusNoteNotification` for a search match.
    fn select_search_match(&mut self, project: &UProject, found: Option<NoteId>) {
        let Some(note_id) = found else {
            return;
        };
        self.selection = vec![note_id];
        self.selection_reversed = false;
        let note = self.vm.part(project).and_then(|part| part.notes.iter().find(|note| note.id == note_id)).cloned();
        if let Some(note) = note {
            self.vm.focus_note(project, &note);
        }
    }

    /// `PianoRollWindow.SearchNote`.
    fn show_search_bar(&mut self, project: &UProject) {
        let Some(part) = self.vm.part(project).filter(|part| !part.notes.is_empty()) else {
            return;
        };
        let first_lyric = self.selected_notes(part).first().map(|note| note.lyric.clone());
        self.search_bar = Some(SearchBar::show(part, first_lyric.as_deref(), self.search_note_mode));
    }

    /// `SearchBar.Hide`.
    fn hide_search_bar(&mut self) {
        if let Some(bar) = self.search_bar.take() {
            self.search_note_mode = bar.note_mode;
        }
    }

    fn search_bar_layout(&self, main: &MainWindow, layout: &PianoRollLayout, window: &mut Window) -> search_bar::BarLayout {
        let family = main.family();
        search_bar::layout(layout.notes(), main.strings(), &|text, size| menus::measure_text(window, text, size, family))
    }

    /// Clicks on the search bar's radio buttons, text box and buttons.
    fn on_search_bar_click(&mut self, project: &UProject, hit: search_bar::Hit) {
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let Some(bar) = self.search_bar.as_mut() else {
            return;
        };
        // Every control but the text box takes the focus from it.
        let gets_focus = hit == search_bar::Hit::Box && !bar.focused;
        if hit == search_bar::Hit::Box {
            bar.focused = true;
        } else {
            bar.lose_focus();
        }
        match hit {
            search_bar::Hit::NoteMode => bar.set_note_mode(part, true),
            search_bar::Hit::AliasMode => bar.set_note_mode(part, false),
            // `Box_GotFocus`.
            search_bar::Hit::Box => bar.all_selected |= gets_focus,
            search_bar::Hit::Button(search_bar::Button::Next) => {
                let found = bar.next();
                self.select_search_match(project, found);
            }
            search_bar::Hit::Button(search_bar::Button::Prev) => {
                let found = bar.prev();
                self.select_search_match(project, found);
            }
            search_bar::Hit::Button(search_bar::Button::All) => {
                self.selection = bar.matches().to_vec();
                self.selection_reversed = false;
            }
            search_bar::Hit::Button(search_bar::Button::Close) => self.hide_search_bar(),
            search_bar::Hit::Background => {}
        }
    }

    /// `Box_KeyDown` while the search box has the focus.
    fn on_search_key(&mut self, project: &UProject, event: &KeyDownEvent) {
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let Some(bar) = self.search_bar.as_mut() else {
            return;
        };
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        let shift_only = m.shift && !m.control && !m.alt && !m.platform;
        let typed = keystroke.key_char.as_deref().filter(|_| !m.control && !m.alt);
        match bar.key(part, &keystroke.key, shift_only, typed) {
            SearchKey::Next => {
                let found = bar.next();
                self.select_search_match(project, found);
            }
            SearchKey::Prev => {
                let found = bar.prev();
                self.select_search_match(project, found);
            }
            SearchKey::Hide => self.hide_search_bar(),
            SearchKey::Edited | SearchKey::Ignored => {}
        }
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
                plugin_names: self.legacy_plugin_names(),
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
        // Measured on the original: the submenu opens at the bottom of the 24 px toolbar row,
        // below the row's margin as well as the header.
        let y = 2.0 * MENU_BAR_MARGIN + MENU_BAR_HEIGHT;
        self.popups = vec![MenuPopup { items, x: header_x, y, highlighted: None, kind: menus::PopupKind::Menu }];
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
            let above: f32 = popup.items[..index].iter().map(ContextItem::height).sum();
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
        // In a top menu's own submenu, Left and Right move to the neighbouring header, unless
        // Right opens the highlighted item's submenu.
        if let Some(open) = self.bar_menu.filter(|_| level == 0) {
            let opens_submenu = self.popups[0].highlighted.is_some_and(|index| !self.popups[0].items[index].children.is_empty());
            let target = match key {
                "left" => Some((open + BAR_SUBMENUS - 1) % BAR_SUBMENUS),
                "right" if !opens_submenu => Some((open + 1) % BAR_SUBMENUS),
                _ => None,
            };
            if let (Some(target), Some(main)) = (target, self.main.upgrade()) {
                let bounds = {
                    let main = main.read(cx);
                    let headers = menus::piano_roll_menu(main.strings());
                    menus::menu_bar_item_bounds(window, &headers, main.family())
                };
                if let Some(&(x, _)) = bounds.get(target) {
                    self.open_bar_menu(target, MENU_BAR_MARGIN + x, window, cx);
                    if let Some(popup) = self.popups.first_mut() {
                        popup.highlighted = Some(0);
                    }
                }
                return;
            }
        }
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
                        submenu.highlighted = submenu.items.iter().position(|item| !item.separator);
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
            MenuAction::Dialog(notes_menu::PendingDialog::PasteParams) => {
                let selected = self.vm.part(project).map(|part| self.selected_notes(part).iter().map(|n| n.id).collect()).unwrap_or_default();
                main.update(cx, |main, cx| main.paste_selected_params(part_id, selected, window, cx));
            }
            MenuAction::Dialog(notes_menu::PendingDialog::SearchNote) => self.show_search_bar(project),
            MenuAction::Dialog(notes_menu::PendingDialog::NoteDefaults) => {
                let look = main.read(cx).look();
                crate::views::dialogs::note_defaults::open(window, cx, look);
            }
            MenuAction::LegacyPlugin(index) => self.run_legacy_plugin(main, index, window, cx),
            MenuAction::PluginOpenFolder => cx.open_with_system(&PathManager::inst().plugins_path()),
            MenuAction::PluginReload => self.legacy_plugins = plugin::load_all(&PathManager::inst().plugins_path()),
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
            MenuAction::RenderBatch(kind) => self.run_render_batch(main, kind, window, cx),
            MenuAction::Quantize => {
                let selected = self.vm.part(project).map(|part| self.selected_notes(part).iter().map(|n| n.id).collect::<Vec<_>>()).unwrap_or_default();
                let edit = openutau_doc::editing::QuantizeNotes::new(project.resolution() * 4 / self.vm.snap_div.max(1));
                main.update(cx, |main, _| main.edit_doc(|doc| openutau_doc::editing::BatchEdit::run(&edit, doc, part_id, &selected)));
            }
            MenuAction::AddBreath => self.add_breath_note(main, window, cx),
            MenuAction::CommonnoteCopy => {
                if let Some(part) = self.vm.part(project) {
                    let selected = self.selected_notes(part);
                    let notes: Vec<UNote> = if selected.is_empty() { part.notes.clone() } else { selected.into_iter().cloned().collect() };
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(openutau_formats::commonnote::dumps(&notes, project)));
                }
            }
            MenuAction::CommonnotePaste => self.commonnote_paste(main, window, cx),
            MenuAction::SliderBatch(kind) => {
                let selected = self.vm.part(project).map(|part| self.selected_notes(part).iter().map(|n| n.id).collect()).unwrap_or_default();
                kind.open(main, part_id, selected, window, cx);
            }
            MenuAction::LyricsReplace => crate::views::dialogs::lyrics_replace::open(window, cx, main, part_id, &self.selection.iter().copied().collect::<Vec<_>>()),
            MenuAction::NotePhonemizer(name) => {
                let Some(part) = self.vm.part(project) else {
                    return;
                };
                let commands = note_properties::phonemizer_commands(project, part, &self.selected_notes(part), name);
                Self::execute_group(main, "command.property.edit", commands, cx);
            }
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let was_editing = self.drag.is_some();
        self.set_hovered_note(None, cx);
        self.handle_mouse_down(event, window, cx);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let layout = Self::layout(window);
        let in_expressions = layout.expressions().contains(x, y);
        if was_editing && self.drag.is_none() {
            // A press while another edit holds the pointer only ends it.
            self.cursor = None;
        } else if event.button == MouseButton::Right && in_expressions {
            self.cursor = Some(cursors::NO);
        } else if event.button == MouseButton::Left && in_expressions {
            self.cursor = None;
        } else if !was_editing {
            if let Some(cursor) = self.drag.as_ref().and_then(Drag::press_cursor) {
                self.cursor = Some(cursor);
            }
        }
    }

    fn handle_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
        if let Some(dropdown) = self.panel_dropdown.take() {
            self.on_panel_dropdown_press(&main, dropdown, x, y, event.button == MouseButton::Left, cx);
            cx.notify();
            return;
        }
        // A press anywhere but on the focused text box takes the focus from it.
        if self.panel_edit.is_some() && !self.press_on_panel_edit(&main, &layout, x, y, window, cx) {
            self.commit_panel_edit(&main, cx);
        }
        // The drop-down dismisses on a press outside it, which goes no further.
        if let Some((selector, _)) = self.exp_dropdown.take() {
            let main_window = main.read(cx);
            let chosen = self
                .exp_dropdown_at(selector, main_window, window)
                .and_then(|dropdown| dropdown.item_at(x, y))
                .filter(|_| event.button == MouseButton::Left);
            if let Some(item) = chosen {
                self.curve_selection.clear();
                main.update(cx, |main, _| main.edit_doc(|doc| expressions::choose(doc.project_mut(), selector, item)));
            }
            cx.notify();
            return;
        }
        let selector_column = Rect::new(0.0, layout.expressions().y, KEYBOARD_WIDTH, layout.expressions().h);
        if event.button == MouseButton::Left && preferences::get().show_expressions {
            if let Some(index) = expressions::selector_at(selector_column, x, y) {
                self.select_expression(&main, index, cx);
                return;
            }
            if let Some(index) = expressions::combo_at(selector_column, x, y) {
                self.exp_dropdown = Some((index, None));
                cx.notify();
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
            // The composition belonged to the closed box; the next box starts without it.
            self.ime_marked = None;
        }
        if self.search_bar.is_some() {
            let bar_layout = self.search_bar_layout(main.read(cx), &layout, window);
            match search_bar::hit(&bar_layout, x, y) {
                Some(hit) => {
                    if event.button == MouseButton::Left {
                        self.on_search_bar_click(main.read(cx).doc().project(), hit);
                    }
                    cx.notify();
                    return;
                }
                None => {
                    if let Some(bar) = self.search_bar.as_mut() {
                        bar.lose_focus();
                    }
                }
            }
        }
        if layout.timeline().contains(x, y) && matches!(event.button, MouseButton::Left | MouseButton::Right) {
            if event.button == MouseButton::Left {
                self.timeline_drag = Some(TimelineDrag::Seek);
                self.on_timeline_pointer(&main, &layout, x, false, cx);
                // `TimelineDoubleTapped`.
                if event.click_count == 2 {
                    main.update(cx, |main, cx| {
                        main.set_range_selection(0, 0);
                        cx.notify();
                    });
                }
            } else {
                self.timeline_drag = Some(TimelineDrag::Range { start_x: x });
            }
            cx.notify();
            return;
        }
        // `KeyboardPointerPressed`: any button, while no key is held.
        if layout.keyboard().contains(x, y) {
            if self.keyboard_tone.is_none() {
                self.play_keyboard_tone(&main, layout.keyboard(), y, cx);
            }
            return;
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
            let tool = (0..expressions::CURVE_TOOLS.len())
                .filter(|_| self.shows_curve_toolbar(main.read(cx).doc().project()))
                .find(|&i| expressions::curve_tool_rect(exp_area, i).contains(x, y));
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
        let no_modifiers = !event.modifiers.modified();
        if matches!(event.button, MouseButton::Left | MouseButton::Right) && no_modifiers && notes.contains(x, y) && self.drag.is_none() {
            // The press goes on as on the open part's notes, now in the other part.
            let point = ((x - notes.x) as f64, (y - notes.y) as f64);
            if let Some(other) = self.hit_other_part_note(project, point) {
                self.open_other_part(&main, other, cx);
            }
        }
        let project = main.read(cx).doc().project();
        if event.button == MouseButton::Right && notes.contains(x, y) && self.drag.is_none() {
            let point = ((x - notes.x) as f64, (y - notes.y) as f64);
            self.begin_right_press(&main, point, event.modifiers, (x, y), cx);
            cx.notify();
            return;
        }
        let show_note_params = preferences::get().show_note_params;
        if event.button == MouseButton::Right && show_note_params && layout.note_properties().contains(x, y) {
            self.begin_panel_edit(&main, &layout, event.button, event.click_count, x, y, window, cx);
            cx.notify();
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        if let Some(item) = Self::toolbar_item_at(main.read(cx), &layout, window, x, y) {
            if let Some((_, state)) = self.toolbar_tip.as_mut() {
                *state = ToolTipState::Dismissed;
            }
            let main_window = main.read(cx);
            self.on_toolbar_click(&item, main_window.doc().project(), main_window.strings());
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
            self.begin_panel_edit(&main, &layout, event.button, event.click_count, x, y, window, cx);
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
    /// `HitTestOtherPartNote`: the other part on the track whose note is at the point, or,
    /// outside the open part, the part the point is in; `None` when the open part's note, pitch
    /// point or vibrato handle is there.
    fn hit_other_part_note(&self, project: &UProject, point: (f64, f64)) -> Option<PartId> {
        let part = self.vm.part(project)?;
        let (show_pitch, show_vibrato, lock_pitch, lock_vibrato, pitch_point_tool) = {
            let prefs = preferences::get();
            let pitch_point_tool = prefs.edit_tool.base_tool == PITCH_POINT_TOOL;
            (prefs.show_pitch, prefs.show_vibrato, prefs.lock_unselected_notes_pitch, prefs.lock_unselected_notes_vibrato, pitch_point_tool)
        };
        let open_part_hit = note_edit::hit_note(&self.vm, part, point.0, point.1).is_some()
            || (show_pitch && pitch::hit_pitch_point(&self.vm, project, part, &self.selection, lock_pitch, pitch_point_tool, point).is_some())
            || (show_vibrato && vibrato::hit_vibrato(&self.vm, project, part, &self.selection, lock_vibrato, point).is_some());
        if open_part_hit {
            return None;
        }
        let tick = note_edit::point_to_tick(&self.vm, point.0) + part.position;
        let tone = note_edit::point_to_tone_double(&self.vm, point.1);
        // Parts later in the project are drawn on top in the parts panel, so they come first.
        let others: Vec<&UVoicePart> =
            project.parts.iter().rev().filter_map(UPart::as_voice).filter(|p| p.track_no == part.track_no && p.id != part.id).collect();
        let note_hit = others.iter().find(|other| {
            other.notes.iter().any(|note| {
                other.position + note.position <= tick && tick <= other.position + note.end() && (tone - note.adjusted_tone() as f64).abs() <= 0.5
            })
        });
        if let Some(other) = note_hit {
            return Some(other.id);
        }
        if part.position <= tick && tick < part.end() {
            return None;
        }
        others.iter().find(|other| other.position <= tick && tick < other.end()).map(|other| other.id)
    }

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

    /// The press handlers of `NotePropertiesControl` and `NotePropertyExpression`: the sliders,
    /// text boxes, buttons, combo boxes, toggle switch and check box of the panel.
    #[allow(clippy::too_many_arguments)]
    fn begin_panel_edit(
        &mut self,
        main: &Entity<MainWindow>,
        layout: &PianoRollLayout,
        button: MouseButton,
        click_count: usize,
        x: f32,
        y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use note_properties::{PanelHit, SliderTag};

        let main_window = main.read(cx);
        let (strings, family) = (main_window.strings(), main_window.family());
        let project = main_window.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let values = self.panel_values(project, part, strings);
        let measure = |text: &str, size: f32| menus::measure_text(window, text, size, family);
        let Some(hit) = note_properties::hit_test(layout.note_properties(), &values, &self.panel_view, x, y, &measure) else {
            return;
        };
        let right = button == MouseButton::Right;
        let selected = self.selected_notes(part);
        let presets = note_presets::current();
        match hit {
            PanelHit::Header(index) => {
                if button == MouseButton::Left {
                    self.panel_view.toggle(layout.note_properties(), &values, index);
                }
            }
            // The expanders' content is disabled while no note is selected.
            _ if self.selection.is_empty() => {}
            PanelHit::Slider { enabled: false, .. } | PanelHit::Text { enabled: false, .. } => {}
            PanelHit::Slider { slider, .. } if right => {
                let (name_key, commands) = match slider.tag {
                    SliderTag::AutoVibratoLength => return,
                    SliderTag::Exp(index) => {
                        let Some(exp) = values.expressions.get(index) else {
                            return;
                        };
                        ("command.property.edit", note_properties::exp_commands(project, part, &selected, &exp.abbr, None))
                    }
                    tag => {
                        let reset = tag.reset_value(&presets);
                        let auto_vibrato = values.auto_vibrato_min_length();
                        ("command.property.reset", note_properties::slider_commands(project, part, &selected, tag, reset, &presets, auto_vibrato))
                    }
                };
                Self::execute_group(main, name_key, commands, cx);
            }
            // `OnComboBoxPointerPressed`: a right press resets the expression.
            PanelHit::Combo(note_properties::ComboKind::ExpOptions(index), _) if right => {
                if let Some(exp) = values.expressions.get(index) {
                    let commands = note_properties::exp_commands(project, part, &selected, &exp.abbr, None);
                    Self::execute_group(main, "command.property.edit", commands, cx);
                }
            }
            _ if button != MouseButton::Left => {}
            PanelHit::Slider { slider, .. } => {
                main.update(cx, |main, _| main.start_undo_group("command.property.edit"));
                self.drag = Some(Drag::PanelSlider(slider));
                self.apply_panel_slider(main, slider, x, cx);
            }
            PanelHit::Text { field, rect, .. } => {
                if self.panel_edit.as_ref().is_none_or(|edit| edit.field != field) {
                    self.panel_edit = Some(note_properties::PanelEdit::new(field, values.field_text(field)));
                    self.ime_marked = None;
                }
                if let Some(edit) = self.panel_edit.as_mut() {
                    edit.click(x - rect.x, click_count, &measure);
                }
            }
            PanelHit::Phonemizer(button) => {
                // `OnPhonemizerButtonClicked` opens nothing on a note that extends another.
                if !values.phonemizer_enabled {
                    return;
                }
                let track_phonemizer = project.tracks.get(part.track_no).map_or("", |t| t.phonemizer_id.as_str());
                let recent = preferences::get().recent_phonemizers.clone();
                let items = note_properties::phonemizer_menu(strings, track_phonemizer, &recent);
                let entries: Vec<menus::MenuEntry> = items.iter().map(ContextItem::entry).collect();
                let menu = menus::popup_layout(window, &entries, family, menus::PopupKind::Context);
                let window_height = f32::from(window.viewport_size().height);
                let (menu_x, menu_y) = note_properties::phonemizer_menu_origin(button, menu.width, menu.height, window_height);
                self.popups = vec![MenuPopup::context(items, menu_x, menu_y)];
            }
            PanelHit::Combo(combo, rect) => {
                let items = note_properties::combo_items(combo, &values, &presets, strings);
                let bottom = layout.note_properties().y + layout.note_properties().h;
                let selected = note_properties::combo_selected(combo, &values);
                self.panel_dropdown = Some(note_properties::ComboDropDown::new(combo, rect, &items, selected, bottom, &measure));
            }
            PanelHit::Save(kind) => self.save_panel_preset(main, kind, &values, selected.first().map(|note| (*note).clone()), window, cx),
            PanelHit::Remove(kind) => self.remove_panel_preset(kind),
            PanelHit::VibratoToggle => {
                let commands = note_properties::vibrato_toggle_commands(project, part, &selected, &presets, values.auto_vibrato_min_length());
                Self::execute_group(main, "command.vibrato.edit", commands, cx);
            }
            PanelHit::AutoVibratoCheck => self.update_panel_choices(|choices| choices.auto_vibrato_toggle = !choices.auto_vibrato_toggle),
        }
    }

    fn execute_group(main: &Entity<MainWindow>, name_key: &'static str, commands: Vec<Box<dyn UCommand>>, cx: &mut Context<Self>) {
        main.update(cx, |main, cx| {
            main.start_undo_group(name_key);
            for command in commands {
                main.execute(command);
            }
            main.end_undo_group();
            cx.notify();
        });
    }

    /// The panel's choices, reset as `OnSelectNotes` does when the selection has changed.
    fn panel_choices(&self) -> note_properties::PanelChoices {
        let mut stored = self.panel_choices.borrow_mut();
        if stored.0 != self.selection {
            *stored = (self.selection.clone(), note_properties::PanelChoices::new(&note_presets::current()));
        }
        stored.1.clone()
    }

    fn update_panel_choices(&self, update: impl FnOnce(&mut note_properties::PanelChoices)) {
        self.panel_choices();
        update(&mut self.panel_choices.borrow_mut().1);
    }

    /// `OnTextBoxLostFocus`: the focused text box's changed text goes to the selected notes.
    fn commit_panel_edit(&mut self, main: &Entity<MainWindow>, cx: &mut Context<Self>) {
        let Some(edit) = self.panel_edit.take() else {
            return;
        };
        self.ime_marked = None;
        let Some(text) = edit.changed_text() else {
            return;
        };
        if edit.field == note_properties::TextField::Number(note_properties::SliderTag::AutoVibratoLength) {
            if let Ok(length) = text.trim().parse::<f64>() {
                self.update_panel_choices(|choices| choices.auto_vibrato_length = length);
            }
            return;
        }
        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let selected = self.selected_notes(part);
        if selected.is_empty() {
            return;
        }
        let values = self.panel_values(project, part, main_window.strings());
        let commands = note_properties::text_commands(project, part, &selected, &values, edit.field, text, &note_presets::current());
        Self::execute_group(main, "command.property.edit", commands, cx);
    }

    fn press_on_panel_edit(&self, main: &Entity<MainWindow>, layout: &PianoRollLayout, x: f32, y: f32, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(edit) = &self.panel_edit else {
            return false;
        };
        if !preferences::get().show_note_params {
            return false;
        }
        let main = main.read(cx);
        let Some(part) = self.vm.part(main.doc().project()) else {
            return false;
        };
        let values = self.panel_values(main.doc().project(), part, main.strings());
        let measure = |text: &str, size: f32| menus::measure_text(window, text, size, main.family());
        let hit = note_properties::hit_test(layout.note_properties(), &values, &self.panel_view, x, y, &measure);
        matches!(hit, Some(note_properties::PanelHit::Text { field, .. }) if field == edit.field)
    }

    /// Keys while a panel text box has the focus: Enter and Tab move the focus away, which
    /// commits the text; the rest edit it.
    fn on_panel_key(&mut self, main: &Entity<MainWindow>, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if matches!(keystroke.key.as_str(), "enter" | "tab") {
            self.commit_panel_edit(main, cx);
            return;
        }
        let Some(edit) = self.panel_edit.as_mut() else {
            return;
        };
        if edit.text.key(event, cx) == crate::views::dialogs::text_box::TextBoxKey::Ignored {
            let typed = keystroke.key_char.as_deref().filter(|_| !keystroke.modifiers.control && !keystroke.modifiers.alt);
            if let Some(typed) = typed {
                edit.text.replace_text_in_range(None, typed);
            }
        }
    }

    /// The press while a panel drop-down is open: an item is chosen, anywhere else only
    /// closes it.
    fn on_panel_dropdown_press(&mut self, main: &Entity<MainWindow>, dropdown: note_properties::ComboDropDown, x: f32, y: f32, left: bool, cx: &mut Context<Self>) {
        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let values = self.panel_values(project, part, main_window.strings());
        let count = note_properties::combo_items(dropdown.combo, &values, &note_presets::current(), main_window.strings()).len();
        if let Some(item) = dropdown.item_at(count, x, y).filter(|_| left) {
            self.choose_panel_dropdown_item(main, dropdown.combo, item, cx);
        }
    }

    /// Keys while a panel drop-down is open, as the Avalonia `ComboBox` takes them: Up and Down
    /// move the focus through the items, Enter and Space choose the focused one, and Escape,
    /// Alt+Up, Alt+Down and F4 close it.
    fn on_panel_dropdown_key(&mut self, main: &Entity<MainWindow>, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) {
        let Some(mut dropdown) = self.panel_dropdown else {
            return;
        };
        let alt = keystroke.modifiers.alt;
        match keystroke.key.as_str() {
            "escape" | "f4" => self.panel_dropdown = None,
            "up" | "down" if alt => self.panel_dropdown = None,
            "enter" | "space" => {
                self.panel_dropdown = None;
                if let Some(item) = dropdown.focused {
                    self.choose_panel_dropdown_item(main, dropdown.combo, item, cx);
                }
            }
            "up" | "down" => {
                let main_window = main.read(cx);
                let Some(part) = self.vm.part(main_window.doc().project()) else {
                    return;
                };
                let values = self.panel_values(main_window.doc().project(), part, main_window.strings());
                let count = note_properties::combo_items(dropdown.combo, &values, &note_presets::current(), main_window.strings()).len();
                dropdown.move_focus(count, if keystroke.key == "up" { -1 } else { 1 });
                self.panel_dropdown = Some(dropdown);
            }
            _ => {}
        }
    }

    fn choose_panel_dropdown_item(&mut self, main: &Entity<MainWindow>, combo: note_properties::ComboKind, item: usize, cx: &mut Context<Self>) {
        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let presets = note_presets::current();
        let values = self.panel_values(project, part, main_window.strings());
        if note_properties::combo_selected(combo, &values) == Some(item) {
            return;
        }
        match combo {
            note_properties::ComboKind::Preset(note_properties::PresetKind::Portamento) => {
                self.update_panel_choices(|choices| choices.portamento_preset = Some(item));
            }
            note_properties::ComboKind::Preset(note_properties::PresetKind::Vibrato) => {
                self.update_panel_choices(|choices| choices.vibrato_preset = Some(item));
            }
            note_properties::ComboKind::PitchShape => self.update_panel_choices(|choices| choices.pitch_shape = Some(item)),
            note_properties::ComboKind::ExpOptions(_) => {}
        }
        let selected = self.selected_notes(part);
        if let Some((name_key, commands)) = note_properties::combo_commands(project, part, &selected, &values, combo, item, &presets) {
            Self::execute_group(main, name_key, commands, cx);
        }
    }

    /// `OnSavePortamentoPreset` and `OnSaveVibratoPreset`: a `TypeInDialog` asks for the name.
    fn save_panel_preset(
        &mut self,
        main: &Entity<MainWindow>,
        kind: note_properties::PresetKind,
        values: &note_properties::NoteValues,
        first_note: Option<UNote>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::views::dialogs::type_in;

        let look = main.read(cx).look();
        let values = values.clone();
        let this = cx.entity().downgrade();
        let options = type_in::TypeInOptions { title: look.get("notedefaults.preset.namenew"), text: "", prompt: None, height: None };
        type_in::open(
            window,
            cx,
            look,
            options,
            Box::new(move |name, _, cx| {
                if name.is_empty() {
                    return;
                }
                let mut presets = (*note_presets::current()).clone();
                match kind {
                    note_properties::PresetKind::Portamento => {
                        presets.portamento_presets.push(note_properties::portamento_preset_to_save(&name, first_note.as_ref(), &values));
                    }
                    note_properties::PresetKind::Vibrato => presets.vibrato_presets.push(note_properties::vibrato_preset_to_save(&name, &values)),
                }
                note_presets::set(presets);
                note_presets::save(&PathManager::inst().note_presets_file_path());
                let _ = this.update(cx, |_, cx| cx.notify());
            }),
        );
    }

    /// `RemoveAppliedPortamentoPreset` and `RemoveAppliedVibratoPreset`.
    fn remove_panel_preset(&mut self, kind: note_properties::PresetKind) {
        let choices = self.panel_choices();
        let applied = match kind {
            note_properties::PresetKind::Portamento => choices.portamento_preset,
            note_properties::PresetKind::Vibrato => choices.vibrato_preset,
        };
        let Some(index) = applied else {
            return;
        };
        let mut presets = (*note_presets::current()).clone();
        let list_len = match kind {
            note_properties::PresetKind::Portamento => presets.portamento_presets.len(),
            note_properties::PresetKind::Vibrato => presets.vibrato_presets.len(),
        };
        if index >= list_len {
            return;
        }
        match kind {
            note_properties::PresetKind::Portamento => _ = presets.portamento_presets.remove(index),
            note_properties::PresetKind::Vibrato => _ = presets.vibrato_presets.remove(index),
        }
        note_presets::set(presets);
        note_presets::save(&PathManager::inst().note_presets_file_path());
        self.update_panel_choices(|choices| match kind {
            note_properties::PresetKind::Portamento => choices.portamento_preset = None,
            note_properties::PresetKind::Vibrato => choices.vibrato_preset = None,
        });
    }

    /// The wheel over the note properties scrolls its `ScrollViewer`.
    fn scroll_note_properties(&mut self, layout: &PianoRollLayout, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else {
            return;
        };
        let notches = match event.delta {
            ScrollDelta::Lines(lines) => lines.y / 3.0,
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / 120.0,
        };
        let main = main.read(cx);
        let project = main.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let values = self.panel_values(project, part, main.strings());
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let delta = -notches * note_properties::WHEEL_NOTCH_SCROLL;
        if let Some(dropdown) = self.panel_dropdown.as_mut() {
            if dropdown.rect.contains(x, y) {
                let count = note_properties::combo_items(dropdown.combo, &values, &note_presets::current(), main.strings()).len();
                dropdown.scroll_by(count, delta);
                cx.notify();
                return;
            }
            self.panel_dropdown = None;
        }
        self.panel_view.scroll_by(layout.note_properties(), &values, delta);
        cx.notify();
    }

    /// `SliderPointerMoved`: `SetNoteParams` with the slider's value.
    fn apply_panel_slider(&mut self, main: &Entity<MainWindow>, slider: note_properties::SliderHit, x: f32, cx: &mut Context<Self>) {
        let main_window = main.read(cx);
        let project = main_window.doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
        let selected = self.selected_notes(part);
        let value = slider.value_at(x);
        let values = self.panel_values(project, part, main_window.strings());
        let commands = match slider.tag {
            note_properties::SliderTag::AutoVibratoLength => {
                self.update_panel_choices(|choices| choices.auto_vibrato_length = value);
                cx.notify();
                return;
            }
            note_properties::SliderTag::Exp(index) => match values.expressions.get(index) {
                Some(exp) => note_properties::exp_commands(project, part, &selected, &exp.abbr, Some(value as f32)),
                None => return,
            },
            tag => note_properties::slider_commands(project, part, &selected, tag, value, &note_presets::current(), values.auto_vibrato_min_length()),
        };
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
                let items = notes_menu::note_menu(main_window.strings(), self.selection.len(), &self.legacy_plugin_names());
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
                let (position, tone) = part.notes.iter().find(|n| n.id == note_id).map_or((0, 0), |n| (n.position, n.tone));
                let x_offset = point.0 - self.vm.tick_tone_to_point(position as f64, 0.0).0;
                let duplicate = only(false, false, true);
                let state = note_edit::MoveState { note_id, start: point, x_offset, duplicate_pending: duplicate };
                let name_key = if duplicate { "command.note.duplicate" } else { "command.note.move" };
                self.start_edit_tone(main, tone, cx);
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
        if let Some((tone, _, _)) = new_note {
            self.start_edit_tone(main, tone, cx);
        }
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

    /// `NotesViewModel.ShowCurveToolbar`.
    fn shows_curve_toolbar(&self, project: &UProject) -> bool {
        self.primary_descriptor(project).is_some_and(|descriptor| descriptor.kind == UExpressionType::Curve)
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
        // A move only follows the pointer, and its tone, once it has gone 4 px.
        let pointer_tone = match &self.drag {
            Some(Drag::Draw { note_id: Some(_) }) => Some(note_edit::point_to_tone(&self.vm, y)),
            Some(Drag::Move(state)) if (x - state.start.0).abs() + (y - state.start.1).abs() >= 4.0 => Some(note_edit::point_to_tone(&self.vm, y)),
            _ => None,
        };
        if let Some(tone) = pointer_tone {
            self.follow_edit_tone(main, tone, cx);
        }
        let project = main.read(cx).doc().project();
        let Some(part) = self.vm.part(project) else {
            return;
        };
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
        self.end_edit_tone(main, cx);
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
            let in_plugin_menu = self.popups.last().is_some_and(|popup| notes_menu::is_plugin_menu(&popup.items));
            if in_plugin_menu && !event.keystroke.modifiers.modified() {
                // `Enum.TryParse(plugin.Shortcut, out Key key)` is case-sensitive, so only
                // capital letters become shortcuts.
                let key = event.keystroke.key.as_str();
                let shortcut = self.legacy_plugins.iter().position(|plugin| {
                    plugin.shortcut.len() == 1 && plugin.shortcut.chars().all(|c| c.is_ascii_uppercase()) && plugin.shortcut.eq_ignore_ascii_case(key)
                });
                if let Some(index) = shortcut {
                    self.close_popups();
                    self.run_legacy_plugin(&main, index, window, cx);
                    cx.notify();
                    return;
                }
            }
            self.on_popup_key(&event.keystroke.key, window, cx);
            cx.notify();
            return;
        }
        if self.exp_dropdown.is_some() && event.keystroke.key == "escape" {
            self.exp_dropdown = None;
            cx.notify();
            return;
        }
        if self.panel_dropdown.is_some() {
            self.on_panel_dropdown_key(&main, &event.keystroke, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        // The text boxes take the key's character here, so it must not reach the input handler
        // as well.
        if self.lyric_box.is_some() {
            self.on_lyric_key(&main, event, cx);
            cx.stop_propagation();
            return;
        }
        let m = event.keystroke.modifiers;
        // A focused TextBox takes every key the window would handle.
        if self.panel_edit.is_some() {
            if event.keystroke.key == "f4" && m.alt && !m.control && !m.shift {
                window.remove_window();
                return;
            }
            self.on_panel_key(&main, event, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.search_bar.as_ref().is_some_and(|bar| bar.focused) {
            if event.keystroke.key == "f4" && m.alt && !m.control && !m.shift {
                window.remove_window();
                return;
            }
            let project = main.read(cx).doc().project();
            self.on_search_key(project, event);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let ctrl_only = m.control && !m.shift && !m.alt;
        let no_modifiers = !m.control && !m.shift && !m.alt;
        match event.keystroke.key.as_str() {
            // The detached window hides in C#; here it closes as its close button does, and the
            // next open makes it again.
            "f4" if m.alt && !m.control && !m.shift => window.remove_window(),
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
            // `LoadRenderedPitch` of the selected notes; nothing without a selection.
            "r" if ctrl_only => {
                if !self.selection.is_empty() {
                    self.run_render_batch(&main, notes_menu::RenderBatch::LoadRenderedPitch, window, cx);
                }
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
        self.update_toolbar_tip(event.pressed_button.is_some(), window, cx);
        if let (Some(_), Some(main)) = (self.keyboard_tone, self.main.upgrade()) {
            // The key captures the pointer, so the tone follows it past the keyboard.
            self.play_keyboard_tone(&main, Self::layout(window).keyboard(), self.value_tip_pointer.1, cx);
            return;
        }
        if let (Some(state), Some(main)) = (&self.keyboard_split, self.main.upgrade()) {
            let x = (self.value_tip_pointer.0 - Self::layout(window).notes().x) as f64;
            let (vm, part_id) = (&self.vm, self.vm.part_id);
            main.update(cx, |main, cx| {
                split::update_split(main, vm, part_id, state, x);
                cx.notify();
            });
            return;
        }
        if let (Some(dropdown), Some(main)) = (self.panel_dropdown, self.main.upgrade()) {
            let (x, y) = self.value_tip_pointer;
            let main = main.read(cx);
            let item = self.vm.part(main.doc().project()).and_then(|part| {
                let values = self.panel_values(main.doc().project(), part, main.strings());
                let count = note_properties::combo_items(dropdown.combo, &values, &note_presets::current(), main.strings()).len();
                dropdown.item_at(count, x, y)
            });
            if let Some(open) = self.panel_dropdown.as_mut().filter(|open| open.hovered != item) {
                open.hovered = item;
                cx.notify();
            }
            return;
        }
        if let (Some((selector, hovered)), Some(main)) = (self.exp_dropdown, self.main.upgrade()) {
            let (x, y) = self.value_tip_pointer;
            let item = self.exp_dropdown_at(selector, main.read(cx), window).and_then(|dropdown| dropdown.item_at(x, y));
            if item != hovered {
                self.exp_dropdown = Some((selector, item));
                cx.notify();
            }
            return;
        }
        if let (Some(_), Some(main)) = (self.timeline_drag, self.main.upgrade()) {
            self.on_timeline_pointer(&main, &Self::layout(window), self.value_tip_pointer.0, false, cx);
            return;
        }
        if let (None, Some(_), Some(main)) = (&self.drag, &self.search_bar, self.main.upgrade()) {
            let bar_layout = self.search_bar_layout(main.read(cx), &Self::layout(window), window);
            let (x, y) = self.value_tip_pointer;
            let hovered = search_bar::hit(&bar_layout, x, y);
            if let Some(bar) = self.search_bar.as_mut().filter(|bar| bar.hovered != hovered) {
                bar.hovered = hovered;
                cx.notify();
            }
            if let Some(hit) = hovered {
                self.selectable_note = None;
                self.set_hovered_note(None, cx);
                let cursor = (hit == search_bar::Hit::Box).then_some(CursorStyle::IBeam);
                if cursor != self.cursor {
                    self.cursor = cursor;
                    cx.notify();
                }
                return;
            }
        }
        if self.drag.is_some() {
            if event.pressed_button == Some(MouseButton::Left) {
                self.set_hovered_note(None, cx);
            }
        } else {
            self.selectable_note = self.selectable_note_at(self.value_tip_pointer, self.ctrl_held, window, cx);
            self.set_hovered_note(self.selectable_note, cx);
        }
        let Some(drag) = &mut self.drag else {
            self.update_alias_hover(self.value_tip_pointer, window, cx);
            let cursor = self.hover_cursor(self.value_tip_pointer, self.ctrl_held, window, cx);
            if cursor != self.cursor {
                self.cursor = cursor;
                cx.notify();
            }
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
            self.timeline_drag = None;
            return;
        };
        if self.keyboard_tone.is_some() {
            self.end_keyboard_tone(&main, cx);
            return;
        }
        let timeline_button = match self.timeline_drag {
            Some(TimelineDrag::Seek) => Some(MouseButton::Left),
            Some(TimelineDrag::Range { .. }) => Some(MouseButton::Right),
            None => None,
        };
        if timeline_button == Some(event.button) {
            self.on_timeline_pointer(&main, &Self::layout(window), f32::from(event.position.x), true, cx);
            return;
        }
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
        self.cursor = None;
        self.set_hovered_note(self.selectable_note, cx);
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
    /// and Alt zooms the tones, at the pointer. The timeline always zooms the ticks.
    fn on_scroll_wheel(&mut self, event: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let layout = Self::layout(window);
        let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
        let notes = layout.notes();
        if layout.show_note_params && layout.note_properties().contains(x, y) {
            self.scroll_note_properties(&layout, event, cx);
            return;
        }
        let on_scaler = layout.view_scaler().contains(x, y);
        if !notes.contains(x, y) && !layout.keyboard().contains(x, y) && !layout.timeline().contains(x, y) && !on_scaler {
            return;
        }
        if self.lyric_box.take().is_some() {
            self.ime_marked = None;
        }
        let (dx, dy) = match event.delta {
            ScrollDelta::Lines(lines) => (lines.x, lines.y),
            ScrollDelta::Pixels(pixels) => (f32::from(pixels.x) / 120.0 * 3.0, f32::from(pixels.y) / 120.0 * 3.0),
        };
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
        } else if m.control || layout.timeline().contains(x, y) {
            // `TimelinePointerWheelChanged` zooms the ticks with any modifier.
            self.vm.on_x_zoomed(project, anchor, 0.1 * notches);
        } else if m.alt {
            self.vm.on_y_zoomed(anchor, 0.1 * notches);
        } else {
            // Shift turns the vertical wheel sideways; some platforms already send it sideways.
            let (sideways, vertical) = if m.shift && dy != 0.0 { (dy, dx) } else { (dx, dy) };
            if sideways != 0.0 {
                let tick_offset = self.vm.tick_offset - self.vm.viewport_ticks() / 8.0 * (sideways / 3.0) as f64;
                self.vm.set_tick_offset(project, tick_offset);
            }
            if vertical != 0.0 {
                self.vm.set_track_offset(self.vm.track_offset - self.vm.viewport_tracks() / 8.0 * (vertical / 3.0) as f64);
            }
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
        // The original stacks two `TickBackground`s here; the second keeps the default
        // `ShowBar="True"`, so the bar numbers, tempos and time signatures show here as well.
        for show_bar in [false, true] {
            let exp_grid = TickGrid { width: expressions.w, height: expressions.h, show_bar, ..grid };
            paint::tick_grid(&mut exp_ops, project, theme, &exp_grid, &bar_number_width);
        }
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
        let hover_glow = |note| if prefs.note_hover_glow { self.hover_glow.glow(note) } else { 0.0 };
        let phrases = if prefs.show_final_pitch || prefs.show_expressions { self.final_pitch_phrases(project, main, part) } else { Vec::new() };
        let final_pitch_phrases: &[Arc<RenderPhrase>] = if prefs.show_final_pitch { &phrases } else { &[] };
        notes_canvas(&mut notes_layer, &self.vm, project, part, &selection, theme, notes, window, family, &playback_effects, &hover_glow, final_pitch_phrases);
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
            let scene = expressions::CurveScene {
                project,
                part,
                view: expressions::CurveView { tick_offset: self.vm.tick_offset, tick_width: self.vm.tick_width },
                selection: &self.curve_selection,
                selected_notes: &selection,
                phrases: &phrases,
                theme,
                measure: &measure,
            };
            expressions::paint_curves(&mut curves, expressions, &scene);
            list.layers.push(curves);
            if self.shows_curve_toolbar(project) {
                let mut curve_tools = Layer::clipped(expressions);
                expressions::paint_curve_tools(&mut curve_tools, expressions, self.curve_tool, theme);
                list.layers.push(curve_tools);
            }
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
            let color_name = project.tracks.get(part.track_no).filter(|_| prefs.use_track_color).map_or("Blue", |track| track.track_color.as_str());
            let track_color = crate::theme::track_color_by_name(color_name);
            let values = self.panel_values(project, part, main.strings());
            let preedit = self.ime_marked.as_deref().filter(|_| self.lyric_box.is_none());
            let state = note_properties::PanelState {
                selected_count: self.selection.len(),
                values: values.clone(),
                view: self.panel_view,
                edit: self.panel_edit.as_ref().map(|edit| (edit, preedit)),
                focus_accent: track_color.accent,
            };
            note_properties::paint_note_properties(&mut list, layout.note_properties(), &state, theme, main.strings(), &measure);
            if let Some(dropdown) = &self.panel_dropdown {
                let items = note_properties::combo_items(dropdown.combo, &values, &note_presets::current(), main.strings());
                let selected = note_properties::combo_selected(dropdown.combo, &values);
                dropdown.paint(&mut list, &items, selected, track_color.accent_light_semi(), theme);
            }
        }
        if let Some(bar) = &self.search_bar {
            // `NotesViewModel.LoadTrackColor`: `SelectedTrackAccentBrush`.
            let color_name = project.tracks.get(part.track_no).filter(|_| prefs.use_track_color).map_or("Blue", |track| track.track_color.as_str());
            let track = crate::theme::track_color_by_name(color_name);
            let bar_layout = search_bar::layout(layout.notes(), main.strings(), &measure);
            let mut layer = Layer::default();
            let preedit = self.ime_marked.as_deref().filter(|_| self.lyric_box.is_none() && bar.focused);
            search_bar::paint(&mut layer, bar, preedit, &bar_layout, theme, &track, main.strings(), &measure);
            list.layers.push(layer);
        }
        if let Some(lyric_box) = &self.lyric_box {
            lyric_box::paint(&mut list, lyric_box, self.ime_marked.as_deref(), layout.notes(), theme, main.strings(), &measure);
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
        if let Some((selector, hovered)) = self.exp_dropdown {
            if let Some(dropdown) = self.exp_dropdown_at(selector, main, window) {
                let labels = expressions::dropdown_labels(project);
                let selected = expressions::selector_item(project, selector);
                let color_name = project.tracks.get(part.track_no).map_or("Blue", |track| track.track_color.as_str());
                let selected_background = crate::theme::track_color_by_name(color_name).accent_light_semi();
                dropdown.paint(&mut list, &labels, selected, hovered, selected_background, theme, &measure);
            }
        }
        if let Some((button, ToolTipState::Shown(x, y))) = self.toolbar_tip {
            let window_width = f32::from(window.viewport_size().width);
            list.layers.push(toolbar_tip(main.strings().get(button.tip_key()), (x, y), window_width, theme, &measure));
        }
        (list, background_layers)
    }

    /// The panel keeps showing a selected note that an undo took out of the part, as the
    /// original does until the selection changes.
    fn panel_values(&self, project: &UProject, part: &UVoicePart, strings: &Strings) -> note_properties::NoteValues {
        let presets = note_presets::current();
        let selected = self.selected_notes(part);
        let mut values = self.panel_note_values(project, part, &selected, &presets, strings);
        values.choices = self.panel_choices();
        values.expressions = note_properties::expression_values(project, part, &selected);
        values
    }

    fn panel_note_values(
        &self,
        project: &UProject,
        part: &UVoicePart,
        selected: &[&UNote],
        presets: &note_presets::NotePresets,
        strings: &Strings,
    ) -> note_properties::NoteValues {
        if self.selection.is_empty() {
            return note_properties::NoteValues::defaults(presets);
        }
        let mut shown = self.panel_note.borrow_mut();
        if let Some(note) = selected.first() {
            *shown = Some((*note).clone());
        }
        let Some(note) = shown.as_ref() else {
            return note_properties::NoteValues::defaults(presets);
        };
        let track_phonemizer = project.tracks.get(part.track_no).map_or("", |t| t.phonemizer_id.as_str());
        let phonemizer = note_properties::phonemizer_text(note, track_phonemizer, strings);
        let mut values = note_properties::NoteValues::of_note(note, phonemizer, presets);
        values.tuning_bold |= selected.iter().any(|n| n.tuning != 0);
        values
    }

    fn toolbar_items(main: &MainWindow, layout: &PianoRollLayout, window: &Window, show_note_params: bool) -> Vec<ToolbarItem> {
        const MENU_MARGIN: f32 = 2.0;
        const MENU_GAP: f32 = 12.0;
        let menu = menus::piano_roll_menu(main.strings());
        let menu_right = menus::menu_bar_item_bounds(window, &menu, main.family()).last().map_or(0.0, |(x, w)| x + w);
        piano_roll_toolbar::toolbar_items(MENU_MARGIN + menu_right + MENU_GAP, layout.note_params_column(), show_note_params)
    }

    /// The toolbar button at a point; the note properties column covers the buttons that
    /// overflow into it.
    fn toolbar_item_at(main: &MainWindow, layout: &PianoRollLayout, window: &Window, x: f32, y: f32) -> Option<ToolbarItem> {
        let show_note_params = preferences::get().show_note_params;
        let covered_by_column = |x: f32| show_note_params && x >= layout.note_params_column().x;
        Self::toolbar_items(main, layout, window, show_note_params)
            .into_iter()
            .find(|item| item.rect.contains(x, y) && (matches!(item.button, ToolbarButton::NoteParams) || !covered_by_column(x)))
    }

    /// `ToolTip.Tip` on the toolbar: it opens at the pointer once it has rested `ShowDelay` on
    /// a button, at once when it moves on from a button whose tip is open, and closes when it
    /// leaves.
    fn update_toolbar_tip(&mut self, pressed: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(main) = self.main.upgrade() else {
            return;
        };
        let (x, y) = self.value_tip_pointer;
        let free = !pressed && self.drag.is_none() && self.popups.is_empty() && self.panel_dropdown.is_none();
        let hovered = if free { Self::toolbar_item_at(main.read(cx), &Self::layout(window), window, x, y).map(|item| item.button) } else { None };
        let previous = self.toolbar_tip;
        if previous.map(|(button, _)| button) == hovered {
            return;
        }
        let was_shown = matches!(previous, Some((_, ToolTipState::Shown(..))));
        self.toolbar_tip_timer = None;
        self.toolbar_tip = hovered.map(|button| (button, if was_shown { ToolTipState::Shown(x, y) } else { ToolTipState::Waiting }));
        if was_shown {
            cx.notify();
        }
        let Some(button) = hovered.filter(|_| !was_shown) else {
            return;
        };
        self.toolbar_tip_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOOLTIP_SHOW_DELAY).await;
            _ = this.update(cx, |this, cx| {
                if this.toolbar_tip == Some((button, ToolTipState::Waiting)) {
                    let (x, y) = this.value_tip_pointer;
                    this.toolbar_tip = Some((button, ToolTipState::Shown(x, y)));
                    cx.notify();
                }
            });
        }));
    }
}

/// Fluent's `ToolTip`, 20 px under where it opened: a square 1 px border of the base color at
/// 0x99 around `SystemChromeMediumLowColor`, padding 8,5,8,7. It is a popup that may leave the
/// window on the original; here it is shifted left to stay inside.
fn toolbar_tip(text: &str, (x, y): (f32, f32), window_width: f32, theme: &Theme, measure: &dyn Fn(&str, f32) -> f32) -> Layer {
    const PADDING: (f32, f32, f32, f32) = (8.0, 5.0, 8.0, 7.0);
    const OFFSET_Y: f32 = 20.0;
    const FONT_SIZE: f32 = 12.0;
    let lines: Vec<&str> = text.split('\n').collect();
    let text_width = lines.iter().map(|line| measure(line, FONT_SIZE)).fold(0.0, f32::max).ceil();
    let row = line_height(FONT_SIZE);
    let width = text_width + PADDING.0 + PADDING.2 + 2.0;
    let height = row * lines.len() as f32 + PADDING.1 + PADDING.3 + 2.0;
    let rect = Rect::new(x.min(window_width - width).max(0.0), y + OFFSET_Y, width, height);
    let (background, base) = if theme.is_dark_mode { (gpui::rgb(0x2B2B2B), gpui::rgb(0xFFFFFF)) } else { (gpui::rgb(0xF2F2F2), gpui::rgb(0x000000)) };
    let border = gpui::Rgba { a: 0x99 as f32 / 255.0, ..base };
    let mut layer = Layer::default();
    layer.bordered(rect, background, 0.0, 1.0, border);
    for (i, line) in lines.iter().enumerate() {
        layer.text(rect.x + 1.0 + PADDING.0, rect.y + 1.0 + PADDING.1 + row * i as f32, line.to_string(), FONT_SIZE, theme.foreground);
    }
    layer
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
        DrawOp::VGradientPolygon { points, top, bottom } => {
            DrawOp::VGradientPolygon { points: points.into_iter().map(|(x, y)| (x + dx, y + dy)).collect(), top, bottom }
        }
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
    hover_glow: &dyn Fn(NoteId) -> f32,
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
            note_body(layer, vm, other, index, offset, theme, area, window, family, OTHER_PART_OPACITY, false, effects, 0.0);
        }
    }
    for index in 0..part.notes.len() {
        let note = &part.notes[index];
        if note.left_bound() as f64 >= right_tick || note.right_bound() as f64 <= left_tick {
            continue;
        }
        let selected = selection.contains(&note.id);
        let effects = playback_effects((part.id, note.id));
        note_body(layer, vm, part, index, 0, theme, area, window, family, 1.0, selected, effects, hover_glow(note.id));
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
    hover_glow: f32,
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
    note_hover::paint(layer, rect, brush, hover_glow);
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
        if self.singer_images.is_loading() {
            window.request_animation_frame();
        }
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
        let text_input = self.takes_text_input().then(|| {
            let entity = cx.entity();
            let focus = self.focus.clone();
            canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, gpui::ElementInputHandler::new(bounds, entity), cx))
                .absolute()
                .size_full()
        });

        div()
            .id("piano-roll")
            .track_focus(&self.focus)
            .size_full()
            .bg(theme.background)
            .ui_font(family)
            .cursor(self.cursor.unwrap_or(CursorStyle::Arrow))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.on_pointer_left(cx);
                }
            }))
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
            .children(text_input)
            .child(render_menu_bar(&menu_items, self.bar_menu, &theme, family, window, cx))
            .children(popups)
            .into_any_element()
    }
}

/// Characters that come without a key event, such as `SendInput`'s Unicode packets or an input
/// method's result, for the lyric box or the focused search box, which draw the composition at
/// their caret.
impl gpui::EntityInputHandler for PianoRoll {
    fn text_for_range(&mut self, _: std::ops::Range<usize>, _: &mut Option<std::ops::Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.ime_marked.clone().unwrap_or_default())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<gpui::UTF16Selection> {
        let end = self.ime_marked.as_ref().map_or(0, |marked| marked.encode_utf16().count());
        Some(gpui::UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        self.ime_marked.as_ref().map(|marked| 0..marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.ime_marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<std::ops::Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.ime_marked = None;
        self.type_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_marked = (!text.is_empty()).then(|| text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        element_bounds: gpui::Bounds<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        let main = self.main.upgrade()?;
        let main = main.read(cx);
        let family = main.family();
        let layout = Self::layout(window);
        let measure = |text: &str, size: f32| menus::measure_text(window, text, size, family);
        // The handler's document is the composition alone, so the range's start is an offset
        // into it.
        let preedit = self.ime_marked.as_deref().map(|marked| {
            let end = marked.char_indices().map(|(i, _)| i).chain([marked.len()]).find(|&i| marked[..i].encode_utf16().count() >= range_utf16.start);
            &marked[..end.unwrap_or(marked.len())]
        });
        let caret = if let Some(lyric_box) = &self.lyric_box {
            lyric_box::caret_bounds(lyric_box, layout.notes(), preedit, &measure)
        } else if let Some(edit) = &self.panel_edit {
            let part = self.vm.part(main.doc().project())?;
            let values = self.panel_values(main.doc().project(), part, main.strings());
            note_properties::caret_bounds(layout.note_properties(), &values, &self.panel_view, edit, preedit, &measure)?
        } else {
            let bar = self.search_bar.as_ref().filter(|bar| bar.focused)?;
            let bar_layout = search_bar::layout(layout.notes(), main.strings(), &measure);
            search_bar::caret_bounds(bar, &bar_layout, preedit, &measure)
        };
        Some(gpui::Bounds {
            origin: element_bounds.origin + point(px(caret.x), px(caret.y)),
            size: gpui::size(px(caret.w), px(caret.h)),
        })
    }

    fn character_index_for_point(&mut self, _: gpui::Point<gpui::Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

/// The `Menu` at the left of the toolbar row: 20 high inside the row's 2 px margin.
const MENU_BAR_MARGIN: f32 = 2.0;
const MENU_BAR_HEIGHT: f32 = 20.0;
/// The Batch header, whose last submenu is the `PluginMenu` that N opens.
const BATCH_MENU: usize = 2;
/// Edit, View and Batch open submenus; Lyrics Edit and Note Defaults run at once.
const BAR_SUBMENUS: usize = 3;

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
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                // Windows also reports a move when the pointer stays still, which would undo a
                // switch made with the arrow keys.
                let moved = this.menu_bar_pointer.replace(event.position) != Some(event.position);
                if moved && this.bar_menu.is_some_and(|open| open != index) && index < BAR_SUBMENUS {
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

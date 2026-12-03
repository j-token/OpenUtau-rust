//! Geometry, hit testing and drawing of the main page outside the tracks canvas:
//! the playback panel, scroll bars, view scaler, track headers and the track adder.
//! Positions follow the grid of MainWindow.axaml (columns 300,*,24; rows 24,24,*,0,0,20,4).

use gpui::{Corners, Rgba};
use openutau_core::ustx::{UProject, UTrack};
use openutau_doc::DocManager;

use crate::i18n::Strings;
use crate::icons::{self, Icon};
use crate::state::{PlaybackState, TracksViewModel};
use crate::theme::{argb, font_size, line_height, track_color_by_name, white, Theme};
use crate::views::paint::{Layer, Rect};

pub const HEADER_WIDTH: f32 = 300.0;
pub const SIDE_WIDTH: f32 = 24.0;
const ROW_HEIGHT: f32 = 24.0;
const BOTTOM_ROWS: f32 = 24.0;
const SCROLL_BUTTON: f32 = 16.0;
const MIN_THUMB: f32 = 16.0;

#[derive(Clone, Copy, Debug)]
pub struct MainLayout {
    pub width: f32,
    pub height: f32,
}

impl MainLayout {
    pub fn tracks_area(&self) -> Rect {
        Rect::new(HEADER_WIDTH, ROW_HEIGHT, self.width - HEADER_WIDTH - SIDE_WIDTH, self.height - ROW_HEIGHT - BOTTOM_ROWS)
    }

    pub fn timeline(&self) -> Rect {
        let area = self.tracks_area();
        Rect::new(area.x, area.y, area.w, ROW_HEIGHT)
    }

    pub fn parts(&self) -> Rect {
        let area = self.tracks_area();
        Rect::new(area.x, area.y + ROW_HEIGHT, area.w, (area.h - ROW_HEIGHT).max(0.0))
    }

    pub fn headers(&self) -> Rect {
        let parts = self.parts();
        Rect::new(0.0, parts.y, HEADER_WIDTH, parts.h)
    }

    pub fn h_scroll(&self) -> Rect {
        Rect::new(HEADER_WIDTH, 4.0, self.width - HEADER_WIDTH - SIDE_WIDTH, ROW_HEIGHT - 8.0)
    }

    pub fn v_scroll(&self) -> Rect {
        let parts = self.parts();
        Rect::new(self.width - SIDE_WIDTH + 4.0, parts.y, SIDE_WIDTH - 8.0, parts.h)
    }

    pub fn view_scaler(&self) -> Rect {
        Rect::new(self.width - SIDE_WIDTH, ROW_HEIGHT, SIDE_WIDTH, ROW_HEIGHT)
    }
}

pub mod playback_layout {
    use super::Rect;

    pub const LEFT: Rect = Rect { x: 4.0, y: 26.0, w: 72.0, h: 20.0 };
    pub const RIGHT: Rect = Rect { x: 224.0, y: 26.0, w: 72.0, h: 20.0 };
    pub const BUTTON_COUNT: usize = 6;
    const BUTTON_WIDTH: f32 = 21.0;
    const BUTTON_HEIGHT: f32 = 19.0;
    pub const CENTER: Rect = Rect { x: 86.0, y: 26.0, w: BUTTON_WIDTH * BUTTON_COUNT as f32 + 2.0, h: 20.0 };
    /// The beat-per-bar text and the BPM text inside the left border.
    pub const TIME_SIGNATURE: Rect = Rect { x: 5.0, y: 27.0, w: 28.0, h: 18.0 };
    pub const BPM: Rect = Rect { x: 33.0, y: 27.0, w: 42.0, h: 18.0 };

    /// The 19 px buttons overflow the 18 px inside of the border and are centered on it.
    pub fn button(index: usize) -> Rect {
        Rect::new(CENTER.x + 1.0 + BUTTON_WIDTH * index as f32, CENTER.y + 0.5, BUTTON_WIDTH, BUTTON_HEIGHT)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPart {
    LineUp,
    PageUp,
    Thumb,
    PageDown,
    LineDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderPart {
    Body,
    Name,
    Singer,
    Phonemizer,
    Renderer,
    More,
    Settings,
    Mute,
    Solo,
    Fx,
    Volume,
    Pan,
    /// The `TextBlock`s showing the volume and the pan, where a double click edits the value.
    VolumeValue,
    PanValue,
    /// The avatar column, which drags the track to another place.
    MoveHandle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    TimeSignature,
    Bpm,
    PlaybackButton(usize),
    HScroll(ScrollPart),
    VScroll(ScrollPart),
    ViewScaler,
    Timeline,
    Parts,
    TrackHeader(usize, HeaderPart),
    TrackAdder,
}

/// A scroll bar's value range, in the units of the view model (ticks or tracks).
#[derive(Clone, Copy, Debug)]
pub struct ScrollRange {
    pub value: f64,
    pub max: f64,
    pub viewport: f64,
}

pub struct ScrollGeometry {
    pub line_up: Rect,
    pub line_down: Rect,
    pub track: Rect,
    pub thumb: Rect,
    pub horizontal: bool,
}

impl ScrollGeometry {
    pub fn new(bounds: Rect, horizontal: bool, range: ScrollRange) -> Self {
        let length = if horizontal { bounds.w } else { bounds.h };
        let track_length = (length - 2.0 * SCROLL_BUTTON).max(0.0);
        let extent = range.max + range.viewport;
        let thumb_length = if extent > 0.0 {
            ((track_length as f64 * range.viewport / extent) as f32).max(MIN_THUMB).min(track_length)
        } else {
            track_length
        };
        let travel = track_length - thumb_length;
        let offset = if range.max > 0.0 { (travel as f64 * (range.value / range.max).clamp(0.0, 1.0)) as f32 } else { 0.0 };
        // Layout rounding places the thumb on whole pixels.
        let (offset, thumb_length) = (offset.round(), thumb_length.round());
        if horizontal {
            ScrollGeometry {
                line_up: Rect::new(bounds.x, bounds.y, SCROLL_BUTTON, bounds.h),
                line_down: Rect::new(bounds.x + bounds.w - SCROLL_BUTTON, bounds.y, SCROLL_BUTTON, bounds.h),
                track: Rect::new(bounds.x + SCROLL_BUTTON, bounds.y, track_length, bounds.h),
                thumb: Rect::new(bounds.x + SCROLL_BUTTON + offset, bounds.y, thumb_length, bounds.h),
                horizontal,
            }
        } else {
            ScrollGeometry {
                line_up: Rect::new(bounds.x, bounds.y, bounds.w, SCROLL_BUTTON),
                line_down: Rect::new(bounds.x, bounds.y + bounds.h - SCROLL_BUTTON, bounds.w, SCROLL_BUTTON),
                track: Rect::new(bounds.x, bounds.y + SCROLL_BUTTON, bounds.w, track_length),
                thumb: Rect::new(bounds.x, bounds.y + SCROLL_BUTTON + offset, bounds.w, thumb_length),
                horizontal,
            }
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<ScrollPart> {
        if self.line_up.contains(x, y) {
            Some(ScrollPart::LineUp)
        } else if self.line_down.contains(x, y) {
            Some(ScrollPart::LineDown)
        } else if self.thumb.contains(x, y) {
            Some(ScrollPart::Thumb)
        } else if self.track.contains(x, y) {
            let before = if self.horizontal { x < self.thumb.x } else { y < self.thumb.y };
            Some(if before { ScrollPart::PageUp } else { ScrollPart::PageDown })
        } else {
            None
        }
    }

    /// Value units per pixel of thumb travel.
    pub fn value_per_pixel(&self, range: ScrollRange) -> f64 {
        let travel = if self.horizontal { self.track.w - self.thumb.w } else { self.track.h - self.thumb.h };
        if travel <= 0.0 {
            0.0
        } else {
            range.max / travel as f64
        }
    }
}

struct ScrollBarColors {
    arrow: Rgba,
    thumb: Rgba,
    thumb_pointer_over: Rgba,
}

/// The light colors are measured on the original. The dark thumb is measured too; the Fluent
/// thumb is the base color at 20% (and about 37% under the pointer) over the background, which
/// gives the dark pointer-over color. The dark arrow is the base color at 80%, which matches
/// the antialiased chevron of the original.
impl ScrollBarColors {
    const LIGHT: ScrollBarColors = ScrollBarColors { arrow: gray(0x80), thumb: gray(0xCC), thumb_pointer_over: gray(0xA0) };
    const DARK: ScrollBarColors = ScrollBarColors {
        arrow: rgb_const(0xD4, 0xD3, 0xD5),
        thumb: rgb_const(0x50, 0x4F, 0x55),
        thumb_pointer_over: rgb_const(0x77, 0x75, 0x7B),
    };
}

const fn rgb_const(r: u8, g: u8, b: u8) -> Rgba {
    Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
}

const fn gray(v: u8) -> Rgba {
    rgb_const(v, v, v)
}

/// The Fluent scroll bar with `AllowAutoHide="False"`: 16 px line buttons holding thin
/// chevrons and a square thumb.
pub fn themed_scroll_bar(layer: &mut Layer, geometry: &ScrollGeometry, hover: Option<ScrollPart>, theme: &Theme) {
    let colors = if theme.is_dark_mode { &ScrollBarColors::DARK } else { &ScrollBarColors::LIGHT };
    let thumb_color = if hover == Some(ScrollPart::Thumb) { colors.thumb_pointer_over } else { colors.thumb };
    layer.rect(geometry.thumb, thumb_color);
    let (up, down) = (geometry.line_up, geometry.line_down);
    let chevron = |rect: Rect, points: [(f32, f32); 3]| points.iter().map(|(x, y)| (rect.x + x, rect.y + y)).collect();
    if geometry.horizontal {
        layer.polyline(chevron(up, [(10.0, 4.25), (6.5, 8.0), (10.0, 11.75)]), 1.0, colors.arrow);
        layer.polyline(chevron(down, [(6.0, 4.25), (9.5, 8.0), (6.0, 11.75)]), 1.0, colors.arrow);
    } else {
        layer.polyline(chevron(up, [(4.25, 10.0), (8.0, 6.5), (11.75, 10.0)]), 1.0, colors.arrow);
        layer.polyline(chevron(down, [(4.25, 6.0), (8.0, 9.5), (11.75, 6.0)]), 1.0, colors.arrow);
    }
}

pub type Measure<'a> = &'a dyn Fn(&str, f32) -> f32;

fn text_top(top: f32, height: f32, size: f32) -> f32 {
    top + (height - line_height(size)) / 2.0
}

pub struct PlaybackInput<'a> {
    pub doc: &'a DocManager,
    pub playback: &'a PlaybackState,
    pub theme: &'a Theme,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub measure: Measure<'a>,
}

/// The `Border.playback` panel of row 1, column 0.
pub fn playback_panel(layer: &mut Layer, input: &PlaybackInput) {
    use playback_layout as pl;
    let theme = input.theme;
    for border in [pl::LEFT, pl::CENTER, pl::RIGHT] {
        layer.bordered(border, Rgba::default(), 4.0, 1.0, theme.neutral_accent_semi);
    }

    let project = input.doc.project();
    let time_sig = project.time_axis.time_signature_at_tick(input.doc.play_pos_tick);
    let bpm = project.time_axis.get_bpm_at_tick(input.doc.play_pos_tick);
    let size = font_size::PLAYBACK;
    // TextBlock padding 6,0,0,1, vertically centered.
    let top = |rect: Rect| text_top(rect.y, rect.h - 1.0, size) - 0.5;
    let time_sig_text = format!("{}/{}", time_sig.beat_per_bar, time_sig.beat_unit);
    layer.text(pl::TIME_SIGNATURE.x + 6.0, top(pl::TIME_SIGNATURE), time_sig_text, size, theme.foreground);
    layer.text(pl::BPM.x + 6.0, top(pl::BPM), crate::state::bpm_text(bpm), size, theme.foreground);

    let time = crate::state::play_pos_time_text(input.doc);
    let inner = Rect::new(pl::RIGHT.x + 1.0, pl::RIGHT.y + 1.0, pl::RIGHT.w - 2.0, pl::RIGHT.h - 2.0);
    let block_width = (input.measure)(&time, size) + 6.0;
    let x = inner.x + (inner.w - block_width) / 2.0 + 6.0;
    layer.text(x, top(inner), time, size, theme.foreground);

    let icons: [&Icon; pl::BUTTON_COUNT] =
        [&icons::SEEK_START, &icons::PLAY, &icons::PAUSE, &icons::SEEK_END, &icons::LOOP, &icons::METRONOME];
    for (index, icon) in icons.iter().enumerate() {
        let rect = pl::button(index);
        let checked = match index {
            4 => input.playback.loop_playback,
            5 => input.playback.metronome,
            _ => false,
        };
        let hit = Some(Hit::PlaybackButton(index));
        let background = if input.pressed == hit {
            Some(theme.palette.background_pressed)
        } else if input.hover == hit {
            Some(theme.button_background_pointer_over)
        } else if checked {
            Some(theme.neutral_accent_semi)
        } else {
            None
        };
        if let Some(background) = background {
            layer.rounded(rect, background, Corners::all(4.0));
        }
        layer.icon(icon, rect.x + (rect.w - icon.width) / 2.0, rect.y + (rect.h - icon.height) / 2.0, theme.foreground);
    }
}

/// `ViewScaler.UpdatePath`: two chevrons that close up as the tracks grow.
pub fn view_scaler(layer: &mut Layer, rect: Rect, vm: &TracksViewModel, theme: &Theme) {
    use crate::state::view_constants as vc;
    scaler_chevrons(layer, rect, (vc::TRACK_HEIGHT_MIN, vc::TRACK_HEIGHT_MAX), vm.track_height, theme);
}

/// The chevrons of a `ViewScaler` between `min` and `max` at `value`.
pub fn scaler_chevrons(layer: &mut Layer, rect: Rect, (min, max): (f64, f64), value: f64, theme: &Theme) {
    let offset = 7.0 * (max / value).log2() / (max / min).log2();
    let size = if offset < 4.0 { 4.0 } else { 8.0 - offset };
    if !offset.is_finite() || !size.is_finite() {
        return;
    }
    let (ox, oy) = (rect.x + 4.0, rect.y + 4.0);
    let p = |x: f64, y: f64| (ox + x as f32, oy + y as f32);
    let stroke = 1.75;
    layer.polyline(vec![p(8.0 - size, offset + size), p(8.0, offset), p(8.0 + size, offset + size)], stroke, theme.foreground);
    layer.polyline(
        vec![p(8.0 - size, 16.0 - size - offset), p(8.0, 16.0 - offset), p(8.0 + size, 16.0 - size - offset)],
        stroke,
        theme.foreground,
    );
}

/// The rows of a track header's right grid that are shown at a track height.
#[derive(Clone, Copy, Debug)]
pub struct HeaderRows {
    pub singer: bool,
    pub phonemizer: bool,
    pub renderer: bool,
}

impl HeaderRows {
    pub fn for_height(track_height: f64) -> Self {
        HeaderRows { singer: track_height >= 60.0, phonemizer: track_height >= 80.0, renderer: track_height >= 100.0 }
    }
}

const HEADER_BUTTON: f32 = 18.0;
const HEADER_ROW: f32 = HEADER_BUTTON + 2.0;
const HEADER_INNER_RIGHT: f32 = HEADER_WIDTH - 3.0;
const HEADER_TOGGLE_COLUMN: f32 = HEADER_BUTTON + 2.0;

/// The controls of one track header, in client coordinates.
pub struct HeaderGeometry {
    pub frame: Rect,
    pub avatar: Rect,
    pub badge: Rect,
    pub name: Rect,
    pub singer: Option<Rect>,
    pub phonemizer: Option<Rect>,
    pub renderer: Option<Rect>,
    pub settings: Option<Rect>,
    pub more: Option<Rect>,
    pub mute: Rect,
    pub solo: Rect,
    pub fx: Rect,
    pub volume: Rect,
    pub volume_text_x: f32,
    pub pan: Rect,
    pub pan_text_x: f32,
    pub fader_center_y: f32,
    pub volume_value: Rect,
    pub pan_value: Rect,
    pub move_handle: Rect,
}

/// The grid columns of the volume and pan values, `ColumnDefinitions="3,2*,2,28,5,*,2,26"`.
const VOLUME_VALUE_WIDTH: f32 = 28.0;
const PAN_VALUE_WIDTH: f32 = 26.0;

impl HeaderGeometry {
    pub fn new(top: f32, track_height: f64) -> Self {
        let rows = HeaderRows::for_height(track_height);
        let frame = Rect::new(1.0, top + 1.0, HEADER_WIDTH - 2.0, track_height as f32 - 2.0);
        let inner_top = frame.y + 1.0;
        let inner_height = frame.h - 2.0;
        let avatar_size = (track_height as f32 - 4.0).min(100.0);
        // The bordered image is measured within the grid row, so its bottom border sits inside
        // the frame rather than on the frame's own bottom line.
        let avatar = Rect::new(2.0, inner_top, avatar_size + 1.0, (avatar_size + 1.0).min(inner_height));
        let grid_x = avatar.x + avatar.w;
        let button = |row_top: f32, x0: f32, x1: f32| Rect::new(x0 + 1.0, row_top + 1.0, x1 - x0 - 2.0, HEADER_BUTTON);

        let solo_column = HEADER_INNER_RIGHT - HEADER_TOGGLE_COLUMN;
        let mute_column = solo_column - HEADER_TOGGLE_COLUMN;
        let more_column = mute_column - HEADER_TOGGLE_COLUMN;
        let name_right = if rows.renderer { mute_column } else { more_column };

        let mut row_top = inner_top;
        let name = button(row_top, grid_x, name_right);
        let mute = button(row_top, mute_column, solo_column);
        let solo = button(row_top, solo_column, HEADER_INNER_RIGHT);
        let more = (!rows.renderer).then(|| button(row_top, more_column, mute_column));
        row_top += HEADER_ROW;
        let mut optional_row = |shown: bool, x0: f32, x1: f32| {
            shown.then(|| {
                let rect = button(row_top, x0, x1);
                row_top += HEADER_ROW;
                rect
            })
        };
        let singer = optional_row(rows.singer, grid_x, HEADER_INNER_RIGHT);
        let phonemizer = optional_row(rows.phonemizer, grid_x, HEADER_INNER_RIGHT);
        let renderer = optional_row(rows.renderer, grid_x, solo_column);
        let settings = renderer.map(|r| button(r.y - 1.0, solo_column, HEADER_INNER_RIGHT));

        let fx = button(row_top, solo_column, HEADER_INNER_RIGHT);
        // Height 18 with a top margin of 1, centered in the 20 px row.
        let fader_top = row_top + 1.5;
        let fader_width = solo_column - grid_x;
        let star = (fader_width - 66.0).max(0.0);
        let volume_x = grid_x + 3.0;
        let volume_w = star * 2.0 / 3.0;
        let volume_text_x = volume_x + volume_w + 2.0;
        let pan_x = volume_text_x + VOLUME_VALUE_WIDTH + 5.0;
        let pan_w = star / 3.0;
        let pan_text_x = pan_x + pan_w + 2.0;
        let fader_center_y = fader_top + HEADER_BUTTON / 2.0;
        let value_height = line_height(font_size::FADER_VALUE);
        let value_top = fader_center_y - value_height / 2.0;
        HeaderGeometry {
            frame,
            avatar,
            badge: Rect::new(2.0, inner_top, 22.0, 16.0),
            name,
            singer,
            phonemizer,
            renderer,
            settings,
            more,
            mute,
            solo,
            fx,
            volume: Rect::new(volume_x, fader_top, volume_w, HEADER_BUTTON),
            volume_text_x,
            pan: Rect::new(pan_x, fader_top, pan_w, HEADER_BUTTON),
            pan_text_x,
            fader_center_y,
            volume_value: Rect::new(volume_text_x, value_top, VOLUME_VALUE_WIDTH, value_height),
            pan_value: Rect::new(pan_text_x, value_top, PAN_VALUE_WIDTH, value_height),
            move_handle: Rect::new(avatar.x, inner_top, avatar.w, frame.h - 2.0),
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> HeaderPart {
        let candidates = [
            (Some(self.mute), HeaderPart::Mute),
            (Some(self.solo), HeaderPart::Solo),
            (self.more, HeaderPart::More),
            (self.settings, HeaderPart::Settings),
            (Some(self.fx), HeaderPart::Fx),
            (Some(self.name), HeaderPart::Name),
            (self.singer, HeaderPart::Singer),
            (self.phonemizer, HeaderPart::Phonemizer),
            (self.renderer, HeaderPart::Renderer),
            (Some(self.volume), HeaderPart::Volume),
            (Some(self.pan), HeaderPart::Pan),
            (Some(self.volume_value), HeaderPart::VolumeValue),
            (Some(self.pan_value), HeaderPart::PanValue),
            (Some(self.move_handle), HeaderPart::MoveHandle),
        ];
        candidates
            .iter()
            .find_map(|(rect, part)| rect.filter(|r| r.contains(x, y)).map(|_| *part))
            .unwrap_or(HeaderPart::Body)
    }
}

pub fn header_top(vm: &TracksViewModel, headers: Rect, track_no: usize) -> f32 {
    headers.y + ((track_no as f64 - vm.track_offset) * vm.track_height).round() as f32
}

/// `{0:+#00.0;-#00.0}`.
pub fn volume_text(volume: f64) -> String {
    let sign = if volume < 0.0 { '-' } else { '+' };
    format!("{sign}{:04.1}", volume.abs())
}

/// `{0:00R;00L;C}`: the negative section shows no minus sign.
pub fn pan_text(pan: f64) -> String {
    let rounded = pan.abs().round();
    if rounded == 0.0 {
        "C".into()
    } else if pan > 0.0 {
        format!("{rounded:02}R")
    } else {
        format!("{rounded:02}L")
    }
}

pub struct HeaderInput<'a> {
    pub project: &'a UProject,
    pub vm: &'a TracksViewModel,
    pub theme: &'a Theme,
    pub strings: &'a Strings,
    pub headers: Rect,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub measure: Measure<'a>,
    pub use_track_color: bool,
}

/// The headers whose rows show in the header column, with their geometry.
fn visible_headers<'a>(input: &'a HeaderInput) -> impl Iterator<Item = (usize, &'a UTrack, HeaderGeometry)> + 'a {
    input.project.tracks.iter().enumerate().filter_map(|(track_no, track)| {
        let top = header_top(input.vm, input.headers, track_no);
        let below = top > input.headers.y + input.headers.h;
        let above = top + (input.vm.track_height as f32) < input.headers.y;
        (!below && !above).then(|| (track_no, track, HeaderGeometry::new(top, input.vm.track_height)))
    })
}

/// Everything of the headers below the avatars: the avatars are images drawn over this layer,
/// and [`track_badges`] go over them.
pub fn track_headers(layer: &mut Layer, input: &HeaderInput) {
    for (track_no, track, geometry) in visible_headers(input) {
        track_header(layer, input, track_no, track, &geometry);
    }
    track_adder(layer, input);
}

/// Where each visible track's avatar `Image` goes: inside the avatar border's right and bottom lines.
pub fn avatar_rects(input: &HeaderInput) -> Vec<(usize, Rect)> {
    visible_headers(input)
        .map(|(track_no, _, g)| (track_no, Rect::new(g.avatar.x, g.avatar.y, g.avatar.w - 1.0, g.avatar.h - 1.0)))
        .collect()
}

/// The track number badges, which sit over the avatars.
pub fn track_badges(layer: &mut Layer, input: &HeaderInput) {
    for (track_no, track, g) in visible_headers(input) {
        let color = track_color_by_name(&track.track_color);
        layer.rounded(g.badge, color.accent, Corners { top_left: 1.0, top_right: 0.0, bottom_right: 2.0, bottom_left: 0.0 });
        let number = (track_no + 1).to_string();
        let number_width = (input.measure)(&number, font_size::UI);
        layer.bold_text(
            g.badge.x + (g.badge.w - number_width) / 2.0,
            text_top(g.badge.y, g.badge.h, font_size::UI),
            number,
            font_size::UI,
            white(),
        );
    }
}

fn track_header(layer: &mut Layer, input: &HeaderInput, track_no: usize, track: &UTrack, g: &HeaderGeometry) {
    let theme = input.theme;
    let color = track_color_by_name(&track.track_color);
    let selected = input.vm.selected_tracks.contains(&track_no);
    let border = if selected { color.accent } else { theme.neutral_accent_semi };
    layer.bordered(g.frame, Rgba::default(), 2.0, 1.0, border);

    avatar_border(layer, g.avatar, theme.neutral_accent_semi);

    let part_hit = |part: HeaderPart| Some(Hit::TrackHeader(track_no, part));
    let clear_button = |layer: &mut Layer, rect: Rect, part: HeaderPart, text: &str| {
        if input.hover == part_hit(part) {
            layer.rounded(rect, theme.background_pointer_over, Corners::all(4.0));
        }
        layer.text(rect.x + 2.0, text_top(rect.y, rect.h, font_size::UI), text.to_string(), font_size::UI, theme.foreground);
    };
    clear_button(layer, g.name, HeaderPart::Name, &track.track_name);
    let singer_text = track.singer_ref.as_ref().map(|s| s.name());
    let singer_text = singer_text.unwrap_or_else(|| input.strings.get("tracks.selectsinger").to_string());
    if let Some(rect) = g.singer {
        clear_button(layer, rect, HeaderPart::Singer, &singer_text);
    }
    if let Some(rect) = g.phonemizer {
        clear_button(layer, rect, HeaderPart::Phonemizer, &phonemizer_tag(track));
    }
    if let Some(rect) = g.renderer {
        clear_button(layer, rect, HeaderPart::Renderer, &renderer_label(track));
    }
    if let Some(rect) = g.more {
        clear_button(layer, rect, HeaderPart::More, "⋯");
    }
    if let Some(rect) = g.settings {
        if input.hover == part_hit(HeaderPart::Settings) {
            layer.rounded(rect, theme.button_background_pointer_over, Corners::all(4.0));
        }
        layer.icon(&icons::SETTINGS, rect.x, rect.y, theme.neutral_accent);
    }

    let toggle_background = |part: HeaderPart, checked: bool| {
        if input.pressed == part_hit(part) {
            theme.neutral_accent_pointer_over
        } else if input.hover == part_hit(part) {
            theme.neutral_accent
        } else if checked {
            theme.neutral_accent_semi
        } else {
            theme.background
        }
    };
    layer.rounded(g.mute, toggle_background(HeaderPart::Mute, track.mute), Corners::all(4.0));
    layer.icon(&icons::MUTE, g.mute.x, g.mute.y, theme.foreground);
    layer.rounded(g.solo, toggle_background(HeaderPart::Solo, track.solo), Corners::all(4.0));
    layer.icon(&icons::SOLO, g.solo.x, g.solo.y, theme.foreground);

    let fx_on = track.mix_fx.as_ref().is_some_and(|fx| fx.enabled);
    let fx_background = if input.pressed == part_hit(HeaderPart::Fx) {
        Some(theme.neutral_accent_pointer_over)
    } else if input.hover == part_hit(HeaderPart::Fx) {
        Some(theme.neutral_accent)
    } else if fx_on {
        Some(theme.neutral_accent_semi)
    } else {
        None
    };
    if let Some(background) = fx_background {
        layer.rounded(g.fx, background, Corners::all(4.0));
    }
    layer.icon(&icons::MIX_FX, g.fx.x, g.fx.y, theme.foreground);

    let fader_color = if input.use_track_color { color } else { track_color_by_name("Blue") };
    let enabled = !track.muted;
    let hovered = |part: HeaderPart| input.hover == part_hit(part);
    let volume = (track.volume + 24.0) / 36.0;
    fader(layer, g.volume, g.fader_center_y, volume, fader_color, enabled, hovered(HeaderPart::Volume));
    let pan = (track.pan + 100.0) / 200.0;
    fader(layer, g.pan, g.fader_center_y, pan, fader_color, enabled, hovered(HeaderPart::Pan));
    let value_top = text_top(g.volume.y, g.volume.h, font_size::FADER_VALUE);
    layer.text(g.volume_text_x, value_top, volume_text(track.volume), font_size::FADER_VALUE, theme.foreground);
    layer.text(g.pan_text_x, value_top, pan_text(track.pan), font_size::FADER_VALUE, theme.foreground);
}

/// The avatar's `BorderThickness="0,0,1,1" CornerRadius="0,0,2,0"`: right and bottom lines
/// joined by a rounded corner.
fn avatar_border(layer: &mut Layer, avatar: Rect, color: Rgba) {
    const RADIUS: f32 = 2.5;
    let right = avatar.x + avatar.w;
    let bottom = avatar.y + avatar.h;
    layer.rect(Rect::new(right - 1.0, avatar.y, 1.0, bottom - 3.0 - avatar.y), color);
    layer.rect(Rect::new(avatar.x, bottom - 1.0, right - 3.0 - avatar.x, 1.0), color);
    let (center_x, center_y) = (right - 3.0, bottom - 3.0);
    let arc = (0..=6)
        .map(|step| {
            let angle = step as f32 / 6.0 * std::f32::consts::FRAC_PI_2;
            (center_x + RADIUS * angle.cos(), center_y + RADIUS * angle.sin())
        })
        .collect();
    layer.polyline(arc, 1.0, color);
}

/// `Slider.fader`: a 2 px track split by a 16x6 thumb; the gaps beside the thumb were
/// measured on the original.
fn fader(
    layer: &mut Layer,
    rect: Rect,
    center_y: f32,
    fraction: f64,
    color: &crate::theme::TrackColor,
    enabled: bool,
    hovered: bool,
) {
    const THUMB_WIDTH: f32 = 16.0;
    let fraction = fraction.clamp(0.0, 1.0) as f32;
    let thumb_x = rect.x + fraction * (rect.w - THUMB_WIDTH);
    let accent = if !enabled {
        argb(0x33, 0, 0, 0)
    } else if hovered {
        color.accent_light
    } else {
        color.accent
    };
    let track_fill = argb(0x66, 0, 0, 0);
    layer.rect(Rect::new(rect.x, center_y - 1.0, (thumb_x - 2.6 - rect.x).max(0.0), 2.0), accent);
    let increase_x = thumb_x + THUMB_WIDTH + 1.2;
    layer.rect(Rect::new(increase_x, center_y - 1.0, (rect.x + rect.w - increase_x).max(0.0), 2.0), track_fill);
    layer.rounded(Rect::new(thumb_x, center_y - 3.0, THUMB_WIDTH, 6.0), accent, Corners::all(2.0));
}

/// `TrackHeaderViewModel.PhonemizerTag`: without a phonemizer the default one's tag.
fn phonemizer_tag(track: &UTrack) -> String {
    if track.phonemizer_tag.is_empty() {
        "Select Phonemizer".into()
    } else {
        track.phonemizer_tag.clone()
    }
}

/// `RendererSettings.Renderer`, which only validation sets: none, an empty button, before it.
/// Without a loaded singer the renderer is the sine fallback when `PlaySineWhenNoSinger` is on,
/// and none otherwise.
fn renderer_label(track: &UTrack) -> String {
    if !track.render_settings_validated {
        return String::new();
    }
    if !track.singer_loaded() {
        let play_sine = openutau_core::util::preferences::get().play_sine_when_no_singer;
        return if play_sine { "SINE".into() } else { String::new() };
    }
    track.renderer_settings.renderer.clone().unwrap_or_else(|| "CLASSIC".into())
}

/// `TrackAdder` at the row after the last track: a 60x30 button with a plus.
pub fn track_adder_button(vm: &TracksViewModel, headers: Rect, track_count: usize) -> Rect {
    let top = header_top(vm, headers, track_count);
    let h = vm.track_height as f32;
    Rect::new((HEADER_WIDTH - 60.0) / 2.0, top + (h - 30.0) / 2.0, 60.0, 30.0)
}

fn track_adder(layer: &mut Layer, input: &HeaderInput) {
    let button = track_adder_button(input.vm, input.headers, input.project.tracks.len());
    if input.hover == Some(Hit::TrackAdder) {
        layer.rounded(button, input.theme.button_background_pointer_over, Corners::all(4.0));
    }
    let icon = &icons::ADD_TRACK;
    let x = button.x + (button.w - icon.width) / 2.0;
    let y = button.y + (button.h - icon.height) / 2.0;
    layer.icon(icon, x, y, input.theme.neutral_accent_semi);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_text_has_a_sign_and_two_integer_digits() {
        assert_eq!(volume_text(0.0), "+00.0");
        assert_eq!(volume_text(-3.5), "-03.5");
        assert_eq!(volume_text(12.0), "+12.0");
    }

    #[test]
    fn pan_text_shows_side_without_sign() {
        assert_eq!(pan_text(0.0), "C");
        assert_eq!(pan_text(20.0), "20R");
        assert_eq!(pan_text(-5.0), "05L");
    }

    #[test]
    fn default_header_has_every_row_and_the_original_fader_columns() {
        let g = HeaderGeometry::new(48.0, 104.0);

        assert_eq!(g.name.x, 104.0);
        assert_eq!(g.mute.x, 258.0);
        assert_eq!(g.solo.x, 278.0);
        assert!(g.renderer.is_some() && g.more.is_none());
        assert_eq!(g.fader_center_y, 140.5);
        assert_eq!(g.volume.x, 106.0);
    }

    #[test]
    fn avatar_border_stays_inside_the_frame_of_a_default_header() {
        let g = HeaderGeometry::new(80.0, 104.0);

        assert_eq!(g.frame.y + g.frame.h, 183.0);
        assert_eq!(g.avatar.y + g.avatar.h, 182.0);
    }

    #[test]
    fn a_track_shows_no_renderer_before_validation() {
        let track = UTrack::named("Track1");

        assert_eq!(renderer_label(&track), "");
    }

    #[test]
    fn horizontal_thumb_spans_the_viewport_share_of_the_track() {
        let range = ScrollRange { value: 0.0, max: 43920.0, viewport: 17520.0 };

        let g = ScrollGeometry::new(Rect::new(300.0, 4.0, 876.0, 16.0), true, range);

        assert_eq!(g.thumb.x, 316.0);
        assert_eq!(g.thumb.w.round(), 241.0);
    }
}

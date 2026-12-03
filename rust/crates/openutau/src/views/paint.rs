//! The custom-drawn controls of the tracks view, as Avalonia renders them:
//! `TickBackground`, `TrackBackground`, `PartsCanvas`/`PartControl` and the timeline.
//!
//! Scenes are built into a `DrawList` while the view state is borrowed, then painted.
//! Coordinates are local to the canvas; 1 px pens at `x + 0.5` become whole pixel columns.

use gpui::{
    point, px, size, App, Bounds, ContentMask, Corners, Edges, PathBuilder, Pixels, Point, Rgba, SharedString,
    Window,
};
use openutau_core::ustx::{UPart, UProject, UVoicePart, UWavePart};
use openutau_doc::DocManager;

use crate::render_status::PhraseBlocks;
use crate::state::{ticks_per_line, PlaybackState, TracksViewModel};
use crate::theme::{argb, font_size, hsla, kerned_font, line_height, white, Theme};

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn to_bounds(self, origin: Point<Pixels>) -> Bounds<Pixels> {
        Bounds { origin: origin + point(px(self.x), px(self.y)), size: size(px(self.w), px(self.h)) }
    }
}

pub enum DrawOp {
    Quad { rect: Rect, color: Rgba, radius: Corners<f32>, border: Option<(f32, Rgba)> },
    Polygon { points: Vec<(f32, f32)>, color: Rgba },
    Text { x: f32, y: f32, text: SharedString, size: f32, color: Rgba, bold: bool },
    Svg { rect: Rect, path: SharedString, color: Rgba },
    Polyline { points: Vec<(f32, f32)>, width: f32, color: Rgba },
    HGradient { rect: Rect, left: Rgba, right: Rgba },
    /// A `BoxShadow` with no offset: `blur` and `spread` in pixels.
    Shadow { rect: Rect, color: Rgba, blur: f32, spread: f32 },
    /// A polygon filled from `top` at its highest point to `bottom` at its lowest: a
    /// `LinearGradientBrush` from `0%,0%` to `0%,100%` of the geometry's bounds.
    VGradientPolygon { points: Vec<(f32, f32)>, top: Rgba, bottom: Rgba },
}

#[derive(Default)]
pub struct Layer {
    pub clip: Option<Rect>,
    pub ops: Vec<DrawOp>,
}

#[derive(Default)]
pub struct DrawList {
    pub layers: Vec<Layer>,
}

impl Layer {
    pub fn clipped(clip: Rect) -> Self {
        Layer { clip: Some(clip), ops: Vec::new() }
    }

    pub fn rect(&mut self, rect: Rect, color: Rgba) {
        if rect.w > 0.0 && rect.h > 0.0 && color.a > 0.0 {
            self.ops.push(DrawOp::Quad { rect, color, radius: Corners::default(), border: None });
        }
    }

    pub fn rounded(&mut self, rect: Rect, color: Rgba, radius: Corners<f32>) {
        if rect.w > 0.0 && rect.h > 0.0 {
            self.ops.push(DrawOp::Quad { rect, color, radius, border: None });
        }
    }

    pub fn bordered(&mut self, rect: Rect, fill: Rgba, radius: f32, thickness: f32, border: Rgba) {
        self.ops.push(DrawOp::Quad {
            rect,
            color: fill,
            radius: Corners::all(radius),
            border: Some((thickness, border)),
        });
    }

    pub fn text(&mut self, x: f32, y: f32, text: impl Into<SharedString>, size: f32, color: Rgba) {
        self.ops.push(DrawOp::Text { x, y, text: text.into(), size, color, bold: false });
    }

    pub fn bold_text(&mut self, x: f32, y: f32, text: impl Into<SharedString>, size: f32, color: Rgba) {
        self.ops.push(DrawOp::Text { x, y, text: text.into(), size, color, bold: true });
    }

    pub fn icon(&mut self, icon: &crate::icons::Icon, x: f32, y: f32, color: Rgba) {
        let rect = Rect::new(x, y, icon.width, icon.height);
        self.ops.push(DrawOp::Svg { rect, path: icon.path(), color });
    }

    /// A `LinearGradientBrush` from `StartPoint="0%,50%"` to `EndPoint="100%,50%"`.
    pub fn h_gradient(&mut self, rect: Rect, (left, right): (Rgba, Rgba)) {
        if rect.w > 0.0 && rect.h > 0.0 && (left.a > 0.0 || right.a > 0.0) {
            self.ops.push(DrawOp::HGradient { rect, left, right });
        }
    }

    pub fn v_gradient_polygon(&mut self, points: Vec<(f32, f32)>, (top, bottom): (Rgba, Rgba)) {
        if points.len() > 2 && (top.a > 0.0 || bottom.a > 0.0) {
            self.ops.push(DrawOp::VGradientPolygon { points, top, bottom });
        }
    }

    pub fn polyline(&mut self, points: Vec<(f32, f32)>, width: f32, color: Rgba) {
        self.ops.push(DrawOp::Polyline { points, width, color });
    }

    /// A 1 px vertical pen line from `y0` to `y1` at the pixel column `x - 0.5`.
    pub fn vline(&mut self, x: f64, y0: f64, y1: f64, color: Rgba) {
        let column = (x - 0.5).floor() as f32;
        let (top, bottom) = (y0.round() as f32, y1.round() as f32);
        self.rect(Rect::new(column, top, 1.0, bottom - top), color);
    }

    /// A 1 px vertical line dashed 2 on, 4 off, from `y0`.
    pub fn vline_dashed(&mut self, x: f64, y0: f64, y1: f64, color: Rgba) {
        let column = (x - 0.5).floor() as f32;
        let mut y = y0.round() as f32;
        let end = y1 as f32;
        while y < end {
            self.rect(Rect::new(column, y, 1.0, 2.0f32.min(end - y)), color);
            y += 6.0;
        }
    }
}

pub fn paint(list: DrawList, origin: Point<Pixels>, family: &str, window: &mut Window, cx: &mut App) {
    for layer in list.layers {
        let mask = layer.clip.map(|clip| ContentMask { bounds: clip.to_bounds(origin) });
        window.with_content_mask(mask, |window| {
            for op in layer.ops {
                paint_op(op, origin, family, window, cx);
            }
        });
    }
}

pub fn paint_op(op: DrawOp, origin: Point<Pixels>, family: &str, window: &mut Window, cx: &mut App) {
    match op {
        DrawOp::Quad { rect, color, radius, border } => {
            let (border_width, border_color) = border.unwrap_or((0.0, Rgba::default()));
            window.paint_quad(gpui::quad(
                rect.to_bounds(origin),
                Corners {
                    top_left: px(radius.top_left),
                    top_right: px(radius.top_right),
                    bottom_right: px(radius.bottom_right),
                    bottom_left: px(radius.bottom_left),
                },
                color,
                Edges::all(px(border_width)),
                border_color,
                gpui::BorderStyle::Solid,
            ));
        }
        DrawOp::Polygon { points, color } => {
            let mut builder = PathBuilder::fill();
            for (i, (x, y)) in points.iter().enumerate() {
                let p = origin + point(px(*x), px(*y));
                if i == 0 {
                    builder.move_to(p);
                } else {
                    builder.line_to(p);
                }
            }
            builder.close();
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        }
        DrawOp::Text { x, y, text, size, color, bold } => {
            let weight = if bold { gpui::FontWeight::BOLD } else { gpui::FontWeight::NORMAL };
            paint_text(origin + point(px(x), px(y)), text, (size, weight), color, family, window, cx);
        }
        DrawOp::Svg { rect, path, color } => {
            let _ = window.paint_svg(rect.to_bounds(origin), path, gpui::TransformationMatrix::unit(), hsla(color), cx);
        }
        DrawOp::HGradient { rect, left, right } => {
            let background =
                gpui::linear_gradient(90.0, gpui::linear_color_stop(left, 0.0), gpui::linear_color_stop(right, 1.0));
            window.paint_quad(gpui::fill(rect.to_bounds(origin), background));
        }
        DrawOp::Shadow { rect, color, blur, spread } => {
            let shadow = gpui::BoxShadow {
                color: hsla(color),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(blur),
                spread_radius: px(spread),
            };
            window.paint_shadows(rect.to_bounds(origin), Corners::default(), &[shadow]);
        }
        DrawOp::VGradientPolygon { points, top, bottom } => {
            let mut builder = PathBuilder::fill();
            for (i, (x, y)) in points.iter().enumerate() {
                let p = origin + point(px(*x), px(*y));
                if i == 0 {
                    builder.move_to(p);
                } else {
                    builder.line_to(p);
                }
            }
            builder.close();
            if let Ok(path) = builder.build() {
                let background =
                    gpui::linear_gradient(180.0, gpui::linear_color_stop(top, 0.0), gpui::linear_color_stop(bottom, 1.0));
                window.paint_path(path, background);
            }
        }
        DrawOp::Polyline { points, width, color } => {
            let mut builder = PathBuilder::stroke(px(width));
            for (i, (x, y)) in points.iter().enumerate() {
                let p = origin + point(px(*x), px(*y));
                if i == 0 {
                    builder.move_to(p);
                } else {
                    builder.line_to(p);
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        }
    }
}

/// Text whose first line box starts at `top_left`, in window coordinates. gpui shapes one line
/// at a time, so a text with line breaks, as text from a file can have, is painted line by line.
pub fn paint_text(
    top_left: Point<Pixels>,
    text: SharedString,
    (size, weight): (f32, gpui::FontWeight),
    color: Rgba,
    family: &str,
    window: &mut Window,
    cx: &mut App,
) {
    if text.contains(['\n', '\r']) {
        let lines: Vec<String> = text.split('\n').map(|line| line.trim_end_matches('\r').to_string()).collect();
        for (index, line) in lines.into_iter().enumerate() {
            let top = point(top_left.x, top_left.y + px(index as f32 * line_height(size)));
            paint_text(top, SharedString::from(line), (size, weight), color, family, window, cx);
        }
        return;
    }
    let font = gpui::Font { weight, ..kerned_font(family.to_string()) };
    let run = gpui::TextRun { len: text.len(), font, color: hsla(color), background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(text, px(size), &[run], None);
    let y = snapped_text_top(f32::from(top_left.y), size);
    let _ = line.paint(point(top_left.x, px(y)), px(line_height(size)), window, cx);
}

/// Avalonia puts a text's baseline on the nearest pixel row while gpui puts it on the row
/// above, so the top moves to where gpui lands on the rounded baseline.
fn snapped_text_top(top: f32, size: f32) -> f32 {
    let baseline = top + size * crate::theme::ASCENT_RATIO;
    top + baseline.round() - baseline + 0.02
}

/// Layout of the tracks area: rows 1 and 2 of column 1 of the main grid.
#[derive(Clone, Copy, Debug)]
pub struct TracksArea {
    pub width: f32,
    pub height: f32,
}

pub const TIMELINE_HEIGHT: f32 = 24.0;

impl TracksArea {
    pub fn parts(&self) -> Rect {
        Rect::new(0.0, TIMELINE_HEIGHT, self.width, self.height - TIMELINE_HEIGHT)
    }

    pub fn timeline(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width, TIMELINE_HEIGHT)
    }
}

pub struct SceneInput<'a> {
    pub doc: &'a DocManager,
    pub vm: &'a TracksViewModel,
    pub theme: &'a Theme,
    pub render_status_in_track_bar: bool,
    pub phrase_blocks: &'a PhraseBlocks,
    pub playback: &'a PlaybackState,
    pub area: TracksArea,
    pub selection_box: Option<Rect>,
    pub bar_number_width: &'a dyn Fn(&str) -> f32,
}

pub fn tracks_scene(input: &SceneInput) -> DrawList {
    let mut list = DrawList::default();
    let parts_area = input.area.parts();

    let mut timeline = Layer::clipped(input.area.timeline());
    play_pos_marker(&mut timeline, input);
    list.layers.push(timeline);

    let mut track_background = Layer::clipped(Rect::new(0.0, 0.0, input.area.width, input.area.height));
    track_backgrounds(&mut track_background, input, parts_area);
    list.layers.push(track_background);

    let mut ticks = Layer::clipped(Rect::new(0.0, 0.0, input.area.width, input.area.height));
    tick_background(&mut ticks, input);
    list.layers.push(ticks);

    let mut parts = Layer::clipped(parts_area);
    parts_canvas(&mut parts, input, parts_area);
    list.layers.push(parts);

    let mut shadow = Layer::clipped(Rect::new(0.0, 0.0, input.area.width, input.area.height));
    inset_shadow(&mut shadow, input.area.width, input.area.height);
    list.layers.push(shadow);
    list
}

/// `PlayPos` path `M -6.5 0 L 6.5 0 L 6.5 3 L 0 9 L -6.5 3 Z` at `PlayPosX`.
fn play_pos_marker(layer: &mut Layer, input: &SceneInput) {
    let x = input.vm.play_pos_x.round() as f32;
    layer.ops.push(DrawOp::Polygon {
        points: vec![(x - 6.5, 0.0), (x + 6.5, 0.0), (x + 6.5, 3.0), (x, 9.0), (x - 6.5, 3.0)],
        color: input.theme.neutral_accent_semi,
    });
}

/// `TrackBackground.Render` with `IsPianoRoll` and `IsKeyboard` false. A row scrolled
/// half out still draws up into the timeline, as in the original.
fn track_backgrounds(layer: &mut Layer, input: &SceneInput, area: Rect) {
    let vm = input.vm;
    if vm.track_height == 0.0 {
        return;
    }
    let mut track = vm.track_offset as i64;
    let mut top = vm.track_height * (track as f64 - vm.track_offset);
    while top < area.h as f64 {
        let is_alt = (track % 2 == 1) ^ input.theme.is_dark_mode;
        if is_alt {
            let y = area.y + (top as i64) as f32;
            layer.rect(Rect::new(area.x, y, area.w, vm.track_height as f32), input.theme.track_background_alt);
        }
        track += 1;
        top += vm.track_height;
    }
}

/// `TickBackground.Render` with `ShowBar`.
fn tick_background(layer: &mut Layer, input: &SceneInput) {
    let vm = input.vm;
    let grid = TickGrid {
        tick_width: vm.tick_width,
        left_tick: vm.tick_offset,
        snap_div: vm.snap_div,
        width: input.area.width,
        height: input.area.height,
        show_bar: true,
    };
    tick_grid(layer, input.doc.project(), input.theme, &grid, input.bar_number_width);
}

/// What a `TickBackground` is bound to; `left_tick` is `TickOffset + TickOrigin`.
pub struct TickGrid {
    pub tick_width: f64,
    pub left_tick: f64,
    pub snap_div: i32,
    pub width: f32,
    pub height: f32,
    pub show_bar: bool,
}

/// `TickBackground.Render`, in the layer's coordinates from the control's top left.
pub fn tick_grid(layer: &mut Layer, project: &UProject, theme: &Theme, grid: &TickGrid, bar_number_width: &dyn Fn(&str) -> f32) {
    if grid.tick_width <= 0.0 || grid.snap_div <= 0 {
        return;
    }
    let height = grid.height as f64;
    let mut snap_unit = project.resolution() * 4 / grid.snap_div;
    while (snap_unit as f64) * grid.tick_width < crate::state::view_constants::MIN_TICKLINE_WIDTH {
        snap_unit *= 2;
    }
    let min_line_tick = crate::state::view_constants::MIN_TICKLINE_WIDTH / grid.tick_width;
    let pixel_offset = grid.left_tick * grid.tick_width;
    let left_tick = grid.left_tick;
    let right_tick = grid.left_tick + grid.width as f64 / grid.tick_width;
    let time_axis = &project.time_axis;
    let beat_line_top = if grid.show_bar { 24.0 } else { 0.0 };

    let (mut bar, _, _) = time_axis.tick_pos_to_bar_beat(left_tick.floor().max(0.0) as i32);
    let mut bar_tick = time_axis.bar_beat_to_tick_pos(bar, 0);
    let low = theme.tick_line_low;
    while (bar_tick as f64) <= right_tick {
        let x = (bar_tick as f64 * grid.tick_width - pixel_offset).round() + 0.5;
        if grid.show_bar {
            layer.text(x as f32 + 3.0, 10.0, (bar + 1).to_string(), font_size::TICK, theme.bar_number);
        }
        layer.vline(x, -0.5, height + 0.5, theme.tick_line);
        let time_sig = time_axis.time_signature_at_bar(bar);
        let next_bar_tick = time_axis.bar_beat_to_tick_pos(bar + 1, 0);
        let ticks_per_beat = project.resolution() * 4 * time_sig.beat_per_bar / time_sig.beat_unit;
        let ticks_per_line = ticks_per_line(ticks_per_beat, snap_unit, min_line_tick, next_bar_tick - bar_tick);
        if next_bar_tick as f64 > left_tick {
            let mut tick = bar_tick + ticks_per_line;
            while tick < next_bar_tick {
                let (_, _, remaining) = time_axis.tick_pos_to_bar_beat(tick);
                let x = (tick as f64 * grid.tick_width - pixel_offset).round() + 0.5;
                if remaining != 0 {
                    layer.vline_dashed(x, beat_line_top, height + 0.5, low);
                } else {
                    layer.vline(x, beat_line_top, height + 0.5, low);
                }
                tick += ticks_per_line;
            }
        }
        bar_tick = next_bar_tick;
        bar += 1;
    }
    if !grid.show_bar {
        return;
    }

    for tempo in &project.tempos {
        let x = (tempo.position as f64 * grid.tick_width - pixel_offset).round() + 0.5;
        layer.vline_dashed(x, 0.0, 24.0, low);
        layer.text(x as f32 + 3.0, 0.0, crate::state::bpm_text(tempo.bpm), font_size::TICK, theme.bar_number);
    }
    for time_sig in &project.time_signatures {
        let tick = time_axis.bar_beat_to_tick_pos(time_sig.bar_position, 0);
        let bar_text_width = bar_number_width(&(time_sig.bar_position + 1).to_string());
        let x = (tick as f64 * grid.tick_width - pixel_offset).round() + 0.5 + bar_text_width as f64 + 4.0;
        let text = format!("{}/{}", time_sig.beat_per_bar, time_sig.beat_unit);
        layer.text(x as f32 + 3.0, 10.0, text, font_size::TICK, theme.bar_number);
    }
}

/// Avalonia layout rounding of a control placed on a canvas.
pub fn part_rect(vm: &TracksViewModel, part: &UPart) -> Rect {
    let x = ((part.position() as f64 - vm.tick_offset) * vm.tick_width).round();
    let y = ((part.track_no() as f64 - vm.track_offset) * vm.track_height).round();
    let w = (vm.tick_width * part.duration() as f64).round();
    Rect::new(x as f32, y as f32, w as f32, vm.track_height.round() as f32)
}

fn parts_canvas(layer: &mut Layer, input: &SceneInput, area: Rect) {
    let vm = input.vm;
    let theme = input.theme;
    if input.playback.show_play_pos_highlight(input.doc) {
        let x = vm.play_pos_highlight_x.round() as f32;
        let w = vm.play_pos_highlight_width.round() as f32;
        layer.rect(Rect::new(area.x + x, area.y, w, area.h), theme.neutral_accent_semi2);
    }
    for part in &input.doc.project().parts {
        let mut rect = part_rect(vm, part);
        rect.x += area.x;
        rect.y += area.y;
        if rect.x > area.x + area.w || rect.x + rect.w < area.x {
            continue;
        }
        part_control(layer, input, part, rect);
    }
    if input.playback.is_playing {
        let x = vm.play_pos_x.round() as f32;
        layer.rect(Rect::new(area.x + x, area.y, 1.0, area.h), theme.accent2);
    }
    if let Some(selection) = input.selection_box {
        let rect = Rect::new(area.x + selection.x, area.y + selection.y, selection.w, selection.h);
        layer.rect(rect, theme.tick_line_low);
        stroke_rect(layer, rect, 2.0, theme.foreground);
    }
}

/// Avalonia's `Rectangle` deflates its geometry by half the pen, so the stroke lies inside the bounds.
fn stroke_rect(layer: &mut Layer, outer: Rect, thickness: f32, color: Rgba) {
    layer.rect(Rect::new(outer.x, outer.y, outer.w, thickness), color);
    layer.rect(Rect::new(outer.x, outer.y + outer.h - thickness, outer.w, thickness), color);
    layer.rect(Rect::new(outer.x, outer.y + thickness, thickness, outer.h - 2.0 * thickness), color);
    layer.rect(Rect::new(outer.x + outer.w - thickness, outer.y + thickness, thickness, outer.h - 2.0 * thickness), color);
}

const CONTENT_ALPHA: u8 = 0xF8;

fn part_control(layer: &mut Layer, input: &SceneInput, part: &UPart, rect: Rect) {
    let theme = input.theme;
    let selected = input.vm.is_part_selected(part.id());
    let background = if selected { theme.accent2 } else { theme.accent1 };
    let body = Rect::new(rect.x + 1.0, rect.y, rect.w - 1.0, rect.h - 1.0);
    let has_notes = part.as_voice().is_some_and(|v| !v.notes.is_empty());
    if input.render_status_in_track_bar && has_notes {
        let semi = if selected { theme.accent2_semi } else { theme.accent1_semi };
        layer.rounded(body, semi, Corners::all(4.0));
    } else {
        layer.rounded(body, background, Corners::all(4.0));
    }
    if input.render_status_in_track_bar && part.as_voice().is_some() {
        phrase_blocks(layer, input, part, rect, background);
    }
    match part {
        UPart::Voice(voice) => voice_part_notes(layer, input.vm, voice, rect),
        UPart::Wave(wave) => {
            wave_part_waveform(layer, input, wave, rect);
            wave_part_fades(layer, input, wave, rect, selected);
        }
    }
    layer.text(rect.x + 3.0, rect.y + 2.0, part.display_name(), font_size::UI, white());
}

/// A solid block over each rendered phrase, each block starting where the previous one ended and
/// the last reaching the part's end, so the gaps between phrases fill too.
fn phrase_blocks(layer: &mut Layer, input: &SceneInput, part: &UPart, rect: Rect, background: Rgba) {
    let blocks = input.phrase_blocks.get(part.id());
    let tick_width = input.vm.tick_width;
    let mut previous_right = 0.0f32;
    for (i, block) in blocks.iter().enumerate() {
        let is_last = i == blocks.len() - 1;
        let start_x = if i == 0 { 0.0 } else { previous_right as i64 as f32 };
        let end_ticks = if is_last { part.duration() } else { block.end - part.position() };
        let end_x = (end_ticks as f64 * tick_width) as i64 as f32;
        let right = end_x + 0.5;
        previous_right = right;
        if !block.rendered {
            continue;
        }
        let block_rect = Rect::new(rect.x + start_x, rect.y + 1.0, (right - start_x).max(0.0), rect.h - 2.0);
        let corners = if i == 0 {
            Corners { top_left: 4.0, top_right: 0.0, bottom_right: 0.0, bottom_left: 4.0 }
        } else if is_last {
            Corners { top_left: 0.0, top_right: 4.0, bottom_right: 4.0, bottom_left: 0.0 }
        } else {
            Corners::all(0.0)
        };
        layer.rounded(block_rect, background, corners);
    }
}

fn voice_part_notes(layer: &mut Layer, vm: &TracksViewModel, part: &UVoicePart, rect: Rect) {
    if part.notes.is_empty() {
        return;
    }
    let mut max_tone = part.notes.iter().map(|n| n.tone).max().unwrap();
    let mut min_tone = part.notes.iter().map(|n| n.tone).min().unwrap();
    if max_tone - min_tone < 52 {
        let additional = (52 - (max_tone - min_tone)) / 2;
        min_tone -= additional;
        max_tone += additional;
    }
    let scale_y = vm.track_height / (max_tone - min_tone) as f64;
    let pen = 3.0 * scale_y;
    let color = argb(CONTENT_ALPHA, 255, 255, 255);
    for note in &part.notes {
        let x0 = (note.position as f64 * vm.tick_width) as i64 as f32;
        let x1 = ((note.position + note.duration) as f64 * vm.tick_width) as i64 as f32;
        let center = (max_tone - note.tone) as f64 * scale_y;
        let top = (center - pen / 2.0) as f32;
        layer.rect(Rect::new(rect.x + x0, rect.y + top, x1 - x0, pen as f32), color);
    }
}

/// `PartControl.DrawWaveform`: one column per pixel from the part's start, one lane per
/// channel, 2 px from the edges and from each other.
fn wave_part_waveform(layer: &mut Layer, input: &SceneInput, part: &UWavePart, rect: Rect) {
    let Some(peaks) = &part.peaks else {
        return;
    };
    let project: &UProject = input.doc.project();
    let vm = input.vm;
    let pixels_per_tick = vm.tick_width;
    let left = rect.x as f64 - input.area.parts().x as f64;
    let columns = (part.duration as f64 * pixels_per_tick).ceil() as i64;
    let visible_start = ((-left).floor() as i64).clamp(0, columns);
    let visible_end = ((input.area.width as f64 - left).ceil() as i64 + 1).clamp(visible_start, columns);
    if visible_end <= visible_start {
        return;
    }
    let time_axis = &project.time_axis;
    let file_start_ms = time_axis.tick_pos_to_ms_pos(part.position as f64) - part.skip_ms(time_axis);
    let channels = peaks.channels;
    let gap = 2.0;
    let lane_height = ((rect.h as f64 - gap * (channels as f64 + 1.0)) / channels as f64).floor();
    if lane_height < 1.0 {
        return;
    }
    let frame = |ms: f64| ((ms - file_start_ms) * peaks.sample_rate as f64 / 1000.0).floor() as i64;
    let count = (visible_end - visible_start) as usize;
    let edges: Vec<f64> = (0..=count)
        .map(|i| time_axis.tick_pos_to_ms_pos(part.position as f64 + (visible_start as usize + i) as f64 / pixels_per_tick))
        .collect();
    let color = argb(CONTENT_ALPHA, 255, 255, 255);
    for lane in 0..channels {
        let y = gap + lane as f64 * (lane_height + gap);
        let mut columns_px: Vec<Option<(f64, f64)>> = Vec::with_capacity(count);
        for i in 0..count {
            let f0 = frame(edges[i]);
            let f1 = frame(edges[i + 1]).min(peaks.frames as i64);
            let range = if f0 < 0 || f0 >= peaks.frames as i64 {
                None
            } else if f1 > f0 {
                Some(peaks.min_max(lane, f0 as usize, f1 as usize))
            } else {
                // Zoomed in past one sample per column: hold the last sample.
                let f = (f0 - 1).max(0) as usize;
                Some(peaks.min_max(lane, f, f + 1))
            };
            columns_px.push(range.map(|(min, max)| {
                let top = (y + (0.5 - max as f64 * 0.5) * lane_height)
                    .round_ties_even()
                    .clamp(y, y + lane_height - 1.0);
                let bottom = (y + (0.5 - min as f64 * 0.5) * lane_height)
                    .round_ties_even()
                    .clamp(top + 1.0, y + lane_height);
                (top, bottom)
            }));
        }
        let mut k = 0;
        while k < count {
            if columns_px[k].is_none() {
                k += 1;
                continue;
            }
            let run_start = k;
            while k < count && columns_px[k].is_some() {
                k += 1;
            }
            let mut points = Vec::with_capacity((k - run_start) * 4);
            let column_x = |i: usize| rect.x + (visible_start as usize + i) as f32;
            for i in run_start..k {
                let (top, _) = columns_px[i].unwrap();
                points.push((column_x(i), rect.y + top as f32));
                points.push((column_x(i) + 1.0, rect.y + top as f32));
            }
            for i in (run_start..k).rev() {
                let (_, bottom) = columns_px[i].unwrap();
                points.push((column_x(i) + 1.0, rect.y + bottom as f32));
                points.push((column_x(i), rect.y + bottom as f32));
            }
            layer.ops.push(DrawOp::Polygon { points, color });
        }
    }
}

fn wave_part_fades(layer: &mut Layer, input: &SceneInput, part: &UWavePart, rect: Rect, selected: bool) {
    let theme = input.theme;
    let tick_width = input.vm.tick_width as f32;
    let fade_in = part.fadein as f32 * tick_width;
    let fade_out = rect.w - part.fadeout as f32 * tick_width;
    let pen = if selected { theme.accent2 } else { theme.accent1 };
    // A 6 px ellipse with a 1 px pen on its outline.
    let handle = |layer: &mut Layer, x: f32| {
        layer.bordered(Rect::new(rect.x + x - 0.5, rect.y - 0.5, 7.0, 7.0), white(), 3.5, 1.0, pen);
    };
    handle(layer, fade_in);
    handle(layer, fade_out - 6.0);
    if part.fadein > 0 {
        line(layer, (rect.x + 2.0, rect.y + rect.h - 2.0), (rect.x + fade_in + 1.0, rect.y + 2.0), white());
    }
    if part.fadeout > 0 {
        line(layer, (rect.x + rect.w - 1.0, rect.y + rect.h - 2.0), (rect.x + fade_out, rect.y + 2.0), white());
    }
}

fn line(layer: &mut Layer, from: (f32, f32), to: (f32, f32), color: Rgba) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = (dx * dx + dy * dy).sqrt();
    if length == 0.0 {
        return;
    }
    let (nx, ny) = (-dy / length * 0.5, dx / length * 0.5);
    layer.ops.push(DrawOp::Polygon {
        points: vec![
            (from.0 + nx, from.1 + ny),
            (to.0 + nx, to.1 + ny),
            (to.0 - nx, to.1 - ny),
            (from.0 - nx, from.1 - ny),
        ],
        color,
    });
}

/// `BoxShadow="inset 0 0 5 1 #3F000000"`, sampled from the original per pixel row.
const INSET_SHADOW_ALPHA: [f32; 5] = [0.149, 0.098, 0.055, 0.0235, 0.008];

fn inset_shadow(layer: &mut Layer, width: f32, height: f32) {
    inset_shadow_in(layer, Rect::new(0.0, 0.0, width, height));
}

pub fn inset_shadow_in(layer: &mut Layer, area: Rect) {
    let (x, y, width, height) = (area.x, area.y, area.w, area.h);
    for (d, alpha) in INSET_SHADOW_ALPHA.iter().enumerate() {
        let d = d as f32;
        let color = Rgba { r: 0.0, g: 0.0, b: 0.0, a: *alpha };
        layer.rect(Rect::new(x, y + d, width, 1.0), color);
        layer.rect(Rect::new(x, y + height - 1.0 - d, width, 1.0), color);
        layer.rect(Rect::new(x + d, y + d + 1.0, 1.0, height - 2.0 * d - 2.0), color);
        layer.rect(Rect::new(x + width - 1.0 - d, y + d + 1.0, 1.0, height - 2.0 * d - 2.0), color);
    }
}

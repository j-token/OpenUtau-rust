//! The Fluent controls of the dialogs as Styles.axaml restyles them: 20 px buttons, combo
//! boxes and text boxes with square corners, toggle switches, check boxes, `Slider.fader`
//! and the drawer `ListBox`. Sizes and colors were measured on the original.
//!
//! Text is placed at whole pixels, rounded half to even as Avalonia's layout rounding does,
//! because gpui would floor a centred half pixel instead.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    canvas, div, point, prelude::*, px, App, Bounds, ClickEvent, Div, MouseButton, PathBuilder, Pixels, Rgba,
    SharedString, Stateful, Window,
};

use crate::i18n::Strings;
use crate::theme::{with_opacity, Theme};

pub const CONTROL_HEIGHT: f32 = 20.0;
pub const FONT_SIZE: f32 = 12.0;
/// The bottom padding of buttons and combo boxes.
const CONTENT_PADDING_BOTTOM: f32 = 2.0;
const TOGGLE_TRACK: (f32, f32) = (40.0, 20.0);
const TOGGLE_KNOB: f32 = 10.0;
pub const TOGGLE_HEIGHT: f32 = 32.0;
/// Between the switch track and its On/Off content.
const TOGGLE_CONTENT_GAP: f32 = 12.0;
const CHECK_BOX_SIZE: f32 = 20.0;
const THUMB_SIZE: (f32, f32) = (16.0, 6.0);
const TRACK_THICKNESS: f32 = 2.0;
/// Fluent's ComboBox drop down glyph: 12 px wide and 6 tall, 10 px from the right edge.
const CHEVRON_RIGHT: f32 = 10.0;

pub type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// What every dialog needs from the main window to look like it.
#[derive(Clone, Copy)]
pub struct Look {
    pub theme: Theme,
    pub strings: Strings,
    pub family: &'static str,
}

impl Look {
    /// The Fluent base color, black or white by theme, at `opacity`.
    pub fn base(&self, opacity: f32) -> Rgba {
        let base = if self.theme.is_dark_mode { gpui::rgb(0xFFFFFF) } else { gpui::rgb(0x000000) };
        with_opacity(base, opacity)
    }

    /// Fluent `ButtonBackground`: SystemControlBackgroundBaseLowBrush, the base color at 0x33.
    pub fn button_background(&self) -> Rgba {
        self.base(0.2)
    }

    pub fn button_background_pressed(&self) -> Rgba {
        self.base(0.4)
    }

    pub fn border(&self) -> Rgba {
        self.theme.palette.border
    }

    /// ListBoxItem selected: the accent at 0.4 over the list background.
    pub fn list_selected(&self) -> Rgba {
        with_opacity(self.theme.system_accent, 0.4)
    }

    pub fn list_background(&self) -> Rgba {
        self.theme.palette.background_pointer_over
    }

    pub fn get(&self, key: &'static str) -> &'static str {
        self.strings.get(key)
    }
}

/// Avalonia's line box of a TextBlock: Segoe UI's ascent and descent, or the taller line of
/// the fallback font when the text has Hangul or CJK characters.
pub fn text_line_height(text: &str, size: f32) -> f32 {
    if needs_fallback_font(text) {
        (size * 1.4).round()
    } else {
        crate::theme::line_height(size).round()
    }
}

/// Where Avalonia puts content of `content` height centred in `container`.
pub fn centered(container: f32, content: f32) -> f32 {
    ((container - content) / 2.0).round_ties_even()
}

pub fn text_width(window: &Window, text: &str, size: f32, family: &str) -> f32 {
    crate::views::menus::measure_text(window, text, size, family)
}

fn needs_fallback_font(text: &str) -> bool {
    text.chars().any(|c| c as u32 >= 0x1100)
}

/// Segoe UI glyphs sit one pixel lower in Avalonia than gpui draws them in the same line
/// box, measured on drawer items, page labels and buttons. Lines that use the fallback
/// font already match.
fn baseline_shift(text: &str) -> f32 {
    if needs_fallback_font(text) {
        0.0
    } else {
        1.0
    }
}

/// A single line `TextBlock` with the height Avalonia gives it.
pub fn label(text: impl Into<SharedString>, size: f32, color: Rgba) -> Div {
    let text: SharedString = text.into();
    let height = text_line_height(&text, size);
    div()
        .flex_none()
        .h(px(height))
        .pt(px(baseline_shift(&text)))
        .line_height(px(height))
        .text_size(px(size))
        .text_color(color)
        .whitespace_nowrap()
        .child(text)
}

/// A label vertically centred in a row of `row_height`.
pub fn row_label(text: impl Into<SharedString>, size: f32, color: Rgba, row_height: f32) -> Div {
    let text: SharedString = text.into();
    let top = centered(row_height, text_line_height(&text, size));
    label(text, size, color).mt(px(top))
}

/// A line of a `TextBlock` with `LineHeight` set: the larger half of the extra space goes
/// above the text, unlike the centring of a shorter element in a taller one.
pub fn line_height_label(text: impl Into<SharedString>, size: f32, color: Rgba, line_height: f32) -> Div {
    let text: SharedString = text.into();
    let top = ((line_height - text_line_height(&text, size)) / 2.0).ceil();
    label(text, size, color).mt(px(top))
}

/// The restyled `Button`: 20 px tall, padding 4,0,4,2, no border and no corner radius.
pub fn button(id: impl Into<SharedString>, text: &str, enabled: bool, look: &Look, on_click: ClickHandler) -> Stateful<Div> {
    let theme = look.theme;
    let pressed = look.button_background_pressed();
    let hover = theme.button_background_pointer_over;
    let (background, foreground) = if enabled {
        (look.button_background(), theme.foreground)
    } else {
        (theme.palette.background_disabled, theme.foreground_disabled)
    };
    let id: SharedString = id.into();
    let content_height = CONTROL_HEIGHT - CONTENT_PADDING_BOTTOM;
    let mut button = div()
        .id(id)
        .flex_none()
        .h(px(CONTROL_HEIGHT))
        .px(px(4.0))
        .flex()
        .justify_center()
        .items_start()
        .bg(background)
        .child(row_label(text.to_string(), FONT_SIZE, foreground, content_height));
    if enabled {
        button = button
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            .on_click(on_click);
    }
    button
}

/// A stroked polyline in a canvas, in the canvas' coordinates.
pub fn stroke(points: Vec<(f32, f32)>, width: f32, color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let mut builder = PathBuilder::stroke(px(width));
            for (index, (x, y)) in points.iter().enumerate() {
                let point = bounds.origin + point(px(*x), px(*y));
                if index == 0 {
                    builder.move_to(point);
                } else {
                    builder.line_to(point);
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full()
}

/// A canvas that reports its bounds, for drop downs and sliders that need the control's place.
pub type BoundsCell = Rc<Cell<Option<Bounds<Pixels>>>>;

pub fn bounds_probe(cell: BoundsCell) -> impl IntoElement {
    canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| {}).absolute().size_full()
}

fn border_overlay(color: Rgba) -> Div {
    div().absolute().inset_0().border_1().border_color(color)
}

/// The closed `ComboBox`: the selected item with padding 4,0,0,2 and the drop down glyph.
pub fn combo_box(
    id: impl Into<SharedString>,
    text: &str,
    enabled: bool,
    look: &Look,
    probe: BoundsCell,
    on_click: ClickHandler,
) -> Stateful<Div> {
    let theme = look.theme;
    let (background, foreground, border) = if enabled {
        (theme.background, theme.foreground, look.border())
    } else {
        (theme.palette.background_disabled, theme.foreground_disabled, theme.palette.background_disabled)
    };
    let id: SharedString = id.into();
    let chevron = div()
        .absolute()
        .top(px(6.0))
        .right(px(CHEVRON_RIGHT - 1.0))
        .w(px(14.0))
        .h(px(8.0))
        .child(stroke(vec![(1.0, 1.0), (7.0, 7.0), (13.0, 1.0)], 1.0, foreground));
    let content_height = CONTROL_HEIGHT - CONTENT_PADDING_BOTTOM;
    let mut combo = div()
        .id(id)
        .relative()
        .flex_none()
        .h(px(CONTROL_HEIGHT))
        .bg(background)
        .pl(px(4.0))
        .overflow_hidden()
        .child(row_label(text.to_string(), FONT_SIZE, foreground, content_height))
        .child(chevron)
        .child(border_overlay(border))
        .child(bounds_probe(probe));
    if enabled {
        combo = combo.on_click(on_click);
    }
    combo
}

/// The open drop down of a combo box, `width` wide, with 20 px items.
pub fn combo_drop_down(
    items: &[SharedString],
    selected: Option<usize>,
    width: f32,
    look: &Look,
    on_select: Rc<dyn Fn(usize, &mut Window, &mut App)>,
) -> Div {
    let theme = look.theme;
    let hover = theme.button_background_pointer_over;
    let selected_background = with_opacity(theme.system_accent, 0.6);
    let mut list = div()
        .w(px(width))
        .bg(theme.palette.background_pointer_over)
        .border_1()
        .border_color(look.border())
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    for (index, item) in items.iter().enumerate() {
        let on_select = on_select.clone();
        let mut row = div()
            .id(("combo-item", index))
            .h(px(CONTROL_HEIGHT))
            .flex_none()
            .pl(px(4.0))
            .child(row_label(item.clone(), FONT_SIZE, theme.foreground, CONTROL_HEIGHT))
            .hover(move |style| style.bg(hover))
            .on_click(move |_, window, cx| on_select(index, window, cx));
        if selected == Some(index) {
            row = row.bg(selected_background);
        }
        list = list.child(row);
    }
    list
}

/// The Fluent `ToggleSwitch`, 32 px tall, with its On/Off content to the right of the track.
pub fn toggle_switch(id: impl Into<SharedString>, on: bool, enabled: bool, look: &Look, on_click: ClickHandler) -> Stateful<Div> {
    let theme = look.theme;
    let content = if on { look.get("button.on") } else { look.get("button.off") };
    let (track_width, track_height) = TOGGLE_TRACK;
    let knob_left = if on { track_width - 5.0 - TOGGLE_KNOB } else { 5.0 };
    let knob_color = match (on, enabled) {
        (true, _) => crate::theme::white(),
        (false, true) => theme.palette.border_pointer_over,
        (false, false) => theme.foreground_disabled,
    };
    let knob = div()
        .absolute()
        .left(px(knob_left))
        .top(px((track_height - TOGGLE_KNOB) / 2.0))
        .size(px(TOGGLE_KNOB))
        .rounded_full()
        .bg(knob_color);
    let mut track = div()
        .relative()
        .flex_none()
        .mt(px(centered(TOGGLE_HEIGHT, track_height)))
        .w(px(track_width))
        .h(px(track_height))
        .rounded(px(track_height / 2.0));
    track = if on {
        track.bg(theme.accent1).child(knob)
    } else {
        track
            .child(div().absolute().inset_0().rounded(px(track_height / 2.0)).border_1().border_color(look.border()))
            .child(knob)
    };
    let foreground = if enabled { theme.foreground } else { theme.foreground_disabled };
    let id: SharedString = id.into();
    let mut switch = div()
        .id(id)
        .flex_none()
        .h(px(TOGGLE_HEIGHT))
        .flex()
        .items_start()
        .child(track)
        .child(div().flex_none().w(px(TOGGLE_CONTENT_GAP)))
        .child(row_label(content, FONT_SIZE, foreground, TOGGLE_HEIGHT));
    if enabled {
        switch = switch.cursor_pointer().on_click(on_click);
    }
    switch
}

/// The Fluent `CheckBox` box: 20x20 with the check glyph when checked.
pub fn check_box(id: impl Into<SharedString>, checked: bool, look: &Look, on_click: ClickHandler) -> Stateful<Div> {
    let theme = look.theme;
    let id: SharedString = id.into();
    let mut box_ = div().relative().size(px(CHECK_BOX_SIZE));
    box_ = if checked {
        let check = div().absolute().inset_0().child(stroke(vec![(5.0, 10.0), (8.5, 13.5), (15.0, 6.5)], 1.2, crate::theme::white()));
        box_.bg(theme.accent1).child(check)
    } else {
        box_.bg(theme.background).child(border_overlay(look.border()))
    };
    div().id(id).flex_none().size(px(CHECK_BOX_SIZE)).child(box_).on_click(on_click)
}

/// The collapsed Fluent scroll bar: a 2 px thumb 2 px from the right edge between the 16 px
/// line buttons.
const SCROLL_THUMB: (f32, f32, f32) = (2.0, 2.0, 16.0);

/// The thumb of a `ScrollViewer`'s collapsed scroll bar, over the scrolled area. It is painted
/// from the scroll extent of this frame's layout, which is not known while the view is built.
pub fn scroll_indicator(scroll: gpui::ScrollHandle) -> gpui::AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let max_offset = f32::from(scroll.max_offset().height);
            let viewport = f32::from(scroll.bounds().size.height);
            if max_offset <= 0.0 || viewport <= 0.0 {
                return;
            }
            let (width, right, line_button) = SCROLL_THUMB;
            let track = viewport - 2.0 * line_button;
            let thumb = (track * viewport / (viewport + max_offset)).round();
            let offset = -f32::from(scroll.offset().y);
            let top = line_button + ((track - thumb) * offset / max_offset).round();
            let thumb_bounds = Bounds {
                origin: bounds.origin + point(bounds.size.width - px(right + width), px(top)),
                size: gpui::size(px(width), px(thumb)),
            };
            window.paint_quad(gpui::fill(thumb_bounds, gpui::rgb(0x7A7A7A)));
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// `Slider.fader`: a 2 px track, the accent up to the value and a 16x6 thumb.
pub fn slider(value: f64, min: f64, max: f64, look: &Look, probe: BoundsCell) -> impl IntoElement {
    let theme = look.theme;
    let accent = theme.accent1;
    let rest = look.base(0.4);
    let fraction = if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
    canvas(
        move |bounds, _, _| probe.set(Some(bounds)),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let origin = bounds.origin;
            let thumb_x = ((width - THUMB_SIZE.0) as f64 * fraction).round() as f32;
            let track_y = ((height - TRACK_THICKNESS) / 2.0).floor();
            let thumb_y = ((height - THUMB_SIZE.1) / 2.0).floor();
            let quad = |x: f32, y: f32, w: f32, h: f32, color: Rgba, radius: f32| {
                gpui::quad(
                    Bounds { origin: origin + point(px(x), px(y)), size: gpui::size(px(w), px(h)) },
                    px(radius),
                    color,
                    px(0.0),
                    color,
                    gpui::BorderStyle::Solid,
                )
            };
            window.paint_quad(quad(0.0, track_y, width, TRACK_THICKNESS, rest, 0.0));
            window.paint_quad(quad(0.0, track_y, thumb_x + THUMB_SIZE.0 / 2.0, TRACK_THICKNESS, accent, 0.0));
            window.paint_quad(quad(thumb_x, thumb_y, THUMB_SIZE.0, THUMB_SIZE.1, accent, 2.0));
        },
    )
    .w_full()
    .h(px(CONTROL_HEIGHT))
}

/// The slider value under the pointer, snapped to whole `tick` steps as `IsSnapToTickEnabled` does.
pub fn slider_value_at(probe: &BoundsCell, x: Pixels, min: f64, max: f64, tick: f64) -> Option<f64> {
    let bounds = probe.get()?;
    let width = f32::from(bounds.size.width) - THUMB_SIZE.0;
    if width <= 0.0 {
        return None;
    }
    let fraction = ((f32::from(x - bounds.origin.x) - THUMB_SIZE.0 / 2.0) / width).clamp(0.0, 1.0) as f64;
    let value = min + fraction * (max - min);
    let snapped = min + ((value - min) / tick).round() * tick;
    Some(snapped.clamp(min, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centring_rounds_half_pixels_to_even() {
        assert_eq!(centered(32.0, 17.0), 8.0);
        assert_eq!(centered(28.0, 17.0), 6.0);
        assert_eq!(centered(48.0, 17.0), 16.0);
        assert_eq!(centered(18.0, 17.0), 0.0);
    }

    #[test]
    fn hangul_text_gets_the_fallback_line_height() {
        assert_eq!(text_line_height("언어", 12.0), 17.0);
        assert_eq!(text_line_height("UTAU", 12.0), 16.0);
        assert_eq!(text_line_height("참고: 설정", 11.0), 15.0);
    }
}

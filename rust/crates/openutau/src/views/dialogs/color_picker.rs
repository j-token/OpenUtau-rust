//! The flyout of Avalonia's `ColorPicker` with `ColorSpectrumShape="Ring"`: a Spectrum tab, a
//! Palette tab of the Fluent colors and a Components tab of RGB or HSV values, above the color
//! preview. Every place and size below was measured on the original's flyout.

use std::cell::OnceCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, size, AnyElement, App, Bounds, BoxShadow, Div, MouseButton,
    MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels, RenderImage, Rgba, SharedString,
};

use super::widgets::{label, text_line_height, Look, FONT_SIZE};
use crate::custom_theme::rgba_of;
use crate::theme::with_opacity;

/// The flyout's window, its 1 px border included.
pub const SIZE: (f32, f32) = (352.0, 402.0);
const BORDER_OPACITY: f32 = 0x91 as f32 / 255.0;
const HEADER_HEIGHT: f32 = 48.0;
const TAB_WIDTH: f32 = 350.0 / 3.0;
const TAB_UNDERLINE: (f32, f32, f32) = (6.0, 44.0, 2.0);
const HEADER_CORNER: f32 = 3.0;

const VALUE_SLIDER: (f32, f32) = (13.0, 63.0);
const ALPHA_SLIDER: (f32, f32) = (319.0, 63.0);
const VERTICAL_SLIDER: (f32, f32) = (20.0, 264.0);
const THUMB: f32 = 20.0;
const THUMB_RING: f32 = 3.0;
const SPECTRUM_CENTRE: (f32, f32) = (175.5, 194.5);
const SPECTRUM_RADIUS: f32 = 131.0;
const SPECTRUM_THUMB: f32 = 16.0;
const SPECTRUM_THUMB_STROKE: f32 = 2.0;

const PREVIEW: (f32, f32, f32, f32) = (13.0, 344.0, 326.0, 40.0);
const PREVIEW_ACCENT_WIDTH: f32 = 40.0;
const PREVIEW_RAISE: f32 = 5.0;

const PALETTE_ORIGIN: (f32, f32) = (13.0, 67.5);
const PALETTE_ITEM: (f32, f32) = (326.0 / 6.0, 33.0);
const PALETTE_SWATCH_INSET: f32 = 4.0;
const PALETTE_SWATCH_HEIGHT: f32 = 16.0;

const MODE_TOGGLE: (f32, f32, f32, f32) = (13.5, 63.5, 156.0, 31.0);
const HEX_BOX: (f32, f32, f32, f32) = (182.0, 63.0, 157.0, 32.0);
const PREFIX_WIDTH: f32 = 30.0;
/// Where the text starts and how far it sits off the centre in each kind of box, as measured.
const HEX_TEXT: TextPlace = TextPlace { left: 36.0, text_raise: 0.0, prefix_raise: 0.0 };
const COMPONENT_TEXT: TextPlace = TextPlace { left: 41.0, text_raise: 2.0, prefix_raise: 1.0 };
/// The color model toggle's labels use the ToggleButton's 14 px text.
const TOGGLE_FONT_SIZE: f32 = 14.0;
const TOGGLE_TEXT_RAISE: f32 = 2.0;
/// Measured: the unselected half under the pointer is the base color at 0x19.
const TOGGLE_POINTER_OVER_OPACITY: f32 = 0x19 as f32 / 255.0;
const BOX_CORNER: f32 = 4.0;
/// Fluent's `TextControlBackground`, `SystemAltMediumLowColor`.
const TEXT_BOX_FILL_OPACITY: f32 = 0.4;
/// Fluent's `TextControlBackgroundPointerOver`, `SystemAltMediumColor`.
const TEXT_BOX_POINTER_OVER_FILL_OPACITY: f32 = 0.6;
const COMPONENT_TOP: f32 = 127.5;
const COMPONENT_PITCH: f32 = 49.0;
const COMPONENT_BOX: (f32, f32) = (13.0, 110.0);
const COMPONENT_HEIGHT: f32 = 32.0;
const COMPONENT_SLIDER: (f32, f32) = (135.0, 204.0);
const COMPONENT_SLIDER_TOP: f32 = 5.5;

/// Avalonia's checkered background: `#19808080` on every other 4 px cell.
pub const CHECKER_CELL: f32 = 4.0;
pub fn checker_color() -> Rgba {
    Rgba { r: 128.0 / 255.0, g: 128.0 / 255.0, b: 128.0 / 255.0, a: 0x19 as f32 / 255.0 }
}

/// `FluentColorPalette`, row by row.
const PALETTE: [[u32; 6]; 8] = [
    [0xFF4343, 0xE74856, 0x0078D7, 0x0099BC, 0x7A7574, 0x767676],
    [0xD13438, 0xE81123, 0x0063B1, 0x2D7D9A, 0x5D5A50, 0x4C4A48],
    [0xEF6950, 0xEA005E, 0x8E8CD8, 0x00B7C3, 0x68768A, 0x69797E],
    [0xDA3B01, 0xC30052, 0x6B69D6, 0x038387, 0x515C6B, 0x4A5459],
    [0xCA5010, 0xE3008C, 0x8764B8, 0x00B294, 0x567C73, 0x647C64],
    [0xF7630C, 0xBF0077, 0x744DA9, 0x018574, 0x486860, 0x525E54],
    [0xFF8C00, 0xC239B3, 0xB146C2, 0x00CC6A, 0x498205, 0x847545],
    [0xFFB900, 0x9A0089, 0x881798, 0x10893E, 0x107C10, 0x7E735F],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Spectrum,
    Palette,
    Components,
}

/// The value a press or drag sets, from where it is in the flyout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drag {
    Spectrum,
    ValueSlider,
    AlphaSlider,
    Component(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Hex,
    Component(usize),
}

/// The parts that change under the pointer. The palette's swatches and the tabs don't: the
/// original's swatch outline binds a converter that never applies, and its tab backgrounds
/// stay transparent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hover {
    Selector(Drag),
    ColorModel(bool),
    Field(Field),
}

/// What the flyout reports to its owner, which applies it with [`ColorPicker::handle`].
#[derive(Clone, Debug, PartialEq)]
pub enum PickerEvent {
    SelectTab(Tab),
    SetHsvMode(bool),
    Press(Drag, f32, f32),
    Move(f32, f32),
    Release,
    Palette(u32),
    Focus(Field),
    Key(String),
    Hover(Hover, bool),
}

/// Hue in degrees, the rest from 0 to 1. Kept apart from the color so hue and saturation
/// stay put while the value or saturation is 0, as `HsvColor` does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsva {
    pub h: f32,
    pub s: f32,
    pub v: f32,
    pub a: f32,
}

impl Hsva {
    pub fn from_argb(argb: u32) -> Hsva {
        let channel = |shift: u32| ((argb >> shift) & 0xFF) as f32 / 255.0;
        let (r, g, b, a) = (channel(16), channel(8), channel(0), channel(24));
        let max = r.max(g).max(b);
        let delta = max - r.min(g).min(b);
        let h = if delta == 0.0 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / delta).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / delta + 2.0)
        } else {
            60.0 * ((r - g) / delta + 4.0)
        };
        let s = if max == 0.0 { 0.0 } else { delta / max };
        Hsva { h, s, v: max, a }
    }

    pub fn to_argb(self) -> u32 {
        let (r, g, b) = hsv_to_rgb(self.h, self.s, self.v);
        let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
        (byte(self.a) << 24) | (byte(r) << 16) | (byte(g) << 8) | byte(b)
    }

    /// `AccentColorConverter`: the value moved by a tenth for each step.
    fn accent(self, step: i32) -> Hsva {
        Hsva { v: (self.v + step as f32 * 0.1).clamp(0.0, 1.0), ..self }
    }
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let c = v * s;
    let h = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    (r + m, g + m, b + m)
}

fn rgba(hsva: Hsva) -> Rgba {
    rgba_of(hsva.to_argb())
}

#[derive(Clone)]
pub struct ColorPicker {
    pub index: usize,
    pub color: Hsva,
    tab: Tab,
    hsv_mode: bool,
    drag: Option<Drag>,
    editing: Option<(Field, String)>,
    hovered: Option<Hover>,
}

impl ColorPicker {
    pub fn new(index: usize, argb: u32) -> ColorPicker {
        ColorPicker { index, color: Hsva::from_argb(argb), tab: Tab::Spectrum, hsv_mode: false, drag: None, editing: None, hovered: None }
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Applies `event`; true when the color changed.
    pub fn handle(&mut self, event: PickerEvent) -> bool {
        let before = self.color;
        match event {
            PickerEvent::SelectTab(tab) => {
                self.commit_edit();
                self.tab = tab;
            }
            PickerEvent::SetHsvMode(hsv_mode) => {
                self.commit_edit();
                self.hsv_mode = hsv_mode;
            }
            PickerEvent::Press(drag, x, y) => {
                self.commit_edit();
                self.drag = Some(drag);
                self.drag_to(drag, x, y);
            }
            PickerEvent::Move(x, y) => {
                if let Some(drag) = self.drag {
                    self.drag_to(drag, x, y);
                }
            }
            PickerEvent::Release => self.drag = None,
            PickerEvent::Palette(rgb) => {
                self.commit_edit();
                self.color = Hsva::from_argb(0xFF00_0000 | rgb);
            }
            PickerEvent::Focus(field) => {
                self.commit_edit();
                self.editing = Some((field, self.field_text(field)));
            }
            PickerEvent::Key(key) => self.type_key(&key),
            PickerEvent::Hover(part, true) => self.hovered = Some(part),
            PickerEvent::Hover(part, false) => {
                if self.hovered == Some(part) {
                    self.hovered = None;
                }
            }
        }
        self.color != before
    }

    fn drag_to(&mut self, drag: Drag, x: f32, y: f32) {
        let fraction = |start: f32, length: f32, at: f32| ((at - start) / length).clamp(0.0, 1.0);
        let vertical = |top: f32| 1.0 - fraction(top + THUMB / 2.0, VERTICAL_SLIDER.1 - THUMB, y);
        match drag {
            Drag::Spectrum => {
                let (dx, dy) = (x - SPECTRUM_CENTRE.0, y - SPECTRUM_CENTRE.1);
                self.color.h = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                self.color.s = ((dx * dx + dy * dy).sqrt() / SPECTRUM_RADIUS).min(1.0);
            }
            Drag::ValueSlider => self.color.v = vertical(VALUE_SLIDER.1),
            Drag::AlphaSlider => self.color.a = vertical(ALPHA_SLIDER.1),
            Drag::Component(component) => {
                let value = fraction(COMPONENT_SLIDER.0 + THUMB / 2.0, COMPONENT_SLIDER.1 - THUMB, x);
                self.set_component(component, value);
            }
        }
    }

    /// Sets component `index` of the current model from 0 to 1.
    fn set_component(&mut self, index: usize, value: f32) {
        if index == 3 {
            self.color.a = value;
            return;
        }
        if self.hsv_mode {
            match index {
                0 => self.color.h = value * 359.0,
                1 => self.color.s = value,
                _ => self.color.v = value,
            }
            return;
        }
        let argb = self.color.to_argb();
        let shift = 16 - 8 * index as u32;
        let byte = (value * 255.0).round() as u32;
        let argb = (argb & !(0xFF << shift)) | (byte << shift);
        self.set_rgb(argb);
    }

    /// An RGB change keeps the hue, and the saturation too, where the new color has none.
    fn set_rgb(&mut self, argb: u32) {
        let mut color = Hsva::from_argb(argb);
        if color.s == 0.0 || color.v == 0.0 {
            color.h = self.color.h;
        }
        if color.v == 0.0 {
            color.s = self.color.s;
        }
        self.color = color;
    }

    fn component(&self, index: usize) -> f32 {
        if index == 3 {
            return self.color.a;
        }
        if self.hsv_mode {
            return [self.color.h / 359.0, self.color.s, self.color.v][index];
        }
        let argb = self.color.to_argb();
        ((argb >> (16 - 8 * index as u32)) & 0xFF) as f32 / 255.0
    }

    fn component_maximum(&self, index: usize) -> f32 {
        match (self.hsv_mode, index) {
            (false, _) => 255.0,
            (true, 0) => 359.0,
            (true, _) => 100.0,
        }
    }

    fn field_text(&self, field: Field) -> String {
        match field {
            Field::Hex => {
                let argb = self.color.to_argb();
                format!("{:06X}{:02X}", argb & 0xFF_FFFF, argb >> 24)
            }
            Field::Component(index) => format!("{}", (self.component(index) * self.component_maximum(index)).round()),
        }
    }

    fn type_key(&mut self, key: &str) {
        let Some((field, text)) = &mut self.editing else {
            return;
        };
        match key {
            "backspace" => {
                text.pop();
            }
            "enter" => self.commit_edit(),
            "escape" => self.editing = None,
            _ => {
                let accepted = match field {
                    Field::Hex => key.len() == 1 && key.chars().all(|c| c.is_ascii_hexdigit()) && text.len() < 8,
                    Field::Component(_) => key.len() == 1 && key.chars().all(|c| c.is_ascii_digit()) && text.len() < 3,
                };
                if accepted {
                    text.push_str(&key.to_uppercase());
                }
            }
        }
    }

    /// The typed text applies when the box loses focus or Enter is pressed; text that is not
    /// a color or number is dropped.
    pub fn commit_edit(&mut self) {
        let Some((field, text)) = self.editing.take() else {
            return;
        };
        match field {
            Field::Hex => {
                let rgba = match text.len() {
                    6 => u32::from_str_radix(&text, 16).ok().map(|rgb| (rgb << 8) | 0xFF),
                    8 => u32::from_str_radix(&text, 16).ok(),
                    _ => None,
                };
                if let Some(rgba) = rgba {
                    self.set_rgb((rgba >> 8) | ((rgba & 0xFF) << 24));
                }
            }
            Field::Component(index) => {
                if let Ok(number) = text.parse::<f32>() {
                    let maximum = self.component_maximum(index);
                    self.set_component(index, number.clamp(0.0, maximum) / maximum);
                }
            }
        }
    }

    pub fn content(&self, look: Look, emit: Rc<dyn Fn(PickerEvent, &mut App)>) -> AnyElement {
        let body = match self.tab {
            Tab::Spectrum => self.spectrum_tab(look, &emit),
            Tab::Palette => palette_tab(&emit),
            Tab::Components => self.components_tab(look, &emit),
        };
        let base = if look.theme.is_dark_mode { gpui::rgb(0xFFFFFF) } else { gpui::rgb(0x000000) };
        let move_emit = emit.clone();
        let release_emit = emit.clone();
        // The border is a layer of its own so the places inside count from the window's corner.
        let border = div().absolute().inset_0().border_1().border_color(with_opacity(base, BORDER_OPACITY));
        div()
            .relative()
            .size_full()
            .bg(body_background(look))
            .child(self.header(look, &emit))
            .child(body)
            .child(self.preview(look))
            .child(border)
            .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    move_emit(PickerEvent::Move(f32::from(event.position.x), f32::from(event.position.y)), cx);
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| release_emit(PickerEvent::Release, cx))
            .into_any_element()
    }

    fn header(&self, look: Look, emit: &Rc<dyn Fn(PickerEvent, &mut App)>) -> AnyElement {
        let theme = look.theme;
        let (inset, top, thickness) = TAB_UNDERLINE;
        let mut header = div()
            .absolute()
            .left(px(1.0))
            .top(px(1.0))
            .w(px(SIZE.0 - 2.0))
            .h(px(HEADER_HEIGHT))
            .rounded_tl(px(HEADER_CORNER))
            .rounded_tr(px(HEADER_CORNER))
            .bg(theme.palette.background_pointer_over);
        for (index, tab) in [Tab::Spectrum, Tab::Palette, Tab::Components].into_iter().enumerate() {
            let emit = emit.clone();
            let mut item = div()
                .id(("color-tab", index))
                .absolute()
                .left(px(index as f32 * TAB_WIDTH))
                .top_0()
                .w(px(TAB_WIDTH))
                .h(px(HEADER_HEIGHT))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| emit(PickerEvent::SelectTab(tab), cx));
            if tab == self.tab {
                item = item.child(div().absolute().left(px(inset)).right(px(inset)).top(px(top)).h(px(thickness)).bg(theme.system_accent));
            }
            header = header.child(item);
        }
        header.into_any_element()
    }

    fn spectrum_tab(&self, look: Look, emit: &Rc<dyn Fn(PickerEvent, &mut App)>) -> AnyElement {
        let color = self.color;
        let hue = Hsva { s: 1.0, v: 1.0, a: 1.0, ..color };
        let opaque = Hsva { a: 1.0, ..color };
        let transparent = Hsva { a: 0.0, ..color };
        let travel = VERTICAL_SLIDER.1 - THUMB;
        let surrounding = body_background(look);
        let value_selector = Selector::of(hsv_to_rgb(color.h, 1.0, color.v), false);
        let alpha_selector = Selector::of(hsv_to_rgb(color.h, color.s, color.v), is_mostly_transparent(color.a));
        let spectrum_selector = Selector::of(hsv_to_rgb(color.h, color.s, 1.0), false);
        let value_thumb = Thumb { offset: (1.0 - color.v) * travel, color: value_selector.color(look), opacity: self.selector_opacity(Drag::ValueSlider, value_selector) };
        let alpha_thumb = Thumb { offset: (1.0 - color.a) * travel, color: alpha_selector.color(look), opacity: self.selector_opacity(Drag::AlphaSlider, alpha_selector) };
        let value_slider = vertical_slider(VALUE_SLIDER, (rgba(hue), gpui::rgb(0x000000)), value_thumb, false, surrounding);
        let alpha_slider = vertical_slider(ALPHA_SLIDER, (rgba(opaque), rgba(transparent)), alpha_thumb, true, surrounding);
        let spectrum = spectrum_disk(color, spectrum_selector.color(look), self.selector_opacity(Drag::Spectrum, spectrum_selector));
        let press = |drag: Drag, emit: &Rc<dyn Fn(PickerEvent, &mut App)>| {
            let emit = emit.clone();
            move |event: &MouseDownEvent, _: &mut gpui::Window, cx: &mut App| {
                cx.stop_propagation();
                emit(PickerEvent::Press(drag, f32::from(event.position.x), f32::from(event.position.y)), cx);
            }
        };
        let selector_control = |control: gpui::Stateful<Div>, drag: Drag| {
            report_hover(control, Hover::Selector(drag), emit).on_mouse_down(MouseButton::Left, press(drag, emit))
        };
        div()
            .absolute()
            .inset_0()
            .child(selector_control(value_slider, Drag::ValueSlider))
            .child(selector_control(spectrum, Drag::Spectrum))
            .child(selector_control(alpha_slider, Drag::AlphaSlider))
            .into_any_element()
    }

    fn selector_opacity(&self, drag: Drag, selector: Selector) -> f32 {
        if self.hovered == Some(Hover::Selector(drag)) {
            selector.hovered_opacity()
        } else {
            1.0
        }
    }

    fn components_tab(&self, look: Look, emit: &Rc<dyn Fn(PickerEvent, &mut App)>) -> AnyElement {
        let mut tab = div().absolute().inset_0().child(self.mode_toggle(look, emit)).child(self.hex_box(look, emit));
        let labels = if self.hsv_mode { ["H", "S", "V", "A"] } else { ["R", "G", "B", "A"] };
        for (index, name) in labels.into_iter().enumerate() {
            let top = COMPONENT_TOP + index as f32 * COMPONENT_PITCH;
            let field = Field::Component(index);
            let text = match &self.editing {
                Some((editing, text)) if *editing == field => text.clone(),
                _ => self.field_text(field),
            };
            let focus_emit = emit.clone();
            let hovered = self.hovered == Some(Hover::Field(field));
            let number_box = text_box(look, (COMPONENT_BOX.0, top, COMPONENT_BOX.1, COMPONENT_HEIGHT), COMPONENT_TEXT, (name, &text), hovered).id(("component-box", index));
            let number_box = report_hover(number_box, Hover::Field(field), emit)
                .on_mouse_down(MouseButton::Left, move |_, _, cx| focus_emit(PickerEvent::Focus(field), cx));
            tab = tab.child(number_box).child(self.component_slider(index, top, look, emit));
        }
        tab.into_any_element()
    }

    fn mode_toggle(&self, look: Look, emit: &Rc<dyn Fn(PickerEvent, &mut App)>) -> AnyElement {
        let (x, y, width, height) = MODE_TOGGLE;
        let half = width / 2.0;
        let palette = &look.theme.palette;
        let body = body_background(look);
        let background = |hsv_mode: bool| {
            let selected = hsv_mode == self.hsv_mode;
            let hovered = self.hovered == Some(Hover::ColorModel(hsv_mode));
            match (selected, hovered) {
                (true, false) => look.theme.system_accent,
                (true, true) => palette.system_accent_light1,
                (false, false) => blend(look.button_background(), body),
                (false, true) => blend(look.base(TOGGLE_POINTER_OVER_OPACITY), body),
            }
        };
        let (left_color, right_color) = (background(false), background(true));
        let frame = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let left_corners = gpui::Corners { top_left: BOX_CORNER, bottom_left: BOX_CORNER, top_right: 0.0, bottom_right: 0.0 };
                let right_corners = gpui::Corners { top_left: 0.0, bottom_left: 0.0, top_right: BOX_CORNER, bottom_right: BOX_CORNER };
                paint_half_pixel_rect(window, (x + half, y, half, height), right_corners, right_color);
                paint_half_pixel_rect(window, (x, y, half, height), left_corners, left_color);
            },
        )
        .absolute()
        .inset_0();
        let mut toggle = div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height)).flex().child(frame);
        for (index, (name, hsv_mode)) in [("RGB", false), ("HSV", true)].into_iter().enumerate() {
            let foreground = match (hsv_mode == self.hsv_mode, self.hovered == Some(Hover::ColorModel(hsv_mode))) {
                (true, _) => crate::theme::white(),
                (false, true) => palette.foreground_pointer_over,
                (false, false) => look.theme.foreground,
            };
            let emit_press = emit.clone();
            let half_toggle = div()
                .id(("color-model", index))
                .w(px(half))
                .h_full()
                .flex()
                .justify_center()
                .child(centred_label(name, TOGGLE_FONT_SIZE, foreground, height - 2.0 * TOGGLE_TEXT_RAISE));
            toggle = toggle.child(
                report_hover(half_toggle, Hover::ColorModel(hsv_mode), emit)
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| emit_press(PickerEvent::SetHsvMode(hsv_mode), cx)),
            );
        }
        toggle.into_any_element()
    }

    fn hex_box(&self, look: Look, emit: &Rc<dyn Fn(PickerEvent, &mut App)>) -> AnyElement {
        let text = match &self.editing {
            Some((Field::Hex, text)) => text.clone(),
            _ => self.field_text(Field::Hex),
        };
        let hovered = self.hovered == Some(Hover::Field(Field::Hex));
        let hex_box = text_box(look, HEX_BOX, HEX_TEXT, ("#", &text), hovered).id("hex-box");
        let focus_emit = emit.clone();
        report_hover(hex_box, Hover::Field(Field::Hex), emit)
            .on_mouse_down(MouseButton::Left, move |_, _, cx| focus_emit(PickerEvent::Focus(Field::Hex), cx))
            .into_any_element()
    }

    /// `ColorSlider.GetPerceptiveBackgroundColor`: the component alone, at full brightness for
    /// the HSV ones.
    fn perceived_track_color(&self, index: usize) -> (f32, f32, f32) {
        let Hsva { h, s, v, .. } = self.color;
        match (self.hsv_mode, index) {
            (_, 3) => hsv_to_rgb(h, s, v),
            (true, 0) => hsv_to_rgb(h, 1.0, 1.0),
            (true, 1) => hsv_to_rgb(h, s, 1.0),
            (true, _) => hsv_to_rgb(h, 1.0, v),
            (false, _) => {
                let (r, g, b) = hsv_to_rgb(h, s, v);
                [(r, 0.0, 0.0), (0.0, g, 0.0), (0.0, 0.0, b)][index]
            }
        }
    }

    fn component_slider(&self, index: usize, top: f32, look: Look, emit: &Rc<dyn Fn(PickerEvent, &mut App)>) -> AnyElement {
        let surrounding = body_background(look);
        let (x, width) = COMPONENT_SLIDER;
        let track_top = top + COMPONENT_SLIDER_TOP;
        let fill = if self.hsv_mode && index == 0 {
            hue_gradient(width)
        } else {
            let (start, end) = self.component_ends(index);
            div().absolute().inset_0().bg(linear_gradient(90.0, linear_color_stop(start, 0.0), linear_color_stop(end, 1.0)))
        };
        let track = slider_track((0.0, 0.0, width, THUMB), index == 3, fill, surrounding);
        let selector = Selector::of(self.perceived_track_color(index), index == 3 && is_mostly_transparent(self.color.a));
        let drag = Drag::Component(index);
        let thumb = Thumb { offset: self.component(index) * (width - THUMB), color: selector.color(look), opacity: self.selector_opacity(drag, selector) };
        let slider = div()
            .id(("component-slider", index))
            .absolute()
            .left(px(x))
            .top(px(track_top))
            .w(px(width))
            .h(px(THUMB))
            .child(track)
            .child(thumb_ring(thumb.offset, 0.0, &thumb));
        let emit_press = emit.clone();
        report_hover(slider, Hover::Selector(drag), emit)
            .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                emit_press(PickerEvent::Press(drag, f32::from(event.position.x), f32::from(event.position.y)), cx);
            })
            .into_any_element()
    }

    /// The colors at the ends of a component's slider. `IsPerceptive` draws them from
    /// [`Self::perceived_track_color`] rather than the color itself: black to the pure channel
    /// for R, G and B, and full saturation or value for the HSV components they don't set.
    fn component_ends(&self, index: usize) -> (Rgba, Rgba) {
        let color = self.color;
        if index == 3 {
            return (rgba(Hsva { a: 0.0, ..color }), rgba(Hsva { a: 1.0, ..color }));
        }
        let opaque = |(r, g, b): (f32, f32, f32)| Rgba { r, g, b, a: 1.0 };
        if self.hsv_mode {
            let at = |value: f32| match index {
                1 => hsv_to_rgb(color.h, value, 1.0),
                _ => hsv_to_rgb(color.h, 1.0, value),
            };
            return (opaque(at(0.0)), opaque(at(1.0)));
        }
        let channel_only = |level: f32| {
            let mut channels = [0.0; 3];
            channels[index] = level;
            opaque((channels[0], channels[1], channels[2]))
        };
        (channel_only(0.0), channel_only(1.0))
    }

    /// `ColorPreviewer`: the color raised between two darker and two lighter accents.
    fn preview(&self, look: Look) -> AnyElement {
        let (x, y, width, height) = PREVIEW;
        let accent = |step: i32| rgba(self.color.accent(step));
        let side = |left: f32, color: Rgba| div().absolute().left(px(left)).top(px(y)).w(px(PREVIEW_ACCENT_WIDTH)).h(px(height)).child(checker_board(PREVIEW_ACCENT_WIDTH, height)).child(div().absolute().inset_0().bg(color));
        let centre_width = width - 4.0 * PREVIEW_ACCENT_WIDTH;
        let centre = div()
            .absolute()
            .left(px(x + 2.0 * PREVIEW_ACCENT_WIDTH))
            .top(px(y - PREVIEW_RAISE))
            .w(px(centre_width))
            .h(px(height + 2.0 * PREVIEW_RAISE))
            .shadow(vec![BoxShadow {
                color: gpui::hsla(0.0, 0.0, 0.0, 0.75),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(3.5),
                spread_radius: px(2.0),
            }])
            // Avalonia draws the shadow only outside the box; gpui fills the inside too.
            .bg(body_background(look))
            .child(checker_board(centre_width, height + 2.0 * PREVIEW_RAISE))
            .child(div().absolute().inset_0().bg(rgba(self.color)));
        div()
            .absolute()
            .inset_0()
            .child(side(x, accent(-2)))
            .child(side(x + PREVIEW_ACCENT_WIDTH, accent(-1)))
            .child(side(x + width - 2.0 * PREVIEW_ACCENT_WIDTH, accent(1)))
            .child(side(x + width - PREVIEW_ACCENT_WIDTH, accent(2)))
            .child(centre)
            .into_any_element()
    }
}

fn centred_label(text: &str, font_size: f32, color: Rgba, height: f32) -> Div {
    let line = text_line_height(text, font_size);
    label(text.to_string(), font_size, color).mt(px(super::widgets::centered(height, line)))
}

#[derive(Clone, Copy)]
struct TextPlace {
    left: f32,
    text_raise: f32,
    prefix_raise: f32,
}

/// A text box with a prefix cell, as the hex box and the component boxes are drawn. Under the
/// pointer only the box right of the prefix cell changes, its own border included.
fn text_box(look: Look, (x, y, width, height): (f32, f32, f32, f32), place: TextPlace, (prefix, text): (&str, &str), hovered: bool) -> Div {
    let prefix_width = PREFIX_WIDTH;
    let theme = look.theme;
    let alt = if theme.is_dark_mode { gpui::rgb(0x000000) } else { gpui::rgb(0xFFFFFF) };
    // Opaque, so the half covered rows of a box at a half pixel blend with the border under them.
    let fill = blend(with_opacity(alt, TEXT_BOX_FILL_OPACITY), body_background(look));
    let hovered_fill = blend(with_opacity(alt, TEXT_BOX_POINTER_OVER_FILL_OPACITY), body_background(look));
    let (border, prefix_fill) = (look.border(), theme.palette.background_disabled);
    let hovered_border = theme.palette.border_pointer_over;
    let frame = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let inner = BOX_CORNER - 1.0;
            let prefix_corners = gpui::Corners { top_left: inner, bottom_left: inner, top_right: 0.0, bottom_right: 0.0 };
            paint_half_pixel_rect(window, (x, y, width, height), gpui::Corners::all(BOX_CORNER), border);
            paint_half_pixel_rect(window, (x + 1.0, y + 1.0, width - 2.0, height - 2.0), gpui::Corners::all(inner), fill);
            paint_half_pixel_rect(window, (x + 1.0, y + 1.0, prefix_width - 1.0, height - 2.0), prefix_corners, prefix_fill);
            paint_half_pixel_rect(window, (x + prefix_width, y + 1.0, 1.0, height - 2.0), gpui::Corners::all(0.0), border);
            if hovered {
                let box_width = width - prefix_width;
                let right_corners = |radius: f32| gpui::Corners { top_left: 0.0, bottom_left: 0.0, top_right: radius, bottom_right: radius };
                paint_half_pixel_rect(window, (x + prefix_width, y, box_width, height), right_corners(BOX_CORNER), hovered_border);
                paint_half_pixel_rect(window, (x + prefix_width + 1.0, y + 1.0, box_width - 2.0, height - 2.0), right_corners(inner), hovered_fill);
            }
        },
    )
    .absolute()
    .inset_0();
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(width))
        .h(px(height))
        .child(frame)
        .child(
            div()
                .absolute()
                .left(px(1.0))
                .top(px(1.0 - place.prefix_raise))
                .w(px(prefix_width - 1.0))
                .flex()
                .justify_center()
                .child(centred_label(prefix, FONT_SIZE, theme.foreground_disabled, height - 2.0)),
        )
        .child(div().absolute().left(px(place.left)).top(px(1.0 - place.text_raise)).child(centred_label(text, FONT_SIZE, theme.foreground, height - 2.0)))
}

/// A slider's thumb: how far along its track, and its ring.
struct Thumb {
    offset: f32,
    color: Rgba,
    opacity: f32,
}

fn report_hover(control: gpui::Stateful<Div>, part: Hover, emit: &Rc<dyn Fn(PickerEvent, &mut App)>) -> gpui::Stateful<Div> {
    let emit = emit.clone();
    control.on_hover(move |hovered, _, cx| emit(PickerEvent::Hover(part, *hovered), cx))
}

fn vertical_slider((x, y): (f32, f32), (top, bottom): (Rgba, Rgba), thumb: Thumb, checkered: bool, surrounding: Rgba) -> gpui::Stateful<Div> {
    let (width, height) = VERTICAL_SLIDER;
    let gradient = div().absolute().inset_0().bg(linear_gradient(180.0, linear_color_stop(top, 0.0), linear_color_stop(bottom, 1.0)));
    div()
        .id(SharedString::from(format!("slider-{x}")))
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(width))
        .h(px(height))
        .child(slider_track((0.0, 0.0, width, height), checkered, gradient, surrounding))
        .child(thumb_ring(0.0, thumb.offset, &thumb))
}

/// A pill-shaped track. gpui clips children to rectangles only, so the corners are cut by a
/// ring of the surrounding background whose inside is the pill.
fn slider_track((x, y, width, height): (f32, f32, f32, f32), checkered: bool, fill: Div, surrounding: Rgba) -> Div {
    let radius = width.min(height) / 2.0;
    let mut track = div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height));
    if checkered {
        track = track.child(checker_board(width, height));
    }
    let corners = div()
        .absolute()
        .left(px(-radius))
        .top(px(-radius))
        .w(px(width + 2.0 * radius))
        .h(px(height + 2.0 * radius))
        .rounded(px(2.0 * radius))
        .border(px(radius))
        .border_color(surrounding);
    track.child(fill).child(corners)
}

fn body_background(look: Look) -> Rgba {
    if look.theme.is_dark_mode {
        gpui::rgb(0x2B2B2B)
    } else {
        gpui::rgb(0xF2F2F2)
    }
}

fn thumb_ring(left: f32, top: f32, thumb: &Thumb) -> Div {
    div().absolute().left(px(left)).top(px(top)).size(px(THUMB)).rounded_full().border(px(THUMB_RING)).border_color(thumb.color).opacity(thumb.opacity)
}

/// `:light-selector` and `:dark-selector`: a white ring over a dark color, a nearly black one
/// over a light color, and neither over an alpha track that is mostly transparent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Selector {
    Light,
    Dark,
    Plain,
}

impl Selector {
    /// `perceived` is the color under the selector, without its alpha.
    fn of(perceived: (f32, f32, f32), mostly_transparent: bool) -> Selector {
        if mostly_transparent {
            Selector::Plain
        } else if relative_luminance(perceived) <= 0.5 {
            Selector::Light
        } else {
            Selector::Dark
        }
    }

    fn color(self, look: Look) -> Rgba {
        match self {
            Selector::Light => crate::theme::white(),
            Selector::Dark => with_opacity(gpui::rgb(0x000000), 0.9),
            Selector::Plain => look.base(1.0),
        }
    }

    /// The `:pointerover` opacity, which applies while the pointer is anywhere over the
    /// selector's control, not only over the selector.
    fn hovered_opacity(self) -> f32 {
        match self {
            Selector::Light => 0.8,
            Selector::Dark => 0.7,
            Selector::Plain => 0.75,
        }
    }
}

/// `ColorHelper.GetRelativeLuminance`, WCAG's relative luminance of an sRGB color.
fn relative_luminance((r, g, b): (f32, f32, f32)) -> f32 {
    let linear = |c: f32| if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// Avalonia counts an alpha below 128 of 255 as too transparent for a black or white selector.
fn is_mostly_transparent(alpha: f32) -> bool {
    alpha * 255.0 < 127.5
}

/// The hue slider: the six hue segments at full saturation and value, as `IsPerceptive` draws it.
fn hue_gradient(width: f32) -> Div {
    let mut row = div().absolute().inset_0().flex();
    for segment in 0..6 {
        let at = |hue: f32| rgba(Hsva { h: hue, s: 1.0, v: 1.0, a: 1.0 });
        let (start, end) = (at(segment as f32 * 60.0), at((segment + 1) as f32 * 60.0 - 0.001));
        row = row.child(div().w(px(width / 6.0)).h_full().bg(linear_gradient(90.0, linear_color_stop(start, 0.0), linear_color_stop(end, 1.0))));
    }
    row
}

/// The checkered background, cell by cell, filling its parent from the top left.
pub fn checker_board(width: f32, height: f32) -> impl IntoElement {
    let color = checker_color();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (columns, rows) = ((width / CHECKER_CELL).ceil() as usize, (height / CHECKER_CELL).ceil() as usize);
            for row in 0..rows {
                for column in (row % 2..columns).step_by(2) {
                    let origin = bounds.origin + point(px(column as f32 * CHECKER_CELL), px(row as f32 * CHECKER_CELL));
                    window.paint_quad(gpui::fill(Bounds { origin, size: size(px(CHECKER_CELL), px(CHECKER_CELL)) }, color));
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

thread_local! {
    static SPECTRUM: OnceCell<Option<Arc<RenderImage>>> = const { OnceCell::new() };
}

/// The ring spectrum at full value: hue around the centre clockwise from red at the right and
/// saturation out from the centre, drawn at twice the size for a smooth edge.
fn spectrum_image() -> Option<Arc<RenderImage>> {
    SPECTRUM.with(|cell| {
        cell.get_or_init(|| {
            const SCALE: u32 = 2;
            let diameter = (SPECTRUM_RADIUS * 2.0) as u32 * SCALE;
            let radius = diameter as f32 / 2.0;
            let mut pixels = image::RgbaImage::new(diameter, diameter);
            for (x, y, pixel) in pixels.enumerate_pixels_mut() {
                let (dx, dy) = (x as f32 + 0.5 - radius, y as f32 + 0.5 - radius);
                let distance = (dx * dx + dy * dy).sqrt();
                let coverage = (radius - distance + 0.5).clamp(0.0, 1.0);
                let hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                let (r, g, b) = hsv_to_rgb(hue, (distance / radius).min(1.0), 1.0);
                let byte = |value: f32| (value * 255.0).round() as u8;
                *pixel = image::Rgba([byte(b), byte(g), byte(r), byte(coverage)]);
            }
            Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
        })
        .clone()
    })
}

fn spectrum_disk(color: Hsva, ring: Rgba, ring_opacity: f32) -> gpui::Stateful<Div> {
    let (cx, cy) = SPECTRUM_CENTRE;
    let diameter = SPECTRUM_RADIUS * 2.0;
    let angle = color.h.to_radians();
    let thumb = (cx + color.s * SPECTRUM_RADIUS * angle.cos(), cy + color.s * SPECTRUM_RADIUS * angle.sin());
    let ring = Rgba { a: ring.a * ring_opacity, ..ring };
    let disk = canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            if let Some(image) = spectrum_image() {
                let _ = window.paint_image(bounds, Default::default(), image, 0, false);
            }
        },
    )
    .absolute()
    .inset_0();
    let selection = canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let radius = (SPECTRUM_THUMB - SPECTRUM_THUMB_STROKE) / 2.0;
            let centre = bounds.origin + point(px(SPECTRUM_THUMB / 2.0), px(SPECTRUM_THUMB / 2.0));
            let mut builder = PathBuilder::stroke(px(SPECTRUM_THUMB_STROKE));
            let steps = 48;
            for step in 0..=steps {
                let angle = step as f32 / steps as f32 * std::f32::consts::TAU;
                let at = centre + point(px(radius * angle.cos()), px(radius * angle.sin()));
                if step == 0 {
                    builder.move_to(at);
                } else {
                    builder.line_to(at);
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, ring);
            }
        },
    )
    .absolute()
    .left(px(thumb.0 - SPECTRUM_THUMB / 2.0 - (cx - SPECTRUM_RADIUS)))
    .top(px(thumb.1 - SPECTRUM_THUMB / 2.0 - (cy - SPECTRUM_RADIUS)))
    .size(px(SPECTRUM_THUMB));
    div().id("spectrum").absolute().left(px(cx - SPECTRUM_RADIUS)).top(px(cy - SPECTRUM_RADIUS)).size(px(diameter)).child(disk).child(selection)
}

fn palette_item_origin(row: usize, column: usize) -> (f32, f32) {
    (PALETTE_ORIGIN.0 + column as f32 * PALETTE_ITEM.0, PALETTE_ORIGIN.1 + row as f32 * PALETTE_ITEM.1)
}

fn palette_tab(emit: &Rc<dyn Fn(PickerEvent, &mut App)>) -> AnyElement {
    let (item_width, item_height) = PALETTE_ITEM;
    let swatches = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for (row, colors) in PALETTE.iter().enumerate() {
                for (column, rgb) in colors.iter().copied().enumerate() {
                    let (x, y) = palette_item_origin(row, column);
                    let swatch = (x + PALETTE_SWATCH_INSET, y + PALETTE_SWATCH_INSET, item_width - 2.0 * PALETTE_SWATCH_INSET, PALETTE_SWATCH_HEIGHT);
                    fill_fractional(window, bounds.origin, swatch, gpui::rgb(rgb));
                }
            }
        },
    )
    .absolute()
    .inset_0();
    let mut tab = div().absolute().inset_0().child(swatches);
    for (row, colors) in PALETTE.iter().enumerate() {
        for (column, rgb) in colors.iter().copied().enumerate() {
            let emit = emit.clone();
            let (x, y) = palette_item_origin(row, column);
            tab = tab.child(
                div()
                    .id(("palette", row * 6 + column))
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(item_width))
                    .h(px(item_height))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| emit(PickerEvent::Palette(rgb), cx)),
            );
        }
    }
    tab.into_any_element()
}

/// Fills a rectangle whose edges may lie on half pixels, in the window's coordinates, blending
/// those edges' rows and columns at half coverage as Avalonia does. gpui antialiases a quad's
/// fractional top and left edges but drops the pixels its bottom and right edges half cover, so
/// the shape is painted as its whole-pixel inside and, at half opacity, its whole-pixel outside.
fn paint_half_pixel_rect(window: &mut gpui::Window, (x, y, width, height): (f32, f32, f32, f32), corners: gpui::Corners<f32>, color: Rgba) {
    let rect = |left: f32, top: f32, right: f32, bottom: f32| Bounds { origin: point(px(left), px(top)), size: size(px(right - left), px(bottom - top)) };
    let grown = |radius: f32, grow: f32| if radius > 0.0 { px(radius + grow) } else { px(0.0) };
    let radii = |grow: f32| gpui::Corners {
        top_left: grown(corners.top_left, grow),
        top_right: grown(corners.top_right, grow),
        bottom_left: grown(corners.bottom_left, grow),
        bottom_right: grown(corners.bottom_right, grow),
    };
    let inside = rect(x.ceil(), y.ceil(), (x + width).floor(), (y + height).floor());
    let outside = rect(x.floor(), y.floor(), (x + width).ceil(), (y + height).ceil());
    window.paint_quad(gpui::fill(inside, color).corner_radii(radii(-0.5)));
    if outside != inside {
        window.paint_quad(gpui::fill(outside, Rgba { a: color.a * 0.5, ..color }).corner_radii(radii(0.5)));
    }
}

fn blend(top: Rgba, under: Rgba) -> Rgba {
    let mix = |a: f32, b: f32| a * top.a + b * (1.0 - top.a);
    Rgba { r: mix(top.r, under.r), g: mix(top.g, under.g), b: mix(top.b, under.b), a: 1.0 }
}

/// Fills a rectangle with fractional edges as Avalonia's renderer does: the pixels it partly
/// covers get the color at that coverage, where gpui would snap the edges to whole pixels.
fn fill_fractional(window: &mut gpui::Window, origin: gpui::Point<Pixels>, (x, y, width, height): (f32, f32, f32, f32), color: Rgba) {
    let (left, right) = (x.ceil(), (x + width).floor());
    let (top, bottom) = (y.ceil(), (y + height).floor());
    let columns = [(x.floor(), left - x), (left, right - left), (right, x + width - right)];
    let rows = [(y.floor(), top - y), (top, bottom - top), (bottom, y + height - bottom)];
    for (column_index, (column, column_cover)) in columns.into_iter().enumerate() {
        for (row_index, (row, row_cover)) in rows.into_iter().enumerate() {
            let column_width = if column_index == 1 { column_cover } else { 1.0 };
            let row_height = if row_index == 1 { row_cover } else { 1.0 };
            let coverage = if column_index == 1 { 1.0 } else { column_cover } * if row_index == 1 { 1.0 } else { row_cover };
            if column_width <= 0.0 || row_height <= 0.0 || coverage <= 0.0 {
                continue;
            }
            let cell = Bounds { origin: origin + point(px(column), px(row)), size: size(px(column_width), px(row_height)) };
            window.paint_quad(gpui::fill(cell, Rgba { a: color.a * coverage, ..color }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trips_a_color() {
        let color = Hsva::from_argb(0xFF4EA6EA);

        assert_eq!(color.to_argb(), 0xFF4EA6EA);
    }

    #[test]
    fn a_lighter_accent_of_black_is_a_tenth_brighter() {
        assert_eq!(Hsva::from_argb(0xFF000000).accent(1).to_argb(), 0xFF1A1A1A);
        assert_eq!(Hsva::from_argb(0xFF000000).accent(-1).to_argb(), 0xFF000000);
    }

    #[test]
    fn the_hex_box_shows_the_alpha_last() {
        let picker = ColorPicker::new(0, 0x80123456);

        assert_eq!(picker.field_text(Field::Hex), "12345680");
    }

    #[test]
    fn the_hsv_model_shows_alpha_in_percent() {
        let mut picker = ColorPicker::new(0, 0x80FFFFFF);

        picker.handle(PickerEvent::SetHsvMode(true));

        assert_eq!(picker.field_text(Field::Component(3)), "50");
    }

    #[test]
    fn a_light_track_gets_the_dark_selector() {
        let white = (1.0, 1.0, 1.0);
        let red = (1.0, 0.0, 0.0);

        assert_eq!(Selector::of(white, false), Selector::Dark);
        assert_eq!(Selector::of(red, false), Selector::Light);
        assert_eq!(Selector::of(white, true), Selector::Plain);
    }

    #[test]
    fn the_red_track_of_white_runs_from_black_to_pure_red() {
        let picker = ColorPicker::new(0, 0xFFFFFFFF);

        let (start, end) = picker.component_ends(0);

        assert_eq!((start, end), (gpui::rgb(0x000000), gpui::rgb(0xFF0000)));
    }

    #[test]
    fn the_saturation_track_is_drawn_at_full_value() {
        let mut picker = ColorPicker::new(0, 0xFF400000);
        picker.handle(PickerEvent::SetHsvMode(true));

        let (start, end) = picker.component_ends(1);

        assert_eq!((start, end), (gpui::rgb(0xFFFFFF), gpui::rgb(0xFF0000)));
    }

    #[test]
    fn leaving_a_part_that_is_no_longer_hovered_keeps_the_new_hover() {
        let mut picker = ColorPicker::new(0, 0xFFFFFFFF);
        picker.handle(PickerEvent::Hover(Hover::Field(Field::Hex), true));
        picker.handle(PickerEvent::Hover(Hover::ColorModel(true), true));

        picker.handle(PickerEvent::Hover(Hover::Field(Field::Hex), false));

        assert_eq!(picker.hovered, Some(Hover::ColorModel(true)));
    }

    #[test]
    fn typed_hex_without_alpha_is_opaque() {
        let mut picker = ColorPicker::new(0, 0x80000000);
        picker.handle(PickerEvent::Focus(Field::Hex));
        for _ in 0..8 {
            picker.handle(PickerEvent::Key("backspace".into()));
        }
        for key in ["F", "F", "0", "0", "0", "0"] {
            picker.handle(PickerEvent::Key(key.into()));
        }

        picker.handle(PickerEvent::Key("enter".into()));

        assert_eq!(picker.color.to_argb(), 0xFFFF0000);
    }

    #[test]
    fn a_spectrum_press_on_black_sets_the_hue_and_keeps_it_black() {
        let mut picker = ColorPicker::new(0, 0xFF000000);
        picker.handle(PickerEvent::Press(Drag::Spectrum, SPECTRUM_CENTRE.0, SPECTRUM_CENTRE.1 + SPECTRUM_RADIUS));

        assert_eq!(picker.color.h, 90.0);
        assert_eq!(picker.color.to_argb(), 0xFF000000);
    }
}

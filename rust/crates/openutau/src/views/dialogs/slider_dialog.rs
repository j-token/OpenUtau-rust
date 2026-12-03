//! `SliderDialog`: a 150 px fader snapped to its tick with the value beside it, over an OK
//! button. Enter or OK calls `on_finish` with the value and closes; Escape closes without it.

use gpui::{div, prelude::*, px, App, Context, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Window};

use super::widgets::{button, label, slider, slider_value_at, BoundsCell, Look, CONTROL_HEIGHT, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const SIZE: (f32, f32) = (300.0, 120.0);
const MARGIN: f32 = 10.0;
const SLIDER_WIDTH: f32 = 150.0;
const VALUE_WIDTH: f32 = 20.0;
const BUTTON_MIN_WIDTH: f32 = 100.0;

pub type OnFinish = Box<dyn FnOnce(f64, &mut Window, &mut App)>;

pub struct SliderRange {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub tick: f64,
}

pub struct SliderDialog {
    look: Look,
    range: SliderRange,
    probe: BoundsCell,
    dragging: bool,
    focus: FocusHandle,
    on_finish: Option<OnFinish>,
}

pub fn open(owner: &Window, cx: &mut App, look: Look, title: &str, range: SliderRange, on_finish: OnFinish) {
    let options = DialogOptions { title, size: SIZE, resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        SliderDialog { look, range, probe: BoundsCell::default(), dragging: false, focus, on_finish: Some(on_finish) }
    });
}

impl SliderDialog {
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::modal::release_owner(super::modal::native_handle(window));
        if let Some(on_finish) = self.on_finish.take() {
            on_finish(self.range.value, window, cx);
        }
        window.remove_window();
    }

    fn drag_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let SliderRange { min, max, tick, .. } = self.range;
        if let Some(value) = slider_value_at(&self.probe, x, min, max, tick) {
            self.range.value = value;
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => super::close(window),
            "enter" => self.finish(window, cx),
            _ => {}
        }
    }
}

impl Render for SliderDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let SliderRange { value, min, max, .. } = self.range;
        let fader = div()
            .id("slider")
            .flex_none()
            .w(px(SLIDER_WIDTH))
            .child(slider(value, min, max, &look, self.probe.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.dragging = true;
                    this.drag_to(event.position.x, cx);
                }),
            );
        let value_text = div().flex_none().w(px(VALUE_WIDTH)).overflow_hidden().child(label(value.to_string(), FONT_SIZE, theme.foreground));
        let row = div().m(px(MARGIN)).h(px(CONTROL_HEIGHT)).flex().justify_center().items_center().gap(px(MARGIN)).child(fader).child(value_text);
        let ok = button("ok", "OK", true, &look, Box::new(cx.listener(|this, _, window, cx| this.finish(window, cx))))
            .min_w(px(BUTTON_MIN_WIDTH))
            .m(px(MARGIN));
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .flex()
            .flex_col()
            .justify_center()
            .items_center()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if !this.dragging {
                    return;
                }
                if event.pressed_button == Some(MouseButton::Left) {
                    this.drag_to(event.position.x, cx);
                } else {
                    this.dragging = false;
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = false))
            .child(row)
            .child(ok)
    }
}

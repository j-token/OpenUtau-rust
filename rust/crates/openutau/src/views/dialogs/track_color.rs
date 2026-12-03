//! `TrackColorDialog` and `TrackColorViewModel`: the track colors in two rows, Cancel and Apply.
//! Enter applies, Escape cancels.

use gpui::{div, prelude::*, px, App, Context, FocusHandle, KeyDownEvent, Window};

use super::widgets::{button, text_tip, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::{TrackColor, UiFont, TRACK_COLORS};

const SIZE: (f32, f32) = (450.0, 130.0);
const BUTTON_ROW: f32 = 50.0;
const LIST_MARGIN_X: f32 = 20.0;
const ROWS: usize = 2;
/// Measured on the original: the `UniformGrid` cells come out 46x26, not the 45.6x25 that the
/// list's 410x50 would give, and the grid stays centred on the list.
const CELL_SIZE: (f32, f32) = (46.0, 26.0);
const ITEM_HEIGHT: f32 = 24.0;
const ITEM_PADDING: f32 = 4.0;
const SWATCH_WIDTH: f32 = 25.0;
const BUTTON_MIN_WIDTH: f32 = 50.0;
const BUTTON_SPACING: f32 = 10.0;

pub type OnFinish = Box<dyn FnOnce(&'static str, &mut App)>;

pub struct TrackColorDialog {
    look: Look,
    selected: usize,
    focus: FocusHandle,
    on_finish: Option<OnFinish>,
}

/// The track's color is selected, or Blue when the track names one that does not exist.
pub fn open(owner: &Window, cx: &mut App, look: Look, track_color: &str, on_finish: OnFinish) {
    let selected = TRACK_COLORS
        .iter()
        .position(|c| c.name == track_color)
        .or_else(|| TRACK_COLORS.iter().position(|c| c.name == "Blue"))
        .unwrap_or(0);
    let options = DialogOptions { title: look.get("tracks.trackcolor"), size: SIZE, resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        TrackColorDialog { look, selected, focus, on_finish: Some(on_finish) }
    });
}

impl TrackColorDialog {
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(on_finish) = self.on_finish.take() {
            on_finish(TRACK_COLORS[self.selected].name, cx);
        }
        super::close(window);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => super::close(window),
            "enter" => self.finish(window, cx),
            _ => {}
        }
    }

    fn render_item(&self, index: usize, color: &TrackColor, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = self.look.theme.button_background_pointer_over;
        let mut item = div()
            .id(("track-color", index))
            .flex_none()
            .w(px(CELL_SIZE.0))
            .h(px(ITEM_HEIGHT))
            .py(px(ITEM_PADDING))
            // Centred as the original rounds it: the half pixel left over goes to the right.
            .pl(px(((CELL_SIZE.0 - SWATCH_WIDTH) / 2.0).floor()))
            .flex()
            .child(div().w(px(SWATCH_WIDTH)).h_full().rounded(px(2.0)).bg(color.accent))
            .tooltip(text_tip(self.look.theme, self.look.family, color.name))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = index;
                cx.notify();
            }));
        item = if index == self.selected { item.bg(color.accent_light_semi()) } else { item.hover(move |style| style.bg(hover)) };
        item
    }
}

impl Render for TrackColorDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let columns = TRACK_COLORS.len().div_ceil(ROWS);
        let mut list = div().flex_none().mx(px(LIST_MARGIN_X)).flex().flex_col();
        for (row, colors) in TRACK_COLORS.chunks(columns).enumerate() {
            let mut cells = div().flex_none().h(px(CELL_SIZE.1)).flex().items_center();
            for (column, color) in colors.iter().enumerate() {
                cells = cells.child(self.render_item(row * columns + column, color, cx));
            }
            list = list.child(cells);
        }
        let on_cancel: ClickHandler = Box::new(|_, window, _| super::close(window));
        let on_apply: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.finish(window, cx)));
        let buttons = div()
            .h(px(BUTTON_ROW))
            .flex()
            .justify_center()
            .items_start()
            .gap(px(BUTTON_SPACING))
            .child(button("cancel", look.get("button.cancel"), true, &look, on_cancel).min_w(px(BUTTON_MIN_WIDTH)).my(px(4.0)))
            .child(button("apply", look.get("button.apply"), true, &look, on_apply).min_w(px(BUTTON_MIN_WIDTH)).my(px(4.0)));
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
            .child(div().flex_1().flex().flex_col().justify_center().child(list))
            .child(buttons)
    }
}

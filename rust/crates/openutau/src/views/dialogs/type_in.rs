//! `TypeInDialog`: a text box and an OK button, with an optional prompt above them.
//! Enter or OK calls `on_finish` with the text and closes; Escape closes without it.

use std::ops::Range;

use gpui::{
    canvas, div, prelude::*, px, App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, Point, UTF16Selection, Window,
};

use super::text_box::{TextBox, TextBoxKey};
use super::widgets::{button, Look};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const WIDTH: f32 = 320.0;
const DEFAULT_HEIGHT: f32 = 120.0;
const MARGIN: f32 = 4.0;
const PROMPT_MARGIN: f32 = 20.0;
const PROMPT_MAX_WIDTH: f32 = 560.0;

pub type OnFinish = Box<dyn FnOnce(String, &mut Window, &mut App)>;

pub struct TypeInDialog {
    look: Look,
    prompt: Option<String>,
    text_box: TextBox,
    focus: FocusHandle,
    on_finish: Option<OnFinish>,
}

pub struct TypeInOptions<'a> {
    pub title: &'a str,
    pub text: &'a str,
    pub prompt: Option<&'a str>,
    /// `dialog.Height`, which some callers raise to fit the prompt.
    pub height: Option<f32>,
}

/// Opens with the text selected, as the dialog selects it when shown.
pub fn open(owner: &Window, cx: &mut App, look: Look, options: TypeInOptions, on_finish: OnFinish) {
    open_selected(owner, cx, look, options, on_finish, true);
}

/// For the main window's menu: on the original, the menu takes the focus back as it closes
/// (`OnMainMenuClosed`), and the text box drops its selection with the focus, leaving the
/// caret before the text.
pub fn open_from_main_menu(owner: &Window, cx: &mut App, look: Look, options: TypeInOptions, on_finish: OnFinish) {
    open_selected(owner, cx, look, options, on_finish, false);
}

fn open_selected(owner: &Window, cx: &mut App, look: Look, options: TypeInOptions, on_finish: OnFinish, selected: bool) {
    let height = options.height.unwrap_or(DEFAULT_HEIGHT);
    let prompt = options.prompt.map(str::to_string);
    let text = options.text.to_string();
    let dialog = DialogOptions { title: options.title, size: (WIDTH, height), resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, dialog, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let mut text_box = TextBox::new(&text);
        if selected {
            text_box.select_all();
        }
        text_box.focused = true;
        TypeInDialog { look, prompt, text_box, focus, on_finish: Some(on_finish) }
    });
}

impl TypeInDialog {
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::modal::release_owner(super::modal::native_handle(window));
        if let Some(on_finish) = self.on_finish.take() {
            on_finish(self.text_box.text.clone(), window, cx);
        }
        window.remove_window();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => super::close(window),
            "enter" => self.finish(window, cx),
            _ => {
                if self.text_box.key(event, cx) != TextBoxKey::Ignored {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
        }
    }
}

impl EntityInputHandler for TypeInDialog {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        Some(self.text_box.text_for_range_utf16(range, adjusted_range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.text_box.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.text_box.marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.text_box.unmark_text();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.text_box.replace_text_in_range(range, text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.text_box.replace_and_mark_text_in_range(range, new_text, new_selected_range);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.text_box.bounds_for_range_utf16(range_utf16, element_bounds, window, &self.look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for TypeInDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let prompt = self.prompt.clone().map(|prompt| {
            div()
                .m(px(PROMPT_MARGIN))
                .max_w(px(PROMPT_MAX_WIDTH))
                .text_size(px(12.0))
                .line_height(px(super::widgets::text_line_height(&prompt, 12.0)))
                .child(prompt)
        });
        let entity = cx.entity();
        let focus = self.focus.clone();
        let input_handler = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx),
        )
        .absolute()
        .size_full();
        let text_box = div()
            .id("text-box")
            .relative()
            .m(px(MARGIN))
            .child(self.text_box.render(window, &look))
            .child(input_handler)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let x = f32::from(event.position.x) - MARGIN;
                    this.text_box.click(x, window, &this.look);
                    cx.notify();
                }),
            );
        let ok = button("ok", "OK", true, &look, Box::new(cx.listener(|this, _, window, cx| this.finish(window, cx)))).m(px(MARGIN));
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(12.0))
            .flex()
            .flex_col()
            .justify_center()
            .children(prompt)
            .child(text_box)
            .child(ok)
    }
}

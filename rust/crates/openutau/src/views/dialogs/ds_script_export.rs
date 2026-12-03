//! `DsScriptExportDialog`: which curves the DiffSinger scripts get. OK or Enter calls
//! `on_confirm` with the options; Cancel or Escape closes without exporting.

use gpui::{div, prelude::*, px, App, Context, FocusHandle, FontWeight, KeyDownEvent, Window};
use openutau_core::util::preferences;
use openutau_diffsinger::script::DsScriptExportOptions;

use super::widgets::{button, centered, check_box, label, text_line_height, text_width, ClickHandler, Look, CONTROL_HEIGHT};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const WIDTH: f32 = 380.0;
const MARGIN: f32 = 12.0;
const SPACING: f32 = 8.0;
/// The default `TextBlock` size, which the window's text keeps.
const TEXT_SIZE: f32 = 14.0;
const HINT_SIZE: f32 = 12.0;
const CHECK_BOX_SIZE: f32 = 20.0;
const CHECK_LABEL_GAP: f32 = 6.0;
const BUTTON_GAP: f32 = 8.0;
const BUTTONS_MARGIN_TOP: f32 = 4.0;
/// The `Margin="0,4"` of the Button style.
const BUTTON_MARGIN_Y: f32 = 4.0;

pub type OnConfirm = Box<dyn FnOnce(DsScriptExportOptions, &mut Window, &mut App)>;

pub struct DsScriptExportDialog {
    look: Look,
    focus: FocusHandle,
    export_pitch: bool,
    export_variance: bool,
    /// `TensorCacheEnabled`: variance curves come from the tensor cache.
    tensor_cache: bool,
    on_confirm: Option<OnConfirm>,
}

/// The hint's lines when it wraps in the dialog's content width.
fn hint_lines(owner: &Window, look: &Look) -> f32 {
    let width = text_width(owner, look.get("dialogs.exportds.variance.hint"), HINT_SIZE, look.family);
    (width / (WIDTH - 2.0 * MARGIN)).ceil().max(1.0)
}

/// `SizeToContent="Height"`: the stack of the title, two check rows, the hint when it shows
/// and the buttons.
fn content_height(owner: &Window, look: &Look, tensor_cache: bool) -> f32 {
    let title = text_line_height(look.get("dialogs.exportds.curves"), TEXT_SIZE);
    let buttons = BUTTONS_MARGIN_TOP + CONTROL_HEIGHT + 2.0 * BUTTON_MARGIN_Y;
    let mut height = 2.0 * MARGIN + title + 2.0 * (SPACING + CHECK_BOX_SIZE) + SPACING + buttons;
    if !tensor_cache {
        height += SPACING + hint_lines(owner, look) * text_line_height(look.get("dialogs.exportds.variance.hint"), HINT_SIZE);
    }
    height
}

pub fn open(owner: &Window, cx: &mut App, look: Look, on_confirm: OnConfirm) {
    let tensor_cache = preferences::get().diff_singer_tensor_cache;
    let size = (WIDTH, content_height(owner, &look, tensor_cache));
    let dialog = DialogOptions { title: look.get("dialogs.exportds.caption"), size, resizable: false, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, dialog, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        DsScriptExportDialog { look, focus, export_pitch: true, export_variance: false, tensor_cache, on_confirm: Some(on_confirm) }
    });
}

impl DsScriptExportDialog {
    /// `BuildOptions`: variance only with the tensor cache.
    fn options(&self) -> DsScriptExportOptions {
        DsScriptExportOptions { export_pitch: self.export_pitch, export_variance: self.tensor_cache && self.export_variance }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::modal::release_owner(super::modal::native_handle(window));
        if let Some(on_confirm) = self.on_confirm.take() {
            on_confirm(self.options(), window, cx);
        }
        window.remove_window();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => super::close(window),
            "enter" => self.confirm(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn check_row(&self, id: &'static str, key: &'static str, checked: bool, enabled: bool, on_click: ClickHandler) -> impl IntoElement {
        let theme = self.look.theme;
        let mut box_ = check_box(id, checked, &self.look, on_click);
        if !enabled {
            box_ = box_.opacity(0.5);
        }
        let text = self.look.get(key);
        div()
            .flex()
            .items_start()
            .h(px(CHECK_BOX_SIZE))
            .child(box_)
            .child(label(text, TEXT_SIZE, theme.foreground).ml(px(CHECK_LABEL_GAP)).mt(px(centered(CHECK_BOX_SIZE, text_line_height(text, TEXT_SIZE)))))
    }
}

impl Render for DsScriptExportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let pitch: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.export_pitch = !this.export_pitch;
            cx.notify();
        }));
        let tensor_cache = self.tensor_cache;
        let variance: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
            if tensor_cache {
                this.export_variance = !this.export_variance;
                cx.notify();
            }
        }));
        let hint = (!tensor_cache).then(|| {
            let text = look.get("dialogs.exportds.variance.hint");
            div()
                .text_size(px(HINT_SIZE))
                .line_height(px(text_line_height(text, HINT_SIZE)))
                .text_color(theme.foreground_secondary)
                .child(text)
        });
        let ok: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.confirm(window, cx)));
        let cancel: ClickHandler = Box::new(|_, window, _| super::close(window));
        let buttons = div()
            .mt(px(BUTTONS_MARGIN_TOP))
            .flex()
            .gap(px(BUTTON_GAP))
            .child(button("ok", look.get("button.ok"), true, &look, ok).flex_1().my(px(BUTTON_MARGIN_Y)))
            .child(button("cancel", look.get("button.cancel"), true, &look, cancel).flex_1().my(px(BUTTON_MARGIN_Y)));
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .p(px(MARGIN))
            .flex()
            .flex_col()
            .gap(px(SPACING))
            .child(label(look.get("dialogs.exportds.curves"), TEXT_SIZE, theme.foreground).font_weight(FontWeight::SEMIBOLD))
            .child(self.check_row("pitch", "dialogs.exportds.pitch", self.export_pitch, true, pitch))
            .child(self.check_row("variance", "dialogs.exportds.variance", self.export_variance, tensor_cache, variance))
            .children(hint)
            .child(buttons)
    }
}

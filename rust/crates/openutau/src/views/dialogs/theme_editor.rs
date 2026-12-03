//! `ThemeEditorWindow`: one switch, one combo box and a color button for each color of a
//! custom theme. Every change previews on all windows at once; Save writes the file and
//! closing returns every window to the saved theme.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{div, prelude::*, px, size, AnyElement, App, Bounds, Context, FocusHandle, KeyDownEvent, MouseButton, ScrollHandle, SharedString, Window, WindowHandle};

use super::color_picker::{self, ColorPicker, PickerEvent};
use super::drop_down::{self, DropDown, PopupPlacement};
use super::widgets::{
    self, button, combo_box, row_label, text_width, toggle_switch_with_content, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE,
    TOGGLE_HEIGHT,
};
use crate::custom_theme::{color_to_string, parse_color, ThemeYaml};
use crate::theme::{with_opacity, Theme, UiFont};

const CLIENT_SIZE: (f32, f32) = (325.0, 500.0);
const MARGIN: f32 = 10.0;
const SPACING: f32 = 5.0;
const COMBO_MARGIN_Y: f32 = 4.0;
/// The combo box around its selected text: the content's padding and the glyph's column.
const COMBO_EXTRA_WIDTH: f32 = 36.0;
const COLOR_BUTTON: (f32, f32) = (64.0, 32.0);
/// Measured on the original, inside the 1 px border: the color, then the glyph's band from
/// its left end down to its tip and back up.
const SWATCH: (f32, f32, f32, f32) = (1.0, 1.0, 29.0, 28.0);
const GLYPH_POINTS: [(f32, f32); 3] = [(40.0, 11.667), (46.0, 17.667), (52.0, 11.667)];
/// The button row: 20 px buttons in a row of 28.
const BUTTON_ROW_HEIGHT: f32 = 28.0;
const BUTTON_GAP: f32 = 10.0;

const TRANSPARENCIES: [&str; 5] = ["Transparent", "None", "Blur", "AcrylicBlur", "Mica"];
/// The rows between separators.
const GROUP_SIZES: [usize; 9] = [4, 4, 2, 3, 5, 4, 3, 3, 3];
const COLOR_COUNT: usize = 31;

pub type OnChanged = Rc<dyn Fn(&mut App)>;

thread_local! {
    static OPEN: RefCell<Option<WindowHandle<ThemeEditor>>> = const { RefCell::new(None) };
}

/// `ThemeEditorWindow.IsOpen`.
pub fn is_open() -> bool {
    OPEN.with(|open| open.borrow().is_some())
}

/// The labels of the color rows and the file's values they edit, in the window's order.
fn colors(yaml: &mut ThemeYaml) -> [(&'static str, &mut String); COLOR_COUNT] {
    [
        ("BackgroundColor", &mut yaml.background_color),
        ("BackgroundColorPointerOver", &mut yaml.background_color_pointer_over),
        ("BackgroundColorPressed", &mut yaml.background_color_pressed),
        ("BackgroundColorDisabled", &mut yaml.background_color_disabled),
        ("ForegroundColor", &mut yaml.foreground_color),
        ("ForegroundColorPointerOver", &mut yaml.foreground_color_pointer_over),
        ("ForegroundColorPressed", &mut yaml.foreground_color_pressed),
        ("ForegroundColorDisabled", &mut yaml.foreground_color_disabled),
        ("BorderColor", &mut yaml.border_color),
        ("BorderColorPointerOver", &mut yaml.border_color_pointer_over),
        ("SystemAccentColor", &mut yaml.system_accent_color),
        ("SystemAccentColorLight1", &mut yaml.system_accent_color_light1),
        ("SystemAccentColorDark1", &mut yaml.system_accent_color_dark1),
        ("NeutralAccentColor", &mut yaml.neutral_accent_color),
        ("NeutralAccentColorPointerOver", &mut yaml.neutral_accent_color_pointer_over),
        ("AccentColor1", &mut yaml.accent_color1),
        ("AccentColor2", &mut yaml.accent_color2),
        ("AccentColor3", &mut yaml.accent_color3),
        ("TickLineColor", &mut yaml.tick_line_color),
        ("BarNumberColor", &mut yaml.bar_number_color),
        ("FinalPitchColor", &mut yaml.final_pitch_color),
        ("TrackBackgroundAltColor", &mut yaml.track_background_alt_color),
        ("WhiteKeyColorLeft", &mut yaml.white_key_color_left),
        ("WhiteKeyColorRight", &mut yaml.white_key_color_right),
        ("WhiteKeyNameColor", &mut yaml.white_key_name_color),
        ("CenterKeyColorLeft", &mut yaml.center_key_color_left),
        ("CenterKeyColorRight", &mut yaml.center_key_color_right),
        ("CenterKeyNameColor", &mut yaml.center_key_name_color),
        ("BlackKeyColorLeft", &mut yaml.black_key_color_left),
        ("BlackKeyColorRight", &mut yaml.black_key_color_right),
        ("BlackKeyNameColor", &mut yaml.black_key_name_color),
    ]
}

/// The view model reads each color with `Color.Parse` and saves it with `Color.ToString`, so
/// the file is written back in that form. A color that does not parse keeps the default.
fn read_theme(path: &PathBuf) -> ThemeYaml {
    let mut yaml = ThemeYaml::read(path).unwrap_or_else(|e| {
        log::error!("Failed to parse yaml in {}: {e:#}", path.display());
        ThemeYaml::default()
    });
    let mut defaults = ThemeYaml::default();
    for ((_, value), (_, default)) in colors(&mut yaml).into_iter().zip(colors(&mut defaults)) {
        let argb = parse_color(value).or_else(|| parse_color(default)).unwrap_or(0);
        *value = color_to_string(argb);
    }
    yaml
}

/// `ThemeEditorWindow.Show`: opens the editor of the theme file at `path`, or activates the
/// open one. `on_changed` re-reads the theme of every other window.
pub fn open(cx: &mut App, look: Look, path: PathBuf, on_changed: OnChanged) {
    if let Some(handle) = OPEN.with(|open| *open.borrow()) {
        if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
            return;
        }
    }
    let yaml = read_theme(&path);
    let options = super::DialogOptions { title: look.get("themeeditor.title"), size: CLIENT_SIZE, resizable: true, placement: super::Placement::CenterOwner };
    let notify_opened = on_changed.clone();
    let handle = super::open_topmost(cx, options, move |window, cx| {
        cx.on_release(|this: &mut ThemeEditor, cx| {
            OPEN.with(|open| open.borrow_mut().take());
            crate::theme::set_edited_palette(None);
            let on_changed = this.on_changed.clone();
            cx.defer(move |cx| on_changed(cx));
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus);
        let mut editor = ThemeEditor {
            look,
            path,
            yaml,
            on_changed,
            transparency_open: false,
            transparency_bounds: BoundsCell::default(),
            color_bounds: (0..COLOR_COUNT).map(|_| BoundsCell::default()).collect(),
            picker: None,
            swallow_click: false,
            scroll: ScrollHandle::new(),
            focus,
        };
        editor.preview();
        editor
    });
    if let Some(handle) = handle {
        OPEN.with(|open| *open.borrow_mut() = Some(handle));
        // The opener is mid-update; it learns of the editor once that update is done.
        cx.defer(move |cx| notify_opened(cx));
    }
}

pub struct ThemeEditor {
    look: Look,
    path: PathBuf,
    yaml: ThemeYaml,
    on_changed: OnChanged,
    transparency_open: bool,
    transparency_bounds: BoundsCell,
    color_bounds: Vec<BoundsCell>,
    picker: Option<ColorPicker>,
    /// A press that closed the open flyout, whose click must not open it again.
    swallow_click: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl ThemeEditor {
    fn open_picker(&mut self, index: usize, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.swallow_click) {
            return;
        }
        let argb = parse_color(colors(&mut self.yaml)[index].1).unwrap_or(0);
        self.picker = Some(ColorPicker::new(index, argb));
        cx.notify();
    }

    /// Avalonia's light dismiss: a press outside the open flyout only closes it.
    fn dismiss_picker(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(mut picker) = self.picker.take() else {
            return false;
        };
        picker.commit_edit();
        self.apply_picker(&picker, cx);
        cx.notify();
        true
    }

    fn picker_event(&mut self, event: PickerEvent, cx: &mut Context<Self>) {
        let Some(mut picker) = self.picker.take() else {
            return;
        };
        let changed = picker.handle(event);
        if changed {
            self.apply_picker(&picker, cx);
        }
        self.picker = Some(picker);
        cx.notify();
    }

    fn apply_picker(&mut self, picker: &ColorPicker, cx: &mut Context<Self>) {
        let text = color_to_string(picker.color.to_argb());
        if *colors(&mut self.yaml)[picker.index].1 != text {
            self.change(cx, |yaml| *colors(yaml)[picker.index].1 = text);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.picker.as_ref().is_some_and(ColorPicker::is_editing) {
            return;
        }
        let key = match event.keystroke.key_char.as_deref() {
            Some(text) if event.keystroke.key.len() == 1 => text.to_string(),
            _ => event.keystroke.key.clone(),
        };
        self.picker_event(PickerEvent::Key(key), cx);
        cx.stop_propagation();
    }
    /// The view model's subscriptions: the colors go into the application's resources.
    fn preview(&mut self) {
        let palette = self.yaml.palette();
        crate::theme::set_edited_palette(Some(palette.clone()));
        self.look.theme = Theme::new(palette);
    }

    fn change(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut ThemeYaml)) {
        edit(&mut self.yaml);
        self.preview();
        (self.on_changed)(cx);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window) {
        if let Err(e) = self.yaml.write(&self.path) {
            log::error!("Failed to write {}: {e:#}", self.path.display());
        }
        super::close(window);
    }

    fn labelled_row(&self, text: &str, height: f32, control: AnyElement) -> AnyElement {
        div()
            .relative()
            .flex_none()
            .h(px(height))
            .child(row_label(text.to_string(), FONT_SIZE, self.look.theme.foreground, height))
            .child(div().absolute().top_0().right_0().child(control))
            .into_any_element()
    }

    fn dark_mode_row(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let look = &self.look;
        // The window leaves the switch's own content, which Fluent does not translate.
        let (on, off) = ("On", "Off");
        let content_width = text_width(window, on, FONT_SIZE, look.family).max(text_width(window, off, FONT_SIZE, look.family)).ceil();
        let is_dark_mode = self.yaml.is_dark_mode;
        let content = if is_dark_mode { on } else { off };
        let on_click: ClickHandler = Box::new(cx.listener(|this, _, _, cx| this.change(cx, |yaml| yaml.is_dark_mode = !yaml.is_dark_mode)));
        let switch = toggle_switch_with_content("is-dark-mode", is_dark_mode, true, look, content, Some(content_width), on_click);
        self.labelled_row("IsDarkMode", TOGGLE_HEIGHT, switch.into_any_element())
    }

    fn transparency_row(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let text = self.yaml.transparency.clone();
        let width = text_width(window, &text, FONT_SIZE, self.look.family).ceil() + COMBO_EXTRA_WIDTH;
        let on_click: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.transparency_open = !this.transparency_open;
            cx.notify();
        }));
        let combo = combo_box("transparency", &text, true, &self.look, self.transparency_bounds.clone(), on_click).w(px(width));
        let combo = div().py(px(COMBO_MARGIN_Y)).child(combo).into_any_element();
        self.labelled_row("Transparency", CONTROL_HEIGHT + 2.0 * COMBO_MARGIN_Y, combo)
    }

    /// Fluent's `Separator`: 1 px of BaseMediumLow.
    fn separator(&self) -> AnyElement {
        div().flex_none().h(px(1.0)).bg(self.look.base(0.4)).into_any_element()
    }

    fn color_button(&self, index: usize, argb: u32, cx: &mut Context<Self>) -> AnyElement {
        let look = self.look;
        let (swatch_x, swatch_y, swatch_width, swatch_height) = SWATCH;
        let swatch = div()
            .absolute()
            .left(px(swatch_x))
            .top(px(swatch_y))
            .w(px(swatch_width))
            .h(px(swatch_height))
            .overflow_hidden()
            .child(color_picker::checker_board(swatch_width, swatch_height))
            .child(div().absolute().inset_0().bg(crate::custom_theme::rgba_of(argb)));
        let glyph_color = with_opacity(look.base(1.0), widgets::CHEVRON_OPACITY);
        let glyph = div().absolute().inset_0().child(widgets::stroke(GLYPH_POINTS.to_vec(), widgets::CHEVRON_THICKNESS, glyph_color));
        let pointer_over_border = look.base(0.4);
        let pressed_background = look.base(0.4);
        // Avalonia fills the background inside the border, which is translucent over the window.
        let background = div().id(("color-background", index)).absolute().inset_0().bg(look.base(0.2)).active(move |style| style.bg(pressed_background));
        div()
            .id(("color", index))
            .relative()
            .flex_none()
            .w(px(COLOR_BUTTON.0))
            .h(px(COLOR_BUTTON.1))
            .border_1()
            .border_color(look.base(0.1))
            .hover(move |style| style.border_color(pointer_over_border))
            .child(background)
            .child(swatch)
            .child(glyph)
            .child(widgets::bounds_probe(self.color_bounds[index].clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dismiss_picker(cx) {
                        this.swallow_click = true;
                        cx.stop_propagation();
                    }
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_picker(index, cx)))
            .into_any_element()
    }

    fn rows(&mut self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = vec![self.dark_mode_row(window, cx), self.transparency_row(window, cx)];
        let entries: Vec<(&'static str, u32)> =
            colors(&mut self.yaml).into_iter().map(|(label, value)| (label, parse_color(value).unwrap_or(0))).collect();
        let mut index = 0;
        for group in GROUP_SIZES {
            rows.push(self.separator());
            for _ in 0..group {
                let (label, argb) = entries[index];
                let button = self.color_button(index, argb, cx);
                rows.push(self.labelled_row(label, COLOR_BUTTON.1, button));
                index += 1;
            }
        }
        rows
    }

    fn buttons(&self, cx: &mut Context<Self>) -> AnyElement {
        let cancel: ClickHandler = Box::new(cx.listener(|_, _, window, _| super::close(window)));
        let save: ClickHandler = Box::new(cx.listener(|this, _, window, _| this.save(window)));
        div()
            .flex_none()
            .h(px(BUTTON_ROW_HEIGHT))
            .px(px(MARGIN))
            .pt(px((BUTTON_ROW_HEIGHT - CONTROL_HEIGHT) / 2.0))
            .flex()
            .gap(px(BUTTON_GAP))
            .child(button("cancel", self.look.get("button.cancel"), true, &self.look, cancel).flex_1())
            .child(button("save", self.look.get("button.save"), true, &self.look, save).flex_1())
            .into_any_element()
    }

    fn flyout(&self, cx: &mut Context<Self>) -> Option<DropDown> {
        let picker = self.picker.clone()?;
        // The probe measures inside the button's border; the flyout lines up with its outside.
        let inner = self.color_bounds[picker.index].get()?;
        let anchor = Bounds { origin: inner.origin - gpui::point(px(1.0), px(1.0)), size: inner.size + size(px(2.0), px(2.0)) };
        let entity = cx.entity().downgrade();
        let emit: Rc<dyn Fn(PickerEvent, &mut App)> = Rc::new(move |event, cx| {
            let _ = entity.update(cx, |this, cx| this.picker_event(event, cx));
        });
        let look = self.look;
        let content: drop_down::DropDownContent = Rc::new(move |_, _| picker.content(look, emit.clone()));
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.picker = None);
        let (width, height) = color_picker::SIZE;
        Some(DropDown { anchor, placement: PopupPlacement::AboveCentred, size: size(px(width), px(height)), look, content, on_dismiss })
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        if self.picker.is_some() {
            return self.flyout(cx);
        }
        if !self.transparency_open {
            return None;
        }
        let anchor = self.transparency_bounds.get()?;
        let items: Vec<SharedString> = TRANSPARENCIES.iter().map(|item| SharedString::from(*item)).collect();
        let selected = TRANSPARENCIES.iter().position(|item| *item == self.yaml.transparency);
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.transparency_open = false;
                this.change(cx, |yaml| yaml.transparency = TRANSPARENCIES[index].to_string());
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.transparency_open = false);
        let anchor = Bounds { origin: anchor.origin, size: size(anchor.size.width, px(CONTROL_HEIGHT)) };
        Some(drop_down::combo_list(window, anchor, items, selected, drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }
}

impl Render for ThemeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        window.set_window_title(look.get("themeeditor.title"));
        let rows = self.rows(window, cx);
        let list = div()
            .id("theme-colors")
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("theme-colors-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().px(px(MARGIN)).flex().flex_col().gap(px(SPACING)).children(rows)),
            )
            .child(widgets::scroll_indicator(self.scroll.clone()));
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.on_key_down(event, cx)))
            .size_full()
            .py(px(MARGIN))
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .child(list)
            .child(self.buttons(cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.transparency_open) {
                        cx.notify();
                    }
                    this.dismiss_picker(cx);
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_color_has_a_row_in_a_group() {
        assert_eq!(GROUP_SIZES.iter().sum::<usize>(), COLOR_COUNT);
    }

    #[test]
    fn a_read_theme_has_its_colors_in_saved_form() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("night.yaml");
        std::fs::write(&path, "name: Night\nbackground_color: '#FFF'\nborder_color: nonsense\n").unwrap();

        let yaml = read_theme(&path);

        assert_eq!(yaml.name, "Night");
        assert_eq!(yaml.background_color, "White");
        assert_eq!(yaml.border_color, "#ff707070");
        assert_eq!(yaml.white_key_color_left, "Transparent");
    }
}

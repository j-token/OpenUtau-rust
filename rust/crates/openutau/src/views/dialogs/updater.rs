//! `UpdaterDialog`: the logo, the version, the release channel and the update status over
//! the GitHub and Update buttons.
//!
//! The original updates itself from the appcast of the stakira/OpenUtau GitHub releases,
//! which ship the .NET build. Installing one over this port would replace it, so the check
//! ends as the original's does when it finds no appcast: "Unable to check update", with
//! Update disabled.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{div, img, prelude::*, px, App, Context, Image, ImageFormat, ImageSource, SharedString, Window};
use openutau_core::util::preferences;

use super::drop_down::{self, DropDown};
use super::widgets::{button, combo_box, label, row_label, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const SIZE: (f32, f32) = (400.0, 340.0);
pub(crate) const ICON_SIZE: f32 = 96.0;
pub(crate) const LOGOTYPE_HEIGHT: f32 = 16.0;
/// logotype.png is 560x48. Avalonia rounds the 186.67 px wide image to 187.
pub(crate) const LOGOTYPE_WIDTH: f32 = 187.0;
const COMBO_WIDTH: f32 = 120.0;
const BUTTON_WIDTH: f32 = 120.0;
/// Styles.axaml's vertical margin of buttons and combo boxes, measured on the original.
const CONTROL_MARGIN_Y: f32 = 4.0;
/// Fluent's `ComboBox.MaxDropDownHeight`.
const MAX_DROP_DOWN_HEIGHT: f32 = 504.0;
const CHANNELS: [&str; 3] = ["stable", "beta", "alpha"];
const CHANNEL_KEYS: [&str; 3] = ["prefs.channel.stable", "prefs.channel.beta", "prefs.channel.alpha"];

static ICON_ICO: &[u8] = include_bytes!("../../../../../../OpenUtau/Assets/open-utau.ico");
static LOGOTYPE: &[u8] = include_bytes!("../../../../../../OpenUtau/Assets/logotype.png");
static LOGOTYPE_WHITE: &[u8] = include_bytes!("../../../../../../OpenUtau/Assets/logotype-w.png");

/// The app icon as an `Image` source shows it: the largest frame of open-utau.ico.
pub(crate) fn app_icon() -> Option<Arc<Image>> {
    largest_png_in_ico(ICON_ICO).map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png.to_vec())))
}

/// `LogoTypeDark` or `LogoTypeLight`, whichever the theme shows.
pub(crate) fn logotype(is_dark_mode: bool) -> Arc<Image> {
    let png = if is_dark_mode { LOGOTYPE_WHITE } else { LOGOTYPE };
    Arc::new(Image::from_bytes(ImageFormat::Png, png.to_vec()))
}

pub struct UpdaterDialog {
    look: Look,
    channel: usize,
    status: &'static str,
    popup_open: bool,
    probe: BoundsCell,
    icon: Option<Arc<Image>>,
    logotype: Arc<Image>,
}

pub fn open(owner: &Window, cx: &mut App, look: Look) {
    let options = DialogOptions { title: look.get("updater.caption"), size: SIZE, resizable: false, placement: Placement::CenterScreen };
    let channel = CHANNELS.iter().position(|c| *c == preferences::get().channel).unwrap_or(0);
    super::open_dialog(owner, cx, options, move |_, _| UpdaterDialog {
        look,
        channel,
        status: look.get("updater.status.unknown"),
        popup_open: false,
        probe: Default::default(),
        icon: app_icon(),
        logotype: logotype(look.theme.is_dark_mode),
    });
}

/// The largest PNG frame of an ICO file, the one Skia decodes for an `Image` source.
fn largest_png_in_ico(ico: &[u8]) -> Option<&[u8]> {
    const PNG_SIGNATURE: &[u8] = b"\x89PNG";
    let count = u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?) as usize;
    (0..count)
        .filter_map(|index| {
            let entry = ico.get(6 + 16 * index..22 + 16 * index)?;
            let size = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
            let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
            let frame = ico.get(offset..offset + size)?;
            let width = u32::from_be_bytes(frame.get(16..20)?.try_into().ok()?);
            frame.starts_with(PNG_SIGNATURE).then_some((width, frame))
        })
        .max_by_key(|(width, _)| *width)
        .map(|(_, frame)| frame)
}

impl UpdaterDialog {
    /// The channel subscription: saves the preference and checks again.
    fn select_channel(&mut self, index: usize) {
        self.channel = index;
        self.popup_open = false;
        preferences::get_mut().channel = CHANNELS[index].to_string();
        preferences::save();
        self.status = self.look.get("updater.status.unknown");
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        if !self.popup_open {
            return None;
        }
        let bounds = self.probe.get()?;
        let labels: Vec<SharedString> = CHANNEL_KEYS.iter().map(|key| SharedString::from(self.look.get(key))).collect();
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new({
            let entity = entity.clone();
            move |index, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.select_channel(index);
                    cx.notify();
                });
            }
        });
        let on_dismiss = Rc::new(move |cx: &mut App| {
            let _ = entity.update(cx, |this, cx| {
                this.popup_open = false;
                cx.notify();
            });
        });
        Some(drop_down::combo_list(window, bounds, labels, Some(self.channel), MAX_DROP_DOWN_HEIGHT, self.look, on_select, on_dismiss))
    }
}

/// `AppVersion`: the build's version with four parts, and "(alpha)" when its revision is set
/// as `ReleaseChannel.FromVersion` reads it.
fn app_version() -> String {
    let mut parts: Vec<&str> = env!("CARGO_PKG_VERSION").split(['.', '-', '+']).take(4).collect();
    parts.resize(4, "0");
    let is_alpha = parts[3].parse::<u32>().is_ok_and(|revision| revision > 0);
    let suffix = if is_alpha { " (alpha)" } else { "" };
    format!("v{}{suffix}", parts.join("."))
}

impl Render for UpdaterDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let theme = look.theme;
        let centered_line = |text: SharedString, top: f32| div().mt(px(top)).mx(px(40.0)).flex().justify_center().child(label(text, FONT_SIZE, theme.foreground));

        let mut logo = div().mt(px(20.0)).mb(px(4.0)).flex().flex_col().items_center();
        if let Some(icon) = &self.icon {
            logo = logo.child(img(ImageSource::Image(icon.clone())).size(px(ICON_SIZE)));
        } else {
            logo = logo.child(div().size(px(ICON_SIZE)));
        }
        // Avalonia floors the image's centred offset.
        let logotype_left = ((SIZE.0 - LOGOTYPE_WIDTH) / 2.0).floor();
        logo = logo.child(
            div().w_full().pl(px(logotype_left)).mt(px(8.0)).child(img(ImageSource::Image(self.logotype.clone())).w(px(LOGOTYPE_WIDTH)).h(px(LOGOTYPE_HEIGHT))),
        );

        let on_combo: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.popup_open = !this.popup_open;
            cx.notify();
        }));
        let channel_text = look.get(CHANNEL_KEYS[self.channel]);
        let channel = div()
            .mt(px(8.0))
            .mx(px(40.0))
            .flex()
            .justify_center()
            .gap(px(10.0))
            .child(row_label(look.get("prefs.channel"), FONT_SIZE, theme.foreground, CONTROL_HEIGHT + 2.0 * CONTROL_MARGIN_Y))
            .child(combo_box("channel", channel_text, true, &look, self.probe.clone(), on_combo).w(px(COMBO_WIDTH)).my(px(CONTROL_MARGIN_Y)));

        let status = div()
            .flex_1()
            .mx(px(40.0))
            .flex()
            .flex_col()
            .justify_end()
            .items_center()
            .child(label(self.status, FONT_SIZE, theme.foreground).font_weight(gpui::FontWeight::BOLD));

        let on_github: ClickHandler = Box::new(|_, _, cx| cx.open_url("https://github.com/stakira/OpenUtau/wiki"));
        let buttons = div()
            .my(px(20.0))
            .flex()
            .justify_center()
            .gap(px(20.0))
            .child(button("github", look.get("updater.github"), true, &look, on_github).w(px(BUTTON_WIDTH)).my(px(CONTROL_MARGIN_Y)))
            .child(button("update", look.get("updater.update"), false, &look, Box::new(|_, _, _| {})).w(px(BUTTON_WIDTH)).my(px(CONTROL_MARGIN_Y)));

        div()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .flex()
            .flex_col()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.popup_open) {
                        cx.notify();
                    }
                }),
            )
            .child(logo)
            .child(centered_line(app_version().into(), 4.0).mb(px(4.0)))
            .child(centered_line(look.get("updater.description").into(), 4.0).mb(px(4.0)))
            .child(channel)
            .child(status)
            .child(buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_uses_its_largest_png_frame() {
        let png = largest_png_in_ico(ICON_ICO).unwrap();

        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 512);
    }
}

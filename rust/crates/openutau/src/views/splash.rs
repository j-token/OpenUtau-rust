//! `SplashWindow`: the icon and the logotype in a borderless window centred on the screen,
//! shown while the phonemizers, singers and tools load off the UI thread.

use std::sync::Arc;

use gpui::{div, img, point, prelude::*, px, size, App, Bounds, Context, Image, ImageSource, Rgba, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions};
use openutau_core::util::preferences;

use super::dialogs::modal::{self, Rect};
use super::dialogs::updater::{app_icon, logotype, ICON_SIZE, LOGOTYPE_HEIGHT, LOGOTYPE_WIDTH};
use crate::theme::Theme;

/// The XAML's 400x180 client area inside the 1 px border Windows keeps around it.
const CLIENT_SIZE: (f32, f32) = (400.0, 180.0);
pub const BORDER: f32 = 1.0;
const ICON_TOP: f32 = 20.0;
const LOGOTYPE_TOP: f32 = 136.0;
/// logotype.png is 560x48.
const LOGOTYPE_EXACT_WIDTH: f32 = 560.0 * LOGOTYPE_HEIGHT / 48.0;

pub struct SplashWindow {
    background: Rgba,
    icon: Option<Arc<Image>>,
    logotype: Arc<Image>,
}

pub fn open(cx: &mut App) -> Option<WindowHandle<SplashWindow>> {
    let theme = Theme::for_theme_name(&preferences::get().theme_name);
    let opened = open_border_only(cx, "SplashWindow", CLIENT_SIZE, |_, cx| {
        cx.new(|_| SplashWindow { background: theme.background, icon: app_icon(), logotype: logotype(theme.is_dark_mode) })
    });
    opened.inspect_err(|e| log::error!("Failed to open the splash window: {e:#}")).ok()
}

/// A `WindowDecorations="BorderOnly"` window that cannot be resized: `client` inside the 1 px
/// border Windows keeps, centred in the screen's work area. The view pads itself by `BORDER`.
pub fn open_border_only<V: 'static + Render>(
    cx: &mut App,
    title: &'static str,
    client: (f32, f32),
    build: impl FnOnce(&mut Window, &mut App) -> gpui::Entity<V>,
) -> anyhow::Result<WindowHandle<V>> {
    let outer = size(px(client.0 + 2.0 * BORDER), px(client.1 + 2.0 * BORDER));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.0), px(0.0)), size: outer })),
        // A title bar keeps gpui from insetting the client area for resize borders; the native
        // style below takes it off again.
        titlebar: Some(TitlebarOptions { title: Some(title.into()), appears_transparent: false, traffic_light_position: None }),
        show: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        let hwnd = modal::native_handle(window);
        let frame = Rect { left: 0, top: 0, right: f32::from(outer.width) as i32, bottom: f32::from(outer.height) as i32 };
        let (x, y) = modal::work_area(hwnd).map_or((0, 0), |area| modal::centered_origin(area, frame));
        native::show_borderless(hwnd, Rect { left: x, top: y, right: x + frame.right, bottom: y + frame.bottom });
        build(window, cx)
    })
}

impl Render for SplashWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let icon = match &self.icon {
            Some(icon) => img(ImageSource::Image(icon.clone())).size(px(ICON_SIZE)).into_any_element(),
            None => div().size(px(ICON_SIZE)).into_any_element(),
        };
        let icon_left = (CLIENT_SIZE.0 - ICON_SIZE) / 2.0;
        // Measured on the original: the 186.67 px image is centred at 106.67, which lands on 107.
        let logotype_left = ((CLIENT_SIZE.0 - LOGOTYPE_EXACT_WIDTH) / 2.0).round();
        let client = div()
            .relative()
            .size_full()
            .child(div().absolute().left(px(icon_left)).top(px(ICON_TOP)).child(icon))
            .child(
                div()
                    .absolute()
                    .left(px(logotype_left))
                    .top(px(LOGOTYPE_TOP))
                    .child(img(ImageSource::Image(self.logotype.clone())).w(px(LOGOTYPE_WIDTH)).h(px(LOGOTYPE_HEIGHT))),
            );
        div().size_full().p(px(BORDER)).bg(self.background).child(client)
    }
}

#[cfg(windows)]
mod native {
    use super::super::dialogs::modal::{NativeHandle, Rect};

    const GWL_STYLE: i32 = -16;
    const WS_POPUP: isize = 0x8000_0000u32 as i32 as isize;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    const SWP_SHOWWINDOW: u32 = 0x0040;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowLongPtrW(hwnd: NativeHandle, index: i32, value: isize) -> isize;
        fn SetWindowPos(hwnd: NativeHandle, after: NativeHandle, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(hwnd: NativeHandle, attribute: u32, value: *const u32, size: u32) -> i32;
    }

    /// `WindowDecorations="BorderOnly"`: no title bar, the rounded corners and the border of a
    /// Windows 11 window, at `rect`.
    pub fn show_borderless(hwnd: NativeHandle, rect: Rect) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, WS_POPUP);
            DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND, 4);
            SetWindowPos(hwnd, 0, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW);
        }
    }
}

#[cfg(not(windows))]
mod native {
    use super::super::dialogs::modal::{NativeHandle, Rect};

    pub fn show_borderless(_: NativeHandle, _: Rect) {}
}

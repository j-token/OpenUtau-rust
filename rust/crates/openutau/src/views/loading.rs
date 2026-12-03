//! `LoadingWindow`: the icon over "Loading...", modal over the window that waits for a slow
//! step, centred on the screen.

use std::sync::Arc;
use std::time::Duration;

use futures::future::Either;
use gpui::{div, img, prelude::*, px, AnyWindowHandle, App, AsyncApp, Context, Image, ImageSource, Task, Window, WindowHandle};

use super::dialogs::modal;
use super::dialogs::updater::app_icon;
use super::dialogs::widgets::{centered, label, text_line_height, text_width, Look, FONT_SIZE};
use super::splash::{open_border_only, BORDER};
use crate::theme::UiFont;

/// `MinWidth` and `MinHeight`, which the content stays inside.
const CLIENT_SIZE: (f32, f32) = (300.0, 150.0);
const ICON_SIZE: f32 = 80.0;
const ICON_TOP: f32 = 20.0;
/// The text's `Margin="0,110,0,10"`; it is centred in what is left.
const TEXT_MARGIN: (f32, f32) = (110.0, 10.0);
const TEXT: &str = "Loading...";

pub struct LoadingWindow {
    look: Look,
    icon: Option<Arc<Image>>,
}

/// `BeginLoadingImmediate`: shows the window over `owner`, which takes no input until [`close`].
pub fn open(owner: &Window, cx: &mut App, look: Look) -> Option<WindowHandle<LoadingWindow>> {
    let owner = modal::native_handle(owner);
    let opened = open_border_only(cx, "Loading", CLIENT_SIZE, |window, cx| {
        modal::set_modal_owner(modal::native_handle(window), owner);
        cx.new(|_| LoadingWindow { look, icon: app_icon() })
    });
    opened.inspect_err(|e| log::error!("Failed to open the loading window: {e:#}")).ok()
}

/// `BeginLoading` around `task`: the window shows over `owner` once the task has run for
/// 250 ms, and closes when it ends.
pub async fn load_for<T: Unpin>(owner: AnyWindowHandle, look: Look, task: Task<T>, cx: &mut AsyncApp) -> T {
    let delay = cx.background_executor().timer(Duration::from_millis(250));
    let task = match futures::future::select(task, delay).await {
        Either::Left((value, _)) => return value,
        Either::Right((_, task)) => task,
    };
    let loading = cx.update(|cx| owner.update(cx, |_, window, cx| open(window, cx, look)).ok().flatten()).ok().flatten();
    let value = task.await;
    if let Some(loading) = loading {
        let _ = cx.update(|cx| close(loading, cx));
    }
    value
}

/// `EndLoading`. The owner stays disabled when a dialog opened while loading has taken it over.
pub fn close(handle: WindowHandle<LoadingWindow>, cx: &mut App) {
    let mut owner = 0;
    let _ = handle.update(cx, |_, window, _| {
        let loading = modal::native_handle(window);
        owner = modal::owner(loading);
        // The window goes only after this update, so `restore_owner` still finds it as the
        // owner's enabled popup and would leave the owner disabled.
        modal::release_owner(loading);
        window.remove_window();
    });
    modal::restore_owner(owner);
}

impl Render for LoadingWindow {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = self.look.theme;
        let icon = match &self.icon {
            Some(icon) => img(ImageSource::Image(icon.clone())).size(px(ICON_SIZE)).into_any_element(),
            None => div().size(px(ICON_SIZE)).into_any_element(),
        };
        let text_room = CLIENT_SIZE.1 - TEXT_MARGIN.0 - TEXT_MARGIN.1;
        let text_top = TEXT_MARGIN.0 + centered(text_room, text_line_height(TEXT, FONT_SIZE));
        // Avalonia floors the text's centred offset; flex centring would round it.
        let text_left = ((CLIENT_SIZE.0 - text_width(window, TEXT, FONT_SIZE, self.look.family)) / 2.0).floor();
        let client = div()
            .relative()
            .size_full()
            .child(div().absolute().left(px((CLIENT_SIZE.0 - ICON_SIZE) / 2.0)).top(px(ICON_TOP)).child(icon))
            .child(div().absolute().left(px(text_left)).top(px(text_top)).child(label(TEXT, FONT_SIZE, theme.foreground)));
        div().size_full().p(px(BORDER)).bg(theme.background).ui_font(self.look.family).child(client)
    }
}

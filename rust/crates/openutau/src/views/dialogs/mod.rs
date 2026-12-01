//! The dialogs and secondary windows of `OpenUtau/Views`, one module per dialog.

pub mod data_grid;
pub mod expressions_dialog;
pub mod lyrics_dialog;
pub mod message_box;
pub mod modal;
pub mod oto_plot;
pub mod preferences;
pub mod remap_time_axis;
pub mod singer_setup;
pub mod singers;
pub mod text_box;
pub mod track_settings;
pub mod type_in;
pub mod widgets;

use gpui::{px, size, App, AppContext, Bounds, Context, Render, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions};

pub use modal::Placement;

pub struct DialogOptions<'a> {
    pub title: &'a str,
    /// The client size of the XAML `Width` and `Height`.
    pub size: (f32, f32),
    pub resizable: bool,
    /// The XAML `WindowStartupLocation`.
    pub placement: Placement,
}

/// `ShowDialog(owner)`: opens a dialog that keeps the input from `owner` until it closes.
pub fn open_dialog<V: Render + 'static>(
    owner: &Window,
    cx: &mut App,
    options: DialogOptions,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Option<WindowHandle<V>> {
    open_owned(owner, cx, options, true, build)
}

/// `Show(owner)`: opens a window that stays above `owner` and leaves it usable.
pub fn open_window<V: Render + 'static>(
    owner: &Window,
    cx: &mut App,
    options: DialogOptions,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Option<WindowHandle<V>> {
    open_owned(owner, cx, options, false, build)
}

fn open_owned<V: Render + 'static>(
    owner: &Window,
    cx: &mut App,
    options: DialogOptions,
    modal: bool,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Option<WindowHandle<V>> {
    let (width, height) = options.size;
    let title = options.title;
    let owner_handle = modal::native_handle(owner);
    let display = owner.display(cx).map(|display| display.id());
    let bounds = Bounds::centered(display, size(px(width), px(height)), cx);
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.to_string().into()), ..Default::default() }),
        is_resizable: options.resizable,
        is_minimizable: true,
        window_min_size: Some(size(px(width.min(300.0)), px(height.min(120.0)))),
        display_id: display,
        ..Default::default()
    };
    let opened = cx.open_window(window_options, |window, cx| {
        let view = cx.new(|cx| build(window, cx));
        if modal {
            cx.observe_release(&view, move |_, _| modal::restore_owner(owner_handle)).detach();
        }
        on_closing(window, cx, |_, _| {});
        view
    });
    match opened {
        Ok(handle) => {
            let placement = options.placement;
            let _ = handle.update(cx, |_, window, _| {
                modal::show_dialog(modal::native_handle(window), owner_handle, placement, modal)
            });
            Some(handle)
        }
        Err(e) => {
            log::error!("Failed to open the {title} dialog: {e:#}");
            None
        }
    }
}

/// Runs `closing` when the title bar's close button closes the dialog.
pub fn on_closing(window: &mut Window, cx: &mut App, closing: impl Fn(&mut Window, &mut App) + 'static) {
    window.on_window_should_close(cx, move |window, cx| {
        modal::release_owner(modal::native_handle(window));
        closing(window, cx);
        true
    });
}

/// Closes a dialog from one of its buttons or keys.
pub fn close(window: &mut Window) {
    modal::release_owner(modal::native_handle(window));
    window.remove_window();
}

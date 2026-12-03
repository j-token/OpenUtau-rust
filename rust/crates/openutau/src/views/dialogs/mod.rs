//! The dialogs and secondary windows of `OpenUtau/Views`, one module per dialog.

pub mod data_grid;
pub mod color_picker;
pub mod daw_integration;
pub mod developer_window;
pub mod drop_down;
pub mod ds_script_export;
pub mod edit_subbanks;
pub mod exe_setup;
pub mod expressions_dialog;
pub mod frq_regen;
pub mod graph_editor;
pub mod lyrics_dialog;
pub mod lyrics_replace;
pub mod merge_voicebank;
pub mod message_box;
pub mod mix_fx;
pub mod modal;
pub mod note_defaults;
pub mod oto_plot;
pub mod package_manager;
pub mod paste_params;
pub mod phonemizer_installer;
pub mod phonetic_assistant;
pub mod preferences;
pub mod remap_time_axis;
pub mod singer_publish;
pub mod singer_setup;
pub mod singers;
pub mod slider_dialog;
pub mod text_box;
pub mod theme_editor;
pub mod time_signature;
pub mod track_color;
pub mod track_settings;
pub mod transcribe;
pub mod type_in;
pub mod updater;
pub mod voice_color_mapping;
pub mod widgets;
pub mod yaml_editor;
pub mod yaml_validator;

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
    open_owned(Some(owner), cx, options, Attachment::Modal, build)
}

/// `Show()` of a `Topmost` window without an owner.
pub fn open_topmost<V: Render + 'static>(
    cx: &mut App,
    options: DialogOptions,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Option<WindowHandle<V>> {
    open_owned(None, cx, options, Attachment::Topmost, build)
}

/// `Show(owner)`: opens a window that stays above `owner` and leaves it usable.
pub fn open_window<V: Render + 'static>(
    owner: &Window,
    cx: &mut App,
    options: DialogOptions,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Option<WindowHandle<V>> {
    open_owned(Some(owner), cx, options, Attachment::Owned, build)
}

/// `Show()` without an owner: a window of its own that `opener`'s window can cover, opened on
/// `opener`'s screen.
pub fn open_unowned<V: Render + 'static>(
    opener: &Window,
    cx: &mut App,
    options: DialogOptions,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Option<WindowHandle<V>> {
    open_owned(Some(opener), cx, options, Attachment::Unowned, build)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Attachment {
    Modal,
    Owned,
    Topmost,
    Unowned,
}

fn open_owned<V: Render + 'static>(
    owner: Option<&Window>,
    cx: &mut App,
    options: DialogOptions,
    attachment: Attachment,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> Option<WindowHandle<V>> {
    let (width, height) = options.size;
    let title = options.title;
    let modal = attachment == Attachment::Modal;
    let owner_handle = owner.map_or(0, modal::native_handle);
    let display = owner.and_then(|owner| owner.display(cx)).map(|display| display.id());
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
        crate::pointer_leave::end_hovers_when_pointer_leaves(window);
        view
    });
    match opened {
        Ok(handle) => {
            let placement = options.placement;
            let dark = crate::theme::Theme::for_theme_name(&openutau_core::util::preferences::get().theme_name).is_dark_mode;
            let _ = handle.update(cx, |_, window, _| {
                // The title bar follows the app's theme, not the system's, as Avalonia's does.
                if let Some(native) = crate::window_layout::native_window(window) {
                    crate::window_layout::set_dark_title_bar(native, dark);
                }
                let dialog = modal::native_handle(window);
                match attachment {
                    Attachment::Topmost => modal::show_topmost(dialog),
                    Attachment::Unowned => modal::center_in_work_area(dialog),
                    Attachment::Modal | Attachment::Owned => modal::show_dialog(dialog, owner_handle, placement, modal),
                }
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

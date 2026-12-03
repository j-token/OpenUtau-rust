//! The open list of a combo box in its own borderless window, as Avalonia's `Popup` shows it:
//! the list can reach past the dialog's edges, opens below the combo or above it when the
//! screen has no room below, and leaves the dialog active while the pointer is in the list.
//!
//! A dialog describes its open list on every render and passes `None` when none is open;
//! [`sync`] opens, refreshes, moves and closes the window to match.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    div, point, prelude::*, px, size, AnyElement, AnyWindowHandle, App, Bounds, Context, Pixels, SharedString, Subscription, TitlebarOptions,
    Window, WindowBounds, WindowHandle, WindowKind, WindowOptions,
};

use super::modal::{self, NativeHandle, Rect};
use super::widgets::{combo_drop_down, Look, CONTROL_HEIGHT, FONT_SIZE};
use crate::theme::UiFont;

/// Fluent's `ComboBox.MaxDropDownHeight`.
pub const MAX_HEIGHT: f32 = 504.0;

/// Builds the list each time its window renders. Clicks in it run in the list's window.
pub type DropDownContent = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// Where the window opens against its anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupPlacement {
    /// A combo box's list: below, left edges aligned.
    Below,
    /// A flyout with `Placement="Top"`: above, centred, below when there is no room above.
    AboveCentred,
}

pub struct DropDown {
    /// The combo box, in the dialog's window.
    pub anchor: Bounds<Pixels>,
    pub placement: PopupPlacement,
    pub size: gpui::Size<Pixels>,
    pub look: Look,
    pub content: DropDownContent,
    /// Runs when the list closes without a choice: the dialog lost the activation.
    pub on_dismiss: Rc<dyn Fn(&mut App)>,
}

/// The list of a plain combo box: `items` in 20 px rows, at most `max_height` tall with the
/// rest scrolled. `on_select` runs with the dialog's window, not the list's.
pub fn combo_list(
    owner: &Window,
    anchor: Bounds<Pixels>,
    items: Vec<SharedString>,
    selected: Option<usize>,
    max_height: f32,
    look: Look,
    on_select: Rc<dyn Fn(usize, &mut Window, &mut App)>,
    on_dismiss: Rc<dyn Fn(&mut App)>,
) -> DropDown {
    let width = f32::from(anchor.size.width);
    let height = (items.len() as f32 * CONTROL_HEIGHT + 2.0).min(max_height);
    let on_select = in_owner(owner, on_select);
    let content: DropDownContent = Rc::new(move |_, _| {
        let list = combo_drop_down(&items, selected, width, &look, on_select.clone());
        div().id("drop-down").size_full().overflow_y_scroll().child(list).into_any_element()
    });
    DropDown { anchor, placement: PopupPlacement::Below, size: size(px(width), px(height)), look, content, on_dismiss }
}

/// A dismiss handler that closes the dialog's list with `close` and renders the dialog again.
pub fn on_dismiss<V: 'static>(cx: &Context<V>, close: impl Fn(&mut V) + 'static) -> Rc<dyn Fn(&mut App)> {
    let entity = cx.entity().downgrade();
    Rc::new(move |cx| {
        let _ = entity.update(cx, |this, cx| {
            close(this);
            cx.notify();
        });
    })
}

/// `on_select` as the list's rows call it, run with the dialog's window once the click is done.
pub fn in_owner(owner: &Window, on_select: Rc<dyn Fn(usize, &mut Window, &mut App)>) -> Rc<dyn Fn(usize, &mut Window, &mut App)> {
    let owner = owner.window_handle();
    Rc::new(move |index, _, cx| {
        let on_select = on_select.clone();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |_, window, cx| on_select(index, window, cx));
        });
    })
}

struct DropDownView {
    look: Look,
    content: DropDownContent,
}

impl Render for DropDownView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        div()
            .size_full()
            .bg(look.theme.background)
            .text_color(look.theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .child((self.content)(window, cx))
    }
}

enum Slot {
    Opening(Rect),
    Open { handle: WindowHandle<DropDownView>, hwnd: NativeHandle, rect: Rect, _activation: Subscription },
}

thread_local! {
    /// The open list of each dialog, by the dialog's native window.
    static OPEN: RefCell<HashMap<NativeHandle, Slot>> = RefCell::new(HashMap::new());
}

/// Makes the dialog's list window match `drop_down`.
pub fn sync<V: 'static>(window: &mut Window, cx: &mut Context<V>, drop_down: Option<DropDown>) {
    let owner = modal::native_handle(window);
    if owner == 0 {
        return;
    }
    let Some(drop_down) = drop_down else {
        if let Some(Slot::Open { handle, .. }) = OPEN.with(|open| open.borrow_mut().remove(&owner)) {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
        return;
    };
    let rect = screen_rect(window, owner, &drop_down);
    let current = OPEN.with(|open| match open.borrow().get(&owner) {
        Some(Slot::Opening(_)) => Some(None),
        Some(Slot::Open { handle, rect: placed, .. }) => Some(Some((*handle, *placed))),
        None => None,
    });
    match current {
        Some(None) => OPEN.with(|open| {
            open.borrow_mut().insert(owner, Slot::Opening(rect));
        }),
        Some(Some((handle, placed))) => {
            let DropDown { look, content, .. } = drop_down;
            if placed != rect {
                OPEN.with(|open| {
                    if let Some(Slot::Open { rect: stored, .. }) = open.borrow_mut().get_mut(&owner) {
                        *stored = rect;
                    }
                });
            }
            cx.defer(move |cx| {
                let updated = handle.update(cx, |view, window, cx| {
                    (view.look, view.content) = (look, content);
                    if placed != rect {
                        native::place(modal::native_handle(window), rect);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    OPEN.with(|open| open.borrow_mut().remove(&owner));
                }
            });
        }
        None => {
            OPEN.with(|open| open.borrow_mut().insert(owner, Slot::Opening(rect)));
            let owner_window = window.window_handle();
            let on_dismiss = drop_down.on_dismiss.clone();
            // The dialog is mid-update in this callback, so the dismissal waits until it is done.
            let activation = cx.observe_window_activation(window, move |_, window, cx| {
                let list_took_activation = OPEN.with(|open| match open.borrow().get(&owner) {
                    Some(Slot::Open { hwnd, .. }) => native::foreground() == *hwnd,
                    _ => false,
                });
                if !window.is_window_active() && !list_took_activation {
                    let on_dismiss = on_dismiss.clone();
                    cx.defer(move |cx| on_dismiss(cx));
                }
            });
            cx.defer(move |cx| open_list(cx, owner, owner_window, drop_down, activation));
        }
    }
}

fn open_list(cx: &mut App, owner: NativeHandle, owner_window: AnyWindowHandle, drop_down: DropDown, activation: Subscription) {
    let Some(rect) = OPEN.with(|open| match open.borrow().get(&owner) {
        Some(Slot::Opening(rect)) => Some(*rect),
        _ => None,
    }) else {
        return;
    };
    let display = owner_window.update(cx, |_, window, cx| window.display(cx).map(|d| d.id())).ok().flatten();
    let DropDown { size, look, content, .. } = drop_down;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.0), px(0.0)), size })),
        titlebar: Some(TitlebarOptions { title: None, appears_transparent: false, traffic_light_position: None }),
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: display,
        ..Default::default()
    };
    match cx.open_window(options, move |_, cx| cx.new(|_| DropDownView { look, content })) {
        Ok(handle) => {
            let hwnd = handle
                .update(cx, |_, window, _| {
                    crate::pointer_leave::end_hovers_when_pointer_leaves(window);
                    modal::native_handle(window)
                })
                .unwrap_or(0);
            native::show(hwnd, owner, rect);
            OPEN.with(|open| open.borrow_mut().insert(owner, Slot::Open { handle, hwnd, rect, _activation: activation }));
        }
        Err(e) => {
            log::error!("Failed to open a drop down: {e:#}");
            OPEN.with(|open| open.borrow_mut().remove(&owner));
        }
    }
}

/// The list's place on the screen, in physical pixels.
fn screen_rect(window: &Window, owner: NativeHandle, drop_down: &DropDown) -> Rect {
    let scale = window.scale_factor();
    let physical = |v: Pixels| (f32::from(v) * scale).round() as i32;
    let (left, top) = native::client_origin(owner);
    let anchor = Rect {
        left: left + physical(drop_down.anchor.origin.x),
        top: top + physical(drop_down.anchor.origin.y),
        right: left + physical(drop_down.anchor.origin.x + drop_down.anchor.size.width),
        bottom: top + physical(drop_down.anchor.origin.y + drop_down.anchor.size.height),
    };
    let (width, height) = (physical(drop_down.size.width), physical(drop_down.size.height));
    let work = modal::work_area(owner).unwrap_or(Rect { left: i32::MIN / 2, top: i32::MIN / 2, right: i32::MAX / 2, bottom: i32::MAX / 2 });
    let (x, y) = match drop_down.placement {
        PopupPlacement::Below => place(anchor, (width, height), work),
        PopupPlacement::AboveCentred => place_above_centred(anchor, (width, height), work),
    };
    Rect { left: x, top: y, right: x + width, bottom: y + height }
}

fn place_above_centred(anchor: Rect, (width, height): (i32, i32), work: Rect) -> (i32, i32) {
    let centred = anchor.left + (anchor.right - anchor.left - width) / 2;
    let x = centred.min(work.right - width).max(work.left);
    let y = if anchor.top - height >= work.top {
        anchor.top - height
    } else if anchor.bottom + height <= work.bottom {
        anchor.bottom
    } else {
        work.top
    };
    (x, y)
}

/// Avalonia's bottom placement with its flip and slide adjustments: below the combo when the
/// list fits there, above it when it fits there, otherwise pushed up until it fits, and slid
/// sideways to stay on the screen.
fn place(anchor: Rect, (width, height): (i32, i32), work: Rect) -> (i32, i32) {
    let x = anchor.left.min(work.right - width).max(work.left);
    let y = if anchor.bottom + height <= work.bottom {
        anchor.bottom
    } else if anchor.top - height >= work.top {
        anchor.top - height
    } else {
        (work.bottom - height).max(work.top)
    };
    (x, y)
}

#[cfg(windows)]
mod native {
    use super::{NativeHandle, Rect};

    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;
    const GWLP_HWNDPARENT: i32 = -8;
    const WS_POPUP: isize = 0x8000_0000u32 as i32 as isize;
    const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    const WS_EX_TOPMOST: isize = 0x0000_0008;
    const HWND_TOPMOST: NativeHandle = -1;
    const WM_MOUSEACTIVATE: u32 = 0x0021;
    const MA_NOACTIVATE: isize = 3;
    const WM_SIZE: u32 = 0x0005;
    const SIZE_RESTORED: usize = 0;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    const SWP_SHOWWINDOW: u32 = 0x0040;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_DONOTROUND: u32 = 1;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowLongPtrW(hwnd: NativeHandle, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: NativeHandle, index: i32) -> isize;
        fn SetWindowPos(hwnd: NativeHandle, after: NativeHandle, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        fn ClientToScreen(hwnd: NativeHandle, point: *mut Point) -> i32;
        fn PostMessageW(hwnd: NativeHandle, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn GetForegroundWindow() -> NativeHandle;
    }

    pub fn foreground() -> NativeHandle {
        unsafe { GetForegroundWindow() }
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(hwnd: NativeHandle, attribute: u32, value: *const u32, size: u32) -> i32;
    }

    type SubclassProc = unsafe extern "system" fn(NativeHandle, u32, usize, isize, usize, usize) -> isize;

    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(hwnd: NativeHandle, proc: SubclassProc, id: usize, data: usize) -> i32;
        fn DefSubclassProc(hwnd: NativeHandle, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    /// Clicks in the list leave the dialog active, as Avalonia's popups answer
    /// `WM_MOUSEACTIVATE`. `WS_EX_NOACTIVATE` would do the same but also hides the window from
    /// tools that list a dialog's owned windows.
    unsafe extern "system" fn no_mouse_activation(hwnd: NativeHandle, msg: u32, wparam: usize, lparam: isize, _: usize, _: usize) -> isize {
        if msg == WM_MOUSEACTIVATE {
            return MA_NOACTIVATE;
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    pub fn client_origin(hwnd: NativeHandle) -> (i32, i32) {
        let mut point = Point { x: 0, y: 0 };
        unsafe { ClientToScreen(hwnd, &mut point) };
        (point.x, point.y)
    }

    /// Turns the window gpui made into a frameless, square-cornered popup owned by `owner`
    /// that never takes the activation, and shows it at `rect`.
    pub fn show(hwnd: NativeHandle, owner: NativeHandle, rect: Rect) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner);
            SetWindowLongPtrW(hwnd, GWL_STYLE, WS_POPUP);
            let extended = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, extended | WS_EX_TOOLWINDOW);
            SetWindowSubclass(hwnd, no_mouse_activation, 1, 0);
            DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_DONOTROUND, 4);
            // Over a topmost owner, such as the theme editor, the popup has to be topmost too.
            let owner_is_topmost = GetWindowLongPtrW(owner, GWL_EXSTYLE) & WS_EX_TOPMOST != 0;
            let after = if owner_is_topmost { HWND_TOPMOST } else { 0 };
            SetWindowPos(hwnd, after, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW);
        }
        post_size(hwnd, rect);
    }

    pub fn place(hwnd: NativeHandle, rect: Rect) {
        if hwnd == 0 {
            return;
        }
        unsafe { SetWindowPos(hwnd, 0, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE) };
        post_size(hwnd, rect);
    }

    /// gpui drops the `WM_SIZE` that `SetWindowPos` sends while the app is mid-update, which
    /// every caller here is, and would keep drawing at the hidden window's first size. The
    /// posted copy arrives from the message loop, after the update.
    fn post_size(hwnd: NativeHandle, rect: Rect) {
        let (width, height) = ((rect.right - rect.left) as u16 as isize, (rect.bottom - rect.top) as u16 as isize);
        unsafe { PostMessageW(hwnd, WM_SIZE, SIZE_RESTORED, (height << 16) | width) };
    }
}

#[cfg(not(windows))]
mod native {
    use super::{NativeHandle, Rect};

    pub fn client_origin(_: NativeHandle) -> (i32, i32) {
        (0, 0)
    }
    pub fn show(_: NativeHandle, _: NativeHandle, _: Rect) {}
    pub fn place(_: NativeHandle, _: Rect) {}
    pub fn foreground() -> NativeHandle {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect { left: 0, top: 0, right: 1920, bottom: 1032 };

    #[test]
    fn a_list_that_fits_opens_below_the_combo() {
        let combo = Rect { left: 100, top: 400, right: 248, bottom: 420 };

        assert_eq!(place(combo, (148, 504), WORK), (100, 420));
    }

    #[test]
    fn a_list_with_no_room_below_flips_above_the_combo() {
        let combo = Rect { left: 100, top: 700, right: 248, bottom: 720 };

        assert_eq!(place(combo, (148, 504), WORK), (100, 196));
    }

    #[test]
    fn a_list_with_room_on_neither_side_is_pushed_up_to_fit() {
        let combo = Rect { left: 1850, top: 300, right: 1998, bottom: 320 };

        assert_eq!(place(combo, (148, 900), WORK), (1772, 132));
    }
}

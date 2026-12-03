//! What `Window.ShowDialog(owner)` does that gpui has no option for: the dialog is owned by
//! the window that opened it, the owner takes no input until the dialog closes, and the
//! dialog starts centred on the owner or on the owner's screen.
//!
//! gpui creates every window without an owner, so this is done on the native window after
//! it opens. Positions use the visible frame (DWM extended frame bounds), which is what
//! Avalonia centres, because the invisible resize borders differ between resizable and
//! fixed windows.

use gpui::Window;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    CenterScreen,
    CenterOwner,
}

/// A native window handle, or 0 where there is none.
pub type NativeHandle = isize;

pub fn native_handle(window: &Window) -> NativeHandle {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        #[cfg(windows)]
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
        _ => 0,
    }
}

/// `left, top, right, bottom` in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(C)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    fn width(&self) -> i32 {
        self.right - self.left
    }

    fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

/// The top left corner that centres a `frame` sized window in `area`, as Avalonia's
/// `PixelRect.CenterRect` rounds it.
pub fn centered_origin(area: Rect, frame: Rect) -> (i32, i32) {
    let x = area.left + (area.width() - frame.width()) / 2;
    let y = area.top + (area.height() - frame.height()) / 2;
    (x, y)
}

/// Makes `dialog` an owned window of `owner`, modal when `modal` is set, and moves it to its
/// start position. An owned window stays above its owner and closes with it, as `Show(owner)`
/// does.
pub fn show_dialog(dialog: NativeHandle, owner: NativeHandle, placement: Placement, modal: bool) {
    if dialog == 0 || owner == 0 {
        return;
    }
    if modal {
        set_modal_owner(dialog, owner);
    } else {
        native::set_owner(dialog, owner);
    }
    let (Some(dialog_visible), Some(owner_visible)) = (native::visible_frame(dialog), native::visible_frame(owner)) else {
        return;
    };
    let border = native::resize_border();
    let owner_frame = avalonia_frame(owner_visible, border);
    let area = match placement {
        Placement::CenterOwner => owner_frame,
        Placement::CenterScreen => native::work_area(owner).unwrap_or(owner_frame),
    };
    let (x, y) = centered_origin(area, avalonia_frame(dialog_visible, border));
    native::move_visible_frame(dialog, dialog_visible, x + border, y);
}

/// `Show()` without an owner and `Topmost="True"`: the window stays above every other window,
/// centred in its screen's work area as `CenterOwner` falls back to without an owner.
pub fn show_topmost(window: NativeHandle) {
    if window == 0 {
        return;
    }
    native::set_topmost(window);
    center_in_work_area(window);
}

/// `WindowStartupLocation="CenterScreen"` of a window shown without an owner.
pub fn center_in_work_area(window: NativeHandle) {
    if window == 0 {
        return;
    }
    let (Some(visible), Some(area)) = (native::visible_frame(window), native::work_area(window)) else {
        return;
    };
    let border = native::resize_border();
    let (x, y) = centered_origin(area, avalonia_frame(visible, border));
    native::move_visible_frame(window, visible, x + border, y);
}

/// `ShowToolWindow` of a window already open: back from the taskbar if minimized, then active.
pub fn bring_to_front(window: NativeHandle) {
    if window == 0 {
        return;
    }
    native::restore_if_minimized(window);
    native::activate(window);
}

/// Makes `dialog` an owned window of `owner` that takes the owner's input until it closes,
/// without moving it.
pub fn set_modal_owner(dialog: NativeHandle, owner: NativeHandle) {
    if dialog == 0 || owner == 0 {
        return;
    }
    native::set_owner(dialog, owner);
    // A dialog opened by a press: disabling the owner takes its mouse capture, so the release
    // would never reach it and its drag state would swallow the next press. It gets the
    // release now, where Avalonia reports the lost capture.
    native::release_captured_buttons(owner);
    native::enable(owner, false);
}

pub fn owner(dialog: NativeHandle) -> NativeHandle {
    if dialog == 0 { 0 } else { native::owner(dialog) }
}

/// The rectangle Avalonia centres: the visible frame with the invisible resize border on the
/// left, right and bottom, which its windows have even when they cannot be resized.
pub fn avalonia_frame(visible: Rect, border: i32) -> Rect {
    Rect { left: visible.left - border, top: visible.top, right: visible.right + border, bottom: visible.bottom + border }
}

/// The work area of the screen `window` is on, in screen pixels.
pub fn work_area(window: NativeHandle) -> Option<Rect> {
    native::work_area(window)
}

/// Gives the input back to the owner of `dialog`. Call it before the dialog window goes,
/// so Windows activates the owner instead of another application.
pub fn release_owner(dialog: NativeHandle) {
    if dialog == 0 {
        return;
    }
    let owner = native::owner(dialog);
    if owner != 0 {
        native::enable(owner, true);
    }
}

/// The safety net after the dialog window is gone: input back to `owner` and owner active,
/// unless the dialog's result opened another dialog on the same owner.
pub fn restore_owner(owner: NativeHandle) {
    if owner != 0 && !native::has_enabled_popup(owner) {
        native::enable(owner, true);
        native::activate(owner);
    }
}

#[cfg(windows)]
mod native {
    use super::{NativeHandle, Rect};

    const GWLP_HWNDPARENT: i32 = -8;
    const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
    const MONITOR_DEFAULTTONEAREST: u32 = 2;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;
    const VK_MBUTTON: i32 = 0x04;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_MBUTTONUP: u32 = 0x0208;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct MonitorInfo {
        size: u32,
        monitor: Rect,
        work: Rect,
        flags: u32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnableWindow(hwnd: NativeHandle, enable: i32) -> i32;
        fn SetWindowLongPtrW(hwnd: NativeHandle, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: NativeHandle, index: i32) -> isize;
        fn GetWindowRect(hwnd: NativeHandle, rect: *mut Rect) -> i32;
        fn SetWindowPos(hwnd: NativeHandle, after: NativeHandle, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        fn SetForegroundWindow(hwnd: NativeHandle) -> i32;
        fn GetWindow(hwnd: NativeHandle, command: u32) -> NativeHandle;
        fn GetSystemMetrics(index: i32) -> i32;
        fn MonitorFromWindow(hwnd: NativeHandle, flags: u32) -> isize;
        fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
        fn GetCapture() -> NativeHandle;
        fn GetCursorPos(point: *mut Point) -> i32;
        fn ScreenToClient(hwnd: NativeHandle, point: *mut Point) -> i32;
        fn GetAsyncKeyState(key: i32) -> i16;
        fn PostMessageW(hwnd: NativeHandle, message: u32, wparam: usize, lparam: isize) -> i32;
        fn IsIconic(hwnd: NativeHandle) -> i32;
        fn ShowWindow(hwnd: NativeHandle, command: i32) -> i32;
    }

    pub fn restore_if_minimized(hwnd: NativeHandle) {
        const SW_RESTORE: i32 = 9;
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
        }
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmGetWindowAttribute(hwnd: NativeHandle, attribute: u32, value: *mut Rect, size: u32) -> i32;
    }

    pub fn set_owner(dialog: NativeHandle, owner: NativeHandle) {
        unsafe { SetWindowLongPtrW(dialog, GWLP_HWNDPARENT, owner) };
    }

    pub fn set_topmost(hwnd: NativeHandle) {
        const HWND_TOPMOST: NativeHandle = -1;
        unsafe { SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE) };
    }

    pub fn owner(dialog: NativeHandle) -> NativeHandle {
        unsafe { GetWindowLongPtrW(dialog, GWLP_HWNDPARENT) }
    }

    pub fn enable(hwnd: NativeHandle, enabled: bool) {
        unsafe { EnableWindow(hwnd, enabled as i32) };
    }

    pub fn activate(hwnd: NativeHandle) {
        unsafe { SetForegroundWindow(hwnd) };
    }

    /// Posts the button-up of each button still held while `hwnd` has the mouse capture, at
    /// the pointer, as the window would get it from Windows.
    pub fn release_captured_buttons(hwnd: NativeHandle) {
        const BUTTON_RELEASES: [(i32, u32); 3] = [(VK_LBUTTON, WM_LBUTTONUP), (VK_RBUTTON, WM_RBUTTONUP), (VK_MBUTTON, WM_MBUTTONUP)];
        if unsafe { GetCapture() } != hwnd {
            return;
        }
        let mut pointer = Point { x: 0, y: 0 };
        if unsafe { GetCursorPos(&mut pointer) == 0 || ScreenToClient(hwnd, &mut pointer) == 0 } {
            return;
        }
        let position = ((pointer.y as u16 as isize) << 16) | pointer.x as u16 as isize;
        for (key, release) in BUTTON_RELEASES {
            let is_down = unsafe { GetAsyncKeyState(key) } < 0;
            if is_down {
                unsafe { PostMessageW(hwnd, release, 0, position) };
            }
        }
    }

    /// The invisible resize border of a sizable window: `SM_CXSIZEFRAME + SM_CXPADDEDBORDER`.
    pub fn resize_border() -> i32 {
        const SM_CXSIZEFRAME: i32 = 32;
        const SM_CXPADDEDBORDER: i32 = 92;
        unsafe { GetSystemMetrics(SM_CXSIZEFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER) }
    }

    pub fn has_enabled_popup(owner: NativeHandle) -> bool {
        const GW_ENABLEDPOPUP: u32 = 6;
        let popup = unsafe { GetWindow(owner, GW_ENABLEDPOPUP) };
        popup != 0 && popup != owner
    }

    pub fn visible_frame(hwnd: NativeHandle) -> Option<Rect> {
        let mut rect = Rect::default();
        let size = std::mem::size_of::<Rect>() as u32;
        let ok = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut rect, size) } == 0;
        ok.then_some(rect)
    }

    pub fn work_area(hwnd: NativeHandle) -> Option<Rect> {
        let mut info = MonitorInfo { size: std::mem::size_of::<MonitorInfo>() as u32, monitor: Rect::default(), work: Rect::default(), flags: 0 };
        let ok = unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &mut info)
        } != 0;
        ok.then_some(info.work)
    }

    /// Moves the window so its visible frame starts at `x, y`.
    pub fn move_visible_frame(hwnd: NativeHandle, visible: Rect, x: i32, y: i32) {
        let mut outer = Rect::default();
        if unsafe { GetWindowRect(hwnd, &mut outer) } == 0 {
            return;
        }
        let (left, top) = (x - (visible.left - outer.left), y - (visible.top - outer.top));
        unsafe { SetWindowPos(hwnd, 0, left, top, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
    }
}

#[cfg(not(windows))]
mod native {
    use super::{NativeHandle, Rect};

    pub fn set_owner(_: NativeHandle, _: NativeHandle) {}
    pub fn set_topmost(_: NativeHandle) {}
    pub fn owner(_: NativeHandle) -> NativeHandle {
        0
    }
    pub fn enable(_: NativeHandle, _: bool) {}
    pub fn activate(_: NativeHandle) {}
    pub fn restore_if_minimized(_: NativeHandle) {}
    pub fn release_captured_buttons(_: NativeHandle) {}
    pub fn has_enabled_popup(_: NativeHandle) -> bool {
        false
    }
    pub fn resize_border() -> i32 {
        0
    }
    pub fn visible_frame(_: NativeHandle) -> Option<Rect> {
        None
    }
    pub fn work_area(_: NativeHandle) -> Option<Rect> {
        None
    }
    pub fn move_visible_frame(_: NativeHandle, _: Rect, _: i32, _: i32) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_is_centred_in_the_work_area_with_the_odd_pixel_on_the_right() {
        let work_area = Rect { left: 0, top: 0, right: 1920, bottom: 1032 };
        let message_box = Rect { left: 0, top: 0, right: 302, bottom: 182 };

        assert_eq!(centered_origin(work_area, message_box), (809, 425));
    }

    #[test]
    fn message_box_sits_half_a_resize_border_above_the_work_area_centre() {
        let work_area = Rect { left: 0, top: 0, right: 1920, bottom: 1032 };
        let visible = Rect { left: 0, top: 0, right: 302, bottom: 182 };

        let (x, y) = centered_origin(work_area, avalonia_frame(visible, 8));

        assert_eq!((x + 8, y), (809, 421));
    }

    #[test]
    fn dialog_is_centred_on_its_owner() {
        let owner = Rect { left: 163, top: 156, right: 1365, bottom: 838 };
        let type_in = Rect { left: 0, top: 0, right: 322, bottom: 152 };

        assert_eq!(centered_origin(owner, type_in), (603, 421));
    }
}

//! Tools > Layout: `OnMenuLayoutReset` and `LayoutSplit` of MainWindow.axaml.cs. GPUI 0.2.2
//! cannot move or resize a window, so the windows are placed with Win32 on Windows.

use gpui::Window;

/// The items of the Layout menu. A split gives the main window 1/n of the primary screen's
/// height (`VSplit`) or width (`HSplit`), and the piano roll the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowLayout {
    Reset,
    VSplit(u8),
    HSplit(u8),
}

/// A native window handle, taken while the window is borrowed and used after.
#[derive(Clone, Copy)]
pub struct NativeWindow(isize);

pub fn native_window(window: &Window) -> Option<NativeWindow> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(NativeWindow(handle.hwnd.get())),
        _ => None,
    }
}

#[cfg(windows)]
pub fn apply(layout: WindowLayout, main: NativeWindow, piano_roll: Option<NativeWindow>) {
    match layout {
        WindowLayout::Reset => {
            win32::place(main, (0, 0), (1024.0, 576.0));
            if let Some(piano_roll) = piano_roll {
                win32::place(piano_roll, (100, 100), (1024.0, 576.0));
            }
        }
        WindowLayout::VSplit(n) => win32::split(main, piano_roll, None, Some(1.0 / n as f64)),
        WindowLayout::HSplit(n) => win32::split(main, piano_roll, Some(1.0 / n as f64), None),
    }
}

/// Avalonia draws the caption in the app's theme variant, while GPUI follows the system's
/// light or dark mode; this puts the app's back. GPUI sets the system's again only when that
/// changes.
#[cfg(windows)]
pub fn set_dark_title_bar(window: NativeWindow, dark: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    let enabled: i32 = dark.into();
    // SAFETY: the handle belongs to a live window and the value outlives the call.
    unsafe {
        DwmSetWindowAttribute(
            window.0 as windows_sys::Win32::Foundation::HWND,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &enabled as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

#[cfg(not(windows))]
pub fn set_dark_title_bar(_window: NativeWindow, _dark: bool) {}

/// Where Windows puts a window created with `CW_USEDEFAULT`, as Avalonia creates a window whose
/// XAML sets no size: the frame's top left in screen pixels and the client size in device
/// independent pixels. Windows cascades these positions from one window to the next.
#[cfg(windows)]
pub fn default_placement() -> Option<((i32, i32), (f64, f64))> {
    win32::default_placement()
}

#[cfg(not(windows))]
pub fn default_placement() -> Option<((i32, i32), (f64, f64))> {
    None
}

/// `WindowState = WindowState.Normal` for a minimized or maximized window.
#[cfg(windows)]
pub fn show_normal(window: NativeWindow) {
    win32::restore(window);
}

#[cfg(not(windows))]
pub fn show_normal(_window: NativeWindow) {}

/// Moves `window` to `position` in screen pixels with a client area of `client`.
#[cfg(windows)]
pub fn place(window: NativeWindow, position: (i32, i32), client: (f64, f64)) {
    win32::place(window, position, client);
}

#[cfg(not(windows))]
pub fn place(_window: NativeWindow, _position: (i32, i32), _client: (f64, f64)) {}

#[cfg(not(windows))]
pub fn apply(layout: WindowLayout, _main: NativeWindow, _piano_roll: Option<NativeWindow>) {
    log::info!("{layout:?} needs a window placement API this platform does not have here");
}

#[cfg(windows)]
mod win32 {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetClientRect, GetWindowRect, IsIconic, IsZoomed, SetWindowPos, ShowWindow, CW_USEDEFAULT, SWP_NOACTIVATE,
        SWP_NOZORDER, SW_RESTORE, WS_OVERLAPPEDWINDOW,
    };

    use super::NativeWindow;

    const DEFAULT_DPI: f64 = 96.0;

    fn hwnd(window: NativeWindow) -> HWND {
        window.0 as HWND
    }

    /// `WindowState = WindowState.Normal`.
    pub fn restore(window: NativeWindow) {
        let hwnd = hwnd(window);
        // SAFETY: the handle belongs to a live window of this thread.
        unsafe {
            if IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
        }
    }

    struct Frame {
        scale: f64,
        /// `FrameSize` and `ClientSize`, in device independent pixels.
        frame: (f64, f64),
        client: (f64, f64),
    }

    fn frame(window: NativeWindow) -> Option<Frame> {
        let hwnd = hwnd(window);
        let (mut outer, mut inner) = (RECT { left: 0, top: 0, right: 0, bottom: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
        // SAFETY: the handle belongs to a live window and the rectangles outlive the calls.
        let (ok, dpi) = unsafe { (GetWindowRect(hwnd, &mut outer) != 0 && GetClientRect(hwnd, &mut inner) != 0, GetDpiForWindow(hwnd)) };
        if !ok {
            return None;
        }
        let scale = if dpi == 0 { 1.0 } else { dpi as f64 / DEFAULT_DPI };
        let size = |r: &RECT| ((r.right - r.left) as f64 / scale, (r.bottom - r.top) as f64 / scale);
        Some(Frame { scale, frame: size(&outer), client: size(&inner) })
    }

    /// `Position` in physical pixels, then `Width` and `Height`, the client size in device
    /// independent pixels.
    pub fn place(window: NativeWindow, (x, y): (i32, i32), (width, height): (f64, f64)) {
        restore(window);
        let Some(frame) = frame(window) else {
            return;
        };
        let extra_width = ((frame.frame.0 - frame.client.0) * frame.scale).round();
        let extra_height = ((frame.frame.1 - frame.client.1) * frame.scale).round();
        let outer_width = (width.max(0.0) * frame.scale).round() + extra_width;
        let outer_height = (height.max(0.0) * frame.scale).round() + extra_height;
        // SAFETY: the handle belongs to a live window of this thread.
        unsafe {
            SetWindowPos(hwnd(window), null_mut(), x, y, outer_width as i32, outer_height as i32, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    /// Asks Windows by creating a hidden window of the built-in `STATIC` class.
    pub fn default_placement() -> Option<((i32, i32), (f64, f64))> {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: the class name is a null-terminated string that outlives the call, and the
        // window is destroyed before returning.
        let probe = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        if probe.is_null() {
            return None;
        }
        let mut outer = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: the probe window is alive until DestroyWindow.
        let has_rect = unsafe { GetWindowRect(probe, &mut outer) } != 0;
        let client = frame(NativeWindow(probe as isize)).map(|frame| frame.client);
        unsafe { DestroyWindow(probe) };
        client.filter(|_| has_rect).map(|client| ((outer.left, outer.top), client))
    }

    struct Screen {
        working_area: RECT,
        scaling: f64,
    }

    /// `Screens.Primary`.
    fn primary_screen() -> Option<Screen> {
        // SAFETY: the monitor info is sized as GetMonitorInfoW requires and outlives the calls.
        unsafe {
            let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
            let scaling = if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0 && dpi_x > 0 {
                dpi_x as f64 / DEFAULT_DPI
            } else {
                1.0
            };
            Some(Screen { working_area: info.rcWork, scaling })
        }
    }

    /// `LayoutSplit`: both windows tile the primary screen's working area, the main window
    /// at its top left.
    pub fn split(main: NativeWindow, piano_roll: Option<NativeWindow>, x: Option<f64>, y: Option<f64>) {
        let Some(screen) = primary_screen() else {
            return;
        };
        let work = screen.working_area;
        let screen_width = (work.right - work.left) as f64 / screen.scaling;
        let screen_height = (work.bottom - work.top) as f64 / screen.scaling;
        restore(main);
        let (border, title_bar_height) = match frame(main) {
            Some(frame) => {
                let border = (frame.frame.0 - frame.client.0) / 2.0;
                (border, frame.frame.1 - frame.client.1 - border)
            }
            None => (0.0, 20.0),
        };
        let start_x = work.left - (border * screen.scaling) as i32;
        let start_y = work.top;

        let width = x.map_or(screen_width, |x| screen_width * x);
        let height = y.map_or(screen_height, |y| screen_height * y) - title_bar_height;
        place(main, (start_x, start_y), (width, height));
        let Some(piano_roll) = piano_roll else {
            return;
        };
        let offset_x = if x.is_some() { width } else { 0.0 };
        let offset_y = if y.is_some() { height + title_bar_height } else { 0.0 };
        let position = (start_x + (offset_x * screen.scaling) as i32, start_y + (offset_y * screen.scaling) as i32);
        let piano_roll_width = if x.is_some() { screen_width - width } else { screen_width };
        let piano_roll_height = if y.is_some() { screen_height - offset_y } else { screen_height } - title_bar_height;
        place(piano_roll, position, (piano_roll_width, piano_roll_height));
    }
}

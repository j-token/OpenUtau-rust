//! gpui on Windows tells a window's elements nothing when the pointer leaves the window, so
//! whatever was under it last stays hovered. Avalonia ends those hovers; a pointer move to a
//! point outside the window, sent once the pointer has left, ends them here.

use gpui::Window;

pub fn end_hovers_when_pointer_leaves(window: &Window) {
    #[cfg(windows)]
    platform::subclass(crate::views::dialogs::modal::native_handle(window));
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(windows)]
mod platform {
    use std::cell::RefCell;
    use std::collections::HashSet;

    use crate::views::dialogs::modal::NativeHandle;

    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const WM_NCDESTROY: u32 = 0x0082;
    const SUBCLASS_ID: usize = 0x4F55_0001;
    /// (-1, -1) as the signed words of a mouse message's position.
    const OUTSIDE: isize = 0xFFFF_FFFF;

    type SubclassProc = unsafe extern "system" fn(NativeHandle, u32, usize, isize, usize, usize) -> isize;

    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(hwnd: NativeHandle, proc: SubclassProc, id: usize, data: usize) -> i32;
        fn DefSubclassProc(hwnd: NativeHandle, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn PostMessageW(hwnd: NativeHandle, msg: u32, wparam: usize, lparam: isize) -> i32;
    }

    thread_local! {
        /// Windows whose move outside is on its way. gpui answers that move by tracking the
        /// pointer again, which reports another leave at once; that one is not answered.
        static MOVING_OUTSIDE: RefCell<HashSet<NativeHandle>> = RefCell::new(HashSet::new());
    }

    pub fn subclass(hwnd: NativeHandle) {
        if hwnd != 0 {
            unsafe { SetWindowSubclass(hwnd, on_message, SUBCLASS_ID, 0) };
        }
    }

    unsafe extern "system" fn on_message(hwnd: NativeHandle, msg: u32, wparam: usize, lparam: isize, _: usize, _: usize) -> isize {
        let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        match msg {
            WM_MOUSELEAVE => {
                let answered = MOVING_OUTSIDE.with(|windows| windows.borrow_mut().remove(&hwnd));
                if !answered {
                    MOVING_OUTSIDE.with(|windows| windows.borrow_mut().insert(hwnd));
                    unsafe { PostMessageW(hwnd, WM_MOUSEMOVE, 0, OUTSIDE) };
                }
            }
            WM_NCDESTROY => {
                MOVING_OUTSIDE.with(|windows| windows.borrow_mut().remove(&hwnd));
            }
            _ => {}
        }
        result
    }
}

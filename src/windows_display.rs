//! Windows display sizing and the unattended demo's scoped idle request.
use minifb::Window;
use std::{marker::PhantomData, rc::Rc};
use winapi::{
    shared::windef::{DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, RECT},
    um::winbase::SetThreadExecutionState,
    um::winnt::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, EXECUTION_STATE},
    um::winuser::{
        GetMonitorInfoW, GetWindowRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        PostMessageW, SC_MAXIMIZE, SetThreadDpiAwarenessContext, WM_SYSCOMMAND,
    },
};

/// Owns one persistent idle request on the cabinet's UI thread.
#[derive(Default)]
pub(super) struct DemoDisplay {
    requested: bool,
    previous: Option<EXECUTION_STATE>,
    // SetThreadExecutionState changes the calling thread's state. Drop must
    // run on the same thread even if the cabinet exits on a rendering error.
    _thread: PhantomData<Rc<()>>,
}

impl DemoDisplay {
    pub(super) fn set_active(&mut self, active: bool) {
        if active == self.requested {
            return;
        }
        self.requested = active;
        if !active {
            self.restore();
        } else if self.previous.is_none() {
            // SAFETY: All flags are documented constants and the call takes no pointers.
            let previous = unsafe {
                SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED)
            };
            if previous == 0 {
                eprintln!("Windows declined the demo's display-awake request.");
            } else {
                self.previous = Some(previous);
            }
        }
    }

    fn restore(&mut self) {
        if let Some(previous) = self.previous {
            // SAFETY: Restore the state obtained on this same thread.
            if unsafe { SetThreadExecutionState(ES_CONTINUOUS | previous) } == 0 {
                eprintln!("Windows could not restore the display idle timer.");
            } else {
                self.previous = None;
            }
        }
    }
}

impl Drop for DemoDisplay {
    fn drop(&mut self) {
        self.restore();
    }
}

pub(super) struct DisplayPixels(DPI_AWARENESS_CONTEXT);

impl DisplayPixels {
    pub(super) fn enter() -> Self {
        // SAFETY: This documented context constant changes only the calling
        // UI thread. The guard outlives the HWND and restores the prior context.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for DisplayPixels {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The previous context came from this same UI thread.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

pub(super) fn fit_on_startup(window: &mut Window) {
    let hwnd = window.get_window_handle().cast();
    // SAFETY: The HWND belongs to this window. Both structs contain only
    // integers, and GetMonitorInfoW receives its required size.
    let (bounds, work) = unsafe {
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        let mut bounds: RECT = std::mem::zeroed();
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(monitor, &mut info) == 0 || GetWindowRect(hwnd, &mut bounds) == 0 {
            return;
        }
        (bounds, info.rcWork)
    };
    let width = bounds.right - bounds.left;
    let height = bounds.bottom - bounds.top;
    if width > work.right - work.left || height > work.bottom - work.top {
        // minifb binds its window state in the first event pump. Queue the
        // native maximize so its WM_SIZE updates the framebuffer destination.
        unsafe { PostMessageW(hwnd, WM_SYSCOMMAND, SC_MAXIMIZE, 0) };
    } else {
        let x = bounds.left.clamp(work.left, work.right - width);
        let y = bounds.top.clamp(work.top, work.bottom - height);
        if (x, y) != (bounds.left, bounds.top) {
            window.set_position(x as isize, y as isize);
        }
    }
}

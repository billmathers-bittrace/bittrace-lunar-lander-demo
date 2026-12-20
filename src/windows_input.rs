//! Some Windows keyboard clients send virtual keys with an empty scan-code
//! field. Supply that field before minifb decodes the message for this window.
use minifb::Window;
use winapi::{
    shared::{
        basetsd::{DWORD_PTR, UINT_PTR},
        minwindef::{LPARAM, LRESULT, UINT, WPARAM},
        windef::HWND,
    },
    um::{
        commctrl::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        winuser::{
            MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, VK_LEFT, VK_RIGHT, VK_UP, WM_KEYDOWN, WM_KEYUP,
            WM_NCDESTROY, WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

pub(super) fn install(window: &Window) -> Result<(), String> {
    // SAFETY: minifb owns this live HWND on our UI thread. No application data
    // is passed to the callback, which removes itself during window destruction.
    let ok = unsafe { SetWindowSubclass(window.get_window_handle().cast(), Some(forward), 1, 0) };
    if ok == 0 {
        return Err("Could not initialize keyboard input for the game window.".into());
    }
    Ok(())
}

fn with_scan_code(msg: UINT, key: WPARAM, flags: LPARAM) -> LPARAM {
    if !matches!(msg, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP)
        || (flags >> 16) & 0xff != 0
    {
        return flags;
    }
    // SAFETY: MapVirtualKeyW takes integer values and writes no caller memory.
    let scan = unsafe { MapVirtualKeyW(key as UINT, MAPVK_VK_TO_VSC_EX) };
    // Arrow virtual keys can map to the keypad's unprefixed scan code on
    // Windows. Specify the navigation-cluster bit for these arcade controls.
    let extended =
        matches!(scan >> 8, 0xe0 | 0xe1) || matches!(key as i32, VK_LEFT | VK_RIGHT | VK_UP);
    flags | (((scan & 0xff) as LPARAM) << 16) | (LPARAM::from(extended) << 24)
}

unsafe extern "system" fn forward(
    hwnd: HWND,
    msg: UINT,
    key: WPARAM,
    flags: LPARAM,
    id: UINT_PTR,
    _: DWORD_PTR,
) -> LRESULT {
    // SAFETY: Windows supplies this HWND and subclass identity for this
    // dispatch. All messages continue down the existing chain exactly once.
    unsafe {
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(forward), id);
        }
        DefSubclassProc(hwnd, msg, key, with_scan_code(msg, key, flags))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winapi::um::winuser::{VK_RETURN, WM_USER};

    #[test]
    fn virtual_keys_get_the_same_scan_bits_as_physical_input() {
        assert_eq!(
            with_scan_code(WM_KEYDOWN, VK_RETURN as WPARAM, 1),
            0x001c_0001
        );
        assert_eq!(
            with_scan_code(WM_KEYUP, VK_UP as WPARAM, 0xc000_0001),
            0xc148_0001
        );
        let actual_scan = 0x114d_0001;
        assert_eq!(
            with_scan_code(WM_KEYDOWN, VK_RETURN as WPARAM, actual_scan),
            actual_scan
        );
        assert_eq!(with_scan_code(WM_USER, VK_UP as WPARAM, 5), 5);
    }
}

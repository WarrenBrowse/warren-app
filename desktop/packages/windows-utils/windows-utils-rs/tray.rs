//! Puts the app's notification area icon back on whole pixels.
//!
//! When the display scale changes while the app runs, the Windows 11 taskbar
//! can lay its notification area out a fraction of a pixel off (0.5 px at
//! 125 %, 0.25 px at 175 %, measured on a windows-2025 runner, Windows' own
//! icons included), and then draws every icon in it blurred, whatever image
//! it is handed. Hiding the app's icon for a moment and showing it again
//! makes the taskbar lay the area out afresh, on whole pixels. Deleting it and
//! adding it back at once, which is what Electron does on "TaskbarCreated",
//! leaves the offset in place.

use std::ops::RangeInclusive;

use neon::prelude::{Context, FunctionContext};
use neon::result::JsResult;
use neon::types::{JsBoolean, JsNumber};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::{
    NIF_STATE, NIM_MODIFY, NIS_HIDDEN, NOTIFY_ICON_STATE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId,
};
use windows::core::BOOL;

/// The class of the hidden window that owns Electron's tray icons
/// (shell/browser/ui/win/notify_icon_host.cc).
const ELECTRON_NOTIFY_ICON_HOST: &str = "Electron_NotifyIconHostWindow";

/// The ids Electron gives a process's tray icons: from 2 (`kBaseIconId`), one
/// more for each Tray the process ever creates. The app creates one.
const ELECTRON_ICON_IDS: RangeInclusive<u32> = 2..=33;

/// Hides or shows the app's tray icons. Returns how many icons changed.
pub fn set_tray_icons_hidden(mut cx: FunctionContext<'_>) -> JsResult<'_, JsNumber> {
    let hidden = cx.argument::<JsBoolean>(0)?.value(&mut cx);
    let changed = set_icons_hidden(
        ELECTRON_NOTIFY_ICON_HOST,
        std::process::id(),
        ELECTRON_ICON_IDS,
        hidden,
    );
    Ok(cx.number(changed as f64))
}

/// Hides or shows the icons `ids` of each top-level window of `class` that
/// belongs to `process`, and returns how many icons the taskbar changed.
fn set_icons_hidden(class: &str, process: u32, ids: RangeInclusive<u32>, hidden: bool) -> usize {
    let state = if hidden {
        NIS_HIDDEN
    } else {
        NOTIFY_ICON_STATE(0)
    };
    let mut changed = 0;
    for window in windows_of(class, process) {
        for id in ids.clone() {
            let data = NOTIFYICONDATAW {
                cbSize: u32::try_from(size_of::<NOTIFYICONDATAW>()).expect("a small struct"),
                hWnd: window,
                uID: id,
                uFlags: NIF_STATE,
                dwState: state,
                dwStateMask: NIS_HIDDEN,
                ..Default::default()
            };
            // SAFETY: `data` is a whole NOTIFYICONDATAW that outlives the call.
            if unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const data) }.as_bool() {
                changed += 1;
            }
        }
    }
    changed
}

/// The top-level windows of `class` that belong to `process`.
fn windows_of(class: &str, process: u32) -> Vec<HWND> {
    let mut search = Search {
        process,
        class: class.encode_utf16().collect(),
        found: Vec::new(),
    };
    // SAFETY: `collect` reads `search` only through this pointer, and only
    // while EnumWindows runs, which `search` outlives.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut search as isize)) };
    search.found
}

struct Search {
    process: u32,
    class: Vec<u16>,
    found: Vec<HWND>,
}

unsafe extern "system" fn collect(window: HWND, search: LPARAM) -> BOOL {
    // SAFETY: `search` is the pointer to a live `Search` that `windows_of`
    // handed EnumWindows.
    let search = unsafe { &mut *(search.0 as *mut Search) };
    let mut process = 0;
    // SAFETY: `process` is a valid place for the id.
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
    if process == search.process {
        let mut name = [0u16; 64];
        // SAFETY: the buffer is writable for its whole length.
        let length = unsafe { GetClassNameW(window, &mut name) };
        let name = usize::try_from(length).map_or(&name[..0], |length| &name[..length]);
        if name == search.class.as_slice() {
            search.found.push(window);
        }
    }
    BOOL(1)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::{LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{NIF_ICON, NIM_ADD, NIM_DELETE, NOTIFY_ICON_DATA_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, IDI_APPLICATION, LoadIconW, RegisterClassW,
        WINDOW_EX_STYLE, WNDCLASSW, WS_POPUP,
    };
    use windows::core::{HSTRING, PCWSTR};

    use super::*;

    unsafe extern "system" fn plain(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: forwards the arguments the system passed in.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    /// A hidden top-level window of a new class, as Electron's host window
    /// is, with a notification area icon under id 2.
    struct HostWithIcon {
        window: HWND,
    }

    impl HostWithIcon {
        fn new(class: &str) -> Self {
            let class = HSTRING::from(class);
            // SAFETY: a null module name asks for this executable's handle.
            let instance = unsafe { GetModuleHandleW(None) }.expect("module handle");
            let description = WNDCLASSW {
                lpfnWndProc: Some(plain),
                hInstance: instance.into(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            // SAFETY: `description` and the class name it points to are alive.
            let atom = unsafe { RegisterClassW(&raw const description) };
            assert_ne!(atom, 0);
            // SAFETY: the class was just registered under this name.
            let window = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    PCWSTR(class.as_ptr()),
                    PCWSTR::null(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )
            }
            .expect("window");
            // SAFETY: IDI_APPLICATION is a stock icon.
            let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.expect("stock icon");
            let data = Self::icon(window, NIF_ICON);
            let data = NOTIFYICONDATAW {
                hIcon: icon,
                ..data
            };
            // SAFETY: `data` is a whole NOTIFYICONDATAW that outlives the call.
            let added = unsafe { Shell_NotifyIconW(NIM_ADD, &raw const data) }.as_bool();
            assert!(
                added,
                "the taskbar refused a notification area icon: no Explorer in this session"
            );
            Self { window }
        }

        fn icon(window: HWND, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
            NOTIFYICONDATAW {
                cbSize: u32::try_from(size_of::<NOTIFYICONDATAW>()).expect("a small struct"),
                hWnd: window,
                uID: 2,
                uFlags: flags,
                ..Default::default()
            }
        }
    }

    impl Drop for HostWithIcon {
        fn drop(&mut self) {
            let data = Self::icon(self.window, NOTIFY_ICON_DATA_FLAGS(0));
            // SAFETY: `data` names the icon this value added; the window was
            // created by this thread.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &raw const data);
                let _ = DestroyWindow(self.window);
            }
        }
    }

    #[test]
    fn hides_and_shows_the_icons_of_this_process_host_windows_and_no_other() {
        let _host = HostWithIcon::new("WarrenTestNotifyIconHost");
        let _other = HostWithIcon::new("WarrenTestOtherWindow");

        let hidden = set_icons_hidden("WarrenTestNotifyIconHost", std::process::id(), 2..=33, true);
        let shown = set_icons_hidden(
            "WarrenTestNotifyIconHost",
            std::process::id(),
            2..=33,
            false,
        );

        assert_eq!((hidden, shown), (1, 1));
    }

    #[test]
    fn leaves_the_icons_of_another_process_alone() {
        let _host = HostWithIcon::new("WarrenTestForeignHost");

        let changed = set_icons_hidden(
            "WarrenTestForeignHost",
            std::process::id() + 1,
            2..=33,
            true,
        );

        assert_eq!(changed, 0);
    }
}

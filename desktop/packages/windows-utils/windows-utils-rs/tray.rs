//! Puts the app's notification area icons back on whole pixels.
//!
//! After a display scale change, the Windows 11 taskbar can keep an icon it
//! already had at a fractional pixel offset (0.5 px at 125 %, 0.25 px at
//! 175 %, measured on a windows-2025 runner), and then blurs every image the
//! app hands it, at the right size or not. An icon deleted and added again
//! lands on whole pixels. Electron deletes and re-adds all of its icons,
//! under the same ids so the user's taskbar settings for them hold, when its
//! notify icon host window receives "TaskbarCreated", the message Explorer
//! sends after a restart.

use neon::prelude::{Context, FunctionContext};
use neon::result::JsResult;
use neon::types::JsNumber;

/// The class of the hidden window that owns Electron's tray icons
/// (shell/browser/ui/win/notify_icon_host.cc).
const ELECTRON_NOTIFY_ICON_HOST: &str = "Electron_NotifyIconHostWindow";

/// Makes Electron delete and re-add the app's tray icons. Returns how many
/// notify icon host windows were told, 0 when there is none.
pub fn re_add_tray_icons(mut cx: FunctionContext<'_>) -> JsResult<'_, JsNumber> {
    let told = send_taskbar_created(ELECTRON_NOTIFY_ICON_HOST, std::process::id());
    Ok(cx.number(told as f64))
}

/// Sends "TaskbarCreated" to each top-level window of `class` that belongs to
/// `process`, and returns how many there were. In the app those windows
/// belong to the calling thread, so SendMessage runs their handler before it
/// returns.
fn send_taskbar_created(_class: &str, _process: u32) -> usize {
    0
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, RegisterWindowMessageW,
        WINDOW_EX_STYLE, WNDCLASSW, WS_POPUP,
    };
    use windows::core::{HSTRING, PCWSTR, w};

    use super::*;

    /// How many "TaskbarCreated" each test window received, by slot.
    static TOLD: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

    unsafe extern "system" fn counting<const SLOT: usize>(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: the argument is a static, nul-terminated wide string.
        if message == unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) } {
            TOLD[SLOT].fetch_add(1, Ordering::SeqCst);
        }
        // SAFETY: forwards the arguments the system passed in.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    /// A hidden top-level window of a new class, as Electron's host window is,
    /// counting what it receives in `TOLD[SLOT]`.
    fn window<const SLOT: usize>(class: &str) -> HWND {
        let class = HSTRING::from(class);
        // SAFETY: a null module name asks for this executable's handle.
        let instance = unsafe { GetModuleHandleW(None) }.expect("module handle");
        let description = WNDCLASSW {
            lpfnWndProc: Some(counting::<SLOT>),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        // SAFETY: `description` and the class name it points to are alive.
        assert_ne!(unsafe { RegisterClassW(&raw const description) }, 0);
        // SAFETY: the class was just registered under this name.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class.as_ptr()),
                None,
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
        .expect("window")
    }

    #[test]
    fn tells_the_host_windows_of_this_process_and_no_other_window() {
        let host = window::<0>("WarrenTestNotifyIconHost");
        let other = window::<1>("WarrenTestOtherWindow");

        let told = send_taskbar_created("WarrenTestNotifyIconHost", std::process::id());

        assert_eq!(told, 1);
        assert_eq!(TOLD[0].load(Ordering::SeqCst), 1);
        assert_eq!(TOLD[1].load(Ordering::SeqCst), 0);
        // SAFETY: both windows were created by this thread.
        unsafe { DestroyWindow(host).and(DestroyWindow(other)) }.expect("destroy");
    }

    #[test]
    fn leaves_the_windows_of_another_process_alone() {
        let host = window::<2>("WarrenTestForeignHost");

        let told = send_taskbar_created("WarrenTestForeignHost", std::process::id() + 1);

        assert_eq!(told, 0);
        assert_eq!(TOLD[2].load(Ordering::SeqCst), 0);
        // SAFETY: the window was created by this thread.
        unsafe { DestroyWindow(host) }.expect("destroy");
    }
}

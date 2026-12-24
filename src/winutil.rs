use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Memory::{GetProcessHeaps, HeapCompact};
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MessageBoxW, PeekMessageW, TranslateMessage, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, MSG, PM_REMOVE,
};

static MUTEX: OnceLock<usize> = OnceLock::new();

pub fn acquire_single_instance() -> bool {
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 1, to_wide("Local\\TgBotBridge_SingleInstance").as_ptr());
        if handle.is_null() {
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return false;
        }
        let _ = MUTEX.set(handle as usize);
        true
    }
}

pub fn message_box(title: &str, text: &str, error: bool) {
    unsafe {
        let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
        MessageBoxW(
            std::ptr::null_mut(),
            to_wide(text).as_ptr(),
            to_wide(title).as_ptr(),
            MB_OK | icon,
        );
    }
}

/// Ask Windows to release freed heap pages and trim the working set after
/// the GUI (OpenGL context, egui font atlas, textures) is dropped.
pub fn trim_memory() {
    unsafe {
        let count = GetProcessHeaps(0, std::ptr::null_mut());
        if count > 0 {
            let mut heaps = vec![std::ptr::null_mut(); count as usize];
            let actual = GetProcessHeaps(count, heaps.as_mut_ptr());
            for heap in heaps.into_iter().take(actual as usize) {
                if !heap.is_null() {
                    for _ in 0..3 {
                        HeapCompact(heap, 0);
                    }
                }
            }
        }
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// Pump pending Win32 messages on the main thread. eframe/winit defer the
/// actual HWND destruction to a posted message; pumping it frees the old
/// window when the GUI is unloaded to tray.
pub fn pump_messages() {
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[allow(dead_code)]
fn _h(_: HANDLE) {}

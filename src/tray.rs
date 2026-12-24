use crate::process::BackendCommand;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, EnumWindows, GetCursorPos, GetMessageW, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, ShowWindow, TrackPopupMenu, TranslateMessage,
    MF_SEPARATOR, MF_STRING, MSG, SW_SHOW, TPM_NONOTIFY, TPM_RETURNCMD, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSW,
};

const TRAY_ID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 1;
const MENU_TOGGLE: usize = 100;
const MENU_SETTINGS: usize = 101;
const MENU_STOP: usize = 102;
const MENU_EXIT: usize = 103;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    ShowWindow,
    ShowSettings,
    HideWindow,
    StopServices,
    Exit,
}

struct TrayCtx {
    event_tx: Mutex<Sender<TrayEvent>>,
    backend_tx: Mutex<Sender<BackendCommand>>,
    tray_hwnd: AtomicIsize,
    ready: Arc<AtomicBool>,
    window_alive: Arc<AtomicBool>,
}

static CTX: OnceLock<Arc<TrayCtx>> = OnceLock::new();

pub struct Tray {
    rx: Arc<Mutex<Receiver<TrayEvent>>>,
    pub ready: Arc<AtomicBool>,
    pub window_alive: Arc<AtomicBool>,
    tray_hwnd: Arc<AtomicIsize>,
    join: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn start(backend_tx: Sender<BackendCommand>) -> Self {
        let (event_tx, event_rx) = mpsc::channel();
        let ready = Arc::new(AtomicBool::new(false));
        let window_alive = Arc::new(AtomicBool::new(false));
        let tray_hwnd = Arc::new(AtomicIsize::new(0));
        let ctx = Arc::new(TrayCtx {
            event_tx: Mutex::new(event_tx),
            backend_tx: Mutex::new(backend_tx),
            tray_hwnd: AtomicIsize::new(0),
            ready: ready.clone(),
            window_alive: window_alive.clone(),
        });
        let _ = CTX.set(ctx.clone());
        let ctx_thread = ctx.clone();
        let tray_thread = tray_hwnd.clone();

        let join = std::thread::Builder::new()
            .name("tray-icon".into())
            .spawn(move || unsafe {
                let hinstance = GetModuleHandleW(std::ptr::null());
                let class_name = to_wide("TgBotBridgeTrayWnd");
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(wndproc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: std::ptr::null_mut(),
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: class_name.as_ptr(),
                };
                RegisterClassW(&wc);
                let tray = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    to_wide("TgBotBridgeTray").as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    hinstance,
                    std::ptr::null(),
                );
                if tray.is_null() {
                    return;
                }
                let tray_isize = tray as isize;
                ctx_thread.tray_hwnd.store(tray_isize, Ordering::SeqCst);
                tray_thread.store(tray_isize, Ordering::SeqCst);

                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = tray;
                nid.uID = TRAY_ID;
                nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                nid.uCallbackMessage = WM_TRAY;
                let icon = LoadIconW(hinstance, 1 as *const u16);
                nid.hIcon = if icon.is_null() {
                    LoadIconW(std::ptr::null_mut(), 32512 as *const u16)
                } else {
                    icon
                };
                let tip = to_wide("TgBotBridge — Telegram Bot API → MTProto");
                for (i, ch) in tip.iter().take(nid.szTip.len() - 1).enumerate() {
                    nid.szTip[i] = *ch;
                }
                if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                    // Keep the icon even when the GUI window is unloaded.
                    ctx_thread.ready.store(true, Ordering::SeqCst);
                    crate::log_line("Tray icon ready");
                } else {
                    crate::log_line("Tray icon creation failed");
                }

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                Shell_NotifyIconW(NIM_DELETE, &nid);
            })
            .expect("spawn tray thread");

        Self {
            rx: Arc::new(Mutex::new(event_rx)),
            ready,
            window_alive,
            tray_hwnd,
            join: Some(join),
        }
    }

    pub fn try_recv_event(&self) -> Option<TrayEvent> {
        let rx = self.rx.lock().ok()?;
        rx.try_recv().ok()
    }

    pub fn wait_event_timeout(&self, timeout: Duration) -> Option<TrayEvent> {
        let rx = self.rx.lock().ok()?;
        match rx.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    pub fn set_window_alive(&self, alive: bool) {
        self.window_alive.store(alive, Ordering::SeqCst);
    }

    pub fn focus_main_window(&self) {
        focus_window();
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let hwnd = self.tray_hwnd.load(Ordering::SeqCst);
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
            }
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = lparam as u32;
            match event {
                WM_LBUTTONDBLCLK => toggle_window(),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_TRAY_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

const WM_TRAY_CLOSE: u32 = WM_APP + 2;

fn send_event(ctx: &TrayCtx, event: TrayEvent) {
    if let Ok(tx) = ctx.event_tx.lock() {
        let _ = tx.send(event);
    }
}

fn toggle_window() {
    let Some(ctx) = CTX.get() else { return };
    if ctx.window_alive.load(Ordering::SeqCst) {
        send_event(ctx, TrayEvent::HideWindow);
    } else {
        send_event(ctx, TrayEvent::ShowWindow);
    }
}

fn focus_window() {
    let hwnd = find_main_window();
    if hwnd != 0 {
        unsafe {
            ShowWindow(hwnd as HWND, SW_SHOW);
            SetForegroundWindow(hwnd as HWND);
        }
    }
}

fn show_menu(hwnd: HWND) {
    let Some(ctx) = CTX.get() else { return };
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let visible = ctx.window_alive.load(Ordering::SeqCst);
        let toggle_text = to_wide(if visible {
            crate::i18n::tr("Свернуть окно", "Hide window")
        } else {
            crate::i18n::tr("Восстановить окно", "Show window")
        });
        AppendMenuW(menu, MF_STRING, MENU_TOGGLE, toggle_text.as_ptr());
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_SETTINGS,
            to_wide(crate::i18n::tr("Показать настройки", "Open settings")).as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_STOP,
            to_wide(crate::i18n::tr("Остановить службы", "Stop services")).as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_EXIT,
            to_wide(crate::i18n::tr("Выход", "Exit")).as_ptr(),
        );

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        ) as usize;
        DestroyMenu(menu);
        PostMessageW(hwnd, 0, 0, 0);

        match cmd {
            MENU_TOGGLE => toggle_window(),
            MENU_SETTINGS => {
                if ctx.window_alive.load(Ordering::SeqCst) {
                    focus_window();
                }
                send_event(ctx, TrayEvent::ShowSettings);
            }
            MENU_STOP => {
                if let Ok(tx) = ctx.backend_tx.lock() {
                    let _ = tx.send(BackendCommand::Stop);
                }
                send_event(ctx, TrayEvent::StopServices);
            }
            MENU_EXIT => {
                if let Ok(tx) = ctx.backend_tx.lock() {
                    let _ = tx.send(BackendCommand::Stop);
                }
                send_event(ctx, TrayEvent::Exit);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn enum_windows(
    hwnd: HWND,
    lparam: LPARAM,
) -> windows_sys::Win32::Foundation::BOOL {
    let data = &mut *(lparam as *mut FindData);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == data.pid {
        let len = GetWindowTextLengthW(hwnd);
        if len > 0 {
            let mut buf = vec![0u16; len as usize + 1];
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if copied > 0 {
                let title = String::from_utf16_lossy(&buf[..copied as usize]);
                if title.contains("Telegram Bot API") {
                    data.hwnd = hwnd as isize;
                    return 0;
                }
            }
        }
    }
    1
}

struct FindData {
    pid: u32,
    hwnd: isize,
}

fn find_main_window() -> isize {
    let mut data = FindData {
        pid: std::process::id(),
        hwnd: 0,
    };
    unsafe {
        EnumWindows(Some(enum_windows), &mut data as *mut _ as LPARAM);
    }
    data.hwnd
}

fn to_wide(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

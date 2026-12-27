#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod bridge;
mod config;
mod control;
mod i18n;
mod process;
mod runtime;
mod tray;
mod update;
mod ui;
mod winutil;

use config::{AppConfig, Paths};
use control::{ControlContext, IpcClient};
use process::{Backend, BackendCommand};
use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::Write;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;
use tray::{Tray, TrayEvent};
use update::{AvailableUpdates, UpdateStatus, APP_CURRENT_VERSION};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

static LOG_FILE: OnceLock<Mutex<std::fs::File>> = OnceLock::new();

const APP_ICON_ICO: &[u8] = include_bytes!("../assets/icon.ico");

/// Decode the largest PNG frame from the embedded .ico so eframe/winit can set
/// both the title-bar icon and the Windows taskbar icon (instead of egui's default).
fn load_window_icon() -> Option<egui::IconData> {
    let bytes = APP_ICON_ICO;
    if bytes.len() < 6 || u16::from_le_bytes([bytes[2], bytes[3]]) != 1 {
        return None;
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let entry = 6 + i * 16;
        if entry + 16 > bytes.len() {
            break;
        }
        let width = match bytes[entry] {
            0 => 256,
            w => w as u32,
        };
        let size = u32::from_le_bytes(bytes[entry + 8..entry + 12].try_into().ok()?) as usize;
        let offset =
            u32::from_le_bytes(bytes[entry + 12..entry + 16].try_into().ok()?) as usize;
        let data = bytes.get(offset..offset.checked_add(size)?)?;
        if data.starts_with(b"\x89PNG\r\n\x1a\n")
            && best.map(|(best_w, _)| width > best_w).unwrap_or(true)
        {
            best = Some((width, data));
        }
    }
    let (_, png_bytes) = best?;
    let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some(egui::IconData {
        rgba: buf,
        width: info.width,
        height: info.height,
    })
}

fn open_log_file(paths: &Paths) {
    let _ = paths.ensure();
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.app_log())
        .ok();
    if let Some(file) = file {
        let _ = LOG_FILE.set(Mutex::new(file));
    }
}

pub fn init_log(paths: &Paths) {
    open_log_file(paths);
    log_line("================ TgBotBridge started ================");
}

pub fn log_line(msg: &str) {
    let line = format!("[{}] {}\n", timestamp(), msg);
    if let Some(lock) = LOG_FILE.get() {
        if let Ok(mut file) = lock.lock() {
            let _ = file.write_all(line.as_bytes());
            let _ = file.flush();
        }
    }
    #[cfg(debug_assertions)]
    eprint!("{line}");
}

pub fn timestamp() -> String {
    unsafe {
        let mut st: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut st);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
}

fn spawn_gui_child(
    port: u16,
    token: &str,
    open_settings: bool,
    paths: &Paths,
    tray: &Tray,
) -> Result<Child, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    let child = Command::new(exe)
        .arg("--ui")
        .current_dir(&paths.root)
        .env("TGBOTBRIDGE_IPC_PORT", port.to_string())
        .env("TGBOTBRIDGE_IPC_TOKEN", token)
        .env(
            "TGBOTBRIDGE_IPC_SETTINGS",
            if open_settings { "1" } else { "0" },
        )
        .spawn()
        .map_err(|e| format!("spawn UI process: {e}"))?;
    tray.set_window_alive(true);
    log_line(&format!("GUI process started (pid {})", child.id()));
    Ok(child)
}

fn main() {
    let paths = Paths::discover();
    let _ = paths.ensure();

    // GUI child process mode: only runs eframe/egui and talks to the background
    // process over a loopback IPC socket. Exits completely when hidden to tray.
    if std::env::args().any(|a| a == "--ui") {
        open_log_file(&paths);
        std::panic::set_hook(Box::new(|info| {
            log_line(&format!("UI PANIC: {info}"));
        }));
        let cfg = AppConfig::load(&paths);
        i18n::set_language(&cfg.general.language);
        let Some(ipc) = IpcClient::from_env() else {
            log_line("UI process: missing IPC environment");
            return;
        };
        let shared = Arc::new(RwLock::new(cfg.clone()));
        let update_status = Arc::new(Mutex::new(UpdateStatus::default()));
        let updates = Arc::new(Mutex::new(AvailableUpdates {
            app_current: APP_CURRENT_VERSION.to_string(),
            tgws_current: cfg.components.tgws_version.clone(),
            ..Default::default()
        }));
        let exit_app = Arc::new(AtomicBool::new(false));
        let open_settings = std::env::var("TGBOTBRIDGE_IPC_SETTINGS")
            .map(|v| v == "1")
            .unwrap_or(false);
        let app = ui::GuiApp::new(
            paths,
            shared,
            ipc,
            updates,
            update_status,
            exit_app,
            open_settings,
        );
        let mut viewport = egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([920.0, 600.0])
            .with_visible(true)
            .with_title("TgBotBridge — Telegram Bot API → MTProto");
        if let Some(icon) = load_window_icon() {
            viewport = viewport.with_icon(icon);
        }
        let options = eframe::NativeOptions {
            viewport,
            ..Default::default()
        };
        if let Err(err) = eframe::run_native(
            "TgBotBridge",
            options,
            Box::new(|cc| Ok(Box::new(app.with_context(cc)))),
        ) {
            log_line(&format!("UI process error: {err}"));
        }
        return;
    }

    init_log(&paths);
    std::panic::set_hook(Box::new(|info| {
        log_line(&format!("PANIC: {info}"));
    }));

    let cfg = AppConfig::load(&paths);
    i18n::set_language(&cfg.general.language);

    if let Err(err) = runtime::ensure_runtime(&paths) {
        log_line(&format!("Runtime error: {err}"));
        winutil::message_box(
            i18n::tr("TgBotBridge — ошибка", "TgBotBridge — error"),
            &err,
            true,
        );
        return;
    }

    if !winutil::acquire_single_instance() {
        winutil::message_box(
            "TgBotBridge",
            i18n::tr(
                "Программа уже запущена.\n\nНайдите окно TgBotBridge на панели задач\n\
                 или завершите работающий экземпляр.",
                "The application is already running.\n\nFind the TgBotBridge window on the taskbar\n\
                 or terminate the running instance.",
            ),
            false,
        );
        return;
    }

    if !paths.config_file().exists() {
        let _ = cfg.save(&paths);
    }

    let shared = Arc::new(RwLock::new(cfg.clone()));
    let update_status = Arc::new(Mutex::new(UpdateStatus::default()));
    let exit_app = Arc::new(AtomicBool::new(false));
    let ui_events: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));

    let backend = Arc::new(Backend::start(
        paths.clone(),
        shared.clone(),
        update_status.clone(),
    ));
    let tray = Arc::new(Tray::start(backend.tx.clone()));
    let control_ctx = Arc::new(ControlContext {
        paths: paths.clone(),
        shared: shared.clone(),
        backend_tx: backend.tx.clone(),
        state: backend.state.clone(),
        update_status: update_status.clone(),
        exit_app: exit_app.clone(),
        ui_events: ui_events.clone(),
        tray_ready: tray.ready.clone(),
    });
    let control = match control::start_server(control_ctx) {
        Ok(server) => server,
        Err(err) => {
            log_line(&format!("Control server error: {err}"));
            winutil::message_box(
                i18n::tr("TgBotBridge — ошибка", "TgBotBridge — error"),
                &err,
                true,
            );
            return;
        }
    };
    backend.send(BackendCommand::Start);

    let mut gui_child: Option<Child> = None;
    if !cfg.general.start_in_tray {
        match spawn_gui_child(control.port, &control.token, false, &paths, &tray) {
            Ok(child) => gui_child = Some(child),
            Err(err) => {
                log_line(&format!("GUI spawn failed: {err}"));
                exit_app.store(true, Ordering::SeqCst);
            }
        }
    } else {
        winutil::trim_memory();
    }

    loop {
        if exit_app.load(Ordering::SeqCst) {
            break;
        }
        let restart_required = update_status
            .lock()
            .map(|s| s.restart_required)
            .unwrap_or(false);
        if restart_required {
            log_line("Update staged; exiting background process for restart");
            break;
        }

        if let Some(child) = gui_child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    log_line(&format!("GUI process exited ({status})"));
                    gui_child = None;
                    tray.set_window_alive(false);
                    winutil::trim_memory();
                }
                Ok(None) => {}
                Err(err) => {
                    log_line(&format!("GUI wait error: {err}"));
                    gui_child = None;
                    tray.set_window_alive(false);
                }
            }
        }

        while let Some(event) = tray.try_recv_event() {
            match event {
                TrayEvent::ShowWindow => {
                    if gui_child.is_none() {
                        match spawn_gui_child(control.port, &control.token, false, &paths, &tray) {
                            Ok(child) => gui_child = Some(child),
                            Err(err) => log_line(&format!("GUI spawn failed: {err}")),
                        }
                    }
                }
                TrayEvent::ShowSettings => {
                    if gui_child.is_some() {
                        if let Ok(mut queue) = ui_events.lock() {
                            queue.push_back("show_settings".into());
                        }
                    } else {
                        match spawn_gui_child(control.port, &control.token, true, &paths, &tray) {
                            Ok(child) => gui_child = Some(child),
                            Err(err) => log_line(&format!("GUI spawn failed: {err}")),
                        }
                    }
                }
                TrayEvent::HideWindow => {
                    if gui_child.is_some() {
                        if let Ok(mut queue) = ui_events.lock() {
                            queue.push_back("hide".into());
                        }
                    }
                }
                TrayEvent::StopServices => {
                    if gui_child.is_some() {
                        if let Ok(mut queue) = ui_events.lock() {
                            queue.push_back("stop_services".into());
                        }
                    }
                }
                TrayEvent::Exit => {
                    exit_app.store(true, Ordering::SeqCst);
                }
            }
        }

        if gui_child.is_none() {
            winutil::pump_messages();
            std::thread::sleep(Duration::from_millis(100));
        } else {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    if let Some(mut child) = gui_child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    tray.set_window_alive(false);
    drop(tray);
    drop(backend);
    log_line("TgBotBridge exited cleanly");
}

#[cfg(test)]
mod tests {
    use super::load_window_icon;

    #[test]
    fn embedded_window_icon_decodes() {
        let icon = load_window_icon().expect("embedded icon.ico should contain a PNG frame");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        assert!(icon.rgba.iter().any(|b| *b != 0));
    }
}

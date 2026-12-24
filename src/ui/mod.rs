use crate::autostart;
use crate::i18n::{is_en, tr};
use crate::config::{
    is_hex_secret, parse_dc_ips, random_secret_hex, AppConfig, Paths,
};
use crate::control::IpcClient;
use crate::process::{BackendCommand, RuntimeState};
use crate::update::{
    check_updates, now_secs, AvailableUpdates, UpdateStatus,
};
use eframe::egui;
use egui::{
    pos2, Align, Align2, Color32, FontData, FontDefinitions, FontFamily, FontId, Layout,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Vec2,
};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

const ACCENT: Color32 = Color32::from_rgb(62, 132, 255);
const GREEN: Color32 = Color32::from_rgb(46, 202, 113);
const RED: Color32 = Color32::from_rgb(239, 82, 82);
const AMBER: Color32 = Color32::from_rgb(245, 176, 65);
const BG: Color32 = Color32::from_rgb(14, 17, 22);
const PANEL: Color32 = Color32::from_rgb(21, 25, 32);
const CARD: Color32 = Color32::from_rgb(27, 32, 41);
const CARD2: Color32 = Color32::from_rgb(33, 39, 49);
const TEXT: Color32 = Color32::from_rgb(232, 237, 245);
const MUTED: Color32 = Color32::from_rgb(148, 158, 174);
const BORDER: Color32 = Color32::from_rgb(48, 56, 70);

static ICON_FONT: OnceLock<bool> = OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Settings,
    Logs,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Overview => tr("Обзор", "Overview"),
            Tab::Settings => tr("Настройки", "Settings"),
            Tab::Logs => tr("Журнал", "Logs"),
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Tab::Overview => "\u{e80f}", // Home
            Tab::Settings => "\u{e713}", // Settings
            Tab::Logs => "\u{e8a5}",     // Document
        }
    }
    fn fallback_icon(self) -> &'static str {
        match self {
            Tab::Overview => "⌂",
            Tab::Settings => "⚙",
            Tab::Logs => "≡",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Tgws,
    BotApi,
    Updates,
    General,
}

impl SettingsTab {
    fn title(self) -> &'static str {
        match self {
            SettingsTab::Tgws => "TG-WS-PROXY",
            SettingsTab::BotApi => "Bot API",
            SettingsTab::Updates => tr("Обновления", "Updates"),
            SettingsTab::General => tr("Общие", "General"),
        }
    }
    fn icon(self) -> &'static str {
        match self {
            SettingsTab::Tgws => "\u{e774}",    // Globe
            SettingsTab::BotApi => "\u{e8bd}",  // Chat
            SettingsTab::Updates => "\u{e72c}", // Refresh
            SettingsTab::General => "\u{e713}", // Settings
        }
    }
    fn fallback_icon(self) -> &'static str {
        match self {
            SettingsTab::Tgws => "◈",
            SettingsTab::BotApi => "⚙",
            SettingsTab::Updates => "↻",
            SettingsTab::General => "⚙",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogSource {
    App,
    Tgws,
    BotApi,
}

impl LogSource {
    fn title(self) -> &'static str {
        match self {
            LogSource::App => tr("Приложение", "Application"),
            LogSource::Tgws => "tg-ws-proxy",
            LogSource::BotApi => "Bot API",
        }
    }
}

struct LogView {
    source: LogSource,
    text: String,
    path: PathBuf,
    len: u64,
    last_refresh: Instant,
    auto: bool,
}

impl LogView {
    fn new(paths: &Paths) -> Self {
        let mut view = Self {
            source: LogSource::BotApi,
            text: String::new(),
            path: paths.botbridge_log(),
            len: 0,
            last_refresh: Instant::now() - Duration::from_secs(10),
            auto: true,
        };
        view.set_source(paths, LogSource::BotApi);
        view
    }

    fn set_source(&mut self, paths: &Paths, source: LogSource) {
        self.source = source;
        self.path = match source {
            LogSource::App => paths.app_log(),
            LogSource::Tgws => paths.tgws_log(),
            LogSource::BotApi => paths.botbridge_log(),
        };
        self.len = 0;
        self.refresh(true);
    }

    fn refresh(&mut self, force: bool) {
        if !force && !self.auto {
            return;
        }
        if !force && self.last_refresh.elapsed() < Duration::from_millis(900) {
            return;
        }
        self.last_refresh = Instant::now();
        let Ok(mut file) = fs::File::open(&self.path) else {
            if force {
                let path = self.path.display();
                self.text = if is_en() {
                    format!("Log file has not been created yet:\n{path}")
                } else {
                    format!("Файл журнала ещё не создан:\n{path}")
                };
            }
            return;
        };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len == self.len && !force {
            return;
        }
        let start = len.saturating_sub(300 * 1024);
        let _ = file.seek(SeekFrom::Start(start));
        let mut buf = Vec::new();
        let _ = file.read_to_end(&mut buf);
        let text = String::from_utf8_lossy(&buf).to_string();
        self.text = if start > 0 {
            if is_en() {
                format!("... (end of file shown) ...\n{text}")
            } else {
                format!("... (показан конец файла) ...\n{text}")
            }
        } else {
            text
        };
        self.len = len;
    }
}

struct Toast {
    text: String,
    error: bool,
    at: Instant,
}

pub struct GuiApp {
    paths: Paths,
    shared: Arc<RwLock<AppConfig>>,
    draft: AppConfig,
    state: RuntimeState,
    ipc: IpcClient,
    tray_ready: bool,
    exit_app: Arc<AtomicBool>,
    updates: Arc<Mutex<AvailableUpdates>>,
    update_status: Arc<Mutex<UpdateStatus>>,
    checking_updates: Arc<AtomicBool>,
    tab: Tab,
    settings_tab: SettingsTab,
    log: LogView,
    secret_visible: bool,
    bot_hash_visible: bool,
    toast: Option<Toast>,
    hide_to_tray_requested: bool,
    show_close_dialog: bool,
    show_update_dialog: bool,
    show_api_help: bool,
    auto_update_sent: bool,
    update_notified: bool,
    seen_update_finished: bool,
    last_check_attempt: Instant,
}

impl GuiApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        paths: Paths,
        shared: Arc<RwLock<AppConfig>>,
        ipc: IpcClient,
        updates: Arc<Mutex<AvailableUpdates>>,
        update_status: Arc<Mutex<UpdateStatus>>,
        exit_app: Arc<AtomicBool>,
        open_settings: bool,
    ) -> Self {
        let draft = shared.read().map(|c| c.clone()).unwrap_or_default();
        Self {
            log: LogView::new(&paths),
            paths,
            shared,
            draft,
            state: RuntimeState::default(),
            ipc,
            tray_ready: true,
            exit_app,
            updates,
            update_status,
            checking_updates: Arc::new(AtomicBool::new(false)),
            tab: if open_settings { Tab::Settings } else { Tab::Overview },
            settings_tab: if open_settings { SettingsTab::BotApi } else { SettingsTab::Tgws },
            secret_visible: false,
            bot_hash_visible: false,
            toast: None,
            hide_to_tray_requested: false,
            show_close_dialog: false,
            show_update_dialog: false,
            show_api_help: false,
            auto_update_sent: false,
            update_notified: false,
            seen_update_finished: false,
            last_check_attempt: Instant::now() - Duration::from_secs(3600),
        }
    }

    pub fn with_context(self, cc: &eframe::CreationContext<'_>) -> Self {
        setup_style(&cc.egui_ctx);
        self.spawn_update_check();
        self
    }

    fn send_backend_command(&mut self, cmd: BackendCommand) {
        let name = match cmd {
            BackendCommand::Start => "start",
            BackendCommand::Stop => "stop",
            BackendCommand::Restart => "restart",
            BackendCommand::Apply => "apply",
            BackendCommand::Update { .. } => "update",
            BackendCommand::Shutdown => "exit",
        };
        if let Err(err) = self.ipc.command(name) {
            crate::log_line(&format!("IPC command {name} failed: {err}"));
            self.toast(format!("IPC error: {err}"), true);
        }
    }

    fn request_exit(&mut self) {
        if !self.exit_app.swap(true, Ordering::SeqCst) {
            let _ = self.ipc.command("exit");
        }
    }

    fn poll_ipc(&mut self, ctx: &egui::Context) {
        match self.ipc.poll() {
            Ok(snap) => {
                self.state = snap.state;
                if let Ok(mut st) = self.update_status.lock() {
                    *st = snap.update_status;
                }
                self.tray_ready = snap.tray_ready;
                for ev in snap.ui_events {
                    match ev.as_str() {
                        "show_settings" => {
                            self.tab = Tab::Settings;
                            self.settings_tab = SettingsTab::BotApi;
                        }
                        "hide" => {
                            self.hide_to_tray_requested = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        "stop_services" => {
                            self.toast(
                                tr("Службы остановлены из трея", "Services stopped from tray"),
                                false,
                            );
                        }
                        _ => {}
                    }
                }
            }
            Err(err) => {
                crate::log_line(&format!("IPC lost: {err}"));
                self.exit_app.store(true, Ordering::SeqCst);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            error,
            at: Instant::now(),
        });
    }

    fn spawn_update_check(&self) {
        if self.checking_updates.swap(true, Ordering::SeqCst) {
            return;
        }
        let paths = self.paths.clone();
        let cfg = self
            .shared
            .read()
            .map(|c| c.clone())
            .unwrap_or_else(|_| self.draft.clone());
        let updates = self.updates.clone();
        let flag = self.checking_updates.clone();
        std::thread::spawn(move || {
            let result = check_updates(&paths, &cfg);
            if let Some(err) = &result.error {
                crate::log_line(&format!("Update check error: {err}"));
            }
            crate::log_line(&format!(
                "Update check: tg-ws-proxy {} -> {}",
                result.tgws_current, result.tgws_latest
            ));
            if let Ok(mut guard) = updates.lock() {
                *guard = result;
            }
            flag.store(false, Ordering::SeqCst);
        });
    }

    fn persist(&mut self, apply: bool) {
        let mut cfg = self.draft.clone();
        cfg.normalize();
        if let Err(err) = cfg.save(&self.paths) {
            self.toast(
                if is_en() {
                    format!("Failed to save settings: {err}")
                } else {
                    format!("Не удалось сохранить настройки: {err}")
                },
                true,
            );
            return;
        }
        crate::i18n::set_language(&cfg.general.language);
        if let Ok(mut guard) = self.shared.write() {
            *guard = cfg.clone();
        }
        self.draft = cfg;
        if apply {
            self.send_backend_command(BackendCommand::Apply);
            self.toast(tr("Настройки сохранены, службы перезапускаются", "Settings saved, restarting services"), false);
        } else {
            let _ = self.ipc.reload();
            self.toast(tr("Настройки сохранены", "Settings saved"), false);
        }
    }

    fn update_available(&self) -> bool {
        self.updates.lock().map(|u| u.any()).unwrap_or(false)
    }

    fn handle_updates_tick(&mut self, ctx: &egui::Context) {
        let hours = self.draft.general.update_check_hours.max(1);
        if self.last_check_attempt.elapsed() > Duration::from_secs(hours * 3600)
            && !self.checking_updates.load(Ordering::SeqCst)
        {
            self.last_check_attempt = Instant::now();
            self.spawn_update_check();
        }

        let (busy, finished, restart_required) = self
            .update_status
            .lock()
            .map(|s| (s.busy, s.finished, s.restart_required))
            .unwrap_or((false, false, false));
        if restart_required {
            if !self.exit_app.load(Ordering::SeqCst) {
                self.exit_app.store(true, Ordering::SeqCst);
                self.toast(
                    tr(
                        "Обновление загружено, перезапуск...",
                        "Update downloaded, restarting...",
                    ),
                    false,
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }
        if busy {
            self.seen_update_finished = false;
            ctx.request_repaint_after(Duration::from_millis(300));
        } else if finished && !self.seen_update_finished {
            self.seen_update_finished = true;
            self.last_check_attempt = Instant::now();
            self.spawn_update_check();
        }

        let updates = self
            .updates
            .lock()
            .map(|u| u.clone())
            .unwrap_or_default();
        if !updates.any() {
            self.auto_update_sent = false;
            self.update_notified = false;
            return;
        }
        if !self.draft.general.auto_update && !self.update_notified && !busy {
            self.update_notified = true;
            self.show_update_dialog = true;
        }
        if self.draft.general.auto_update
            && !busy
            && !self.auto_update_sent
            && !self.checking_updates.load(Ordering::SeqCst)
        {
            self.auto_update_sent = true;
            let running = self.state.clone().running;
            let app_update = updates.has_app();
            crate::log_line(if app_update {
                "Auto-update: starting application update"
            } else {
                "Auto-update: starting component update"
            });
            self.send_backend_command(BackendCommand::Update {
                start_after: running,
            });
            self.toast(
                if app_update {
                    tr("Автоматическое обновление TgBotBridge запущено", "Automatic update of TgBotBridge started")
                } else {
                    tr("Автоматическое обновление tg-ws-proxy запущено", "Automatic update of tg-ws-proxy started")
                },
                false,
            );
        }
    }

    fn header(&mut self, ctx: &egui::Context) {
        let state = self.state.clone();
        egui::TopBottomPanel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(18, 12)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("◆").size(26.0).color(ACCENT));
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("TgBotBridge")
                                .size(20.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new("Telegram Bot API → MTProto")
                                .size(11.0)
                                .color(MUTED),
                        );
                    });
                    ui.add_space(18.0);
                    let (label, color) = if state.running {
                        (tr("● РАБОТАЕТ", "● RUNNING"), GREEN)
                    } else if state.error.is_some() {
                        (tr("● ОШИБКА", "● ERROR"), RED)
                    } else {
                        (tr("● ОСТАНОВЛЕНО", "● STOPPED"), MUTED)
                    };
                    egui::Frame::new()
                        .fill(color.gamma_multiply(0.16))
                        .corner_radius(20)
                        .inner_margin(egui::Margin::symmetric(12, 5))
                        .show(ui, |ui| {
                            ui.label(RichText::new(label).color(color).strong());
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if state.running {
                            if big_button(ui, tr("■  Остановить", "■  Stop"), RED.gamma_multiply(0.85)) {
                                self.send_backend_command(BackendCommand::Stop);
                            }
                        } else if big_button(ui, tr("▶  Запустить", "▶  Start"), GREEN.gamma_multiply(0.8)) {
                            self.persist(false);
                            self.send_backend_command(BackendCommand::Start);
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new(tr("↻  Перезапустить", "↻  Restart")).color(TEXT))
                                    .fill(CARD2)
                                    .min_size(Vec2::new(140.0, 32.0)),
                            )
                            .clicked()
                        {
                            self.persist(false);
                            self.send_backend_command(BackendCommand::Restart);
                        }
                        if self.update_available() {
                            if big_button(ui, tr("⬆  Доступно обновление", "⬆  Update available"), AMBER) {
                                self.tab = Tab::Settings;
                                self.settings_tab = SettingsTab::Updates;
                                self.show_update_dialog = true;
                            }
                        }
                    });
                });
            });
    }

    fn nav(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(192.0)
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(12, 14)),
            )
            .show(ctx, |ui| {
                for tab in [Tab::Overview, Tab::Settings, Tab::Logs] {
                    let selected = self.tab == tab;
                    if nav_item(ui, tab, selected) {
                        self.tab = tab;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                            .size(11.0)
                            .color(MUTED),
                    );
                    ui.label(
                        RichText::new("Bot API → grammers → MTProto")
                            .size(10.0)
                            .color(MUTED),
                    );
                    ui.add_space(10.0);
                    let state = self.state.clone();
                    ui.label(
                        RichText::new(if state.running {
                            tr("Службы запущены", "Services are running")
                        } else {
                            tr("Службы остановлены", "Services are stopped")
                        })
                        .size(11.0)
                        .color(if state.running { GREEN } else { MUTED }),
                    );
                });
            });
    }

    fn footer(&self, ctx: &egui::Context) {
        let state = self.state.clone();
        egui::TopBottomPanel::bottom("footer")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 5)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "tg-ws-proxy: {}:{}",
                            self.draft.tgws.host, self.draft.tgws.port
                        ))
                        .size(11.0)
                        .color(MUTED),
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "Bot API: {}:{}",
                            self.draft.botbridge.host, self.draft.botbridge.port
                        ))
                        .size(11.0)
                        .color(MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(start) = state.started_at {
                            let secs = SystemTime::now()
                                .duration_since(start)
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            ui.label(
                                RichText::new(format!("uptime {}", format_uptime(secs)))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        }
                        if let Some(pid) = state.bot_pid {
                            ui.label(
                                RichText::new(format!("bot PID {pid}"))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        }
                        if let Some(pid) = state.tgws_pid {
                            ui.label(
                                RichText::new(format!("tgws PID {pid}"))
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        }
                    });
                });
            });
    }

    fn overview(&mut self, ui: &mut egui::Ui) {
        let state = self.state.clone();
        let cfg = self.draft.clone();

        ui.heading(RichText::new(tr("Обзор", "Overview")).size(24.0).color(TEXT));
        ui.label(
            RichText::new(
                tr("Локальный HTTP Bot API принимает запросы от Home Assistant и ботов, \
                 grammers выполняет их через MTProto, а tg-ws-proxy-rs отправляет трафик \
                 на серверы Telegram через WebSocket/Cloudflare.", "Local HTTP Bot API receives requests from Home Assistant and bots, grammers executes them over MTProto, and tg-ws-proxy-rs sends traffic to Telegram servers via WebSocket/Cloudflare."),
            )
            .color(MUTED),
        );
        ui.add_space(10.0);

        if let Some(err) = &state.error {
            card(ui, |ui| {
                ui.label(RichText::new(format!("⚠  {err}")).color(RED));
            });
            ui.add_space(8.0);
        }
        for warning in &state.warnings {
            card(ui, |ui| {
                ui.label(RichText::new(format!("⚠  {warning}")).color(AMBER));
            });
            ui.add_space(6.0);
        }

        ui.columns(2, |cols| {
            card(&mut cols[0], |ui| {
                ui.label(RichText::new(tr("Состояние", "Status")).size(15.0).strong().color(TEXT));
                ui.add_space(8.0);
                let (label, color) = if state.running {
                    (tr("● Работает", "● Running"), GREEN)
                } else {
                    (tr("● Остановлено", "● Stopped"), MUTED)
                };
                ui.label(RichText::new(label).size(22.0).strong().color(color));
                ui.add_space(6.0);
                if let Some(start) = state.started_at {
                    let secs = SystemTime::now()
                        .duration_since(start)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            tr("Время работы", "Uptime"),
                            format_uptime(secs)
                        ))
                            .color(MUTED),
                    );
                }
                ui.label(
                    RichText::new(format!(
                        "tg-ws-proxy: {}   ·   Bot API: {}",
                        state
                            .tgws_pid
                            .map(|p| format!("PID {p}"))
                            .unwrap_or_else(|| "—".into()),
                        state
                            .bot_pid
                            .map(|p| format!("PID {p}"))
                            .unwrap_or_else(|| "—".into())
                    ))
                    .color(MUTED),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if state.running {
                        if ui.button(tr("Остановить", "Stop")).clicked() {
                            self.send_backend_command(BackendCommand::Stop);
                        }
                        if ui.button(tr("Перезапустить", "Restart")).clicked() {
                            self.persist(false);
                            self.send_backend_command(BackendCommand::Restart);
                        }
                    } else if ui.button(tr("Запустить", "Start")).clicked() {
                        self.persist(false);
                        self.send_backend_command(BackendCommand::Start);
                    }
                });
            });

            card(&mut cols[1], |ui| {
                ui.label(
                    RichText::new(tr("Bot API для Home Assistant", "Bot API for Home Assistant"))
                        .size(15.0)
                        .strong()
                        .color(TEXT),
                );
                ui.add_space(8.0);
                if cfg.botbridge.enabled {
                    let endpoint = bot_endpoint(&cfg);
                    ui.label(RichText::new(tr("Конечная точка API:", "API endpoint:")).color(MUTED));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&endpoint).monospace().color(TEXT));
                        if ui.small_button(tr("Копировать", "Copy")).clicked() {
                            ui.ctx().copy_text(endpoint.clone());
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(if state.bot_ready {
                            tr("Шлюз работает", "Gateway is running")
                        } else {
                            tr("Шлюз запускается / проверьте журнал", "Gateway is starting / check the log")
                        })
                        .color(if state.bot_ready { GREEN } else { AMBER }),
                    );
                    ui.label(
                        RichText::new(tr("«URL прокси» в Home Assistant оставьте пустым.", "Leave the \"Proxy URL\" field empty in Home Assistant."))
                            .size(10.0)
                            .color(MUTED),
                    );
                } else {
                    ui.label(
                        RichText::new(
                            tr("Шлюз выключен. Включите его на вкладке «Bot API» и \
                             укажите API ID, API hash и токен бота.", "Gateway is disabled. Enable it on the \"Bot API\" tab and specify API ID, API hash, and a bot token."),
                        )
                        .color(MUTED),
                    );
                }
            });
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(RichText::new(tr("Что проксируется", "What is proxied")).size(15.0).strong().color(TEXT));
            ui.label(
                RichText::new(
                    tr("Только Bot API-запросы к Telegram. Они принимаются по HTTP, \
                     выполняются через grammers и уходят в MTProto. Другой трафик \
                     (браузер, веб-версия Telegram, HTTPS-сайты) это приложение \
                     не проксирует.", "Only Bot API requests to Telegram. They are received over HTTP, executed via grammers, and sent over MTProto. Other traffic (browser, Telegram Web, HTTPS websites) is not proxied by this application."),
                )
                .color(MUTED),
            );
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Последние записи", "Recent entries")).size(15.0).strong().color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button(tr("Открыть журнал", "Open log")).clicked() {
                        self.tab = Tab::Logs;
                    }
                });
            });
            ui.add_space(4.0);
            let mut text = last_lines(&self.log.text, 8);
            ui.add(
                TextEdit::multiline(&mut text)
                    .code_editor()
                    .desired_rows(8)
                    .desired_width(f32::INFINITY)
                    .interactive(false),
            );
        });
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading(RichText::new(tr("Настройки", "Settings")).size(24.0).color(TEXT));
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for tab in [
                SettingsTab::Tgws,
                SettingsTab::BotApi,
                SettingsTab::Updates,
                SettingsTab::General,
            ] {
                if settings_tab_button(ui, tab, self.settings_tab == tab) {
                    self.settings_tab = tab;
                }
            }
        });
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(10.0);
        match self.settings_tab {
            SettingsTab::Tgws => self.tgws_tab(ui),
            SettingsTab::BotApi => self.botapi_tab(ui),
            SettingsTab::Updates => self.updates_tab(ui),
            SettingsTab::General => self.general_tab(ui),
        }
    }

    fn tgws_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading(RichText::new("TG-WS-PROXY").size(24.0).color(TEXT));
        ui.label(
            RichText::new(
                tr("Внутренний MTProto-выход (tg-ws-proxy-rs). Принимает MTProto от Bot API-шлюза \
                 (grammers) и отправляет его на серверы Telegram через WebSocket / Cloudflare.", "Internal MTProto egress (tg-ws-proxy-rs). Accepts MTProto from the Bot API gateway (grammers) and sends it to Telegram servers via WebSocket / Cloudflare."),
            )
            .color(MUTED),
        );
        ui.add_space(8.0);

        egui::Grid::new("tgws_form")
            .num_columns(2)
            .spacing([18.0, 10.0])
            .min_col_width(180.0)
            .show(ui, |ui| {
                ui.label(RichText::new(tr("IP-адрес", "IP address")).color(MUTED));
                ui.add(TextEdit::singleline(&mut self.draft.tgws.host).desired_width(260.0));
                ui.end_row();

                ui.label(RichText::new(tr("Порт", "Port")).color(MUTED));
                ui.add(egui::DragValue::new(&mut self.draft.tgws.port).range(1..=65535));
                ui.end_row();

                ui.label(
                    RichText::new(tr(
                        "SOCKS5 порт для grammers",
                        "SOCKS5 port for grammers",
                    ))
                    .color(MUTED),
                );
                ui.add(egui::DragValue::new(&mut self.draft.tgws.socks_port).range(1..=65535));
                ui.end_row();

                ui.label(RichText::new(tr("Ключ (secret)", "Secret key")).color(MUTED));
                ui.horizontal(|ui| {
                    let mut secret = self.draft.tgws.secret.clone();
                    let response = ui.add(
                        TextEdit::singleline(&mut secret)
                            .password(!self.secret_visible)
                            .desired_width(260.0)
                            .font(egui::TextStyle::Monospace),
                    );
                    if response.changed() {
                        self.draft.tgws.secret = secret;
                    }
                    if ui
                        .button(if self.secret_visible { "🙈" } else { "👁" })
                        .clicked()
                    {
                        self.secret_visible = !self.secret_visible;
                    }
                    if ui.button(tr("Сгенерировать", "Generate")).clicked() {
                        self.draft.tgws.secret = random_secret_hex();
                    }
                });
                ui.end_row();

                ui.label(RichText::new("DC — IP").color(MUTED));
                ui.vertical(|ui| {
                    let mut dc = self.draft.tgws.dc_ips.clone();
                    let r = ui.add(
                        TextEdit::multiline(&mut dc)
                            .desired_rows(3)
                            .desired_width(340.0)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("2:149.154.167.220"),
                    );
                    if r.changed() {
                        self.draft.tgws.dc_ips = dc;
                    }
                    ui.label(
                        RichText::new(tr("По одному правилу на строку, формат DC:IP", "One rule per line, DC:IP format"))
                            .size(10.0)
                            .color(MUTED),
                    );
                });
                ui.end_row();
            });

        ui.add_space(12.0);
        card(ui, |ui| {
            ui.label(
                RichText::new(tr("Cloudflare / транспорт", "Cloudflare / transport"))
                    .size(14.0)
                    .strong()
                    .color(TEXT),
            );
            ui.add_space(4.0);
            ui.checkbox(
                &mut self.draft.tgws.cfproxy,
                tr("Включить Cloudflare-прокси (fallback)", "Enable Cloudflare proxy (fallback)"),
            );
            ui.checkbox(
                &mut self.draft.tgws.h2,
                tr("HTTP/2 мультиплексирование для медиа", "HTTP/2 multiplexing for media"),
            );
            ui.checkbox(
                &mut self.draft.tgws.no_secure,
                tr("Разрешить порт 80 (--no-secure)", "Allow port 80 (--no-secure)"),
            );
            ui.checkbox(
                &mut self.draft.tgws.force_test_dc,
                tr("Тестовые DC (--force-test-dc)", "Test DCs (--force-test-dc)"),
            );
            ui.add_space(6.0);
            egui::Grid::new("tgws_cf")
                .num_columns(2)
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(tr("Свои CF-домены", "Custom CF domains")).color(MUTED));
                    ui.add(
                        TextEdit::singleline(&mut self.draft.tgws.cfproxy_domains)
                            .desired_width(360.0)
                            .hint_text(tr("через запятую", "comma-separated")),
                    );
                    ui.end_row();
                    ui.label(RichText::new(tr("CF Worker-домены", "CF Worker domains")).color(MUTED));
                    ui.add(
                        TextEdit::singleline(&mut self.draft.tgws.cfproxy_worker_domains)
                            .desired_width(360.0)
                            .hint_text(tr("через запятую", "comma-separated")),
                    );
                    ui.end_row();
                    ui.label(RichText::new(tr("Fake TLS домен", "Fake TLS domain")).color(MUTED));
                    ui.add(
                        TextEdit::singleline(&mut self.draft.tgws.fake_tls_domain)
                            .desired_width(360.0)
                            .hint_text(tr("например, example.com", "e.g. example.com")),
                    );
                    ui.end_row();
                });
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(
                RichText::new(tr("Производительность", "Performance"))
                    .size(14.0)
                    .strong()
                    .color(TEXT),
            );
            egui::Grid::new("tgws_perf")
                .num_columns(2)
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(tr("Буфер сокета, КБ", "Socket buffer, KB")).color(MUTED));
                    ui.add(egui::DragValue::new(&mut self.draft.tgws.buf_kb).range(4..=4096));
                    ui.end_row();
                    ui.label(RichText::new(tr("Размер пула WS на DC", "WS pool size per DC")).color(MUTED));
                    ui.add(egui::DragValue::new(&mut self.draft.tgws.pool_size).range(0..=64));
                    ui.end_row();
                    ui.label(RichText::new(tr("Макс. размер журнала, МБ", "Max log size, MB")).color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut self.draft.tgws.log_max_mb)
                            .range(1.0..=100.0)
                            .speed(0.5),
                    );
                    ui.end_row();
                });
            ui.checkbox(
                &mut self.draft.tgws.verbose,
                tr("Подробный журнал tg-ws-proxy", "Verbose tg-ws-proxy log"),
            );
        });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button(tr("💾  Сохранить и перезапустить", "💾  Save and restart")).clicked() {
                match parse_dc_ips(&self.draft.tgws.dc_ips) {
                    Ok(_) if is_hex_secret(&self.draft.tgws.secret) => self.persist(true),
                    Ok(_) => self.toast(tr("Secret должен содержать 32 hex-символа", "Secret must contain 32 hex characters"), true),
                    Err(e) => self.toast(e, true),
                }
            }
            if ui.button(tr("Открыть каталог tg-ws-proxy", "Open tg-ws-proxy directory")).clicked() {
                open_path(&self.paths.components_dir());
            }
        });
    }

    fn botapi_tab(&mut self, ui: &mut egui::Ui) {
        let state = self.state.clone();
        ui.horizontal(|ui| {
            ui.heading(RichText::new("Bot API").size(24.0).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(tr("❓  Справка: API ID и API hash", "❓  Help: API ID and API hash")).color(TEXT),
                        )
                        .fill(CARD2)
                        .min_size(Vec2::new(250.0, 32.0)),
                    )
                    .clicked()
                {
                    self.show_api_help = true;
                }
            });
        });
        ui.label(
            RichText::new(
                tr("Локальный HTTP Bot API для Home Assistant, aiogram и python-telegram-bot. \
                 Принимает запросы к api.telegram.org и выполняет их через MTProto.", "Local HTTP Bot API for Home Assistant, aiogram, and python-telegram-bot. Accepts requests to api.telegram.org and executes them over MTProto."),
            )
            .color(MUTED),
        );
        ui.add_space(10.0);

        card(ui, |ui| {
            ui.label(RichText::new(tr("Шлюз", "Gateway")).size(15.0).strong().color(TEXT));
            ui.checkbox(
                &mut self.draft.botbridge.enabled,
                tr("Включить локальный Bot API шлюз", "Enable local Bot API gateway"),
            );
            ui.add_space(4.0);
            egui::Grid::new("botbridge_form")
                .num_columns(2)
                .spacing([16.0, 8.0])
                .min_col_width(190.0)
                .show(ui, |ui| {
                    ui.label(RichText::new(tr("Слушать адрес", "Listen address")).color(MUTED));
                    ui.add(
                        TextEdit::singleline(&mut self.draft.botbridge.host)
                            .desired_width(220.0)
                            .hint_text("0.0.0.0"),
                    );
                    ui.end_row();
                    ui.label(RichText::new(tr("Порт", "Port")).color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut self.draft.botbridge.port).range(1..=65535),
                    );
                    ui.end_row();
                    ui.label(RichText::new("API ID").color(MUTED));
                    ui.add(
                        TextEdit::singleline(&mut self.draft.botbridge.api_id)
                            .desired_width(220.0)
                            .hint_text("my.telegram.org/apps"),
                    );
                    ui.end_row();
                    ui.label(RichText::new("API hash").color(MUTED));
                    ui.horizontal(|ui| {
                        let mut hash = self.draft.botbridge.api_hash.clone();
                        let r = ui.add(
                            TextEdit::singleline(&mut hash)
                                .password(!self.bot_hash_visible)
                                .desired_width(320.0),
                        );
                        if r.changed() {
                            self.draft.botbridge.api_hash = hash;
                        }
                        if ui
                            .button(if self.bot_hash_visible { "🙈" } else { "👁" })
                            .clicked()
                        {
                            self.bot_hash_visible = !self.bot_hash_visible;
                        }
                    });
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Токены ботов", "Bot tokens")).color(MUTED));
            let mut tokens = self.draft.botbridge.tokens.clone();
            let r = ui.add(
                TextEdit::multiline(&mut tokens)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace)
                    .hint_text(tr("123456789:AA... — по одному на строку", "123456789:AA... — one per line")),
            );
            if r.changed() {
                self.draft.botbridge.tokens = tokens;
            }
            ui.label(
                RichText::new(
                    tr("API ID и API hash выдаются на my.telegram.org → API development tools. \
                     Без них grammers не сможет подключиться к Telegram.", "API ID and API hash are issued at my.telegram.org → API development tools. Without them grammers cannot connect to Telegram."),
                )
                .size(10.0)
                .color(MUTED),
            );

            ui.add_space(8.0);
            let endpoint = bot_endpoint(&self.draft);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Endpoint для Home Assistant:", "Home Assistant endpoint:")).color(MUTED));
                ui.label(RichText::new(&endpoint).monospace().color(TEXT));
                if ui.small_button(tr("Копировать", "Copy")).clicked() {
                    ui.ctx().copy_text(endpoint.clone());
                }
            });
            if let Some(ip) = local_ip() {
                ui.label(
                    RichText::new(format!(
                        "{}: http://127.0.0.1:{}   ·   {}: http://{ip}:{}",
                        tr("Локально", "Local"),
                        self.draft.botbridge.port,
                        tr("В сети", "Network"),
                        self.draft.botbridge.port
                    ))
                    .size(10.0)
                    .color(MUTED),
                );
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(tr("💾  Сохранить и перезапустить", "💾  Save and restart")).clicked() {
                    if self.draft.botbridge.enabled {
                        let ok_id = self
                            .draft
                            .botbridge
                            .api_id
                            .trim()
                            .parse::<u64>()
                            .is_ok();
                        let ok_hash = self.draft.botbridge.api_hash.trim().len() >= 16;
                        let ok_tokens = !crate::config::parse_tokens(
                            &self.draft.botbridge.tokens,
                        )
                        .is_empty();
                        if !ok_id {
                            self.toast(tr("Укажите числовой API ID", "Enter a numeric API ID"), true);
                        } else if !ok_hash {
                            self.toast(tr("Укажите API hash", "Enter API hash"), true);
                        } else if !ok_tokens {
                            self.toast(tr("Укажите хотя бы один токен бота", "Enter at least one bot token"), true);
                        } else {
                            self.persist(true);
                        }
                    } else {
                        self.persist(true);
                    }
                }
                if ui.button(tr("Открыть каталог", "Open directory")).clicked() {
                    open_path(&self.paths.data().join("botbridge"));
                }
                if ui.button(tr("Открыть журнал", "Open log")).clicked() {
                    open_path(&self.paths.botbridge_log());
                }
            });

            ui.add_space(6.0);
            let status = if self.draft.botbridge.enabled {
                if state.bot_ready {
                    tr("работает", "running").to_string()
                } else if let Some(pid) = state.bot_pid {
                    format!("{} (PID {pid})", tr("запускается", "starting"))
                } else {
                    tr("не запущен", "not running").to_string()
                }
            } else {
                tr("выключен", "disabled").to_string()
            };
            ui.label(
                RichText::new(format!(
                    "{}: {status}",
                    tr("Статус шлюза", "Gateway status")
                ))
                    .color(if state.bot_ready { GREEN } else { MUTED }),
            );
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(
                RichText::new(tr("Настройка Home Assistant", "Home Assistant setup"))
                    .size(15.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new(
                    tr("В интеграции Telegram Bot укажите:\n\
                     • «Конечная точка API» = http://<IP этого компьютера>:8096\n\
                     • «URL прокси» = пусто\n\n\
                     Если Home Assistant в виртуальной машине, используйте IP Windows-хоста \
                     в локальной сети и разрешите входящий порт 8096 в брандмауэре.", "In the Telegram Bot integration, set:\n• \"API endpoint\" = http://<this computer's IP>:8096\n• \"Proxy URL\" = empty\n\nIf Home Assistant runs in a virtual machine, use the Windows host's LAN IP and allow inbound port 8096 in Windows Firewall."),
                )
                .color(MUTED),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    tr("Поле «URL прокси» — это обычный HTTP-прокси для api.telegram.org, \
                     оно здесь не используется. Шлюз сам является конечной точкой Bot API.", "The \"Proxy URL\" field is a regular HTTP proxy for api.telegram.org, it is not used here. The gateway itself is the Bot API endpoint."),
                )
                .color(MUTED),
            );
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(
                RichText::new(tr("Ограничения", "Limitations"))
                    .size(15.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new(
                    tr("Поддерживаются основные методы Bot API (getMe, getUpdates, sendMessage, \
                     sendPhoto, sendDocument, editMessageText, deleteMessage, answerCallbackQuery, \
                     setMyCommands, getFile и др.). Сложные методы могут требовать доработки.\n\
                     Мост написан на Rust с использованием grammers (MIT) и tg-ws-proxy-rs (MIT).", "Core Bot API methods are supported (getMe, getUpdates, sendMessage, getChat, sendPhoto, sendDocument, editMessageText, deleteMessage, answerCallbackQuery, setMyCommands, getFile, etc.). Advanced methods may require additional work.\nThe bridge is written in Rust using grammers (MIT) and tg-ws-proxy-rs (MIT)."),
                )
                .color(MUTED),
            );
        });
    }

    fn updates_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading(RichText::new(tr("Обновления", "Updates")).size(24.0).color(TEXT));
        ui.label(
            RichText::new(
                tr("Приложение следит за релизами TgBotBridge Rust и tg-ws-proxy-rs на GitHub. \
                 При включённом автообновлении новая версия скачивается, \
                 устанавливается и приложение перезапускается.", "The application monitors TgBotBridge Rust and tg-ws-proxy-rs releases on GitHub. When auto-update is enabled, a new version is downloaded, installed, and the application restarts."),
            )
            .color(MUTED),
        );
        ui.add_space(10.0);

        let updates = self
            .updates
            .lock()
            .map(|u| u.clone())
            .unwrap_or_default();
        let status = self
            .update_status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        let busy = status.busy;

        card(ui, |ui| {
            ui.label(
                RichText::new("TgBotBridge")
                    .size(16.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    tr("Установлено", "Installed"),
                    updates.app_current
                ))
                .color(MUTED),
            );
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    tr("Последний релиз", "Latest release"),
                    if updates.app_latest.is_empty() {
                        "—"
                    } else {
                        updates.app_latest.as_str()
                    }
                ))
                .color(MUTED),
            );
            if updates.app_newer() {
                if updates.has_app() {
                    ui.label(
                        RichText::new(tr("Доступно обновление", "Update available"))
                            .color(AMBER)
                            .strong(),
                    );
                } else {
                    ui.label(
                        RichText::new(tr("Доступно обновление, но в релизе нет ZIP-архива", "Update available, but the release has no ZIP archive"))
                            .color(AMBER)
                            .strong(),
                    );
                }
            } else {
                ui.label(RichText::new(tr("Актуально", "Up to date")).color(GREEN));
            }
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(
                RichText::new("tg-ws-proxy")
                    .size(16.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    tr("Установлено", "Installed"),
                    updates.tgws_current
                ))
                .color(MUTED),
            );
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    tr("Последний релиз", "Latest release"),
                    if updates.tgws_latest.is_empty() {
                        "—"
                    } else {
                        updates.tgws_latest.as_str()
                    }
                ))
                .color(MUTED),
            );
            if updates.has_tgws() {
                ui.label(
                    RichText::new(tr("Доступно обновление", "Update available"))
                        .color(AMBER)
                        .strong(),
                );
            } else {
                ui.label(RichText::new(tr("Актуально", "Up to date")).color(GREEN));
            }
        });

        if let Some(err) = &updates.error {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("⚠ {err}"))
                    .color(AMBER)
                    .size(11.0),
            );
        }

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.checkbox(
                &mut self.draft.general.auto_update,
                tr("Автоматически устанавливать обновления без подтверждения", "Automatically install updates without confirmation"),
            );
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Проверять каждые", "Check every")).color(MUTED));
                ui.add(
                    egui::DragValue::new(&mut self.draft.general.update_check_hours)
                        .range(1..=168),
                );
                ui.label(RichText::new(tr("час(ов)", "hour(s)")).color(MUTED));
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !self.checking_updates.load(Ordering::SeqCst),
                        egui::Button::new(tr("↻  Проверить сейчас", "↻  Check now")),
                    )
                    .clicked()
                {
                    self.last_check_attempt = Instant::now();
                    self.spawn_update_check();
                    self.toast(tr("Проверка обновлений запущена", "Update check started"), false);
                }
                if ui.button(tr("💾  Сохранить настройки", "💾  Save settings")).clicked() {
                    self.persist(false);
                }
                let can_update = updates.any() && !busy;
                if ui
                    .add_enabled(can_update, egui::Button::new(tr("⬆  Обновить сейчас", "⬆  Update now")))
                    .clicked()
                {
                    let running = self.state.clone().running;
                    self.send_backend_command(BackendCommand::Update {
                        start_after: running,
                    });
                    self.show_update_dialog = false;
                }
                if ui.button(tr("Релизы TgBotBridge Rust", "TgBotBridge Rust releases")).clicked() {
                    open_url(if updates.app_release_url.is_empty() {
                        "https://github.com/THFNya/TgBotBridge-Rust/releases"
                    } else {
                        updates.app_release_url.as_str()
                    });
                }
                if ui.button(tr("Релизы tg-ws-proxy-rs", "tg-ws-proxy-rs releases")).clicked() {
                    open_url("https://github.com/valnesfjord/tg-ws-proxy-rs/releases");
                }
            });

            if busy || status.finished || status.error.is_some() {
                ui.add_space(8.0);
                if busy {
                    ui.add(egui::ProgressBar::new(0.5).animate(true).show_percentage());
                }
                ui.label(
                    RichText::new(if status.detail.is_empty() {
                        status.title.clone()
                    } else {
                        format!("{}: {}", status.title, status.detail)
                    })
                    .color(if status.error.is_some() { RED } else { MUTED }),
                );
                if let Some(err) = &status.error {
                    ui.label(RichText::new(err).color(RED).size(11.0));
                }
            }

            if updates.checked_at > 0 {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "{}: {} {}",
                        tr("Последняя проверка", "Last check"),
                        format_age(now_secs().saturating_sub(updates.checked_at)),
                        tr("назад", "ago")
                    ))
                    .size(11.0)
                    .color(MUTED),
                );
            }
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(
                RichText::new(tr("Как работают обновления", "How updates work"))
                    .size(14.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new(
                    tr("Для TgBotBridge Rust скачивается ZIP-архив, прикреплённый к последнему \
                     релизу на GitHub (TgBotBridge.exe, tg-ws-proxy.exe, Docs, licenses). \
                     Файлы заменяются с сохранением data/, после чего приложение \
                     перезапускается. Для tg-ws-proxy-rs скачивается Windows-архив релиза \
                     и заменяется tg-ws-proxy.exe.", "For TgBotBridge Rust, the ZIP archive attached to the latest GitHub release is downloaded (TgBotBridge.exe, tg-ws-proxy.exe, Docs, licenses). Files are replaced while preserving data/, then the application restarts. For tg-ws-proxy-rs, the release Windows archive is downloaded and tg-ws-proxy.exe is replaced."),
                )
                .color(MUTED),
            );
        });
    }

    fn general_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading(RichText::new(tr("Общие", "General")).size(24.0).color(TEXT));
        ui.add_space(8.0);

        card(ui, |ui| {
            ui.label(
                RichText::new(tr("Запуск и поведение", "Startup and behavior"))
                    .size(15.0)
                    .strong()
                    .color(TEXT),
            );
            ui.add_space(6.0);
            let old_lang = self.draft.general.language.clone();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(tr("Язык интерфейса", "Interface language")).color(MUTED),
                );
                egui::ComboBox::from_id_salt("language")
                    .selected_text(if old_lang == "en" { "English" } else { "Русский" })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.draft.general.language,
                            "ru".to_string(),
                            "Русский",
                        );
                        ui.selectable_value(
                            &mut self.draft.general.language,
                            "en".to_string(),
                            "English",
                        );
                    });
            });
            if self.draft.general.language != old_lang {
                crate::i18n::set_language(&self.draft.general.language);
                ui.ctx().request_repaint();
            }
            ui.add_space(4.0);
            let old_autostart = self.draft.general.autostart;
            ui.checkbox(
                &mut self.draft.general.autostart,
                tr("Запускать при входе в Windows (задача с правами администратора, без UAC)", "Run at Windows sign-in (scheduled task with admin rights, no UAC)"),
            );
            ui.checkbox(
                &mut self.draft.general.start_in_tray,
                tr("При запуске открывать только в трее (без окна)", "Start minimized to tray (no window)"),
            );
            ui.checkbox(
                &mut self.draft.general.close_to_tray,
                tr("При закрытии крестиком оставлять в трее", "Close button minimizes to tray"),
            );
            ui.label(
                RichText::new(
                    tr("Иконка в трее присутствует всегда. Двойной клик по ней \
                     восстанавливает/сворачивает окно, правая кнопка открывает меню.", "The tray icon is always present. Double-click it to restore/hide the window; right-click opens the menu."),
                )
                .size(10.0)
                .color(MUTED),
            );
            ui.checkbox(
                &mut self.draft.general.auto_restart,
                tr("Автоматически перезапускать упавшие компоненты", "Automatically restart failed components"),
            );
            ui.checkbox(
                &mut self.draft.general.confirm_exit,
                tr("Спрашивать подтверждение при выходе (если не включено закрытие в трей)", "Ask for confirmation on exit (if minimize-to-tray is disabled)"),
            );
            ui.checkbox(
                &mut self.draft.general.verbose_log,
                tr("Подробное журналирование (приложение и шлюз)", "Verbose logging (application and gateway)"),
            );
            if self.draft.general.autostart != old_autostart {
                let result = if self.draft.general.autostart {
                    let exe = std::env::current_exe().unwrap_or_default();
                    autostart::enable(&exe)
                } else {
                    autostart::disable()
                };
                match result {
                    Ok(()) => {
                        self.toast(
                            if self.draft.general.autostart {
                                tr("Автозапуск включён", "Autostart enabled")
                            } else {
                                tr("Автозапуск выключен", "Autostart disabled")
                            },
                            false,
                        );
                        self.persist(false);
                    }
                    Err(err) => {
                        self.draft.general.autostart = old_autostart;
                        self.toast(err, true);
                    }
                }
            }
            ui.add_space(8.0);
            if ui.button(tr("💾  Сохранить и применить", "💾  Save and apply")).clicked() {
                self.persist(true);
            }
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(
                RichText::new(tr("Папки и журналы", "Folders and logs"))
                    .size(15.0)
                    .strong()
                    .color(TEXT),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Открыть папку программы", "Open program folder")).clicked() {
                    open_path(&self.paths.root);
                }
                if ui.button(tr("Открыть данные", "Open data")).clicked() {
                    open_path(&self.paths.data());
                }
                if ui.button(tr("Открыть журналы", "Open logs")).clicked() {
                    open_path(&self.paths.logs());
                }
                if ui.button(tr("Открыть конфиг", "Open config")).clicked() {
                    open_path(&self.paths.config_file());
                }
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "{}: {}",
                    tr("Корень", "Root"),
                    self.paths.root.display()
                ))
                    .size(11.0)
                    .color(MUTED),
            );
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(
                RichText::new(tr("UAC и права", "UAC and permissions"))
                    .size(15.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new(
                    tr("Приложение запускается с правами администратора один раз — при старте. \
                     Это нужно для запуска компонентов и создания задачи автозапуска. \
                     При включённом автозапуске задача планировщика запускает программу \
                     с повышенными правами без повторного запроса UAC.", "The application starts with administrator rights once, at launch. This is required to start components and create the autostart task. With autostart enabled, the Task Scheduler launches the program with elevated rights without another UAC prompt."),
                )
                .color(MUTED),
            );
        });

        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(
                RichText::new(tr("О программе", "About"))
                    .size(15.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new(if is_en() {
                    format!(
                        "TgBotBridge {}\n\
                         Purpose: HTTP Bot API → MTProto via grammers and tg-ws-proxy-rs.\n\
                         Components: grammers (MIT), valnesfjord/tg-ws-proxy-rs (MIT), \
                         Rust + egui.\n\
                         No Python or external runtime.",
                        env!("CARGO_PKG_VERSION")
                    )
                } else {
                    format!(
                        "TgBotBridge {}\n\
                         Назначение: HTTP Bot API → MTProto через grammers и tg-ws-proxy-rs.\n\
                         Компоненты: grammers (MIT), valnesfjord/tg-ws-proxy-rs (MIT), \
                         Rust + egui.\n\
                         Без Python и внешнего runtime.",
                        env!("CARGO_PKG_VERSION")
                    )
                })
                .color(MUTED),
            );
            ui.add_space(4.0);
            if ui.button(tr("Открыть документацию", "Open documentation")).clicked() {
                open_path(self.paths.root.join("Docs"));
            }
        });
    }

    fn logs_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading(RichText::new(tr("Журнал", "Logs")).size(24.0).color(TEXT));
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("log_source")
                .selected_text(self.log.source.title())
                .show_ui(ui, |ui| {
                    for source in [LogSource::BotApi, LogSource::Tgws, LogSource::App] {
                        if ui
                            .selectable_value(&mut self.log.source, source, source.title())
                            .clicked()
                        {
                            self.log.set_source(&self.paths, source);
                        }
                    }
                });
            if ui.button(tr("Обновить", "Refresh")).clicked() {
                self.log.refresh(true);
            }
            ui.checkbox(&mut self.log.auto, tr("Автообновление", "Auto-refresh"));
            if ui.button(tr("Копировать всё", "Copy all")).clicked() {
                ui.ctx().copy_text(self.log.text.clone());
            }
            if ui.button(tr("Открыть файл", "Open file")).clicked() {
                open_path(&self.log.path);
            }
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "{}: {}",
                tr("Файл", "File"),
                self.log.path.display()
            ))
                .size(11.0)
                .color(MUTED),
        );
        ui.add_space(4.0);
        egui::Frame::new()
            .fill(CARD)
            .corner_radius(10)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        let mut text = self.log.text.clone();
                        ui.add(
                            TextEdit::multiline(&mut text)
                                .code_editor()
                                .desired_width(f32::INFINITY)
                                .interactive(false),
                        );
                    });
            });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.show_api_help {
            let mut open = self.show_api_help;
            let mut close_requested = false;
            egui::Window::new(tr("Справка: API ID и API hash", "Help: API ID and API hash"))
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_width(720.0)
                .max_height(620.0)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ScrollArea::vertical().max_height(540.0).show(ui, |ui| {
                        ui.label(
                            RichText::new(tr("Что это такое?", "What is it?"))
                                .size(16.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new(
                                tr("API ID и API hash — это идентификатор и секретный ключ \
                                 приложения Telegram API, зарегистрированного на вашем аккаунте. \
                                 Они говорят серверам Telegram, какое приложение подключается.\n\n\
                                 Это НЕ токен бота. Токен бота выдаёт @BotFather и он \
                                 авторизует конкретного бота. API ID/hash — это «паспорт» \
                                 приложения, через которое grammers подключается к Telegram. \
                                 Один API ID/hash может использоваться для нескольких ботов.", "API ID and API hash are the identifier and secret key of the Telegram API application registered to your account. They tell Telegram servers which application is connecting.\n\nThis is NOT a bot token. A bot token is issued by @BotFather and authorizes a specific bot. API ID/hash is the \"passport\" of the application through which grammers connects to Telegram. One API ID/hash can be used for multiple bots."),
                            )
                            .color(MUTED),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(tr("Зачем они нужны", "Why are they needed?"))
                                .size(16.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new(
                                tr("Telegram не разрешает подключаться к MTProto без \
                                 зарегистрированного приложения. Без API ID/hash grammers \
                                 не сможет установить соединение, и Bot API-шлюз не заработает. \
                                 Поэтому их нужно получить один раз и вписать на вкладке Bot API.", "Telegram does not allow MTProto connections without a registered application. Without API ID/hash grammers cannot establish a connection, and the Bot API gateway will not work. So you need to obtain them once and enter them on the Bot API tab."),
                            )
                            .color(MUTED),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(tr("Как получить", "How to get them"))
                                .size(16.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new(
                                tr("1. Откройте https://my.telegram.org и войдите под своим \
                                 аккаунтом Telegram (номер телефона + код подтверждения).\n\
                                 2. На главной странице выберите «API development tools».\n\
                                 3. Откроется форма «Create new application»:\n\
                                    • App title — любое название, не короче 5 символов \
                                      (например, «My Home Assistant»);\n\
                                    • Short name — 5–32 латинских буквы/цифры \
                                      (например, «homeassistant»);\n\
                                    • URL — можно оставить пустым;\n\
                                    • Platform — выберите «Other» или «Bot / Server»;\n\
                                    • Description — можно оставить пустым.\n\
                                 4. Нажмите «Create application».\n\
                                 5. На странице приложения найдите «App api_id» (число) \
                                    и «App api_hash» (32 hex-символа). Скопируйте оба значения.\n\
                                 6. Вставьте их в поля API ID и API hash на вкладке Bot API \
                                    и нажмите «Сохранить и перезапустить».", "1. Open https://my.telegram.org and sign in with your Telegram account (phone number + confirmation code).\n2. On the main page, select \"API development tools\".\n3. The \"Create new application\" form opens:\n   • App title — any name, at least 5 characters (for example, \"My Home Assistant\");\n   • Short name — 5–32 Latin letters/digits (for example, \"homeassistant\");\n   • URL — can be left empty;\n   • Platform — choose \"Other\" or \"Bot / Server\";\n   • Description — can be left empty.\n4. Click \"Create application\".\n5. On the application page, find \"App api_id\" (number) and \"App api_hash\" (32 hex characters). Copy both values.\n6. Paste them into the API ID and API hash fields on the Bot API tab and click \"Save and restart\"."),
                            )
                            .color(MUTED),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(tr("Важно", "Important"))
                                .size(16.0)
                                .strong()
                                .color(TEXT),
                        );
                        ui.label(
                            RichText::new(
                                tr("• API hash — секрет. Не публикуйте его и не передавайте третьим лицам.\n\
                                 • Если приложение уже создано, повторно создавать его не нужно: \
                                   значения уже есть на странице my.telegram.org.\n\
                                 • Токен бота берётся отдельно: @BotFather → /newbot → токен вида \
                                   123456789:AA...\n\
                                 • Если Telegram пишет «api_id/api_hash combination is invalid», \
                                   проверьте, что скопированы оба значения без пробелов.\n\
                                 • После изменения API ID/hash/токенов сохраните настройки — \
                                   шлюз перезапустится.", "• API hash is a secret. Do not publish it or share it with third parties.\n• If the application already exists, you do not need to create it again: the values are already on the my.telegram.org page.\n• The bot token is obtained separately: @BotFather → /newbot → a token like 123456789:AA...\n• If Telegram says \"api_id/api_hash combination is invalid\", check that both values were copied without spaces.\n• After changing API ID/hash/tokens, save the settings — the gateway will restart."),
                            )
                            .color(MUTED),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(tr("Открыть my.telegram.org", "Open my.telegram.org")).color(TEXT),
                                    )
                                    .fill(ACCENT.gamma_multiply(0.8)),
                                )
                                .clicked()
                            {
                                open_url("https://my.telegram.org");
                            }
                            if ui.button(tr("Закрыть", "Close")).clicked() {
                                close_requested = true;
                            }
                        });
                    });
                });
            self.show_api_help = open && !close_requested;
        }

        if self.show_update_dialog {
            let updates = self
                .updates
                .lock()
                .map(|u| u.clone())
                .unwrap_or_default();
            let mut open = self.show_update_dialog;
            egui::Window::new(tr("Доступно обновление", "Update available"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    if updates.has_app() {
                        ui.label(
                            RichText::new(format!(
                                "TgBotBridge: {} → {}",
                                updates.app_current, updates.app_latest
                            ))
                            .color(TEXT),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                tr("Службы будут остановлены, файлы приложения заменены, \
                                 после чего TgBotBridge автоматически перезапустится. \
                                 Настройки в data/ сохранятся.", "Services will be stopped, application files replaced, and then TgBotBridge will restart automatically. Settings in data/ will be preserved."),
                            )
                            .color(MUTED),
                        );
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "tg-ws-proxy: {} → {}",
                                updates.tgws_current, updates.tgws_latest
                            ))
                            .color(TEXT),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                tr("Компонент будет остановлен, заменён и запущен снова. \
                                 Настройки сохранятся.", "The component will be stopped, replaced, and started again. Settings will be preserved."),
                            )
                            .color(MUTED),
                        );
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Обновить сейчас", "Update now")).clicked() {
                            let running = self.state.clone().running;
                            self.send_backend_command(BackendCommand::Update {
                                start_after: running,
                            });
                            self.show_update_dialog = false;
                            self.tab = Tab::Settings;
                            self.settings_tab = SettingsTab::Updates;
                        }
                        if ui.button(tr("Позже", "Later")).clicked() {
                            self.show_update_dialog = false;
                        }
                    });
                });
            if !open {
                self.show_update_dialog = false;
            }
        }

        if self.show_close_dialog {
            egui::Window::new(tr("Выход", "Exit"))
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(
                            tr("Остановить шлюз и закрыть программу?\n\
                             Активные Bot API-запросы будут прерваны.", "Stop the gateway and close the application?\nActive Bot API requests will be interrupted."),
                        )
                        .color(TEXT),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Выйти", "Exit")).clicked() {
                            self.request_exit();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.button(tr("Отмена", "Cancel")).clicked() {
                            self.show_close_dialog = false;
                        }
                    });
                });
        }

        if let Some(toast) = &self.toast {
            if toast.at.elapsed() > Duration::from_secs(7) {
                self.toast = None;
            }
        }
        if let Some(toast) = &self.toast {
            egui::Area::new(egui::Id::new("toast"))
                .anchor(Align2::RIGHT_BOTTOM, [-18.0, -46.0])
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(if toast.error {
                            Color32::from_rgb(70, 28, 32)
                        } else {
                            Color32::from_rgb(25, 50, 38)
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if toast.error { RED } else { GREEN },
                        ))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(&toast.text)
                                    .color(if toast.error { Color32::WHITE } else { TEXT }),
                            );
                        });
                });
        }
    }


}

impl Drop for GuiApp {
    fn drop(&mut self) {
        crate::log_line("GUI state dropped");
    }
}

impl eframe::App for GuiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_ipc(ctx);

        if ctx.input(|i| i.viewport().close_requested()) {
            if self.hide_to_tray_requested {
                // Window is destroyed; main loop keeps background services and tray alive.
            } else if self.exit_app.load(Ordering::SeqCst) {
                // Exit process.
            } else {
                let tray_ready = self.tray_ready;
                if self.draft.general.close_to_tray && tray_ready {
                    // Child GUI process exits; background parent keeps services in tray.
                    crate::log_line("GUI closing to tray");
                } else if self.draft.general.confirm_exit {
                    self.show_close_dialog = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                } else {
                    self.request_exit();
                }
            }
        }

        self.handle_updates_tick(ctx);
        self.log.refresh(false);

        self.header(ctx);
        self.footer(ctx);
        self.nav(ctx);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(20, 16)),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.tab {
                        Tab::Overview => self.overview(ui),
                        Tab::Settings => self.settings_page(ui),
                        Tab::Logs => self.logs_tab(ui),
                    });
            });

        self.dialogs(ctx);

        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = Color32::from_rgb(10, 12, 16);
    visuals.faint_bg_color = CARD;
    visuals.override_text_color = Some(TEXT);
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.bg_fill = CARD2;
    visuals.widgets.inactive.weak_bg_fill = CARD2;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(43, 52, 67);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(43, 52, 67);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.7);
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = 10.into();
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(10.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::new(14.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::new(14.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::new(11.0, FontFamily::Proportional),
    );
    ctx.set_style(style);

    let mut fonts = FontDefinitions::default();
    if let Ok(bytes) = fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe-ui".into(), Arc::new(FontData::from_owned(bytes)));
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.insert(0, "segoe-ui".into());
        }
    }
    if let Ok(bytes) = fs::read(r"C:\Windows\Fonts\seguisb.ttf") {
        fonts.font_data.insert(
            "segoe-ui-semibold".into(),
            Arc::new(FontData::from_owned(bytes)),
        );
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.insert(0, "segoe-ui-semibold".into());
        }
    }
    if let Ok(bytes) = fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts
            .font_data
            .insert("consolas".into(), Arc::new(FontData::from_owned(bytes)));
        if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
            family.insert(0, "consolas".into());
        }
    }
    let mut icons_ready = false;
    for path in [r"C:\Windows\Fonts\SegoeIcons.ttf", r"C:\Windows\Fonts\segmdl2.ttf"] {
        if let Ok(bytes) = fs::read(path) {
            fonts
                .font_data
                .insert("icons".into(), Arc::new(FontData::from_owned(bytes)));
            fonts.families.insert(
                FontFamily::Name("icons".into()),
                vec!["icons".into()],
            );
            icons_ready = true;
            break;
        }
    }
    let _ = ICON_FONT.set(icons_ready);
    ctx.set_fonts(fonts);
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(14))
        .show(ui, add);
}

fn big_button(ui: &mut egui::Ui, text: &str, color: Color32) -> bool {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).strong())
            .fill(color)
            .stroke(Stroke::NONE)
            .corner_radius(8)
            .min_size(Vec2::new(160.0, 34.0)),
    )
    .clicked()
}

fn nav_item(ui: &mut egui::Ui, tab: Tab, selected: bool) -> bool {
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click());
    let hovered = response.hovered();
    let bg = if selected {
        ACCENT.gamma_multiply(0.78)
    } else if hovered {
        CARD2
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(8), bg);
    }
    let color = if selected { Color32::WHITE } else { MUTED };
    let icons_ready = *ICON_FONT.get().unwrap_or(&false);
    let icon_text = if icons_ready {
        tab.icon()
    } else {
        tab.fallback_icon()
    };
    let icon_font = if icons_ready {
        FontId::new(16.0, FontFamily::Name("icons".into()))
    } else {
        FontId::proportional(15.0)
    };
    ui.painter().text(
        pos2(rect.left() + 14.0, rect.center().y),
        Align2::LEFT_CENTER,
        icon_text,
        icon_font,
        color,
    );
    ui.painter().text(
        pos2(rect.left() + 42.0, rect.center().y),
        Align2::LEFT_CENTER,
        tab.title(),
        FontId::proportional(14.0),
        color,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn settings_tab_button(ui: &mut egui::Ui, tab: SettingsTab, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(170.0, 34.0), Sense::click());
    let hovered = response.hovered();
    let bg = if selected {
        ACCENT.gamma_multiply(0.78)
    } else if hovered {
        CARD2
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(8), bg);
    }
    let color = if selected { Color32::WHITE } else { MUTED };
    let icons_ready = *ICON_FONT.get().unwrap_or(&false);
    let icon_text = if icons_ready {
        tab.icon()
    } else {
        tab.fallback_icon()
    };
    let icon_font = if icons_ready {
        FontId::new(15.0, FontFamily::Name("icons".into()))
    } else {
        FontId::proportional(14.0)
    };
    ui.painter().text(
        pos2(rect.left() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        icon_text,
        icon_font,
        color,
    );
    ui.painter().text(
        pos2(rect.left() + 36.0, rect.center().y),
        Align2::LEFT_CENTER,
        tab.title(),
        FontId::proportional(13.0),
        color,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn bot_endpoint(cfg: &AppConfig) -> String {
    let host = if cfg.botbridge.host == "0.0.0.0" || cfg.botbridge.host.is_empty() {
        local_ip()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "127.0.0.1".to_string())
    } else {
        cfg.botbridge.host.clone()
    };
    format!("http://{host}:{}", cfg.botbridge.port)
}

fn local_ip() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

fn format_uptime(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if is_en() {
        if h > 0 {
            format!("{h} h {m} min")
        } else if m > 0 {
            format!("{m} min {s} s")
        } else {
            format!("{s} s")
        }
    } else if h > 0 {
        format!("{h} ч {m} мин")
    } else if m > 0 {
        format!("{m} мин {s} с")
    } else {
        format!("{s} с")
    }
}

fn format_age(secs: u64) -> String {
    if is_en() {
        if secs < 60 {
            format!("{secs} s")
        } else if secs < 3600 {
            format!("{} min", secs / 60)
        } else if secs < 86400 {
            format!("{} h", secs / 3600)
        } else {
            format!("{} d", secs / 86400)
        }
    } else if secs < 60 {
        format!("{secs} с")
    } else if secs < 3600 {
        format!("{} мин", secs / 60)
    } else if secs < 86400 {
        format!("{} ч", secs / 3600)
    } else {
        format!("{} дн", secs / 86400)
    }
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

fn open_path(path: impl AsRef<std::path::Path>) {
    let _ = Command::new("explorer.exe").arg(path.as_ref()).spawn();
}

fn open_url(url: &str) {
    let _ = Command::new("rundll32.exe")
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .spawn();
}

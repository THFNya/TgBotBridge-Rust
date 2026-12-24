use crate::bridge::{self, BridgeHandle, BridgeSettings};
use crate::config::{
    is_hex_secret, parse_dc_ips, parse_domain_list, parse_tokens, AppConfig, Paths,
};
use crate::i18n::{is_en, tr};
use crate::update::{apply_updates, UpdateOutcome, UpdateStatus};
use std::fs::{self, OpenOptions};
use std::net::ToSocketAddrs;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, Default)]
pub struct RuntimeState {
    pub running: bool,
    pub error: Option<String>,
    pub tgws_pid: Option<u32>,
    pub bot_pid: Option<u32>,
    pub started_at: Option<SystemTime>,
    pub restart_count: u32,
    pub tgws_ready: bool,
    pub bot_ready: bool,
    pub warnings: Vec<String>,
    pub last_action: String,
}

pub struct SharedState {
    inner: Mutex<RuntimeState>,
}

impl SharedState {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(RuntimeState::default()),
        }
    }
    pub fn snapshot(&self) -> RuntimeState {
        self.inner.lock().map(|s| s.clone()).unwrap_or_default()
    }
    pub fn with<R>(&self, f: impl FnOnce(&mut RuntimeState) -> R) -> R {
        let mut guard = self.inner.lock().expect("runtime state poisoned");
        f(&mut guard)
    }
}

struct Job(HANDLE);
unsafe impl Send for Job {}

impl Job {
    fn create() -> std::io::Result<Self> {
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
            {
                let err = std::io::Error::last_os_error();
                CloseHandle(handle);
                return Err(err);
            }
            Ok(Self(handle))
        }
    }

    fn assign(&self, child: &Child) {
        unsafe {
            if AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) == 0 {
                crate::log_line(&format!(
                    "Job assign warning: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub enum BackendCommand {
    Start,
    Stop,
    Restart,
    Apply,
    Update { start_after: bool },
    Shutdown,
}

pub struct Backend {
    pub tx: Sender<BackendCommand>,
    pub state: Arc<SharedState>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Backend {
    pub fn start(
        paths: Paths,
        config: Arc<RwLock<AppConfig>>,
        update_status: Arc<Mutex<UpdateStatus>>,
    ) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let state = Arc::new(SharedState::new());
        let state_thread = state.clone();
        let join = std::thread::Builder::new()
            .name("service-manager".into())
            .spawn(move || {
                manager_loop(paths, config, update_status, rx, state_thread);
            })
            .expect("spawn service manager");
        Self {
            tx,
            state,
            join: Some(join),
        }
    }

    pub fn send(&self, cmd: BackendCommand) {
        let _ = self.tx.send(cmd);
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.tx.send(BackendCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct Managed {
    tgws: Option<Child>,
    bridge: Option<BridgeHandle>,
}

impl Managed {
    fn stop(&mut self) {
        self.stop_bridge();
        self.stop_tgws();
    }
    fn stop_bridge(&mut self) {
        if let Some(bridge) = self.bridge.take() {
            bridge.stop();
        }
    }
    fn stop_tgws(&mut self) {
        if let Some(mut child) = self.tgws.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn manager_loop(
    paths: Paths,
    config: Arc<RwLock<AppConfig>>,
    update_status: Arc<Mutex<UpdateStatus>>,
    rx: Receiver<BackendCommand>,
    state: Arc<SharedState>,
) {
    let job = match Job::create() {
        Ok(job) => job,
        Err(err) => {
            crate::log_line(&format!("Cannot create job object: {err}"));
            return;
        }
    };
    let mut managed = Managed {
        tgws: None,
        bridge: None,
    };
    let mut desired_running = false;
    let mut next_restart: Option<Instant> = None;
    let mut last_restart = Instant::now() - Duration::from_secs(60);
    let mut restart_count = 0u32;

    loop {
        let cmd = rx.recv_timeout(Duration::from_millis(400));
        let mut do_start = false;
        let mut do_stop = false;
        match cmd {
            Ok(BackendCommand::Start) => {
                desired_running = true;
                do_start = true;
                next_restart = None;
                restart_count = 0;
            }
            Ok(BackendCommand::Stop) => {
                desired_running = false;
                do_stop = true;
                next_restart = None;
            }
            Ok(BackendCommand::Restart) => {
                desired_running = true;
                do_stop = true;
                do_start = true;
                next_restart = None;
                restart_count = 0;
            }
            Ok(BackendCommand::Apply) => {
                let was_running =
                    desired_running || managed.tgws.is_some() || managed.bridge.is_some();
                desired_running = was_running;
                do_stop = was_running;
                do_start = was_running;
                next_restart = None;
                restart_count = 0;
            }
            Ok(BackendCommand::Update { start_after }) => {
                managed.stop();
                desired_running = false;
                state.with(|s| {
                    s.running = false;
                    s.tgws_pid = None;
                    s.bot_pid = None;
                    s.tgws_ready = false;
                    s.bot_ready = false;
                    s.last_action = tr("Обновление...", "Updating...").into();
                });
                let mut cfg = config.read().map(|c| c.clone()).unwrap_or_default();
                match apply_updates(&paths, &mut cfg, &update_status) {
                    Ok(UpdateOutcome::Components) => {
                        if let Ok(mut guard) = config.write() {
                            *guard = cfg;
                        }
                        state.with(|s| {
                            s.last_action = tr("Обновлено", "Updated").into();
                            s.error = None;
                        });
                        if start_after {
                            desired_running = true;
                            do_start = true;
                            next_restart = None;
                            restart_count = 0;
                        }
                    }
                    Ok(UpdateOutcome::AppRestart) => {
                        if let Ok(mut guard) = config.write() {
                            *guard = cfg;
                        }
                        state.with(|s| {
                            s.last_action =
                                tr("Перезапуск для обновления", "Restarting for update").into();
                            s.error = None;
                        });
                    }
                    Err(err) => {
                        crate::log_line(&format!("Update failed: {err}"));
                        if let Ok(mut st) = update_status.lock() {
                            st.busy = false;
                            st.error = Some(err.clone());
                            st.detail = tr("Ошибка обновления", "Update failed").into();
                        }
                        state.with(|s| {
                            s.error = Some(err);
                            s.last_action = tr("Ошибка обновления", "Update failed").into();
                        });
                        if start_after {
                            desired_running = true;
                            do_start = true;
                        }
                    }
                }
            }
            Ok(BackendCommand::Shutdown) => {
                managed.stop();
                state.with(|s| {
                    s.running = false;
                    s.tgws_pid = None;
                    s.bot_pid = None;
                    s.last_action = tr("Остановлено", "Stopped").into();
                });
                return;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                managed.stop();
                return;
            }
        }

        if do_stop {
            managed.stop();
            state.with(|s| {
                s.running = false;
                s.tgws_pid = None;
                s.bot_pid = None;
                s.tgws_ready = false;
                s.bot_ready = false;
                s.last_action = tr("Останавливаю...", "Stopping...").into();
            });
            crate::log_line("Services stopped");
        }

        if do_start {
            let cfg = config.read().map(|c| c.clone()).unwrap_or_default();
            match start_services(&paths, &cfg, &job, &mut managed, &state) {
                Ok(()) => {
                    desired_running = true;
                    next_restart = None;
                    last_restart = Instant::now();
                    crate::log_line("Services started");
                }
                Err(err) => {
                    crate::log_line(&format!("Start failed: {err}"));
                    state.with(|s| {
                        s.running = false;
                        s.error = Some(err);
                        s.last_action = tr("Ошибка запуска", "Start failed").into();
                    });
                    desired_running = false;
                }
            }
        }

        if desired_running && managed.tgws.is_some() {
            let mut exited: Option<String> = None;
            if let Some(child) = managed.tgws.as_mut() {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        exited = Some(if is_en() {
                            format!("tg-ws-proxy exited: {status}")
                        } else {
                            format!("tg-ws-proxy завершился: {status}")
                        })
                    }
                    Ok(None) => {}
                    Err(err) => exited = Some(format!("tg-ws-proxy wait error: {err}")),
                }
            }
            if let Some(msg) = exited {
                crate::log_line(&msg);
                managed.stop_tgws();
                managed.stop_bridge();
                state.with(|s| {
                    s.tgws_pid = None;
                    s.bot_pid = None;
                    s.tgws_ready = false;
                    s.bot_ready = false;
                    s.error = Some(msg.clone());
                    s.last_action = tr("tg-ws-proxy остановлен", "tg-ws-proxy stopped").into();
                });
                let auto = config
                    .read()
                    .map(|c| c.general.auto_restart)
                    .unwrap_or(true);
                if auto {
                    next_restart = Some(Instant::now() + Duration::from_secs(3));
                } else {
                    desired_running = false;
                }
            }
        }

        if let Some(at) = next_restart {
            if Instant::now() >= at {
                next_restart = None;
                if restart_count < 10 || last_restart.elapsed() > Duration::from_secs(120) {
                    restart_count += 1;
                    last_restart = Instant::now();
                    crate::log_line("Auto-restarting services");
                    let cfg = config.read().map(|c| c.clone()).unwrap_or_default();
                    managed.stop();
                    match start_services(&paths, &cfg, &job, &mut managed, &state) {
                        Ok(()) => {
                            state.with(|s| s.restart_count += 1);
                        }
                        Err(err) => {
                            crate::log_line(&format!("Auto-restart failed: {err}"));
                            state.with(|s| {
                                s.error = Some(err);
                                s.running = false;
                            });
                            desired_running = false;
                        }
                    }
                } else {
                    crate::log_line("Auto-restart suppressed (too many failures)");
                    desired_running = false;
                    state.with(|s| {
                        s.running = false;
                        s.last_action =
                            tr("Слишком много сбоев", "Too many failures").into();
                    });
                }
            }
        }

        update_readiness(&config, &state, &managed);
    }
}

fn start_services(
    paths: &Paths,
    cfg: &AppConfig,
    job: &Job,
    managed: &mut Managed,
    state: &Arc<SharedState>,
) -> Result<(), String> {
    paths.ensure().map_err(|e| format!("create dirs: {e}"))?;

    if !paths.tgws_exe().exists() {
        return Err(if is_en() {
            format!(
                "tg-ws-proxy.exe not found: {}",
                paths.tgws_exe().display()
            )
        } else {
            format!(
                "Не найден tg-ws-proxy.exe: {}",
                paths.tgws_exe().display()
            )
        });
    }
    if !is_hex_secret(&cfg.tgws.secret) {
        return Err(tr(
            "Secret tg-ws-proxy должен быть 32 hex-символа",
            "tg-ws-proxy secret must contain 32 hex characters",
        )
        .into());
    }
    let dc_ips = parse_dc_ips(&cfg.tgws.dc_ips)?;

    let mut bot_settings = None;
    if cfg.botbridge.enabled {
        let api_id_text = cfg.botbridge.api_id.trim();
        let api_id: i32 = api_id_text.parse::<i32>().map_err(|_| {
            tr(
                "укажите числовой API ID (my.telegram.org)",
                "enter a numeric API ID (my.telegram.org)",
            )
            .to_string()
        })?;
        let api_hash = cfg.botbridge.api_hash.trim().to_string();
        if api_hash.len() < 16 {
            return Err(tr(
                "укажите API hash (my.telegram.org)",
                "enter API hash (my.telegram.org)",
            )
            .into());
        }
        let tokens = parse_tokens(&cfg.botbridge.tokens);
        if tokens.is_empty() {
            return Err(tr(
                "укажите хотя бы один токен бота",
                "enter at least one bot token",
            )
            .into());
        }
        let data_dir = paths.data().join("botbridge");
        fs::create_dir_all(&data_dir)
            .map_err(|e| format!("create botbridge data dir: {e}"))?;
        bot_settings = Some(BridgeSettings {
            api_id,
            api_hash,
            tokens,
            listen_host: cfg.botbridge.host.clone(),
            listen_port: cfg.botbridge.port,
            data_dir,
            log_path: paths.botbridge_log(),
            socks_host: cfg.tgws.socks_host.clone(),
            socks_port: cfg.tgws.socks_port,
        });
    }

    managed.stop();
    let mut warnings = Vec::new();

    // Native tg-ws-proxy-rs: MTProto proxy + Telegram-only SOCKS5 for grammers.
    let console_path = paths.logs().join("tgws-console.log");
    let console_out = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&console_path)
        .map_err(|e| format!("open tgws console: {e}"))?;
    let console_err = console_out
        .try_clone()
        .map_err(|e| format!("clone tgws log: {e}"))?;

    let mut args: Vec<String> = vec![
        "--host".into(),
        cfg.tgws.host.clone(),
        "--port".into(),
        cfg.tgws.port.to_string(),
        "--secret".into(),
        cfg.tgws.secret.clone(),
        "--socks-enabled".into(),
        "--socks-host".into(),
        cfg.tgws.socks_host.clone(),
        "--socks-port".into(),
        cfg.tgws.socks_port.to_string(),
        "--buf-kb".into(),
        cfg.tgws.buf_kb.max(4).to_string(),
        "--pool-size".into(),
        cfg.tgws.pool_size.to_string(),
        "--log-file".into(),
        paths.tgws_log().to_string_lossy().to_string(),
    ];
    for dc in dc_ips {
        args.push("--dc-ip".into());
        args.push(dc);
    }
    if cfg.tgws.cfproxy {
        let domains = parse_domain_list(&cfg.tgws.cfproxy_domains);
        if !domains.is_empty() {
            args.push("--cf-domain".into());
            args.push(domains.join(","));
        }
    }
    let workers = parse_domain_list(&cfg.tgws.cfproxy_worker_domains);
    if !workers.is_empty() {
        args.push("--cf-worker-domain".into());
        args.push(workers.join(","));
    }
    if !cfg.tgws.h2 {
        args.push("--no-h2".into());
    }
    if cfg.tgws.no_secure {
        args.push("--cf-disable-tls".into());
    }
    if !cfg.tgws.fake_tls_domain.trim().is_empty() {
        args.push("--fronting-domain".into());
        args.push(cfg.tgws.fake_tls_domain.trim().into());
    }
    if cfg.tgws.verbose || cfg.general.verbose_log {
        args.push("-v".into());
    }

    let mut tgws_cmd = Command::new(paths.tgws_exe());
    tgws_cmd
        .args(&args)
        .current_dir(paths.components_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::from(console_out))
        .stderr(Stdio::from(console_err));
    let tgws = tgws_cmd
        .spawn()
        .map_err(|e| format!("spawn tg-ws-proxy: {e}"))?;
    job.assign(&tgws);
    managed.tgws = Some(tgws);
    crate::log_line("tg-ws-proxy-rs started");

    if bot_settings.is_some() {
        wait_port(&cfg.tgws.socks_host, cfg.tgws.socks_port, Duration::from_secs(4));
    }

    if let Some(settings) = bot_settings {
        match bridge::spawn_server(settings) {
            Ok(handle) => {
                managed.bridge = Some(handle);
                crate::log_line("Rust Bot API bridge started");
            }
            Err(err) => {
                crate::log_line(&format!("Bot API bridge not started: {err}"));
                warnings.push(format!("Bot API bridge: {err}"));
            }
        }
    }

    let tgws_pid = managed.tgws.as_ref().map(|c| c.id());
    let bot_pid = managed.bridge.as_ref().map(|_| std::process::id());
    state.with(|s| {
        s.running = true;
        s.error = None;
        s.tgws_pid = tgws_pid;
        s.bot_pid = bot_pid;
        s.started_at = Some(SystemTime::now());
        s.restart_count = 0;
        s.warnings = warnings;
        s.last_action = tr("Запущено", "Running").into();
    });
    Ok(())
}

fn wait_port(host: &str, port: u16, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if port_open(host, port) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn update_readiness(
    config: &Arc<RwLock<AppConfig>>,
    state: &Arc<SharedState>,
    managed: &Managed,
) {
    let cfg = match config.read() {
        Ok(c) => c.clone(),
        Err(_) => return,
    };
    let _ = &cfg;
    state.with(|s| {
        s.tgws_ready = managed.tgws.is_some();
        s.bot_ready = cfg.botbridge.enabled && managed.bridge.is_some();
        if let Some(child) = managed.tgws.as_ref() {
            s.tgws_pid = Some(child.id());
        }
        if managed.bridge.is_some() {
            s.bot_pid = Some(std::process::id());
        } else {
            s.bot_pid = None;
        }
    });
}

fn port_open(host: &str, port: u16) -> bool {
    let host = if host == "0.0.0.0" { "127.0.0.1" } else { host };
    let addr = format!("{host}:{port}");
    match addr.to_socket_addrs().ok().and_then(|mut it| it.next()) {
        Some(addr) => std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok(),
        None => false,
    }
}

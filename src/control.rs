use crate::config::{random_secret_hex, AppConfig, Paths};
use crate::process::{BackendCommand, RuntimeState, SharedState};
use crate::update::UpdateStatus;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct ControlContext {
    pub paths: Paths,
    pub shared: Arc<RwLock<AppConfig>>,
    pub backend_tx: Sender<BackendCommand>,
    pub state: Arc<SharedState>,
    pub update_status: Arc<Mutex<UpdateStatus>>,
    pub exit_app: Arc<AtomicBool>,
    pub ui_events: Arc<Mutex<VecDeque<String>>>,
    pub tray_ready: Arc<AtomicBool>,
}

pub struct ControlServer {
    pub port: u16,
    pub token: String,
}

fn reload_config(ctx: &ControlContext) {
    let cfg = AppConfig::load(&ctx.paths);
    crate::i18n::set_language(&cfg.general.language);
    if let Ok(mut guard) = ctx.shared.write() {
        *guard = cfg;
    }
}

fn system_time_to_secs(t: Option<SystemTime>) -> Option<u64> {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs()))
}

fn snapshot_json(ctx: &ControlContext, events: Vec<String>) -> Value {
    let st = ctx.state.snapshot();
    let us = ctx
        .update_status
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    json!({
        "state": {
            "running": st.running,
            "error": st.error,
            "tgws_pid": st.tgws_pid,
            "bot_pid": st.bot_pid,
            "started_at": system_time_to_secs(st.started_at),
            "restart_count": st.restart_count,
            "tgws_ready": st.tgws_ready,
            "bot_ready": st.bot_ready,
            "warnings": st.warnings,
            "last_action": st.last_action,
        },
        "update_status": {
            "busy": us.busy,
            "title": us.title,
            "detail": us.detail,
            "error": us.error,
            "finished": us.finished,
            "restart_required": us.restart_required,
        },
        "ui_events": events,
        "tray_ready": ctx.tray_ready.load(Ordering::SeqCst),
    })
}

fn handle_request(ctx: &ControlContext, req: &Value) -> Value {
    let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or("");
    match cmd {
        "state" => {
            let events = ctx
                .ui_events
                .lock()
                .map(|mut q| q.drain(..).collect::<Vec<_>>())
                .unwrap_or_default();
            let mut out = snapshot_json(ctx, events);
            if let Some(obj) = out.as_object_mut() {
                obj.insert("ok".into(), Value::Bool(true));
            }
            out
        }
        "reload" => {
            reload_config(ctx);
            json!({ "ok": true })
        }
        "command" => {
            let command = req.get("command").and_then(Value::as_str).unwrap_or("");
            match command {
                "start" => {
                    reload_config(ctx);
                    let _ = ctx.backend_tx.send(BackendCommand::Start);
                }
                "stop" => {
                    let _ = ctx.backend_tx.send(BackendCommand::Stop);
                }
                "restart" => {
                    reload_config(ctx);
                    let _ = ctx.backend_tx.send(BackendCommand::Restart);
                }
                "apply" => {
                    reload_config(ctx);
                    let _ = ctx.backend_tx.send(BackendCommand::Apply);
                }
                "update" => {
                    reload_config(ctx);
                    let running = ctx.state.snapshot().running;
                    let _ = ctx
                        .backend_tx
                        .send(BackendCommand::Update { start_after: running });
                }
                "exit" => {
                    ctx.exit_app.store(true, Ordering::SeqCst);
                }
                other => {
                    return json!({ "ok": false, "error": format!("unknown command: {other}") });
                }
            }
            json!({ "ok": true })
        }
        _ => json!({ "ok": false, "error": "unknown request" }),
    }
}

pub fn start_server(ctx: Arc<ControlContext>) -> Result<ControlServer, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("bind control socket: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("control addr: {e}"))?
        .port();
    let token = random_secret_hex();
    let server_token = token.clone();
    std::thread::Builder::new()
        .name("control-ipc".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let ctx = ctx.clone();
                let expected = server_token.clone();
                std::thread::spawn(move || {
                    handle_client(stream, &ctx, &expected);
                });
            }
        })
        .map_err(|e| format!("spawn control thread: {e}"))?;
    Ok(ControlServer { port, token })
}

fn handle_client(stream: TcpStream, ctx: &ControlContext, expected_token: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let req: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(_) => {
            let _ = writer.write_all(b"{\"ok\":false,\"error\":\"bad json\"}\n");
            return;
        }
    };
    let token = req.get("token").and_then(Value::as_str).unwrap_or("");
    let resp = if token != expected_token {
        json!({ "ok": false, "error": "forbidden" })
    } else {
        handle_request(ctx, &req)
    };
    let mut text = serde_json::to_string(&resp).unwrap_or_else(|_| "{\"ok\":false}".into());
    text.push('\n');
    let _ = writer.write_all(text.as_bytes());
    let _ = writer.flush();
}

pub struct IpcClient {
    port: u16,
    token: String,
}

#[derive(Clone)]
pub struct RemoteSnapshot {
    pub state: RuntimeState,
    pub update_status: UpdateStatus,
    pub ui_events: Vec<String>,
    pub tray_ready: bool,
}

impl IpcClient {
    pub fn from_env() -> Option<Self> {
        let port = std::env::var("TGBOTBRIDGE_IPC_PORT").ok()?.parse().ok()?;
        let token = std::env::var("TGBOTBRIDGE_IPC_TOKEN").ok()?;
        Some(Self { port, token })
    }

    fn request(&self, mut body: Value) -> Result<Value, String> {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("token".into(), Value::from(self.token.clone()));
        }
        let mut stream = TcpStream::connect(("127.0.0.1", self.port))
            .map_err(|e| format!("ipc connect: {e}"))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let mut text = serde_json::to_string(&body).map_err(|e| e.to_string())?;
        text.push('\n');
        stream
            .write_all(text.as_bytes())
            .map_err(|e| format!("ipc write: {e}"))?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("ipc read: {e}"))?;
        serde_json::from_str(&line).map_err(|e| format!("ipc json: {e}"))
    }

    pub fn poll(&self) -> Result<RemoteSnapshot, String> {
        let resp = self.request(json!({ "cmd": "state" }))?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err("ipc state rejected".into());
        }
        let st = resp.get("state").cloned().unwrap_or(Value::Null);
        let started_at = st
            .get("started_at")
            .and_then(Value::as_u64)
            .map(|secs| UNIX_EPOCH + Duration::from_secs(secs));
        let parse_opt_u32 = |v: Option<&Value>| v.and_then(Value::as_u64).map(|x| x as u32);
        let runtime = RuntimeState {
            running: st.get("running").and_then(Value::as_bool).unwrap_or(false),
            error: st
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string),
            tgws_pid: parse_opt_u32(st.get("tgws_pid")),
            bot_pid: parse_opt_u32(st.get("bot_pid")),
            started_at,
            restart_count: st
                .get("restart_count")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32,
            tgws_ready: st
                .get("tgws_ready")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            bot_ready: st
                .get("bot_ready")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            warnings: st
                .get("warnings")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            last_action: st
                .get("last_action")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        };
        let us = resp.get("update_status").cloned().unwrap_or(Value::Null);
        let update_status = UpdateStatus {
            busy: us.get("busy").and_then(Value::as_bool).unwrap_or(false),
            title: us
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            detail: us
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            error: us
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string),
            finished: us.get("finished").and_then(Value::as_bool).unwrap_or(false),
            restart_required: us
                .get("restart_required")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        let ui_events = resp
            .get("ui_events")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let tray_ready = resp
            .get("tray_ready")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        Ok(RemoteSnapshot {
            state: runtime,
            update_status,
            ui_events,
            tray_ready,
        })
    }

    pub fn command(&self, command: &str) -> Result<(), String> {
        let resp = self.request(json!({ "cmd": "command", "command": command }))?;
        if resp.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(resp
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("ipc command failed")
                .to_string())
        }
    }

    pub fn reload(&self) -> Result<(), String> {
        let resp = self.request(json!({ "cmd": "reload" }))?;
        if resp.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err("ipc reload failed".into())
        }
    }
}

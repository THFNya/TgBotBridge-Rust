pub mod convert;
pub mod http;
pub mod methods;
pub mod session;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use grammers_client::{Client, InvocationError};
use grammers_mtsender::{
    ConnectionParams, SenderPool, SenderPoolHandle, UpdatesConfiguration,
};
use grammers_mtproto::transport::{Intermediate, Obfuscated};
use grammers_session::types::PeerId;
use grammers_session::Session as _;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;

use self::session::FileSession;

#[derive(Clone, Debug)]
pub struct BridgeSettings {
    pub api_id: i32,
    pub api_hash: String,
    pub tokens: Vec<String>,
    pub listen_host: String,
    pub listen_port: u16,
    pub data_dir: PathBuf,
    pub log_path: PathBuf,
    pub socks_host: String,
    pub socks_port: u16,
}

#[derive(Debug, Clone)]
pub enum BridgeError {
    BadRequest(String),
    Unauthorized(String),
    Forbidden(String),
    FloodWait(u32, String),
    Internal(String),
}

impl BridgeError {
    pub fn status_code(&self) -> u16 {
        match self {
            BridgeError::BadRequest(_) => 400,
            BridgeError::Unauthorized(_) => 401,
            BridgeError::Forbidden(_) => 403,
            BridgeError::FloodWait(_, _) => 429,
            BridgeError::Internal(_) => 500,
        }
    }

    pub fn error_code(&self) -> i32 {
        match self {
            BridgeError::BadRequest(_) => 400,
            BridgeError::Unauthorized(_) => 401,
            BridgeError::Forbidden(_) => 403,
            BridgeError::FloodWait(_, _) => 429,
            BridgeError::Internal(_) => 500,
        }
    }

    pub fn description(&self) -> &str {
        match self {
            BridgeError::BadRequest(s)
            | BridgeError::Unauthorized(s)
            | BridgeError::Forbidden(s)
            | BridgeError::FloodWait(_, s)
            | BridgeError::Internal(s) => s,
        }
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        BridgeError::BadRequest(msg.into())
    }
}

impl From<InvocationError> for BridgeError {
    fn from(err: InvocationError) -> Self {
        match err {
            InvocationError::Rpc(rpc) => {
                let prefix = match rpc.code {
                    400 => "Bad Request",
                    401 => "Unauthorized",
                    403 => "Forbidden",
                    420 | 429 => "Flood wait",
                    _ => "Telegram error",
                };
                let description = format!("{prefix}: {}", rpc.name);
                match rpc.code {
                    400 | 404 => BridgeError::BadRequest(description),
                    401 => BridgeError::Unauthorized(description),
                    403 => BridgeError::Forbidden(description),
                    420 | 429 => BridgeError::FloodWait(
                        rpc.value.unwrap_or(1),
                        description,
                    ),
                    _ => BridgeError::Internal(description),
                }
            }
            InvocationError::Session(e) => BridgeError::Internal(format!("session error: {e}")),
            InvocationError::Io(e) => BridgeError::Internal(format!("I/O error: {e}")),
            InvocationError::Deserialize(e) => {
                BridgeError::Internal(format!("Telegram response error: {e}"))
            }
            InvocationError::Transport(e) => {
                BridgeError::Internal(format!("MTProto transport error: {e}"))
            }
            InvocationError::Dropped(reason) => {
                BridgeError::Internal(format!("request dropped: {reason}"))
            }
            other => BridgeError::Internal(format!("Telegram error: {other}")),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FileRef {
    pub chat_id: i64,
    pub message_id: i32,
    pub kind: String,
}

#[derive(Default)]
pub struct UpdateQueue {
    pub seq: u64,
    pub items: VecDeque<Value>,
}

pub struct BotRuntime {
    pub token_key: String,
    pub client: Client,
    pub session: Arc<FileSession>,
    pub files_dir: PathBuf,
    pub log_path: PathBuf,
    pub pool_handle: SenderPoolHandle,
    pub me_id: i64,
    pub me_username: Option<String>,
    pub me_first_name: String,
    pub updates: StdMutex<UpdateQueue>,
    pub notify: Notify,
    pub files: StdMutex<HashMap<String, FileRef>>,
    task: StdMutex<Option<JoinHandle<()>>>,
}

impl Drop for BotRuntime {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
        self.pool_handle.quit();
    }
}

impl BotRuntime {
    pub fn log(&self, message: &str) {
        append_log(&self.log_path, message);
        crate::log_line(message);
    }

    pub fn push_update(&self, mut value: Value) {
        if let Ok(mut q) = self.updates.lock() {
            q.seq += 1;
            let update_id = q.seq;
            if let Some(obj) = value.as_object_mut() {
                obj.insert("update_id".into(), Value::from(update_id));
            }
            q.items.push_back(value);
            while q.items.len() > 5000 {
                q.items.pop_front();
            }
        }
        self.notify.notify_one();
    }

    pub fn register_file(&self, file_id: String, chat_id: i64, message_id: i32, kind: &str) {
        if let Ok(mut files) = self.files.lock() {
            files.insert(
                file_id,
                FileRef {
                    chat_id,
                    message_id,
                    kind: kind.to_string(),
                },
            );
        }
    }

    pub async fn peer_ref_for(&self, chat_id: i64) -> Result<grammers_session::types::PeerRef, BridgeError> {
        let peer_id =
            PeerId::from_bot_api_dialog_id(chat_id).ok_or_else(|| {
                BridgeError::bad_request("Bad Request: chat not found")
            })?;
        if let Ok(Some(peer_ref)) = self.session.peer_ref(peer_id).await {
            return Ok(peer_ref);
        }
        Ok(peer_id.to_ambient_ref())
    }

    pub async fn get_updates(
        &self,
        offset: Option<i64>,
        timeout: u64,
        allowed_updates: Option<Vec<String>>,
    ) -> Vec<Value> {
        let timeout = timeout.min(50);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout);
        let allowed: HashSet<String> = allowed_updates.unwrap_or_default().into_iter().collect();
        let mut effective_offset = offset;

        loop {
            let batch = {
                let mut q = match self.updates.lock() {
                    Ok(q) => q,
                    Err(_) => return Vec::new(),
                };
                if let Some(off) = effective_offset {
                    if off > q.seq as i64 + 1 {
                        effective_offset = None;
                    }
                }
                if let Some(off) = effective_offset {
                    while let Some(front) = q.items.front() {
                        let uid = front
                            .get("update_id")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        if uid < off {
                            q.items.pop_front();
                        } else {
                            break;
                        }
                    }
                }
                let mut out = Vec::new();
                for item in q.items.iter() {
                    if !allowed.is_empty() {
                        let key = if item.get("message").is_some() {
                            "message"
                        } else if item.get("callback_query").is_some() {
                            "callback_query"
                        } else {
                            ""
                        };
                        if !allowed.contains(key) {
                            continue;
                        }
                    }
                    out.push(item.clone());
                    if out.len() >= 100 {
                        break;
                    }
                }
                out
            };
            if !batch.is_empty() {
                return batch;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Vec::new();
            }
            let remaining = deadline - now;
            let _ = tokio::time::timeout(remaining, self.notify.notified()).await;
        }
    }
}

pub struct AppState {
    pub settings: BridgeSettings,
    pub bots: Mutex<HashMap<String, Arc<BotRuntime>>>,
    pub start_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl AppState {
    pub fn new(settings: BridgeSettings) -> Self {
        Self {
            settings,
            bots: Mutex::new(HashMap::new()),
            start_locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn token_allowed(&self, token: &str) -> bool {
        self.settings.tokens.iter().any(|t| t == token)
    }

    pub async fn get_bot(&self, token: &str) -> Result<Arc<BotRuntime>, BridgeError> {
        if !self.token_allowed(token) {
            return Err(BridgeError::Unauthorized("Unauthorized".into()));
        }
        if let Some(bot) = self.bots.lock().await.get(token).cloned() {
            return Ok(bot);
        }
        let lock = {
            let mut locks = self.start_locks.lock().await;
            locks
                .entry(token.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _guard = lock.lock().await;
        if let Some(bot) = self.bots.lock().await.get(token).cloned() {
            return Ok(bot);
        }
        let bot = start_bot(&self.settings, token).await?;
        self.bots
            .lock()
            .await
            .insert(token.to_string(), bot.clone());
        Ok(bot)
    }

    pub async fn shutdown(&self) {
        let mut bots = self.bots.lock().await;
        bots.clear();
    }
}

pub fn append_log(path: &PathBuf, message: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write;
        let _ = writeln!(file, "[{}] {}", crate::timestamp(), message);
        let _ = file.flush();
    }
}

fn token_key(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    let mut out = String::with_capacity(16);
    for b in &digest[..8] {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

async fn start_bot(settings: &BridgeSettings, token: &str) -> Result<Arc<BotRuntime>, BridgeError> {
    let key = token_key(token);
    let session_path = settings
        .data_dir
        .join("sessions")
        .join(format!("{key}.session.json"));
    let session = Arc::new(
        FileSession::open(&session_path).map_err(|e| BridgeError::Internal(e.to_string()))?,
    );

    let mut params = ConnectionParams::default();
    params.proxy_url = Some(format!(
        "socks5://{}:{}",
        settings.socks_host, settings.socks_port
    ));
    // tg-ws-proxy-rs SOCKS5 accepts obfuscated2 transports (Intermediate/Abridged/Padded).
    params.transport = Box::new(|| Box::new(Obfuscated::new(Intermediate::new())));
    let SenderPool {
        runner,
        updates: update_rx,
        handle,
    } = SenderPool::with_configuration(session.clone(), settings.api_id, params);
    let pool_handle = handle.thin.clone();
    let client = Client::new(handle);
    let runner_task = tokio::spawn(async move {
        let _ = runner.run().await;
    });
    // Keep the runner handle alive by leaking its join handle; the pool quits
    // when BotRuntime::drop calls pool_handle.quit().
    std::mem::forget(runner_task);

    if !client.is_authorized().await? {
        client.bot_sign_in(token, &settings.api_hash).await?;
        let _ = session.save();
    }
    let me = client.get_me().await?;
    let me_id = me.id().bare_id().unwrap_or(0);
    let me_username = me.username().map(|s| s.to_string());
    let me_first_name = me.first_name().unwrap_or("").to_string();

    let stream = client
        .stream_updates(update_rx, UpdatesConfiguration { catch_up: true })
        .await
        .map_err(|e| BridgeError::Internal(format!("updates stream: {e}")))?;

    let files_dir = settings.data_dir.join("files").join(&key);
    let log_path = settings.log_path.clone();
    let runtime = Arc::new(BotRuntime {
        token_key: key,
        client,
        session,
        files_dir,
        log_path,
        pool_handle,
        me_id,
        me_username,
        me_first_name,
        updates: StdMutex::new(UpdateQueue::default()),
        notify: Notify::new(),
        files: StdMutex::new(HashMap::new()),
        task: StdMutex::new(None),
    });

    let weak = Arc::downgrade(&runtime);
    let handle = tokio::spawn(async move {
        let mut stream = stream;
        loop {
            match stream.next().await {
                Ok(update) => {
                    let Some(rt) = weak.upgrade() else {
                        break;
                    };
                    match update {
                        grammers_client::update::Update::NewMessage(msg) => {
                            if !msg.outgoing() {
                                if let Some(value) = convert::message_to_update(&rt, &msg).await {
                                    rt.push_update(serde_json::json!({ "message": value }));
                                }
                            }
                        }
                        grammers_client::update::Update::CallbackQuery(query) => {
                            if let Some(value) = convert::callback_to_update(&rt, &query).await {
                                rt.push_update(serde_json::json!({ "callback_query": value }));
                            }
                        }
                        _ => {}
                    }
                    // grammers does not persist update state automatically. Without
                    // this, every restart catches up from the state saved on the very
                    // first start and replays old messages/callbacks to Bot API clients.
                    if let Err(err) = stream.sync_update_state().await {
                        rt.log(&format!("failed to persist updates state: {err}"));
                    }
                }
                Err(err) => {
                    if let Some(rt) = weak.upgrade() {
                        rt.log(&format!("bot update stream error: {err}"));
                    }
                    break;
                }
            }
        }
    });
    if let Ok(mut guard) = runtime.task.lock() {
        *guard = Some(handle);
    }

    runtime.log(&format!(
        "Bot ready @{} id={} token_key={}",
        runtime.me_username.as_deref().unwrap_or("-"),
        runtime.me_id,
        runtime.token_key
    ));
    Ok(runtime)
}

pub struct BridgeHandle {
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl BridgeHandle {
    pub fn stop(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for BridgeHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

pub fn spawn_server(settings: BridgeSettings) -> Result<BridgeHandle, String> {
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
    let join = std::thread::Builder::new()
        .name("botbridge-http".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let _ = ready_tx.send(Err(format!("tokio runtime: {err}")));
                    return;
                }
            };
            rt.block_on(async move {
                http::serve(settings, ready_tx, shutdown_rx).await;
            });
        })
        .map_err(|e| format!("spawn bridge thread: {e}"))?;

    match ready_rx.recv_timeout(Duration::from_secs(15)) {
        Ok(Ok(())) => Ok(BridgeHandle {
            shutdown: Some(shutdown_tx),
            join: Some(join),
        }),
        Ok(Err(err)) => {
            let _ = join.join();
            Err(err)
        }
        Err(err) => {
            let _ = shutdown_tx.send(());
            let _ = join.join();
            Err(format!("bridge startup timeout/error: {err}"))
        }
    }
}

use std::sync::Arc;

use axum::body::to_bytes;
use axum::extract::State;
use axum::http::{header, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use bytes::Bytes;
use futures_util::stream;
use serde_json::{json, Map, Value};

use super::methods::{call_bot_api, UploadFile};
use super::{append_log, AppState, BridgeError, BridgeSettings};

const MAX_BODY: usize = 64 * 1024 * 1024;

pub async fn serve(
    settings: BridgeSettings,
    ready_tx: std::sync::mpsc::SyncSender<Result<(), String>>,
    shutdown_rx: tokio::sync::oneshot::Receiver<()>,
) {
    let addr = format!("{}:{}", settings.listen_host, settings.listen_port);
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(err) => {
            crate::log_line(&format!("Bot API bridge bind failed on {addr}: {err}"));
            let _ = ready_tx.send(Err(format!("bind {addr}: {err}")));
            return;
        }
    };
    let startup = format!(
        "Bot API bridge listening on {addr} tokens={}",
        settings.tokens.len()
    );
    crate::log_line(&startup);
    append_log(&settings.log_path, &startup);
    let state = Arc::new(AppState::new(settings));
    let _ = ready_tx.send(Ok(()));
    let app = Router::new().fallback(any_handler).with_state(state.clone());
    let server = axum::serve(listener, app);
    tokio::select! {
        _ = server => {},
        _ = shutdown_rx => {},
    }
    state.shutdown().await;
    crate::log_line("Bot API bridge stopped");
    append_log(&state.settings.log_path, "Bot API bridge stopped");
}

async fn any_handler(State(state): State<Arc<AppState>>, req: Request<axum::body::Body>) -> Response {
    
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();

    if path == "/health" {
        let bots = state.bots.lock().await.len();
        return axum::Json(json!({
            "ok": true,
            "service": "tgbotbridge-rust",
            "bots": state.settings.tokens.len(),
            "active_bots": bots,
        }))
        .into_response();
    }

    if let Some(rest) = path.strip_prefix("/file/bot") {
        let Some((token, rel)) = rest.split_once('/') else {
            return error_response(BridgeError::bad_request("Not Found"));
        };
        if !state.token_allowed(token) {
            return error_response(BridgeError::Unauthorized("Unauthorized".into()));
        }
        let rel = rel.replace('\\', "/");
        if rel.contains("..") {
            return error_response(BridgeError::bad_request("Forbidden"));
        }
        let path = state.settings.data_dir.join("files").join(&rel);
        match tokio::fs::read(&path).await {
            Ok(bytes) => {
                let mut resp = Response::new(axum::body::Body::from(bytes));
                resp.headers_mut().insert(
                    header::CONTENT_TYPE,
                    header::HeaderValue::from_static("application/octet-stream"),
                );
                resp
            }
            Err(_) => error_response(BridgeError::bad_request("Not Found")),
        }
    } else if let Some(rest) = path.strip_prefix("/bot") {
        let Some((token, method)) = rest.split_once('/') else {
            return error_response(BridgeError::bad_request("Not Found"));
        };
        if !state.token_allowed(token) {
            return error_response(BridgeError::Unauthorized("Unauthorized".into()));
        }
        if method.is_empty() {
            return error_response(BridgeError::bad_request("Not Found"));
        }
        let (payload, upload) = match parse_payload(req, &query).await {
            Ok(v) => v,
            Err(err) => return error_response(err),
        };
        let bot = match state.get_bot(token).await {
            Ok(b) => b,
            Err(err) => {
                let line = format!(
                    "Bot API {method} failed: {}{}",
                    err.description(),
                    payload_context(&payload)
                );
                crate::log_line(&line);
                append_log(&state.settings.log_path, &line);
                return error_response(err);
            }
        };
        match call_bot_api(&bot, method, &payload, upload.as_ref()).await {
            Ok(result) => axum::Json(json!({ "ok": true, "result": result })).into_response(),
            Err(err) => {
                let line = format!(
                    "Bot API {method} failed: {}{}",
                    err.description(),
                    payload_context(&payload)
                );
                crate::log_line(&line);
                append_log(&state.settings.log_path, &line);
                error_response(err)
            }
        }
    } else {
        error_response(BridgeError::bad_request("Not Found"))
    }
}


fn payload_context(payload: &Map<String, Value>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for key in ["chat_id", "message_id", "callback_query_id", "file_id", "reply_to_message_id"] {
        if let Some(value) = payload.get(key) {
            let text = match value {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let text: String = text.chars().take(80).collect();
            parts.push(format!("{key}={text}"));
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(" "))
    }
}

fn error_response(err: BridgeError) -> Response {
    let status = StatusCode::from_u16(err.status_code()).unwrap_or(StatusCode::BAD_REQUEST);
    let body = if let BridgeError::FloodWait(secs, _) = &err {
        json!({
            "ok": false,
            "error_code": err.error_code(),
            "description": err.description(),
            "parameters": { "retry_after": secs },
        })
    } else {
        json!({
            "ok": false,
            "error_code": err.error_code(),
            "description": err.description(),
        })
    };
    (status, axum::Json(body)).into_response()
}

async fn parse_payload(
    req: Request<axum::body::Body>,
    query: &str,
) -> Result<(Map<String, Value>, Option<UploadFile>), BridgeError> {
    let mut payload = Map::new();
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        payload.insert(k.to_string(), Value::String(v.to_string()));
    }
    let method = req.method().clone();
    let ctype = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|e| BridgeError::bad_request(format!("Bad Request: body read failed: {e}")))?;
    if body.is_empty() {
        return Ok((payload, None));
    }
    let lower = ctype.to_ascii_lowercase();
    if lower.starts_with("multipart/form-data") {
        let boundary = multer::parse_boundary(&ctype)
            .map_err(|e| BridgeError::bad_request(format!("Bad Request: multipart boundary: {e}")))?;
        let body_clone = body.clone();
        let byte_stream = stream::once(async move {
            Ok::<Bytes, std::io::Error>(body_clone)
        });
        let mut multipart = multer::Multipart::new(byte_stream, boundary);
        let mut upload = None;
        while let Some(field) = multipart
            .next_field()
            .await
            .map_err(|e| BridgeError::bad_request(format!("Bad Request: multipart: {e}")))?
        {
            let name = field.name().unwrap_or("").to_string();
            let filename = field.file_name().map(|s| s.to_string());
            if let Some(filename) = filename {
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|e| BridgeError::bad_request(format!("Bad Request: upload: {e}")))?;
                upload = Some(UploadFile {
                    filename,
                    bytes: bytes.to_vec(),
                });
            } else {
                let text = field
                    .text()
                    .await
                    .map_err(|e| BridgeError::bad_request(format!("Bad Request: form field: {e}")))?;
                payload.insert(name, Value::String(text));
            }
        }
        return Ok((payload, upload));
    }
    if lower.starts_with("application/json") {
        if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&body) {
            for (k, v) in map {
                payload.insert(k, v);
            }
        }
        return Ok((payload, None));
    }
    if method != Method::GET {
        for (k, v) in url::form_urlencoded::parse(&body) {
            payload.insert(k.to_string(), Value::String(v.to_string()));
        }
    }
    Ok((payload, None))
}

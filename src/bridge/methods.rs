use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use grammers_client::message::{Button, InputMessage, InputRichMessage, ReplyMarkup};
use grammers_client::peer::Peer;
use grammers_client::tl;
use grammers_session::types::PeerRef;
use grammers_session::Session;
use serde_json::{json, Map, Value};

use super::convert::{
    message_date, peer_to_chat_full_json, peer_to_chat_json,
};
use super::{BotRuntime, BridgeError, FileRef};

#[derive(Clone, Debug)]
pub struct UploadFile {
    pub filename: String,
    pub bytes: Vec<u8>,
}

fn val_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn payload_str(payload: &Map<String, Value>, key: &str) -> Option<String> {
    payload.get(key).map(val_string)
}

fn parse_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        Value::Bool(_) | Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn parse_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        Value::String(s) => {
            let s = s.trim().to_ascii_lowercase();
            matches!(s.as_str(), "1" | "true" | "yes" | "on")
        }
        _ => false,
    }
}

fn payload_bool(payload: &Map<String, Value>, key: &str, default: bool) -> bool {
    payload.get(key).map(parse_bool).unwrap_or(default)
}

fn payload_i64(payload: &Map<String, Value>, key: &str) -> Option<i64> {
    payload.get(key).and_then(parse_i64)
}

fn parse_json_field(v: &Value) -> Option<Value> {
    match v {
        Value::String(s) => serde_json::from_str::<Value>(s).ok(),
        other => Some(other.clone()),
    }
}

fn parse_mode_value(payload: &Map<String, Value>, key: &str) -> Option<String> {
    payload_str(payload, key).and_then(|s| {
        let t = s.trim().to_ascii_lowercase();
        if t.is_empty() {
            None
        } else {
            Some(t)
        }
    })
}

/// Returns true if HTML contains tags that classic MessageEntity formatting
/// cannot represent (tables). Telegram renders them only as rich messages.
fn html_has_rich_tags(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    const TAGS: [&str; 8] = [
        "table", "tr", "td", "th", "thead", "tbody", "tfoot", "caption",
    ];
    TAGS.iter().any(|tag| {
        let needle = format!("<{tag}");
        lower.match_indices(&needle).any(|(idx, _)| {
            lower
                .as_bytes()
                .get(idx + needle.len())
                .map(|b| matches!(b, b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r'))
                .unwrap_or(false)
        })
    })
}

/// Rich HTML treats raw newlines as ordinary whitespace and collapses them.
/// Convert line breaks into `<br>` outside `<pre>` and `<table>` blocks so
/// paragraphs and lines keep the same layout as classic Bot API HTML.
fn rich_html_with_breaks(html: &str) -> String {
    let normalized = html.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len() + 32);
    let mut idx = 0usize;
    let mut pre_depth = 0usize;
    let mut table_depth = 0usize;
    while idx < normalized.len() {
        let next_tag = normalized[idx..].find('<').map(|p| idx + p);
        let text_end = next_tag.unwrap_or(normalized.len());
        let segment = &normalized[idx..text_end];
        if pre_depth > 0 || table_depth > 0 {
            out.push_str(segment);
        } else {
            for ch in segment.chars() {
                if ch == '\n' {
                    out.push_str("<br>");
                } else {
                    out.push(ch);
                }
            }
        }
        if text_end == normalized.len() {
            break;
        }
        let Some(gt_rel) = normalized[text_end..].find('>') else {
            out.push_str(&normalized[text_end..]);
            break;
        };
        let tag_end = text_end + gt_rel + 1;
        let tag = &normalized[text_end..tag_end];
        out.push_str(tag);
        let inner = tag[1..tag.len() - 1].trim();
        let closing = inner.starts_with('/');
        let inner = if closing {
            inner[1..].trim_start()
        } else {
            inner
        };
        let name: String = inner
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        let self_closing = inner.ends_with('/');
        if !self_closing {
            match name.as_str() {
                "pre" => {
                    if closing {
                        pre_depth = pre_depth.saturating_sub(1);
                    } else {
                        pre_depth += 1;
                    }
                }
                "table" => {
                    if closing {
                        table_depth = table_depth.saturating_sub(1);
                    } else {
                        table_depth += 1;
                    }
                }
                _ => {}
            }
        }
        idx = tag_end;
    }
    out
}

fn input_rich_message_html(text: &str) -> InputRichMessage {
    InputRichMessage::html(rich_html_with_breaks(text))
}

fn input_message_with_text(text: &str, parse_mode: Option<&str>) -> InputMessage {
    match parse_mode {
        Some("html") if html_has_rich_tags(text) => {
            InputMessage::new().rich_message(input_rich_message_html(text))
        }
        Some("html") => InputMessage::new().html(text),
        Some("markdown") | Some("markdownv2") => InputMessage::new().markdown(text),
        _ => InputMessage::new().text(text),
    }
}

fn build_markup(payload: &Map<String, Value>) -> Result<Option<ReplyMarkup>, BridgeError> {
    let Some(raw) = payload.get("reply_markup") else {
        return Ok(None);
    };
    let Some(value) = parse_json_field(raw) else {
        return Ok(None);
    };
    let Some(rows) = value.get("inline_keyboard").and_then(|v| v.as_array()) else {
        return Ok(None);
    };
    let mut out: Vec<Vec<Button>> = Vec::new();
    for row in rows {
        let mut line: Vec<Button> = Vec::new();
        if let Some(buttons) = row.as_array() {
            for btn in buttons {
                let text = btn
                    .get("text")
                    .map(val_string)
                    .unwrap_or_default();
                if let Some(url) = btn.get("url").map(val_string).filter(|s| !s.is_empty()) {
                    line.push(Button::url(text, url));
                } else if let Some(data) = btn.get("callback_data") {
                    line.push(Button::data(text, val_string(data).into_bytes()));
                } else {
                    line.push(Button::data(text, b"noop".to_vec()));
                }
            }
        }
        if !line.is_empty() {
            out.push(line);
        }
    }
    if out.is_empty() {
        Ok(None)
    } else {
        Ok(Some(ReplyMarkup::from_buttons(&out)))
    }
}

fn preview_disabled(payload: &Map<String, Value>) -> bool {
    let mut disable_preview = payload_bool(payload, "disable_web_page_preview", false);
    if let Some(lpo) = payload.get("link_preview_options").and_then(parse_json_field) {
        if let Some(disabled) = lpo.get("is_disabled") {
            disable_preview = disable_preview || parse_bool(disabled);
        }
    }
    disable_preview
}

fn apply_common(
    mut msg: InputMessage,
    payload: &Map<String, Value>,
) -> Result<InputMessage, BridgeError> {
    msg = msg.link_preview(!preview_disabled(payload));
    if let Some(reply) = payload_i64(payload, "reply_to_message_id")
        .or_else(|| payload_i64(payload, "message_thread_id"))
    {
        msg = msg.reply_to(Some(reply as i32));
    }
    if payload_bool(payload, "disable_notification", false) {
        msg = msg.silent(true);
    }
    if let Some(markup) = build_markup(payload)? {
        msg = msg.reply_markup(markup);
    }
    Ok(msg)
}

async fn resolve_peer(bot: &BotRuntime, value: &Value) -> Result<Peer, BridgeError> {
    let text = val_string(value).trim().to_string();
    if text.is_empty() {
        return Err(BridgeError::bad_request("Bad Request: chat not found"));
    }
    if let Ok(id) = text.parse::<i64>() {
        let peer_id = grammers_session::types::PeerId::from_bot_api_dialog_id(id)
            .ok_or_else(|| BridgeError::bad_request("Bad Request: chat not found"))?;
        let peer_ref = match bot.session.peer_ref(peer_id).await {
            Ok(Some(r)) => r,
            _ => peer_id.to_ambient_ref(),
        };
        match bot.client.resolve_peer(peer_ref).await {
            Ok(p) => Ok(p),
            Err(err) => Err(map_resolve_error(err)),
        }
    } else {
        let username = text.trim_start_matches('@');
        match bot.client.resolve_username(username).await {
            Ok(Some(p)) => Ok(p),
            Ok(None) => Err(BridgeError::bad_request("Bad Request: chat not found")),
            Err(err) => Err(map_resolve_error(err)),
        }
    }
}

fn map_resolve_error(err: grammers_client::InvocationError) -> BridgeError {
    if let grammers_client::InvocationError::Rpc(ref rpc) = err {
        if rpc.code == 400
            && (rpc.name.contains("INVALID")
                || rpc.name.contains("NOT_FOUND")
                || rpc.name.contains("USERNAME"))
        {
            return BridgeError::bad_request("Bad Request: chat not found");
        }
    }
    err.into()
}

async fn peer_ref_of(peer: &Peer) -> Result<PeerRef, BridgeError> {
    match peer.to_ref().await {
        Ok(Some(r)) => Ok(r),
        Ok(None) => Ok(peer.id().to_ambient_ref()),
        Err(err) => Err(BridgeError::Internal(format!("peer ref: {err}"))),
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn message_result(
    msg: &grammers_client::message::Message,
    peer: &Peer,
    text: &str,
) -> Value {
    json!({
        "message_id": msg.id(),
        "date": message_date(msg),
        "chat": peer_to_chat_json(peer),
        "text": text,
    })
}

fn synthetic_message_result(
    message_id: i32,
    peer: &Peer,
    text: &str,
) -> Value {
    json!({
        "message_id": message_id,
        "date": now_secs(),
        "chat": peer_to_chat_json(peer),
        "text": text,
    })
}

fn parse_chat_id(payload: &Map<String, Value>) -> Result<Value, BridgeError> {
    payload
        .get("chat_id")
        .cloned()
        .ok_or_else(|| BridgeError::bad_request("Bad Request: chat_id is required"))
}

fn log_send_result(
    bot: &BotRuntime,
    method: &str,
    chat_id: &Value,
    sent: &grammers_client::message::Message,
    text_len: usize,
    parse_mode: Option<&str>,
) {
    let chat = val_string(chat_id);
    let id = sent.id();
    if id <= 0 {
        bot.log(&format!(
            "{method} chat_id={chat} ERROR: returned message_id={id} (Telegram/grammers did not provide a valid message id)"
        ));
    } else {
        bot.log(&format!(
            "{method} chat_id={chat} -> message_id={id} text_len={text_len} parse_mode={}",
            parse_mode.unwrap_or("none")
        ));
    }
}

pub async fn call_bot_api(
    bot: &BotRuntime,
    method: &str,
    payload: &Map<String, Value>,
    upload: Option<&UploadFile>,
) -> Result<Value, BridgeError> {
    match method {
        "getMe" => {
            return Ok(json!({
                "id": bot.me_id,
                "is_bot": true,
                "first_name": bot.me_first_name,
                "username": bot.me_username.clone().unwrap_or_default(),
                "can_join_groups": true,
                "can_read_all_group_messages": false,
                "supports_inline_queries": false,
            }));
        }
        "deleteWebhook" | "setWebhook" | "close" | "logOut" => {
            return Ok(Value::Bool(true));
        }
        "getWebhookInfo" => {
            return Ok(json!({
                "url": "",
                "has_custom_certificate": false,
                "pending_update_count": 0,
            }));
        }
        "setMyCommands" => {
            let raw = payload
                .get("commands")
                .cloned()
                .unwrap_or(Value::Array(Vec::new()));
            let commands_value = parse_json_field(&raw).unwrap_or(Value::Array(Vec::new()));
            let mut commands = Vec::new();
            if let Some(arr) = commands_value.as_array() {
                for item in arr {
                    let command = item
                        .get("command")
                        .map(val_string)
                        .unwrap_or_default()
                        .trim_start_matches('/')
                        .to_string();
                    let description = item
                        .get("description")
                        .map(val_string)
                        .unwrap_or_else(|| command.clone());
                    let description: String = description.chars().take(256).collect();
                    commands.push(make_bot_command(command, description));
                }
            }
            let scope = tl::enums::BotCommandScope::Default;
            let lang_code = payload_str(payload, "language_code").unwrap_or_default();
            let req = tl::functions::bots::SetBotCommands {
                scope,
                lang_code,
                commands,
            };
            bot.client.invoke(&req).await?;
            return Ok(Value::Bool(true));
        }
        "getMyCommands" => {
            let scope = tl::enums::BotCommandScope::Default;
            let lang_code = payload_str(payload, "language_code").unwrap_or_default();
            let req = tl::functions::bots::GetBotCommands { scope, lang_code };
            let commands = bot.client.invoke(&req).await?;
            let mut out = Vec::new();
            for command in commands {
                let tl::enums::BotCommand::Command(c) = command;
                out.push(json!({
                    "command": c.command,
                    "description": c.description,
                }));
            }
            return Ok(Value::Array(out));
        }
        "getChat" => {
            let chat_id = parse_chat_id(payload)?;
            let peer = resolve_peer(bot, &chat_id).await?;
            return Ok(peer_to_chat_full_json(&peer));
        }
        "sendMessage" => {
            let chat_id = parse_chat_id(payload)?;
            let peer = resolve_peer(bot, &chat_id).await?;
            let peer_ref = peer_ref_of(&peer).await?;
            let text = payload_str(payload, "text").unwrap_or_default();
            let mode = parse_mode_value(payload, "parse_mode");
            let msg = input_message_with_text(&text, mode.as_deref());
            let msg = apply_common(msg, payload)?;
            let sent = bot.client.send_message(peer_ref, msg).await?;
            log_send_result(bot, "sendMessage", &chat_id, &sent, text.chars().count(), mode.as_deref());
            return Ok(message_result(&sent, &peer, &text));
        }
        "editMessageText" => {
            let chat_id = parse_chat_id(payload)?;
            let peer = resolve_peer(bot, &chat_id).await?;
            let peer_ref = peer_ref_of(&peer).await?;
            let message_id = payload_i64(payload, "message_id")
                .ok_or_else(|| BridgeError::bad_request("Bad Request: message_id is required"))?
                as i32;
            let text = payload_str(payload, "text").unwrap_or_default();
            let mode = parse_mode_value(payload, "parse_mode");
            let chat = val_string(&chat_id);
            let rich_html = matches!(mode.as_deref(), Some("html")) && html_has_rich_tags(&text);
            let result = if rich_html {
                // grammers Client::edit_message does not forward rich_message yet,
                // so invoke messages.editMessage directly to keep tables rendered.
                let markup = build_markup(payload)?;
                let req = tl::functions::messages::EditMessage {
                    no_webpage: preview_disabled(payload),
                    invert_media: false,
                    peer: peer_ref.into(),
                    id: message_id,
                    message: None,
                    media: None,
                    reply_markup: markup.map(|m| m.raw),
                    entities: None,
                    schedule_date: None,
                    schedule_repeat_period: None,
                    quick_reply_shortcut_id: None,
                    rich_message: Some(input_rich_message_html(&text).raw),
                };
                bot.client.invoke(&req).await.map(|_| ())
            } else {
                let msg = input_message_with_text(&text, mode.as_deref());
                let msg = apply_common(msg, payload)?;
                bot.client.edit_message(peer_ref, message_id, msg).await
            };
            match result {
                Ok(()) => {
                    bot.log(&format!(
                        "editMessageText chat_id={chat} message_id={message_id} -> ok text_len={} rich={rich_html}",
                        text.chars().count()
                    ));
                    Ok(synthetic_message_result(message_id, &peer, &text))
                }
                Err(grammers_client::InvocationError::Rpc(ref rpc))
                    if rpc.is("MESSAGE_NOT_MODIFIED") =>
                {
                    bot.log(&format!(
                        "editMessageText chat_id={chat} message_id={message_id} -> unchanged (MESSAGE_NOT_MODIFIED)"
                    ));
                    Ok(synthetic_message_result(message_id, &peer, &text))
                }
                Err(err) => Err(err.into()),
            }
        }
        "deleteMessage" => {
            let chat_id = parse_chat_id(payload)?;
            let peer = resolve_peer(bot, &chat_id).await?;
            let peer_ref = peer_ref_of(&peer).await?;
            let message_id = payload_i64(payload, "message_id")
                .ok_or_else(|| BridgeError::bad_request("Bad Request: message_id is required"))?
                as i32;
            bot.client.delete_messages(peer_ref, &[message_id]).await?;
            bot.log(&format!(
                "deleteMessage chat_id={} message_id={message_id} -> ok",
                val_string(&chat_id)
            ));
            return Ok(Value::Bool(true));
        }
        "answerCallbackQuery" => {
            let query_id = payload_i64(payload, "callback_query_id")
                .ok_or_else(|| BridgeError::bad_request("Bad Request: callback_query_id is required"))?;
            let text = payload_str(payload, "text").filter(|s| !s.is_empty());
            let alert = payload_bool(payload, "show_alert", false);
            let cache_time = payload_i64(payload, "cache_time").unwrap_or(0) as i32;
            let url = payload_str(payload, "url").filter(|s| !s.is_empty());
            let req = tl::functions::messages::SetBotCallbackAnswer {
                alert,
                query_id,
                message: text,
                url,
                cache_time,
            };
            bot.client.invoke(&req).await?;
            return Ok(Value::Bool(true));
        }
        "sendDocument" | "sendPhoto" => {
            let chat_id = parse_chat_id(payload)?;
            let peer = resolve_peer(bot, &chat_id).await?;
            let peer_ref = peer_ref_of(&peer).await?;
            let upload = upload.ok_or_else(|| {
                BridgeError::bad_request(format!("Bad Request: {method} requires multipart file"))
            })?;
            let mut cursor = Cursor::new(upload.bytes.as_slice());
            let uploaded = bot
                .client
                .upload_stream(&mut cursor, upload.bytes.len(), upload.filename.clone())
                .await
                .map_err(|e| BridgeError::Internal(format!("upload failed: {e}")))?;
            let caption = payload_str(payload, "caption").unwrap_or_default();
            let mode = parse_mode_value(payload, "parse_mode");
            let mut msg = input_message_with_text(&caption, mode.as_deref());
            if method == "sendPhoto" {
                msg = msg.photo(uploaded);
            } else {
                msg = msg.file(uploaded);
            }
            let msg = apply_common(msg, payload)?;
            let sent = bot.client.send_message(peer_ref, msg).await?;
            log_send_result(
                bot,
                method,
                &chat_id,
                &sent,
                caption.chars().count(),
                mode.as_deref(),
            );
            return Ok(message_result(&sent, &peer, &caption));
        }
        "getFile" => {
            let file_id = payload_str(payload, "file_id").unwrap_or_default();
            return get_file(bot, &file_id).await;
        }
        "getUpdates" => {
            let offset = payload_i64(payload, "offset");
            let timeout = payload_i64(payload, "timeout").unwrap_or(0).max(0) as u64;
            let allowed = match payload.get("allowed_updates").cloned() {
                Some(Value::Array(arr)) => Some(
                    arr.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect::<Vec<_>>(),
                ),
                Some(Value::String(s)) => {
                    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&s) {
                        Some(
                            arr.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect::<Vec<_>>(),
                        )
                    } else {
                        let list: Vec<String> = s
                            .split(',')
                            .map(|x| x.trim().to_string())
                            .filter(|x| !x.is_empty())
                            .collect();
                        if list.is_empty() { None } else { Some(list) }
                    }
                }
                _ => None,
            };
            let updates = bot.get_updates(offset, timeout, allowed).await;
            return Ok(Value::Array(updates));
        }
        other => {
            return Err(BridgeError::bad_request(format!(
                "Bad Request: method {other} is not supported by this bridge"
            )));
        }
    }
}

fn make_bot_command(command: String, description: String) -> tl::enums::BotCommand {
    tl::enums::BotCommand::Command(tl::types::BotCommand {
        command,
        description,
        ephemeral: false,
    })
}

fn safe_name(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

async fn get_file(bot: &BotRuntime, file_id: &str) -> Result<Value, BridgeError> {
    let file_ref: FileRef = {
        let files = bot
            .files
            .lock()
            .map_err(|_| BridgeError::Internal("file registry poisoned".into()))?;
        files
            .get(file_id)
            .cloned()
            .ok_or_else(|| BridgeError::bad_request("Bad Request: invalid file_id"))?
    };
    let peer_ref = bot.peer_ref_for(file_ref.chat_id).await?;
    let out_dir = bot.files_dir.clone();
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| BridgeError::Internal(format!("create files dir: {e}")))?;
    let file_name = format!("{}_{}", safe_name(file_id), file_ref.kind);
    let path = out_dir.join(&file_name);
    if !path.exists() || path.metadata().map(|m| m.len() == 0).unwrap_or(true) {
        let msgs = bot
            .client
            .get_messages_by_id(peer_ref, &[file_ref.message_id])
            .await?;
        let msg = msgs
            .into_iter()
            .flatten()
            .next()
            .ok_or_else(|| BridgeError::bad_request("Bad Request: source message not found"))?;
        msg.download_media(&path)
            .await
            .map_err(|e| BridgeError::Internal(format!("download failed: {e}")))?;
    }
    let size = path.metadata().map(|m| m.len()).unwrap_or(0) as i64;
    let rel = format!("{}/{}", bot.token_key, file_name);
    bot.log(&format!(
        "getFile file_id={file_id} -> ok file_path={rel} size={size}"
    ));
    Ok(json!({
        "file_id": file_id,
        "file_unique_id": file_id,
        "file_path": rel,
        "file_size": size,
    }))
}

#[cfg(test)]
mod tests {
    use super::{html_has_rich_tags, rich_html_with_breaks};

    #[test]
    fn detects_rich_table_tags() {
        assert!(html_has_rich_tags("<b>Hi</b><table><tr><td>A</td></tr></table>"));
        assert!(html_has_rich_tags("<TABLE border=1><TR><TD>x</TD></TR></TABLE>"));
        assert!(html_has_rich_tags("<table\n><tr><td>x</td></tr></table>"));
    }

    #[test]
    fn ignores_regular_html_and_escaped_tags() {
        assert!(!html_has_rich_tags("<b>bold</b> <i>italic</i> <a href=\"x\">link</a>"));
        assert!(!html_has_rich_tags("text about table and <b>bold</b>"));
        assert!(!html_has_rich_tags("&lt;table&gt;&lt;tr&gt;&lt;td&gt;not a tag"));
        assert!(!html_has_rich_tags("<track src=\"x\">"));
    }

    #[test]
    fn rich_html_keeps_line_breaks() {
        let html = "<b>Title</b>\r\n\r\nLine 1\nLine 2\n<table>\n<tr>\n<td>A</td>\n</tr>\n</table>\n<pre>x\ny</pre>";
        let out = rich_html_with_breaks(html);
        assert!(out.starts_with("<b>Title</b><br><br>Line 1<br>Line 2<br><table>\n<tr>\n<td>A</td>\n</tr>\n</table><br><pre>x\ny</pre>"));
        assert!(out.contains("<table>\n<tr>\n<td>A</td>\n</tr>\n</table>"));
        assert!(out.contains("<pre>x\ny</pre>"));
    }
}

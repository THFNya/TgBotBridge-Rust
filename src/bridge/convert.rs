use grammers_client::media::{Media, PhotoSize};
use grammers_client::message::Message;
use grammers_client::peer::Peer;
use grammers_client::tl;
use grammers_client::update::{CallbackQuery, Message as UpdateMessage};
use grammers_session::types::{PeerId, PeerKind};
use serde_json::{json, Map, Value};

use super::BotRuntime;

pub fn peer_to_chat_json(peer: &Peer) -> Value {
    let id = peer.id().bot_api_dialog_id().unwrap_or(0);
    let mut obj = Map::new();
    obj.insert("id".into(), Value::from(id));
    match peer {
        Peer::User(user) => {
            obj.insert("type".into(), Value::from("private"));
            obj.insert(
                "first_name".into(),
                Value::from(user.first_name().unwrap_or("")),
            );
            if let Some(last) = user.last_name() {
                obj.insert("last_name".into(), Value::from(last));
            }
            if let Some(name) = user.username() {
                obj.insert("username".into(), Value::from(name));
            }
        }
        Peer::Group(group) => {
            let is_mega = group.is_megagroup();
            obj.insert(
                "type".into(),
                Value::from(if is_mega { "supergroup" } else { "group" }),
            );
            obj.insert("title".into(), Value::from(group.title().unwrap_or("")));
            if let Some(name) = group.username() {
                obj.insert("username".into(), Value::from(name));
            }
        }
        Peer::Channel(channel) => {
            obj.insert("type".into(), Value::from("channel"));
            obj.insert("title".into(), Value::from(channel.title()));
            if let Some(name) = channel.username() {
                obj.insert("username".into(), Value::from(name));
            }
        }
        Peer::Community(community) => {
            obj.insert("type".into(), Value::from("supergroup"));
            obj.insert("title".into(), Value::from(community.title()));
        }
    }
    Value::Object(obj)
}

pub fn peer_to_chat_full_json(peer: &Peer) -> Value {
    let mut obj = match peer_to_chat_json(peer) {
        Value::Object(o) => o,
        _ => Map::new(),
    };
    // Required by Bot API ChatFullInfo (python-telegram-bot 22.x / Home Assistant).
    obj.insert("accent_color_id".into(), Value::from(0));
    obj.insert("max_reaction_count".into(), Value::from(11));
    obj.insert(
        "accepted_gift_types".into(),
        json!({
            "unlimited_gifts": false,
            "limited_gifts": false,
            "unique_gifts": false,
            "premium_subscription": false,
            "gifts_from_channels": false,
        }),
    );
    Value::Object(obj)
}

pub fn peer_id_to_chat_json(peer_id: PeerId) -> Value {
    let id = peer_id.bot_api_dialog_id().unwrap_or(0);
    let chat_type = match peer_id.kind() {
        PeerKind::User => "private",
        PeerKind::Chat => "group",
        PeerKind::Channel => "supergroup",
    };
    json!({
        "id": id,
        "type": chat_type,
        "title": "",
        "username": "",
        "first_name": "",
    })
}

pub fn user_to_json(peer: &Peer) -> Value {
    match peer {
        Peer::User(user) => json!({
            "id": peer.id().bot_api_dialog_id().unwrap_or(0),
            "is_bot": user.is_bot(),
            "first_name": user.first_name().unwrap_or(""),
            "last_name": user.last_name().unwrap_or(""),
            "username": user.username().unwrap_or(""),
        }),
        _ => json!({
            "id": peer.id().bot_api_dialog_id().unwrap_or(0),
            "is_bot": false,
            "first_name": peer.name().unwrap_or(""),
        }),
    }
}

pub fn message_date(msg: &Message) -> i64 {
    match &msg.raw {
        tl::enums::Message::Message(m) => m.date as i64,
        tl::enums::Message::Service(m) => m.date as i64,
        tl::enums::Message::Empty(_) => 0,
    }
}

fn photo_dims(photo: &grammers_client::media::Photo) -> (i64, i64, i64) {
    let mut best = (0i32, 0i32, 0i32);
    for thumb in photo.thumbs() {
        match thumb {
            PhotoSize::Size(s) => {
                if s.size >= best.2 {
                    best = (s.width, s.height, s.size);
                }
            }
            PhotoSize::Progressive(s) => {
                let size = s.sizes.iter().copied().max().unwrap_or(0);
                if size >= best.2 {
                    best = (s.width, s.height, size);
                }
            }
            PhotoSize::Cached(s) => {
                let size = s.bytes.len() as i32;
                if size >= best.2 {
                    best = (s.width, s.height, size);
                }
            }
            _ => {}
        }
    }
    (best.0 as i64, best.1 as i64, best.2 as i64)
}

fn doc_is_voice(doc: &grammers_client::media::Document) -> bool {
    if let Some(tl::enums::Document::Document(d)) = &doc.raw.document {
        for attr in &d.attributes {
            if let tl::enums::DocumentAttribute::Audio(a) = attr {
                if a.voice {
                    return true;
                }
            }
        }
    }
    false
}

fn doc_audio_info(doc: &grammers_client::media::Document) -> Option<(i64, Option<String>, Option<String>)> {
    let tl::enums::Document::Document(d) = doc.raw.document.as_ref()? else {
        return None;
    };
    for attr in &d.attributes {
        if let tl::enums::DocumentAttribute::Audio(a) = attr {
            return Some((
                a.duration as i64,
                a.title.clone(),
                a.performer.clone(),
            ));
        }
    }
    None
}

fn doc_video_info(doc: &grammers_client::media::Document) -> Option<(i64, i64, i64, bool)> {
    let tl::enums::Document::Document(d) = doc.raw.document.as_ref()? else {
        return None;
    };
    for attr in &d.attributes {
        if let tl::enums::DocumentAttribute::Video(v) = attr {
            return Some((
                v.w as i64,
                v.h as i64,
                v.duration.round() as i64,
                v.round_message,
            ));
        }
    }
    None
}

fn doc_animation(doc: &grammers_client::media::Document) -> bool {
    let Some(tl::enums::Document::Document(d)) = doc.raw.document.as_ref() else {
        return false;
    };
    d.attributes
        .iter()
        .any(|a| matches!(a, tl::enums::DocumentAttribute::Animated))
}

fn doc_file_name(doc: &grammers_client::media::Document) -> String {
    doc.name().unwrap_or("file").to_string()
}

pub async fn message_to_update(
    rt: &BotRuntime,
    update: &UpdateMessage,
) -> Option<Value> {
    message_to_json(rt, update).await
}

pub async fn message_to_json(rt: &BotRuntime, msg: &Message) -> Option<Value> {
    let peer_id = msg.peer_id();
    let chat_id = peer_id.bot_api_dialog_id().unwrap_or(0);
    let chat_json = msg
        .peer()
        .map(peer_to_chat_json)
        .unwrap_or_else(|| peer_id_to_chat_json(peer_id));

    let date = message_date(msg);
    let mut obj = Map::new();
    obj.insert("message_id".into(), Value::from(msg.id()));
    obj.insert("date".into(), Value::from(date));
    obj.insert("chat".into(), chat_json.clone());

    let sender_peer = msg.sender().or_else(|| {
        if msg.sender_id() == Some(peer_id) {
            msg.peer()
        } else {
            None
        }
    });
    if let Some(peer) = sender_peer {
        let from = user_to_json(peer);
        obj.insert("from".into(), from);
    } else if let Some(sid) = msg.sender_id() {
        if matches!(sid.kind(), PeerKind::User) {
            if let Some(uid) = sid.bot_api_dialog_id() {
                obj.insert(
                    "from".into(),
                    json!({
                        "id": uid,
                        "is_bot": false,
                        "first_name": "",
                        "last_name": "",
                        "username": "",
                    }),
                );
            }
        }
    }

    let media = msg.media();
    let text = msg.text();
    let attachment = matches!(
        media,
        Some(Media::Photo(_)) | Some(Media::Document(_)) | Some(Media::Sticker(_))
    );

    if attachment {
        if !text.is_empty() {
            obj.insert("caption".into(), Value::from(text));
        }
    } else {
        obj.insert("text".into(), Value::from(text));
    }

    let msg_id = msg.id();
    match media {
        Some(Media::Photo(photo)) => {
            let (w, h, size) = photo_dims(&photo);
            let file_id = format!("gram:{chat_id}:{msg_id}:photo");
            rt.register_file(file_id.clone(), chat_id, msg_id, "photo");
            obj.insert(
                "photo".into(),
                json!([{
                    "file_id": file_id,
                    "file_unique_id": file_id,
                    "width": w,
                    "height": h,
                    "file_size": size.max(0) as i64,
                }]),
            );
        }
        Some(Media::Document(doc)) | Some(Media::Sticker(grammers_client::media::Sticker { document: doc, .. })) => {
            let kind = if doc_is_voice(&doc) {
                "voice"
            } else if doc_audio_info(&doc).is_some() {
                "audio"
            } else if doc_video_info(&doc).map(|v| v.3).unwrap_or(false) {
                "video_note"
            } else if doc_video_info(&doc).is_some() {
                "video"
            } else if doc_animation(&doc) {
                "animation"
            } else {
                "document"
            };
            let file_id = format!("gram:{chat_id}:{msg_id}:{kind}");
            rt.register_file(file_id.clone(), chat_id, msg_id, kind);
            let mime = doc.mime_type().unwrap_or("application/octet-stream");
            let size = doc.size().unwrap_or(0) as i64;
            let name = doc_file_name(&doc);
            match kind {
                "voice" => {
                    let duration = doc_audio_info(&doc).map(|a| a.0).unwrap_or(0);
                    obj.insert(
                        "voice".into(),
                        json!({
                            "file_id": file_id,
                            "file_unique_id": file_id,
                            "duration": duration,
                            "mime_type": mime,
                            "file_size": size,
                        }),
                    );
                }
                "audio" => {
                    let (duration, title, performer) =
                        doc_audio_info(&doc).unwrap_or((0, None, None));
                    let mut audio = json!({
                        "file_id": file_id,
                        "file_unique_id": file_id,
                        "duration": duration,
                        "mime_type": mime,
                        "file_size": size,
                        "file_name": name,
                    });
                    if let Some(t) = title {
                        audio["title"] = Value::from(t);
                    }
                    if let Some(p) = performer {
                        audio["performer"] = Value::from(p);
                    }
                    obj.insert("audio".into(), audio);
                }
                "video" => {
                    let (w, h, duration, _) =
                        doc_video_info(&doc).unwrap_or((0, 0, 0, false));
                    obj.insert(
                        "video".into(),
                        json!({
                            "file_id": file_id,
                            "file_unique_id": file_id,
                            "width": w,
                            "height": h,
                            "duration": duration,
                            "file_name": name,
                            "mime_type": mime,
                            "file_size": size,
                        }),
                    );
                }
                "video_note" => {
                    let (w, h, duration, _) =
                        doc_video_info(&doc).unwrap_or((0, 0, 0, true));
                    obj.insert(
                        "video_note".into(),
                        json!({
                            "file_id": file_id,
                            "file_unique_id": file_id,
                            "length": w.max(h),
                            "duration": duration,
                            "file_size": size,
                        }),
                    );
                }
                "animation" => {
                    let (w, h, duration, _) =
                        doc_video_info(&doc).unwrap_or((0, 0, 0, false));
                    obj.insert(
                        "animation".into(),
                        json!({
                            "file_id": file_id,
                            "file_unique_id": file_id,
                            "width": w,
                            "height": h,
                            "duration": duration,
                            "file_name": name,
                            "mime_type": mime,
                            "file_size": size,
                        }),
                    );
                }
                _ => {
                    obj.insert(
                        "document".into(),
                        json!({
                            "file_id": file_id,
                            "file_unique_id": file_id,
                            "file_name": name,
                            "mime_type": mime,
                            "file_size": size,
                        }),
                    );
                }
            }
        }
        _ => {}
    }

    if let Some(reply_id) = msg.reply_to_message_id() {
        obj.insert(
            "reply_to_message".into(),
            json!({
                "message_id": reply_id,
                "date": date,
                "chat": chat_json,
                "text": "",
            }),
        );
    }

    Some(Value::Object(obj))
}

pub async fn callback_to_update(rt: &BotRuntime, query: &CallbackQuery) -> Option<Value> {
    let (query_id, peer_id, user_id, chat_instance, data) = match &query.raw {
        tl::enums::Update::BotCallbackQuery(u) => (
            u.query_id,
            Some(PeerId::from(u.peer.clone())),
            u.user_id,
            u.chat_instance,
            u.data.clone().unwrap_or_default(),
        ),
        tl::enums::Update::InlineBotCallbackQuery(u) => (
            u.query_id,
            None,
            u.user_id,
            u.chat_instance,
            u.data.clone().unwrap_or_default(),
        ),
        _ => return None,
    };

    let from = query
        .sender()
        .map(user_to_json)
        .unwrap_or_else(|| {
            json!({
                "id": user_id,
                "is_bot": false,
                "first_name": "",
            })
        });
    let mut obj = Map::new();
    obj.insert("id".into(), Value::from(query_id.to_string()));
    obj.insert("from".into(), from);
    obj.insert(
        "chat_instance".into(),
        Value::from(chat_instance.to_string()),
    );
    if !data.is_empty() {
        obj.insert(
            "data".into(),
            Value::from(String::from_utf8_lossy(&data).to_string()),
        );
    }
    if let Some(pid) = peer_id {
        if let Some(peer) = query.peer() {
            obj.insert("chat".into(), peer_to_chat_json(peer));
        } else {
            obj.insert("chat".into(), peer_id_to_chat_json(pid));
        }
        if let Ok(msg) = query.load_message().await {
            if let Some(m) = message_to_json(rt, &msg).await {
                obj.insert("message".into(), m);
            }
        }
    }
    Some(Value::Object(obj))
}

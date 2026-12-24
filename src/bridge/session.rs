use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use grammers_session::types::{
    ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState,
};
use grammers_session::{BoxFuture, Session, SessionData};
use serde::{Deserialize, Serialize};

#[derive(Debug)]
pub struct SessionError(pub String);

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SessionError {}

#[derive(Serialize, Deserialize)]
struct SavedSession {
    home_dc: i32,
    dc_options: Vec<DcOption>,
    peer_infos: Vec<PeerInfo>,
    updates_state: UpdatesState,
    /// Old versions saved the initial update state once and never advanced it,
    /// which caused Telegram to replay the same old updates on every restart.
    #[serde(default)]
    updates_state_synced: bool,
}

struct Inner {
    data: SessionData,
    path: PathBuf,
    updates_state_synced: bool,
}

/// Lightweight JSON-backed session storage for grammers.
/// Avoids the heavy libsql dependency and works with the MinGW GNU toolchain.
pub struct FileSession {
    inner: Mutex<Inner>,
}

impl FileSession {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, SessionError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| SessionError(format!("session dir: {e}")))?;
        }
        let (data, updates_state_synced) = if path.exists() {
            match fs::read_to_string(&path) {
                Ok(text) => match serde_json::from_str::<SavedSession>(&text) {
                    Ok(saved) => {
                        // Sessions written before 2.1.1 have a stale update state
                        // (grammers only saves it when sync_update_state is called).
                        // Do not catch up from it, or the bot will replay old user
                        // messages and trigger HA automations on every restart.
                        let updates_state = if saved.updates_state_synced {
                            saved.updates_state
                        } else {
                            SessionData::default().updates_state
                        };
                        (
                            SessionData {
                                home_dc: saved.home_dc,
                                dc_options: saved
                                    .dc_options
                                    .into_iter()
                                    .map(|d| (d.id, d))
                                    .collect(),
                                peer_infos: saved
                                    .peer_infos
                                    .into_iter()
                                    .map(|p| (p.id(), p))
                                    .collect(),
                                updates_state,
                            },
                            saved.updates_state_synced,
                        )
                    }
                    Err(_) => {
                        let _ = fs::rename(&path, path.with_extension("json.broken"));
                        (SessionData::default(), false)
                    }
                },
                Err(_) => (SessionData::default(), false),
            }
        } else {
            (SessionData::default(), false)
        };
        let session = Self {
            inner: Mutex::new(Inner {
                data,
                path,
                updates_state_synced,
            }),
        };
        session.save()?;
        Ok(session)
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>, SessionError> {
        self.inner
            .lock()
            .map_err(|_| SessionError("session lock poisoned".into()))
    }

    pub fn save(&self) -> Result<(), SessionError> {
        let guard = self.lock()?;
        save_locked(&guard)
    }
}

fn save_locked(inner: &Inner) -> Result<(), SessionError> {
    let saved = SavedSession {
        home_dc: inner.data.home_dc,
        dc_options: inner.data.dc_options.values().cloned().collect(),
        peer_infos: inner.data.peer_infos.values().cloned().collect(),
        updates_state: inner.data.updates_state.clone(),
        updates_state_synced: inner.updates_state_synced,
    };
    let text = serde_json::to_string(&saved).map_err(|e| SessionError(e.to_string()))?;
    let tmp = inner.path.with_extension("json.tmp");
    {
        use std::io::Write;
        let mut file =
            fs::File::create(&tmp).map_err(|e| SessionError(format!("save session: {e}")))?;
        file.write_all(text.as_bytes())
            .map_err(|e| SessionError(format!("write session: {e}")))?;
    }
    fs::rename(&tmp, &inner.path).map_err(|e| SessionError(format!("replace session: {e}")))?;
    Ok(())
}

impl Session for FileSession {
    type Error = SessionError;

    fn home_dc_id(&self) -> Result<i32, Self::Error> {
        Ok(self.lock()?.data.home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let mut guard = self.lock()?;
            guard.data.home_dc = dc_id;
            save_locked(&guard)
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, Self::Error> {
        Ok(self.lock()?.data.dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), Self::Error>> {
        let dc_option = dc_option.clone();
        Box::pin(async move {
            let mut guard = self.lock()?;
            guard.data.dc_options.insert(dc_option.id, dc_option);
            save_locked(&guard)
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, Self::Error>> {
        Box::pin(async move { Ok(self.lock()?.data.peer_infos.get(&peer).cloned()) })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let mut guard = self.lock()?;
            guard
                .data
                .peer_infos
                .entry(peer.id())
                .and_modify(|existing| {
                    existing.extend_info(&peer);
                })
                .or_insert(peer);
            save_locked(&guard)
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, Self::Error>> {
        Box::pin(async move { Ok(self.lock()?.data.updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let mut guard = self.lock()?;
            guard.updates_state_synced = true;
            match update {
                UpdateState::All(state) => guard.data.updates_state = state,
                UpdateState::Primary { pts, date, seq } => {
                    guard.data.updates_state.pts = pts;
                    guard.data.updates_state.date = date;
                    guard.data.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => guard.data.updates_state.qts = qts,
                UpdateState::Channel { id, pts } => {
                    let state = &mut guard.data.updates_state;
                    state.channels.retain(|c: &ChannelState| c.id != id);
                    state.channels.push(ChannelState { id, pts });
                }
            }
            save_locked(&guard)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_session::types::UpdateState;

    fn test_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "tgbotbridge-session-{name}-{}.json",
            std::process::id()
        ))
    }

    #[test]
    fn stale_unsynced_update_state_is_reset() {
        let path = test_path("stale");
        let _ = fs::remove_file(&path);
        let old = r#"{
            "home_dc": 2,
            "dc_options": [],
            "peer_infos": [],
            "updates_state": { "pts": 123, "qts": 7, "date": 1000, "seq": 5, "channels": [] }
        }"#;
        fs::write(&path, old).unwrap();
        let session = FileSession::open(&path).unwrap();
        let state = block_on(session.updates_state()).unwrap();
        assert_eq!(state.pts, 0);
        assert_eq!(state.qts, 0);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn synced_update_state_is_persisted() {
        let path = test_path("synced");
        let _ = fs::remove_file(&path);
        let session = FileSession::open(&path).unwrap();
        block_on(session.set_update_state(UpdateState::All(UpdatesState {
            pts: 456,
            qts: 8,
            date: 2000,
            seq: 9,
            channels: Vec::new(),
        })))
        .unwrap();
        drop(session);
        let reopened = FileSession::open(&path).unwrap();
        let state = block_on(reopened.updates_state()).unwrap();
        assert_eq!(state.pts, 456);
        assert_eq!(state.qts, 8);
        assert_eq!(state.date, 2000);
        let _ = fs::remove_file(&path);
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }
}

//! Telegram 登录状态（session）的存储。
//!
//! session 里有“这台电脑已登录你的账号”的密钥，谁拿到它就等于登录了你的号，
//! 所以这里不用 grammers 自带的明文 SQLite 文件，而是：
//! 内存里保存一份 → 有变化时序列化成 JSON → 用 Windows DPAPI 加密后写入磁盘。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use grammers_session::types::{
    ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState,
};
use grammers_session::{BoxFuture, Session, SessionData};
use serde::{Deserialize, Serialize};

use crate::secure::{self, SecureError};

/// 写入磁盘的格式（HashMap 换成 Vec，方便序列化）。
#[derive(Serialize, Deserialize)]
struct Stored {
    home_dc: i32,
    dc_options: Vec<DcOption>,
    peers: Vec<PeerInfo>,
    updates_state: UpdatesState,
}

impl Stored {
    fn from_data(data: &SessionData) -> Self {
        Self {
            home_dc: data.home_dc,
            dc_options: data.dc_options.values().cloned().collect(),
            peers: data.peer_infos.values().cloned().collect(),
            updates_state: data.updates_state.clone(),
        }
    }

    fn into_data(self) -> SessionData {
        // 以内置的服务器地址为底，再用保存过的覆盖（保存的里面带有密钥）。
        let mut dc_options = SessionData::default().dc_options;
        for dc in self.dc_options {
            dc_options.insert(dc.id, dc);
        }
        let peer_infos: HashMap<PeerId, PeerInfo> =
            self.peers.into_iter().map(|p| (p.id(), p)).collect();
        SessionData {
            home_dc: self.home_dc,
            dc_options,
            peer_infos,
            updates_state: self.updates_state,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("登录状态数据的锁已损坏")]
    Poisoned,
}

pub struct PersistentSession {
    data: Mutex<SessionData>,
    path: PathBuf,
    /// 有没有还没写入磁盘的改动。
    dirty: AtomicBool,
}

impl PersistentSession {
    /// 从磁盘读取；文件不存在或已损坏时，从空白状态开始（相当于需要重新登录）。
    pub fn load(path: PathBuf) -> Self {
        let data = match secure::read_encrypted(&path) {
            Ok(Some(bytes)) => match serde_json::from_slice::<Stored>(&bytes) {
                Ok(stored) => stored.into_data(),
                Err(e) => {
                    log::warn!("登录状态文件格式不对，已忽略：{e}");
                    SessionData::default()
                }
            },
            Ok(None) => SessionData::default(),
            Err(e) => {
                log::warn!("读取登录状态失败，已忽略：{e}");
                SessionData::default()
            }
        };
        Self { data: Mutex::new(data), path, dirty: AtomicBool::new(false) }
    }

    fn lock(&self) -> Result<MutexGuard<'_, SessionData>, SessionError> {
        self.data.lock().map_err(|_| SessionError::Poisoned)
    }

    fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    /// 如果有改动，就加密写入磁盘。
    pub fn flush(&self) -> Result<(), SecureError> {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let json = {
            let data = match self.data.lock() {
                Ok(d) => d,
                Err(_) => return Ok(()),
            };
            serde_json::to_vec(&Stored::from_data(&data)).expect("序列化登录状态不会失败")
        };
        let result = secure::write_encrypted(&self.path, &json);
        if result.is_err() {
            self.mark_dirty(); // 下次再试
        }
        result
    }

    /// 立刻写入（例如刚登录成功时）。
    pub fn flush_now(&self) -> Result<(), SecureError> {
        self.mark_dirty();
        self.flush()
    }

    /// 退出登录：清空内存并删除磁盘上的文件。
    pub fn wipe(&self) {
        if let Ok(mut d) = self.data.lock() {
            *d = SessionData::default();
        }
        self.dirty.store(false, Ordering::Release);
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Session for PersistentSession {
    type Error = SessionError;

    fn home_dc_id(&self) -> Result<i32, SessionError> {
        Ok(self.lock()?.home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), SessionError>> {
        Box::pin(async move {
            self.lock()?.home_dc = dc_id;
            let _ = self.flush_now();
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, SessionError> {
        Ok(self.lock()?.dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), SessionError>> {
        let dc_option = dc_option.clone();
        Box::pin(async move {
            self.lock()?.dc_options.insert(dc_option.id, dc_option);
            // 这里可能刚生成了新的加密密钥，立刻保存，避免丢失。
            let _ = self.flush_now();
            Ok(())
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, SessionError>> {
        Box::pin(async move {
            let data = self.lock()?;
            if peer == PeerId::self_user() {
                // “我自己”是个特殊编号，要在缓存里找标记为 is_self 的用户。
                return Ok(data
                    .peer_infos
                    .values()
                    .find(|p| matches!(p, PeerInfo::User { is_self: Some(true), .. }))
                    .cloned());
            }
            Ok(data.peer_infos.get(&peer).cloned())
        })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), SessionError>> {
        Box::pin(async move {
            let mut data = self.lock()?;
            let changed = match data.peer_infos.get_mut(&peer.id()) {
                Some(existing) => {
                    let before = existing.clone();
                    existing.extend_info(&peer);
                    *existing != before
                }
                None => {
                    data.peer_infos.insert(peer.id(), peer);
                    true
                }
            };
            drop(data);
            if changed {
                self.mark_dirty();
            }
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, SessionError>> {
        Box::pin(async move { Ok(self.lock()?.updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), SessionError>> {
        Box::pin(async move {
            let mut data = self.lock()?;
            match update {
                UpdateState::All(state) => data.updates_state = state,
                UpdateState::Primary { pts, date, seq } => {
                    data.updates_state.pts = pts;
                    data.updates_state.date = date;
                    data.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => data.updates_state.qts = qts,
                UpdateState::Channel { id, pts } => {
                    data.updates_state.channels.retain(|c| c.id != id);
                    data.updates_state.channels.push(ChannelState { id, pts });
                }
            }
            drop(data);
            self.mark_dirty();
            Ok(())
        })
    }
}

//! 软件的配置与本地文件位置。
//!
//! - credentials.bin：api_id / api_hash（加密）
//! - session.bin：Telegram 登录状态（加密，见 session_store.rs）
//! - account.json：已登录账号的名字等展示信息（不含任何密钥，断网时也能显示）
//! - settings.json：普通设置，例如代理

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::secure;

#[derive(Clone)]
pub struct Paths {
    dir: PathBuf,
}

impl Paths {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
    pub fn credentials(&self) -> PathBuf {
        self.dir.join("credentials.bin")
    }
    pub fn session(&self) -> PathBuf {
        self.dir.join("session.bin")
    }
    pub fn account(&self) -> PathBuf {
        self.dir.join("account.json")
    }
    pub fn settings(&self) -> PathBuf {
        self.dir.join("settings.json")
    }
}

// ---------- api_id / api_hash ----------

#[derive(Clone, Serialize, Deserialize)]
pub struct ApiCredentials {
    pub api_id: i32,
    pub api_hash: String,
}

impl ApiCredentials {
    /// 检查用户填写的格式，返回能直接显示给用户的中文提示。
    pub fn parse(api_id: &str, api_hash: &str) -> Result<Self, String> {
        let api_id = api_id.trim();
        let api_hash = api_hash.trim();
        let id: i32 = api_id
            .parse()
            .ok()
            .filter(|n: &i32| *n > 0)
            .ok_or("api_id 应该是一串纯数字，请检查是否复制完整")?;
        if api_hash.len() != 32 || !api_hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("api_hash 应该是 32 位的字母和数字，请检查是否复制完整".into());
        }
        Ok(Self { api_id: id, api_hash: api_hash.to_lowercase() })
    }

    pub fn load(paths: &Paths) -> Option<Self> {
        let bytes = secure::read_encrypted(&paths.credentials()).ok()??;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn save(&self, paths: &Paths) -> Result<(), String> {
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        secure::write_encrypted(&paths.credentials(), &json).map_err(|e| e.to_string())
    }
}

// ---------- 已登录账号的展示信息 ----------

#[derive(Clone, Serialize, Deserialize)]
pub struct AccountInfo {
    pub id: i64,
    pub name: String,
    pub username: Option<String>,
}

impl AccountInfo {
    pub fn load(paths: &Paths) -> Option<Self> {
        read_json(&paths.account())
    }
    pub fn save(&self, paths: &Paths) {
        write_json(&paths.account(), self);
    }
    pub fn delete(paths: &Paths) {
        let _ = std::fs::remove_file(paths.account());
    }
}

// ---------- 普通设置 ----------

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 例如 socks5://127.0.0.1:7890；为空表示直连。
    pub proxy_url: Option<String>,
    /// 每天几点生成并推送摘要，格式 "HH:MM"。
    pub summary_time: String,
    /// 每日摘要是否推送到 Telegram。
    pub push_enabled: bool,
    /// “立即总结”的结果是否也推送。
    pub push_manual: bool,
    /// Hermes 的推送目标，空表示 Hermes 配置的 Telegram 主对话。
    pub push_target: Option<String>,
    /// 规则过滤设置。
    pub filter: FilterSettings,
    /// 给 Hermes 的额外要求（例如“重点关注价格变化”）。
    pub extra_prompt: String,
    /// 手动指定 hermes.exe 的位置；为空时自动查找。
    pub hermes_path: Option<String>,
    /// 从这个时间点（Unix 秒）之后的整点才开始生成每日摘要，避免刚装好就补一份“昨天”的。
    pub schedule_since: Option<i64>,
    /// 是否已经做过“默认开启开机自启”。
    pub autostart_initialized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            proxy_url: None,
            summary_time: "17:00".into(),
            push_enabled: true,
            push_manual: true,
            push_target: None,
            filter: FilterSettings::default(),
            extra_prompt: String::new(),
            hermes_path: None,
            schedule_since: None,
            autostart_initialized: false,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterSettings {
    /// 去掉机器人发的消息。
    pub exclude_bots: bool,
    /// 去掉“哈哈”“666”“收到”、纯表情这类没有信息量的消息。
    pub drop_noise: bool,
    /// 有效文字少于这个数的消息直接去掉。
    pub min_chars: usize,
    /// 含有这些词的消息去掉（广告等）。
    pub blocked_keywords: Vec<String>,
    /// 这些人发的消息去掉（填名字或 @用户名）。
    pub blocked_senders: Vec<String>,
}

impl Default for FilterSettings {
    fn default() -> Self {
        Self {
            exclude_bots: true,
            drop_noise: true,
            min_chars: 2,
            blocked_keywords: Vec::new(),
            blocked_senders: Vec::new(),
        }
    }
}

impl Settings {
    /// 解析 summary_time，失败时回落到 17:00。
    pub fn summary_hm(&self) -> (u32, u32) {
        parse_hm(&self.summary_time).unwrap_or((17, 0))
    }
}

pub fn parse_hm(s: &str) -> Option<(u32, u32)> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

impl Settings {
    pub fn load(paths: &Paths) -> Self {
        read_json(&paths.settings()).unwrap_or_default()
    }
    pub fn save(&self, paths: &Paths) {
        write_json(&paths.settings(), self);
    }
}

/// 检查代理地址格式。返回 None 表示不用代理。
pub fn normalize_proxy(input: Option<String>) -> Result<Option<String>, String> {
    let Some(raw) = input.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let url = if raw.contains("://") { raw } else { format!("socks5://{raw}") };
    let rest = url
        .strip_prefix("socks5://")
        .ok_or("目前只支持 SOCKS5 代理，格式像 socks5://127.0.0.1:7890")?;
    let host_port = rest.rsplit('@').next().unwrap_or(rest);
    let ok = host_port
        .rsplit_once(':')
        .map(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok())
        .unwrap_or(false);
    if !ok {
        return Err("代理地址需要包含主机和端口，例如 127.0.0.1:7890".into());
    }
    Ok(Some(url))
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_json<T: Serialize>(path: &Path, value: &T) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_vec_pretty(value) {
        let _ = std::fs::write(path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_credentials() {
        assert!(ApiCredentials::parse("1234567", "0123456789abcdef0123456789ABCDEF").is_ok());
        assert!(ApiCredentials::parse("abc", "0123456789abcdef0123456789abcdef").is_err());
        assert!(ApiCredentials::parse("123", "short").is_err());
    }

    #[test]
    fn proxy_formats() {
        assert_eq!(normalize_proxy(None).unwrap(), None);
        assert_eq!(normalize_proxy(Some("  ".into())).unwrap(), None);
        assert_eq!(
            normalize_proxy(Some("127.0.0.1:7890".into())).unwrap().as_deref(),
            Some("socks5://127.0.0.1:7890")
        );
        assert!(normalize_proxy(Some("http://127.0.0.1:7890".into())).is_err());
        assert!(normalize_proxy(Some("socks5://127.0.0.1".into())).is_err());
    }
}

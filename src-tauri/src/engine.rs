//! 后台调度：软件常驻期间一直在跑。
//!
//! 每 30 秒检查一次：
//! 1. 每 3 分钟同步一次选中群的新消息（没网就等，连上网自动补上漏掉的消息）；
//! 2. 到了每天的推送时间（默认 17:00）就生成每日摘要并推送；
//!    错过了（关机、断网）就在下次能做的时候补上；
//! 3. 有“立即总结”的请求就马上做。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Local, NaiveTime, TimeZone};
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::Notify;

use crate::config::{Paths, Settings};
use crate::db::Db;
use crate::filter;
use crate::hermes;
use crate::prompt::{self, GroupMaterial};
use crate::telegram::{FetchError, Telegram, LOGGED_OUT_MSG};

const SYNC_EVERY: i64 = 3 * 60;
const DAY: i64 = 24 * 3600;
/// 每日摘要失败后，隔多久再试
const RETRY_AFTER: i64 = 15 * 60;
/// 同一天的每日摘要最多试几次（之后等下一天，或你手动点“立即总结”）
const MAX_DAILY_TRIES: i64 = 4;
/// 没网时，每隔多久试一次重新连接
const OFFLINE_RETRY: i64 = 60;
/// 新选中的群，第一次往回补多久的消息
const FIRST_BACKFILL: i64 = DAY;
/// 断网很久后，最多往回补多久
const MAX_BACKFILL: i64 = 7 * DAY;
/// 本地消息保留多久
const KEEP_MESSAGES: i64 = 30 * DAY;
/// 单个群一次最多拉多少条
const MAX_FETCH: usize = 20_000;

#[derive(Serialize, Clone, Default)]
pub struct EngineStatus {
    /// None：还不知道；Some(false)：连不上 Telegram
    pub online: Option<bool>,
    pub syncing: bool,
    pub last_sync_at: Option<i64>,
    pub sync_error: Option<String>,
    /// 正在做的事（中文），没有就是 None
    pub job: Option<String>,
    /// 等着网络恢复后再做的“立即总结”
    pub manual_pending: bool,
    pub next_daily_at: Option<i64>,
}

#[derive(Clone, Copy)]
pub enum ManualRange {
    /// 从上一份每日摘要结束到现在
    SinceLast,
    /// 最近 N 小时
    Hours(i64),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Daily,
    Manual,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Daily => "daily",
            Kind::Manual => "manual",
        }
    }
}

enum RunError {
    /// 没网，先不记失败，等网络恢复
    Offline,
    /// 已经记录在摘要列表里的失败
    Failed,
}

pub struct Engine {
    app: AppHandle,
    db: Arc<Db>,
    tg: Arc<Telegram>,
    paths: Paths,
    work_dir: PathBuf,
    status: Mutex<EngineStatus>,
    manual: Mutex<Option<ManualRange>>,
    wake: Notify,
    job_lock: tokio::sync::Mutex<()>,
    sync_lock: tokio::sync::Mutex<()>,
    last_prune: Mutex<i64>,
    last_sync_attempt: AtomicI64,
    force_sync: AtomicBool,
}

pub fn now() -> i64 {
    Local::now().timestamp()
}

/// 某天 hh:mm 的本地时间戳。
fn at(day: DateTime<Local>, h: u32, m: u32) -> Option<i64> {
    let naive = day.date_naive().and_time(NaiveTime::from_hms_opt(h, m, 0)?);
    Local.from_local_datetime(&naive).earliest().map(|t| t.timestamp())
}

/// 最近一个已经到点的“每日推送时间”。
pub fn latest_slot(now_ts: i64, (h, m): (u32, u32)) -> i64 {
    let now = Local.timestamp_opt(now_ts, 0).single().unwrap_or_else(Local::now);
    match at(now, h, m) {
        Some(today) if today <= now_ts => today,
        _ => at(now - chrono::Duration::days(1), h, m).unwrap_or(now_ts - DAY),
    }
}

pub fn next_slot(now_ts: i64, hm: (u32, u32)) -> i64 {
    let latest = latest_slot(now_ts, hm);
    let next_day = Local.timestamp_opt(latest, 0).single().unwrap_or_else(Local::now) + chrono::Duration::days(1);
    at(next_day, hm.0, hm.1).unwrap_or(latest + DAY)
}

/// “12月6日 17:00 到 12月7日 17:00”
pub fn period_label(start: i64, end: i64) -> String {
    let f = |ts: i64| {
        Local
            .timestamp_opt(ts, 0)
            .single()
            .map(|t| t.format("%-m月%-d日 %H:%M").to_string())
            .unwrap_or_default()
    };
    format!("{} 到 {}", f(start), f(end))
}

impl Engine {
    pub fn new(app: AppHandle, db: Arc<Db>, tg: Arc<Telegram>, paths: Paths, work_dir: PathBuf) -> Self {
        Self {
            app,
            db,
            tg,
            paths,
            work_dir,
            status: Mutex::new(EngineStatus::default()),
            manual: Mutex::new(None),
            wake: Notify::new(),
            job_lock: tokio::sync::Mutex::new(()),
            sync_lock: tokio::sync::Mutex::new(()),
            last_prune: Mutex::new(0),
            last_sync_attempt: AtomicI64::new(0),
            force_sync: AtomicBool::new(true),
        }
    }

    // ===== 对外接口 =====

    pub fn status(&self) -> EngineStatus {
        self.status.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn update(&self, f: impl FnOnce(&mut EngineStatus)) {
        let snapshot = {
            let mut s = self.status.lock().unwrap_or_else(|p| p.into_inner());
            f(&mut s);
            s.clone()
        };
        let _ = self.app.emit("engine://status", snapshot);
    }

    fn summaries_changed(&self) {
        let _ = self.app.emit("summaries://changed", ());
    }

    /// 叫醒调度循环（例如刚选了新群、改了设置）。
    pub fn poke(&self) {
        self.wake.notify_one();
    }

    /// 尽快同步一次（例如刚勾选了新群、刚改了代理）。
    pub fn request_sync(&self) {
        self.force_sync.store(true, Ordering::SeqCst);
        self.poke();
    }

    pub fn request_manual(&self, range: ManualRange) {
        *self.manual.lock().unwrap_or_else(|p| p.into_inner()) = Some(range);
        self.update(|s| s.manual_pending = true);
        self.poke();
    }

    /// 后台主循环，软件运行期间一直在跑。
    pub async fn run(self: Arc<Self>) {
        // 启动后稍等一下，让界面先出来
        tokio::time::sleep(Duration::from_secs(3)).await;
        loop {
            self.tick().await;
            tokio::select! {
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            }
        }
    }

    async fn tick(&self) {
        let settings = Settings::load(&self.paths);
        let hm = settings.summary_hm();
        let t = now();
        self.update(|s| s.next_daily_at = Some(next_slot(t, hm)));

        if !self.tg.is_logged_in() {
            return;
        }
        let chats = self.db.enabled_chats().unwrap_or_default();
        if chats.is_empty() {
            return;
        }

        // 1. 定期同步（没网时每分钟试一次重连）
        let interval = if self.status().online == Some(false) { OFFLINE_RETRY } else { SYNC_EVERY };
        let due = t - self.last_sync_attempt.load(Ordering::SeqCst) >= interval;
        if due || self.force_sync.swap(false, Ordering::SeqCst) {
            let _ = self.sync_all().await;
        }

        // 2. 每日摘要（只处理“开始使用之后”的推送时间点）
        let since = match settings.schedule_since {
            Some(s) => s,
            None => {
                let mut s = settings.clone();
                s.schedule_since = Some(t);
                s.save(&self.paths);
                t
            }
        };
        let slot = latest_slot(t, hm);
        if slot > since && !self.db.daily_done_for(slot).unwrap_or(true) {
            let (tries, last_fail) = self.db.daily_failures_for(slot).unwrap_or((0, None));
            let recently_failed = last_fail.is_some_and(|f| t - f < RETRY_AFTER);
            if tries < MAX_DAILY_TRIES && !recently_failed {
                let start = self.db.last_daily_end().ok().flatten().unwrap_or(slot - DAY).max(slot - MAX_BACKFILL);
                let _ = self.run_summary(Kind::Daily, start, slot).await;
            }
        }

        // 3. 立即总结
        let manual = *self.manual.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(range) = manual {
            let end = now();
            let start = match range {
                ManualRange::SinceLast => self.db.last_daily_end().ok().flatten().unwrap_or(end - DAY),
                ManualRange::Hours(h) => end - h * 3600,
            }
            .max(end - MAX_BACKFILL);
            match self.run_summary(Kind::Manual, start, end).await {
                Err(RunError::Offline) => {} // 保留请求，连上网后自动开始
                _ => {
                    *self.manual.lock().unwrap_or_else(|p| p.into_inner()) = None;
                    self.update(|s| s.manual_pending = false);
                }
            }
        }

        // 4. 每天清理一次很旧的消息
        let should_prune = {
            let mut last = self.last_prune.lock().unwrap_or_else(|p| p.into_inner());
            let due = t - *last > DAY;
            if due {
                *last = t;
            }
            due
        };
        if should_prune {
            let _ = self.db.prune_messages(t - KEEP_MESSAGES);
        }
    }

    // ===== 同步 =====

    /// 把所有选中群的新消息拉下来。没网时返回 Err，等下一轮再试。
    pub async fn sync_all(&self) -> Result<(), ()> {
        let _guard = self.sync_lock.lock().await;
        let chats = self.db.enabled_chats().unwrap_or_default();
        if chats.is_empty() || !self.tg.is_logged_in() {
            return Ok(());
        }
        self.update(|s| s.syncing = true);
        let t = now();
        self.last_sync_attempt.store(t, Ordering::SeqCst);
        let mut chat_errors = Vec::new();
        for chat in &chats {
            let not_before = if chat.last_msg_id == 0 { t - FIRST_BACKFILL } else { t - MAX_BACKFILL };
            match self.tg.fetch_new_messages(chat.id, chat.last_msg_id, not_before, MAX_FETCH).await {
                Ok((rows, max_id)) => {
                    if let Err(e) = self.db.insert_messages(&rows) {
                        chat_errors.push(format!("{}：{e}", chat.title));
                        continue;
                    }
                    let _ = self.db.mark_synced(chat.id, max_id, t);
                }
                Err(FetchError::Offline(msg)) => {
                    self.update(|s| {
                        s.syncing = false;
                        s.online = Some(false);
                        s.sync_error = Some(msg);
                    });
                    return Err(());
                }
                Err(FetchError::LoggedOut) => {
                    self.tg.forget_login().await;
                    let _ = self.app.emit("auth://changed", ());
                    self.update(|s| {
                        s.syncing = false;
                        s.sync_error = Some(LOGGED_OUT_MSG.into());
                    });
                    return Err(());
                }
                Err(FetchError::Chat(msg)) => chat_errors.push(format!("{}：{msg}", chat.title)),
            }
        }
        self.update(|s| {
            s.syncing = false;
            s.online = Some(true);
            s.last_sync_at = Some(t);
            s.sync_error = (!chat_errors.is_empty()).then(|| chat_errors.join("；"));
        });
        let _ = self.app.emit("chats://changed", ());
        Ok(())
    }

    // ===== 生成摘要 =====

    async fn run_summary(&self, kind: Kind, start: i64, end: i64) -> Result<(), RunError> {
        let _job = self.job_lock.lock().await;
        self.update(|s| s.job = Some("正在同步最新消息…".into()));
        // 总结前先同步，保证拿到的是最新消息；没网就先不做
        if self.sync_all().await.is_err() {
            self.update(|s| s.job = None);
            return Err(RunError::Offline);
        }

        let settings = Settings::load(&self.paths);
        let id = match self.db.create_summary(kind.as_str(), start, end, now()) {
            Ok(id) => id,
            Err(_) => {
                self.update(|s| s.job = None);
                return Err(RunError::Failed);
            }
        };
        self.summaries_changed();

        let result = self.generate(&settings, start, end).await;
        let outcome = match result {
            Ok(g) => {
                let _ = self.db.finish_summary(id, &g.content, g.chat_count, g.total, g.kept, now());
                self.summaries_changed();
                let should_push = match kind {
                    Kind::Daily => settings.push_enabled,
                    Kind::Manual => settings.push_enabled && settings.push_manual,
                };
                if should_push {
                    self.update(|s| s.job = Some("正在推送到 Telegram…".into()));
                    let status = match self.push_summary(&settings, kind, start, end, &g.content).await {
                        Ok(()) => "sent".to_string(),
                        Err(e) => format!("failed:{e}"),
                    };
                    let _ = self.db.set_push_status(id, &status);
                } else {
                    let _ = self.db.set_push_status(id, "off");
                }
                Ok(())
            }
            Err(e) => {
                let _ = self.db.fail_summary(id, &e, now());
                Err(RunError::Failed)
            }
        };
        self.summaries_changed();
        self.update(|s| s.job = None);
        outcome
    }

    async fn generate(&self, settings: &Settings, start: i64, end: i64) -> Result<Generated, String> {
        let hermes_exe = hermes::locate(settings.hermes_path.as_deref())
            .ok_or("没找到 Hermes。请在“设置”里指定 hermes.exe 的位置。")?;
        let period = period_label(start, end);
        let with_date = end - start > DAY + 3600;
        self.update(|s| s.job = Some("正在整理聊天记录…".into()));

        struct Group {
            title: String,
            kept: usize,
            lines: Vec<(i64, String)>,
        }
        let chats = self.db.enabled_chats()?;
        let (mut total, mut kept_total) = (0usize, 0usize);
        let mut groups = Vec::new();
        for chat in &chats {
            let messages = self.db.messages_between(chat.id, start, end)?;
            total += messages.len();
            let filtered = filter::apply(messages, &settings.filter);
            kept_total += filtered.kept.len();
            if filtered.kept.is_empty() {
                continue;
            }
            let db = Arc::clone(&self.db);
            let chat_id = chat.id;
            let lookup = move |id: i32| db.message(chat_id, id).ok().flatten();
            let lines = filter::transcript_lines(&filtered.kept, &lookup, with_date);
            groups.push(Group { title: chat.title.clone(), kept: filtered.kept.len(), lines });
        }

        let header = format!(
            "# 群聊摘要\n\n> {period} · {} 个群 · 原始 {total} 条消息，过滤后 {kept_total} 条\n\n",
            chats.len()
        );
        let done = |body: String| Generated { content: format!("{header}{body}"), chat_count: chats.len(), total, kept: kept_total };

        if groups.is_empty() {
            return Ok(done(if total == 0 {
                "这段时间里，选中的群没有新消息。".into()
            } else {
                "这段时间里的消息都被过滤掉了，没有值得总结的内容。".into()
            }));
        }

        let extra = settings.extra_prompt.as_str();
        let texts: Vec<String> =
            groups.iter().map(|g| g.lines.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n")).collect();
        let total_chars: usize = texts.iter().map(|t| t.chars().count()).sum();

        // 情况一：一次放得下 → 一次调用出完整摘要
        if total_chars <= filter::CHUNK_CHARS {
            self.update(|s| s.job = Some("Hermes 正在阅读并总结…".into()));
            let material: Vec<GroupMaterial<'_>> = groups
                .iter()
                .zip(&texts)
                .map(|(g, t)| GroupMaterial { title: &g.title, kept: g.kept, text: t })
                .collect();
            let body = hermes::run(&hermes_exe, &self.work_dir, &prompt::full(&period, &material, extra)).await?;
            return Ok(done(body));
        }

        // 情况二：消息太多 → 每个群单独总结（太大的群再分段），最后写全场要点
        let mut sections = Vec::new();
        let n = groups.len();
        for (i, g) in groups.iter().enumerate() {
            let chunks = filter::split_chunks(&g.lines, filter::CHUNK_CHARS);
            let section = if chunks.len() == 1 {
                self.update(|s| s.job = Some(format!("Hermes 正在总结：{}（{}/{}）", g.title, i + 1, n)));
                hermes::run(&hermes_exe, &self.work_dir, &prompt::group(&period, &g.title, &chunks[0], extra)).await?
            } else {
                let mut stages = Vec::new();
                for (j, chunk) in chunks.iter().enumerate() {
                    self.update(|s| {
                        s.job = Some(format!("Hermes 正在总结：{}（{}/{}，第 {}/{} 段）", g.title, i + 1, n, j + 1, chunks.len()))
                    });
                    let q = prompt::stage(&period, &g.title, j + 1, chunks.len(), chunk, extra);
                    stages.push(hermes::run(&hermes_exe, &self.work_dir, &q).await?);
                }
                self.update(|s| s.job = Some(format!("Hermes 正在合并：{}（{}/{}）", g.title, i + 1, n)));
                hermes::run(&hermes_exe, &self.work_dir, &prompt::merge(&period, &g.title, &stages, extra)).await?
            };
            sections.push(section);
        }
        let sections = sections.join("\n\n");
        self.update(|s| s.job = Some("Hermes 正在写今日要点…".into()));
        let overview = hermes::run(&hermes_exe, &self.work_dir, &prompt::overview(&period, &sections, extra)).await?;
        Ok(done(format!("{overview}\n\n## 分群摘要\n\n{sections}")))
    }

    async fn push_summary(&self, settings: &Settings, kind: Kind, start: i64, end: i64, content: &str) -> Result<(), String> {
        let exe = hermes::locate(settings.hermes_path.as_deref()).ok_or("没找到 Hermes")?;
        let title = match kind {
            Kind::Daily => "每日群聊摘要",
            Kind::Manual => "群聊摘要（手动）",
        };
        let text = format!("【{title}】{}\n\n{}", period_label(start, end), to_plain(content));
        hermes::push(&exe, &self.work_dir, settings.push_target.as_deref(), &text).await
    }

    /// 重新推送某一份摘要（推送失败后在界面上点“重试”）。
    pub async fn repush(&self, id: i64) -> Result<(), String> {
        let row = self.db.get_summary(id)?.ok_or("找不到这份摘要")?;
        let content = row.content.ok_or("这份摘要没有内容")?;
        let settings = Settings::load(&self.paths);
        let kind = if row.kind == "daily" { Kind::Daily } else { Kind::Manual };
        let result = self.push_summary(&settings, kind, row.period_start, row.period_end, &content).await;
        let status = match &result {
            Ok(()) => "sent".to_string(),
            Err(e) => format!("failed:{e}"),
        };
        let _ = self.db.set_push_status(id, &status);
        self.summaries_changed();
        result
    }

    pub async fn test_push(&self) -> Result<(), String> {
        let settings = Settings::load(&self.paths);
        let exe = hermes::locate(settings.hermes_path.as_deref()).ok_or("没找到 Hermes")?;
        hermes::push(&exe, &self.work_dir, settings.push_target.as_deref(), "【群聊摘要】这是一条测试推送。能看到它，说明推送设置正常。").await
    }
}

struct Generated {
    content: String,
    chat_count: usize,
    total: usize,
    kept: usize,
}

/// Telegram 消息里 Markdown 符号会原样显示，推送前转成好读的纯文本。
pub fn to_plain(md: &str) -> String {
    md.lines()
        .map(|line| {
            let t = line.trim_start();
            let heading = t.chars().take_while(|c| *c == '#').count();
            let line = if heading > 0 {
                let title = t[heading..].trim();
                if title.is_empty() { String::new() } else { format!("【{title}】") }
            } else if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                let indent = line.len() - t.len();
                format!("{}• {rest}", " ".repeat(indent))
            } else if let Some(rest) = t.strip_prefix("> ") {
                rest.to_string()
            } else {
                line.to_string()
            };
            line.replace("**", "").replace("__", "")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots() {
        let base = Local.with_ymd_and_hms(2026, 12, 7, 16, 59, 0).unwrap().timestamp();
        let slot = latest_slot(base, (17, 0));
        assert_eq!(slot, Local.with_ymd_and_hms(2026, 12, 6, 17, 0, 0).unwrap().timestamp());
        assert_eq!(next_slot(base, (17, 0)), Local.with_ymd_and_hms(2026, 12, 7, 17, 0, 0).unwrap().timestamp());

        let after = Local.with_ymd_and_hms(2026, 12, 7, 17, 0, 30).unwrap().timestamp();
        assert_eq!(latest_slot(after, (17, 0)), Local.with_ymd_and_hms(2026, 12, 7, 17, 0, 0).unwrap().timestamp());
    }

    #[test]
    fn label() {
        let a = Local.with_ymd_and_hms(2026, 12, 6, 17, 0, 0).unwrap().timestamp();
        let b = Local.with_ymd_and_hms(2026, 12, 7, 17, 0, 0).unwrap().timestamp();
        assert_eq!(period_label(a, b), "12月6日 17:00 到 12月7日 17:00");
    }

    #[test]
    fn markdown_to_plain() {
        let md = "## 今日要点\n- **价格**降到 199\n  - 子项\n> 引用";
        assert_eq!(to_plain(md), "【今日要点】\n• 价格降到 199\n  • 子项\n引用");
    }
}

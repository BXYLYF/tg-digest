//! 本地数据库（SQLite，一个文件：data.db）。
//!
//! 三张表：
//! - chats：你加入的群 / 频道，以及“要不要总结它”
//! - messages：从选中的群同步下来的消息
//! - summaries：生成过的摘要

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

pub struct Db(Mutex<Connection>);

#[derive(Serialize, Clone)]
pub struct ChatRow {
    pub id: i64,
    pub title: String,
    pub kind: String,
    pub username: Option<String>,
    pub enabled: bool,
    pub last_sync_at: Option<i64>,
    /// 最近 24 小时存下来的消息数
    pub recent_count: i64,
}

#[derive(Clone)]
pub struct EnabledChat {
    pub id: i64,
    pub title: String,
    pub last_msg_id: i32,
}

#[derive(Clone, Debug)]
pub struct MsgRow {
    pub chat_id: i64,
    pub msg_id: i32,
    pub date: i64,
    pub sender_id: Option<i64>,
    pub sender_name: String,
    pub sender_username: Option<String>,
    pub sender_is_bot: bool,
    pub text: String,
    pub media: Option<String>,
    pub reply_to: Option<i32>,
}

#[derive(Serialize, Clone)]
pub struct SummaryRow {
    pub id: i64,
    pub kind: String,
    pub period_start: i64,
    pub period_end: i64,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    pub status: String,
    pub error: Option<String>,
    pub chat_count: i64,
    pub message_count: i64,
    pub kept_count: i64,
    pub push_status: Option<String>,
    /// 列表里只给一小段预览；详情才给全文
    pub content: Option<String>,
}

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS chats (
    id            INTEGER PRIMARY KEY,
    title         TEXT NOT NULL,
    kind          TEXT NOT NULL,
    username      TEXT,
    enabled       INTEGER NOT NULL DEFAULT 0,
    last_msg_id   INTEGER NOT NULL DEFAULT 0,
    last_sync_at  INTEGER
);
CREATE TABLE IF NOT EXISTS messages (
    chat_id         INTEGER NOT NULL,
    msg_id          INTEGER NOT NULL,
    date            INTEGER NOT NULL,
    sender_id       INTEGER,
    sender_name     TEXT NOT NULL DEFAULT '',
    sender_username TEXT,
    sender_is_bot   INTEGER NOT NULL DEFAULT 0,
    text            TEXT NOT NULL DEFAULT '',
    media           TEXT,
    reply_to        INTEGER,
    PRIMARY KEY (chat_id, msg_id)
);
CREATE INDEX IF NOT EXISTS idx_messages_date ON messages (chat_id, date);
CREATE TABLE IF NOT EXISTS summaries (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    kind          TEXT NOT NULL,
    period_start  INTEGER NOT NULL,
    period_end    INTEGER NOT NULL,
    created_at    INTEGER NOT NULL,
    finished_at   INTEGER,
    status        TEXT NOT NULL,
    content       TEXT,
    error         TEXT,
    chat_count    INTEGER NOT NULL DEFAULT 0,
    message_count INTEGER NOT NULL DEFAULT 0,
    kept_count    INTEGER NOT NULL DEFAULT 0,
    push_status   TEXT
);
";

type R<T> = Result<T, String>;

fn e(err: rusqlite::Error) -> String {
    format!("数据库出错：{err}")
}

impl Db {
    pub fn open(path: &Path) -> R<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|x| x.to_string())?;
        }
        let conn = Connection::open(path).map_err(e)?;
        conn.execute_batch(SCHEMA).map_err(e)?;
        // 上次关闭软件时还在运行的摘要任务，标记为中断。
        conn.execute(
            "UPDATE summaries SET status = 'failed', error = '软件被关闭，任务中断' WHERE status = 'running'",
            [],
        )
        .map_err(e)?;
        Ok(Self(Mutex::new(conn)))
    }

    fn c(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    // ===== 群 =====

    pub fn upsert_chats(&self, chats: &[(i64, String, String, Option<String>)]) -> R<()> {
        let mut c = self.c();
        let tx = c.transaction().map_err(e)?;
        for (id, title, kind, username) in chats {
            tx.execute(
                "INSERT INTO chats (id, title, kind, username) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET title = ?2, kind = ?3, username = ?4",
                params![id, title, kind, username],
            )
            .map_err(e)?;
        }
        tx.commit().map_err(e)
    }

    pub fn list_chats(&self, since: i64) -> R<Vec<ChatRow>> {
        let c = self.c();
        let mut st = c
            .prepare(
                "SELECT c.id, c.title, c.kind, c.username, c.enabled, c.last_sync_at,
                        (SELECT COUNT(*) FROM messages m WHERE m.chat_id = c.id AND m.date >= ?1)
                 FROM chats c ORDER BY c.enabled DESC, c.title COLLATE NOCASE",
            )
            .map_err(e)?;
        let rows = st
            .query_map([since], |r| {
                Ok(ChatRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    kind: r.get(2)?,
                    username: r.get(3)?,
                    enabled: r.get::<_, i64>(4)? != 0,
                    last_sync_at: r.get(5)?,
                    recent_count: r.get(6)?,
                })
            })
            .map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }

    pub fn set_chat_enabled(&self, id: i64, enabled: bool) -> R<()> {
        self.c()
            .execute("UPDATE chats SET enabled = ?2 WHERE id = ?1", params![id, enabled as i64])
            .map_err(e)?;
        Ok(())
    }

    pub fn enabled_chats(&self) -> R<Vec<EnabledChat>> {
        let c = self.c();
        let mut st = c
            .prepare("SELECT id, title, last_msg_id FROM chats WHERE enabled = 1 ORDER BY title")
            .map_err(e)?;
        let rows = st
            .query_map([], |r| Ok(EnabledChat { id: r.get(0)?, title: r.get(1)?, last_msg_id: r.get(2)? }))
            .map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }

    pub fn mark_synced(&self, chat_id: i64, last_msg_id: i32, now: i64) -> R<()> {
        self.c()
            .execute(
                "UPDATE chats SET last_msg_id = MAX(last_msg_id, ?2), last_sync_at = ?3 WHERE id = ?1",
                params![chat_id, last_msg_id, now],
            )
            .map_err(e)?;
        Ok(())
    }

    // ===== 消息 =====

    pub fn insert_messages(&self, msgs: &[MsgRow]) -> R<()> {
        let mut c = self.c();
        let tx = c.transaction().map_err(e)?;
        {
            let mut st = tx
                .prepare(
                    "INSERT OR REPLACE INTO messages
                     (chat_id, msg_id, date, sender_id, sender_name, sender_username, sender_is_bot, text, media, reply_to)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                )
                .map_err(e)?;
            for m in msgs {
                st.execute(params![
                    m.chat_id,
                    m.msg_id,
                    m.date,
                    m.sender_id,
                    m.sender_name,
                    m.sender_username,
                    m.sender_is_bot as i64,
                    m.text,
                    m.media,
                    m.reply_to
                ])
                .map_err(e)?;
            }
        }
        tx.commit().map_err(e)
    }

    fn map_msg(r: &rusqlite::Row<'_>) -> rusqlite::Result<MsgRow> {
        Ok(MsgRow {
            chat_id: r.get(0)?,
            msg_id: r.get(1)?,
            date: r.get(2)?,
            sender_id: r.get(3)?,
            sender_name: r.get(4)?,
            sender_username: r.get(5)?,
            sender_is_bot: r.get::<_, i64>(6)? != 0,
            text: r.get(7)?,
            media: r.get(8)?,
            reply_to: r.get(9)?,
        })
    }

    const MSG_COLS: &'static str =
        "chat_id, msg_id, date, sender_id, sender_name, sender_username, sender_is_bot, text, media, reply_to";

    /// [start, end) 时间段内的消息，按时间排序。
    pub fn messages_between(&self, chat_id: i64, start: i64, end: i64) -> R<Vec<MsgRow>> {
        let c = self.c();
        let sql = format!(
            "SELECT {} FROM messages WHERE chat_id = ?1 AND date >= ?2 AND date < ?3 ORDER BY date, msg_id",
            Self::MSG_COLS
        );
        let mut st = c.prepare(&sql).map_err(e)?;
        let rows = st.query_map(params![chat_id, start, end], Self::map_msg).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }

    pub fn message(&self, chat_id: i64, msg_id: i32) -> R<Option<MsgRow>> {
        let c = self.c();
        let sql = format!("SELECT {} FROM messages WHERE chat_id = ?1 AND msg_id = ?2", Self::MSG_COLS);
        c.query_row(&sql, params![chat_id, msg_id], Self::map_msg).optional().map_err(e)
    }

    /// 删除很久以前的消息，避免数据库越来越大。
    pub fn prune_messages(&self, before: i64) -> R<usize> {
        self.c().execute("DELETE FROM messages WHERE date < ?1", [before]).map_err(e)
    }

    // ===== 摘要 =====

    pub fn create_summary(&self, kind: &str, start: i64, end: i64, now: i64) -> R<i64> {
        let c = self.c();
        c.execute(
            "INSERT INTO summaries (kind, period_start, period_end, created_at, status) VALUES (?1, ?2, ?3, ?4, 'running')",
            params![kind, start, end, now],
        )
        .map_err(e)?;
        Ok(c.last_insert_rowid())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish_summary(
        &self,
        id: i64,
        content: &str,
        chat_count: usize,
        message_count: usize,
        kept_count: usize,
        now: i64,
    ) -> R<()> {
        self.c()
            .execute(
                "UPDATE summaries SET status = 'done', content = ?2, chat_count = ?3, message_count = ?4,
                 kept_count = ?5, finished_at = ?6, error = NULL WHERE id = ?1",
                params![id, content, chat_count as i64, message_count as i64, kept_count as i64, now],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn fail_summary(&self, id: i64, error: &str, now: i64) -> R<()> {
        self.c()
            .execute(
                "UPDATE summaries SET status = 'failed', error = ?2, finished_at = ?3 WHERE id = ?1",
                params![id, error, now],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn set_push_status(&self, id: i64, status: &str) -> R<()> {
        self.c()
            .execute("UPDATE summaries SET push_status = ?2 WHERE id = ?1", params![id, status])
            .map_err(e)?;
        Ok(())
    }

    fn map_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<SummaryRow> {
        Ok(SummaryRow {
            id: r.get(0)?,
            kind: r.get(1)?,
            period_start: r.get(2)?,
            period_end: r.get(3)?,
            created_at: r.get(4)?,
            finished_at: r.get(5)?,
            status: r.get(6)?,
            error: r.get(7)?,
            chat_count: r.get(8)?,
            message_count: r.get(9)?,
            kept_count: r.get(10)?,
            push_status: r.get(11)?,
            content: r.get(12)?,
        })
    }

    pub fn list_summaries(&self, limit: i64) -> R<Vec<SummaryRow>> {
        let c = self.c();
        let mut st = c
            .prepare(
                "SELECT id, kind, period_start, period_end, created_at, finished_at, status, error,
                        chat_count, message_count, kept_count, push_status, substr(content, 1, 240)
                 FROM summaries ORDER BY id DESC LIMIT ?1",
            )
            .map_err(e)?;
        let rows = st.query_map([limit], Self::map_summary).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }

    pub fn get_summary(&self, id: i64) -> R<Option<SummaryRow>> {
        self.c()
            .query_row(
                "SELECT id, kind, period_start, period_end, created_at, finished_at, status, error,
                        chat_count, message_count, kept_count, push_status, content
                 FROM summaries WHERE id = ?1",
                [id],
                Self::map_summary,
            )
            .optional()
            .map_err(e)
    }

    pub fn delete_summary(&self, id: i64) -> R<()> {
        self.c()
            .execute("DELETE FROM summaries WHERE id = ?1 AND status != 'running'", [id])
            .map_err(e)?;
        Ok(())
    }

    /// 上一份成功的每日摘要的结束时间（下一份从这里接着往下总结）。
    pub fn last_daily_end(&self) -> R<Option<i64>> {
        self.c()
            .query_row(
                "SELECT MAX(period_end) FROM summaries WHERE kind = 'daily' AND status = 'done'",
                [],
                |r| r.get(0),
            )
            .map_err(e)
    }

    /// 某个时间点的每日摘要是否已经成功生成过。
    pub fn daily_done_for(&self, period_end: i64) -> R<bool> {
        let n: i64 = self
            .c()
            .query_row(
                "SELECT COUNT(*) FROM summaries WHERE kind = 'daily' AND status = 'done' AND period_end = ?1",
                [period_end],
                |r| r.get(0),
            )
            .map_err(e)?;
        Ok(n > 0)
    }

    /// 某个时间点的每日摘要失败过几次、最近一次是什么时候（用来控制重试）。
    pub fn daily_failures_for(&self, period_end: i64) -> R<(i64, Option<i64>)> {
        self.c()
            .query_row(
                "SELECT COUNT(*), MAX(finished_at) FROM summaries WHERE kind = 'daily' AND status = 'failed' AND period_end = ?1",
                [period_end],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(chat: i64, id: i32, date: i64, text: &str) -> MsgRow {
        MsgRow {
            chat_id: chat,
            msg_id: id,
            date,
            sender_id: Some(1),
            sender_name: "张三".into(),
            sender_username: None,
            sender_is_bot: false,
            text: text.into(),
            media: None,
            reply_to: None,
        }
    }

    #[test]
    fn chats_messages_summaries() {
        let dir = std::env::temp_dir().join(format!("tgdigest-test-{}", std::process::id()));
        let db = Db::open(&dir.join("t.db")).unwrap();
        db.upsert_chats(&[(-100, "测试群".into(), "超级群".into(), None)]).unwrap();
        db.set_chat_enabled(-100, true).unwrap();
        assert_eq!(db.enabled_chats().unwrap().len(), 1);

        db.insert_messages(&[msg(-100, 1, 1000, "a"), msg(-100, 2, 2000, "b"), msg(-100, 3, 3000, "c")]).unwrap();
        db.mark_synced(-100, 3, 3000).unwrap();
        assert_eq!(db.enabled_chats().unwrap()[0].last_msg_id, 3);
        assert_eq!(db.messages_between(-100, 1500, 3000).unwrap().len(), 1);
        assert_eq!(db.message(-100, 1).unwrap().unwrap().text, "a");

        let id = db.create_summary("daily", 0, 5000, 5000).unwrap();
        assert!(!db.daily_done_for(5000).unwrap());
        db.finish_summary(id, "摘要", 1, 3, 2, 5001).unwrap();
        assert!(db.daily_done_for(5000).unwrap());
        assert_eq!(db.last_daily_end().unwrap(), Some(5000));
        assert_eq!(db.list_summaries(10).unwrap().len(), 1);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}

//! 第一层过滤（规则）+ 把消息整理成 AI 好读的聊天记录。
//!
//! 规则过滤便宜又快，先把明显的垃圾删掉，再交给 Hermes 做“语义上的过滤”。

use std::collections::HashMap;

use chrono::{Local, TimeZone};

use crate::config::FilterSettings;
use crate::db::MsgRow;

/// 单条消息最多保留多少字（超长的消息截断）。
const MAX_MESSAGE_CHARS: usize = 1200;
/// 每段聊天记录最多多少字，超过就分段交给 Hermes。
pub const CHUNK_CHARS: usize = 60_000;

/// 一律当作“没有信息量”的短语（去掉空格和标点、转小写后完全相同才算）。
const NOISE_PHRASES: &[&str] = &[
    "ok", "okk", "okay", "好", "好的", "好滴", "收到", "收", "嗯", "嗯嗯", "哦", "哦哦", "噢", "喔", "对", "对的", "是",
    "是的", "牛", "牛逼", "nb", "强", "厉害", "卧槽", "我草", "草", "艹", "笑死", "谢谢", "感谢", "多谢", "thx", "thanks",
    "ty", "lol", "lmao", "早", "早安", "早上好", "晚安", "午安", "在吗", "在", "顶", "dd", "mark", "插眼", "同问", "同",
    "+1", "1", "?", "？", "啊", "哇", "yes", "no", "yep", "nope", "gg", "666", "999",
];

/// 如果整句只由这些字重复组成，也算没信息量（哈哈哈哈、hhhh、6666、？？？）。
const REPEAT_CHARS: &[char] = &['哈', '呵', '嘿', '嘻', 'h', '6', '?', '？', '!', '！', '.', '。', '草', '1', '啊', '嗯', '哦'];

pub struct Filtered {
    pub kept: Vec<MsgRow>,
}

/// 只保留字母、数字、汉字等“有效字符”，转小写。
fn meaningful(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

pub fn is_noise(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    let lower: String = t.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect();
    let core = meaningful(t);
    // 纯表情 / 纯标点
    if core.is_empty() {
        return true;
    }
    if NOISE_PHRASES.contains(&lower.as_str()) || NOISE_PHRASES.contains(&core.as_str()) {
        return true;
    }
    lower.chars().all(|c| REPEAT_CHARS.contains(&c)) || core.chars().all(|c| REPEAT_CHARS.contains(&c))
}

pub fn apply(messages: Vec<MsgRow>, f: &FilterSettings) -> Filtered {
    let total = messages.len();
    let keywords: Vec<String> =
        f.blocked_keywords.iter().map(|k| k.trim().to_lowercase()).filter(|k| !k.is_empty()).collect();
    let senders: Vec<String> = f
        .blocked_senders
        .iter()
        .map(|s| s.trim().trim_start_matches('@').to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    // 同一个人在同一个群里刚说过一模一样的话 → 刷屏，去掉
    let mut recent: HashMap<(i64, Option<i64>), Vec<String>> = HashMap::new();
    let mut kept = Vec::with_capacity(total);

    for m in messages {
        let text = m.text.trim();
        if text.is_empty() {
            continue; // 没有文字的图片 / 贴纸 / 文件
        }
        if f.exclude_bots && m.sender_is_bot {
            continue;
        }
        let name = m.sender_name.to_lowercase();
        let uname = m.sender_username.as_deref().unwrap_or("").to_lowercase();
        if senders.iter().any(|s| *s == name || (!uname.is_empty() && *s == uname)) {
            continue;
        }
        let lower = text.to_lowercase();
        if keywords.iter().any(|k| lower.contains(k)) {
            continue;
        }
        if f.drop_noise && is_noise(text) {
            continue;
        }
        if meaningful(text).chars().count() < f.min_chars {
            continue;
        }
        let history = recent.entry((m.chat_id, m.sender_id)).or_default();
        let key = meaningful(text);
        if history.contains(&key) {
            continue;
        }
        history.push(key);
        if history.len() > 5 {
            history.remove(0);
        }
        kept.push(m);
    }

    Filtered { kept }
}

fn clip(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        format!("{}…", flat.chars().take(max).collect::<String>())
    }
}

fn time_label(ts: i64, with_date: bool) -> String {
    match Local.timestamp_opt(ts, 0).single() {
        Some(t) if with_date => t.format("%m-%d %H:%M").to_string(),
        Some(t) => t.format("%H:%M").to_string(),
        None => "??:??".into(),
    }
}

/// 把一个群的消息整理成一行一条的聊天记录。回复会带上“回复谁、原话开头”，
/// 不然 AI 看到“三点吧”不知道在说什么。
/// `lookup` 用来找被回复的原消息（可能不在这段时间内）。
pub fn transcript_lines(
    messages: &[MsgRow],
    lookup: &dyn Fn(i32) -> Option<MsgRow>,
    with_date: bool,
) -> Vec<(i64, String)> {
    let by_id: HashMap<i32, &MsgRow> = messages.iter().map(|m| (m.msg_id, m)).collect();
    messages
        .iter()
        .map(|m| {
            let mut line = format!("[{}] {}", time_label(m.date, with_date), fallback_name(&m.sender_name));
            if let Some(reply_id) = m.reply_to {
                let original = by_id.get(&reply_id).map(|r| (*r).clone()).or_else(|| lookup(reply_id));
                if let Some(o) = original.filter(|o| !o.text.trim().is_empty()) {
                    line.push_str(&format!("（回复 {}「{}」）", fallback_name(&o.sender_name), clip(&o.text, 40)));
                }
            }
            if let Some(media) = &m.media {
                line.push_str(&format!(" [{media}]"));
            }
            line.push_str(": ");
            line.push_str(&clip(&m.text, MAX_MESSAGE_CHARS));
            (m.date, line)
        })
        .collect()
}

fn fallback_name(name: &str) -> &str {
    if name.trim().is_empty() { "某人" } else { name }
}

/// 把聊天记录分成不超过 `max_chars` 的几段。
/// 尽量在“聊天中断 90 分钟以上”的地方切，避免把一段讨论切成两半。
pub fn split_chunks(lines: &[(i64, String)], max_chars: usize) -> Vec<String> {
    const GAP: i64 = 90 * 60;
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut prev_date: Option<i64> = None;
    for (date, line) in lines {
        let len = line.chars().count() + 1;
        let gap_split = prev_date.is_some_and(|p| date - p >= GAP)
            && current.chars().count() >= max_chars * 35 / 100;
        if !current.is_empty() && (gap_split || current.chars().count() + len > max_chars) {
            chunks.push(std::mem::take(&mut current));
        }
        current.push_str(line);
        current.push('\n');
        prev_date = Some(*date);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: i32, text: &str) -> MsgRow {
        MsgRow {
            chat_id: 1,
            msg_id: id,
            date: 1_700_000_000 + id as i64 * 60,
            sender_id: Some(7),
            sender_name: "张三".into(),
            sender_username: Some("zhang".into()),
            sender_is_bot: false,
            text: text.into(),
            media: None,
            reply_to: None,
        }
    }

    #[test]
    fn noise_detection() {
        for t in ["哈哈哈哈", "hhhh", "666", "+1", "收到", "好的！", "？？？", "👍👍", "。。。", "OK"] {
            assert!(is_noise(t), "应当算噪音：{t}");
        }
        for t in ["明天三点开会", "价格降到 199 了", "这个版本有 bug", "不行"] {
            assert!(!is_noise(t), "不应算噪音：{t}");
        }
    }

    #[test]
    fn filtering_rules() {
        let mut bot = m(3, "机器人播报");
        bot.sender_is_bot = true;
        let msgs = vec![
            m(1, "明天三点开会"),
            m(2, "哈哈哈"),
            bot,
            m(4, "加群领取免费福利"),
            m(5, "明天三点开会"), // 重复刷屏
            m(6, ""),             // 纯图片
            m(7, "价格降到 199 了"),
        ];
        let f = FilterSettings { blocked_keywords: vec!["免费福利".into()], ..Default::default() };
        let out = apply(msgs, &f);
        let texts: Vec<_> = out.kept.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, vec!["明天三点开会", "价格降到 199 了"]);
    }

    #[test]
    fn blocked_sender() {
        let f = FilterSettings { blocked_senders: vec!["@Zhang".into()], ..Default::default() };
        assert!(apply(vec![m(1, "有用的消息")], &f).kept.is_empty());
    }

    #[test]
    fn reply_context_in_transcript() {
        let a = m(1, "明天几点开会？");
        let mut b = m(2, "三点吧");
        b.reply_to = Some(1);
        b.sender_name = "李四".into();
        let lines = transcript_lines(&[a, b], &|_| None, false);
        assert!(lines[1].1.contains("回复 张三「明天几点开会？」"));
        assert!(lines[1].1.ends_with("三点吧"));
    }

    #[test]
    fn chunking() {
        let lines: Vec<(i64, String)> = (0..100).map(|i| (i * 60, "x".repeat(99))).collect();
        let chunks = split_chunks(&lines, 2_000);
        assert!(chunks.len() >= 5);
        assert!(chunks.iter().all(|c| c.chars().count() <= 2_000));
        assert_eq!(chunks.concat().lines().count(), 100);
    }
}

//! 调用你电脑上的 Hermes Agent：
//! - 写摘要：把“要求 + 聊天记录”写进一个文件，让 Hermes 读这个文件后只输出摘要；
//!   只给它开放“联网搜索”这一组工具，它不能读写电脑上的其他文件。
//! - 推送：用 `hermes send` 通过 Hermes 已配置好的 Telegram 机器人发给你。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

/// 摘要正文前后的标记，用来从 Hermes 的输出里准确取出摘要。
pub const BEGIN: &str = "<<<摘要开始>>>";
pub const END: &str = "<<<摘要结束>>>";

/// 单次调用最长等待时间。
const RUN_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// Telegram 单条消息上限 4096 字，留点余量。
const PUSH_PART_CHARS: usize = 3500;

/// 找 hermes.exe：先用设置里指定的，再找默认安装位置，最后找 PATH。
pub fn locate(custom: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = custom.map(str::trim).filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(local).join("hermes").join("bin").join("hermes.exe");
        if p.is_file() {
            return Some(p);
        }
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).map(|d| d.join("hermes.exe")).find(|p| p.is_file())
    })
}

fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // 不要弹出黑色命令行窗口
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// `hermes --version`，用于设置页检查 Hermes 是否可用。
pub async fn version(exe: &Path) -> Result<String, String> {
    let out = tokio::time::timeout(Duration::from_secs(30), command(exe).arg("--version").output())
        .await
        .map_err(|_| "Hermes 30 秒内没有响应".to_string())?
        .map_err(|e| format!("无法运行 Hermes：{e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().next().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).ok_or_else(|| {
        format!("Hermes 没有返回版本信息：{}", tail(&String::from_utf8_lossy(&out.stderr), 3))
    })
}

/// 让 Hermes 根据 `query`（要求 + 聊天记录）写摘要，返回摘要正文。
pub async fn run(exe: &Path, work_dir: &Path, query: &str) -> Result<String, String> {
    std::fs::create_dir_all(work_dir).map_err(|e| format!("创建工作目录失败：{e}"))?;
    let file = work_dir.join(format!("query-{}.md", std::process::id() as u64 * 1000 + rand_suffix()));
    std::fs::write(&file, query).map_err(|e| format!("写入临时文件失败：{e}"))?;

    let result = tokio::time::timeout(
        RUN_TIMEOUT,
        command(exe)
            .current_dir(work_dir)
            .arg("chat")
            .arg("--query-file")
            .arg(&file)
            .args(["-Q", "-t", "web", "--ignore-rules", "--max-turns", "20", "--run-budget", "900"])
            .output(),
    )
    .await;
    // 临时文件里有聊天内容，用完就删
    let _ = std::fs::remove_file(&file);

    let out = result
        .map_err(|_| "Hermes 运行超过 20 分钟，已停止".to_string())?
        .map_err(|e| format!("无法运行 Hermes：{e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        let detail = tail(&String::from_utf8_lossy(&out.stderr), 4);
        let detail = if detail.is_empty() { tail(&stdout, 4) } else { detail };
        return Err(format!("Hermes 运行失败（退出码 {:?}）：{detail}", out.status.code()));
    }
    extract(&stdout).ok_or_else(|| {
        format!("Hermes 没有按要求输出摘要。它的输出结尾是：{}", tail(&stdout, 4))
    })
}

/// 从输出里取出两个标记之间的内容；没有标记时退而求其次用整段输出。
pub fn extract(stdout: &str) -> Option<String> {
    if let Some(start) = stdout.rfind(BEGIN) {
        let after = &stdout[start + BEGIN.len()..];
        let body = after.find(END).map(|end| &after[..end]).unwrap_or(after);
        let body = body.trim();
        return (!body.is_empty()).then(|| body.to_string());
    }
    // 没有标记：去掉看起来像会话信息的行
    let body: Vec<&str> = stdout
        .lines()
        .filter(|l| {
            let t = l.trim_start().to_lowercase();
            !(t.starts_with("session") || t.starts_with("session_id") || t.starts_with("resume"))
        })
        .collect();
    let body = body.join("\n").trim().to_string();
    (body.chars().count() > 20).then_some(body)
}

fn rand_suffix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 % 1000)
        .unwrap_or(0)
}

/// 把长文按段落切成几条，每条不超过 Telegram 的长度限制。
pub fn split_for_push(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    for para in text.split("\n\n") {
        let para_len = para.chars().count();
        if !current.is_empty() && current.chars().count() + para_len + 2 > PUSH_PART_CHARS {
            parts.push(std::mem::take(&mut current));
        }
        if para_len > PUSH_PART_CHARS {
            // 一段本身就太长：按行再切
            for line in para.lines() {
                if current.chars().count() + line.chars().count() + 1 > PUSH_PART_CHARS && !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
                let line: String = line.chars().take(PUSH_PART_CHARS).collect();
                current.push_str(&line);
                current.push('\n');
            }
            continue;
        }
        if !current.is_empty() {
            current.push_str("\n\n");
        }
        current.push_str(para);
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

/// 通过 Hermes 已配置的 Telegram 机器人推送。
pub async fn push(exe: &Path, work_dir: &Path, target: Option<&str>, text: &str) -> Result<(), String> {
    std::fs::create_dir_all(work_dir).map_err(|e| format!("创建工作目录失败：{e}"))?;
    let target = target.map(str::trim).filter(|t| !t.is_empty()).unwrap_or("telegram");
    let parts = split_for_push(text);
    let total = parts.len();
    for (i, part) in parts.into_iter().enumerate() {
        let body = if total > 1 { format!("({}/{})\n{}", i + 1, total, part) } else { part };
        let file = work_dir.join(format!("push-{}-{i}.txt", rand_suffix()));
        std::fs::write(&file, body).map_err(|e| format!("写入临时文件失败：{e}"))?;
        let out = tokio::time::timeout(
            Duration::from_secs(60),
            command(exe).arg("send").arg("--to").arg(target).arg("--file").arg(&file).arg("-q").output(),
        )
        .await;
        let _ = std::fs::remove_file(&file);
        let out = out
            .map_err(|_| "推送超时（60 秒）".to_string())?
            .map_err(|e| format!("无法运行 Hermes：{e}"))?;
        if !out.status.success() {
            let detail = tail(&String::from_utf8_lossy(&out.stderr), 3);
            let detail = if detail.is_empty() { tail(&String::from_utf8_lossy(&out.stdout), 3) } else { detail };
            return Err(format!("推送失败：{detail}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_between_markers() {
        let out = format!("一些前言\n{BEGIN}\n## 今日要点\n- A\n{END}\nsession_id: 123");
        assert_eq!(extract(&out).unwrap(), "## 今日要点\n- A");
    }

    #[test]
    fn extract_without_markers() {
        let out = "## 今日要点\n- 这是一条足够长的摘要内容，超过二十个字符\nsession_id: abc";
        assert_eq!(extract(out).unwrap(), "## 今日要点\n- 这是一条足够长的摘要内容，超过二十个字符");
    }

    #[test]
    fn split_long_text() {
        let para = "段落".repeat(500); // 1000 字
        let text = vec![para.clone(); 8].join("\n\n"); // 约 8000 字
        let parts = split_for_push(&text);
        assert!(parts.len() >= 3);
        assert!(parts.iter().all(|p| p.chars().count() <= PUSH_PART_CHARS));
    }

    #[test]
    fn finds_installed_hermes() {
        // 你的电脑上装了 Hermes，应当能自动找到
        if std::env::var_os("LOCALAPPDATA").is_some() {
            println!("找到：{:?}", locate(None));
        }
    }
}

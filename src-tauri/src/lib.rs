mod config;
mod db;
mod engine;
mod filter;
mod hermes;
mod prompt;
mod secure;
mod session_store;
mod telegram;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, State};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};

use config::{parse_hm, AccountInfo, FilterSettings, Paths, Settings};
use db::{ChatRow, Db, SummaryRow};
use engine::{Engine, EngineStatus, ManualRange};
use telegram::{AuthStatus, LoginStep, Telegram};

type Tg<'a> = State<'a, Arc<Telegram>>;
type Store<'a> = State<'a, Arc<Db>>;
type Eng<'a> = State<'a, Arc<Engine>>;

// ===== 登录相关 =====

#[tauri::command]
async fn auth_status(tg: Tg<'_>) -> Result<AuthStatus, String> {
    Ok(tg.status().await)
}

#[tauri::command]
async fn save_credentials(tg: Tg<'_>, api_id: String, api_hash: String) -> Result<(), String> {
    tg.save_credentials(api_id, api_hash).await
}

#[tauri::command]
async fn set_proxy(tg: Tg<'_>, eng: Eng<'_>, proxy_url: Option<String>) -> Result<Option<String>, String> {
    let r = tg.set_proxy(proxy_url).await;
    eng.request_sync();
    r
}

#[tauri::command]
async fn qr_start(tg: Tg<'_>) -> Result<(), String> {
    tg.inner().qr_start().await
}

#[tauri::command]
async fn qr_cancel(tg: Tg<'_>) -> Result<(), String> {
    tg.qr_cancel().await;
    Ok(())
}

#[tauri::command]
async fn send_code(tg: Tg<'_>, phone: String) -> Result<(), String> {
    tg.send_code(phone).await
}

#[tauri::command]
async fn submit_code(tg: Tg<'_>, code: String) -> Result<LoginStep, String> {
    tg.submit_code(code).await
}

#[tauri::command]
async fn submit_password(tg: Tg<'_>, password: String) -> Result<AccountInfo, String> {
    tg.submit_password(password).await
}

#[tauri::command]
async fn logout(tg: Tg<'_>) -> Result<(), String> {
    tg.logout().await;
    Ok(())
}

// ===== 群 =====

#[tauri::command]
async fn list_chats(db: Store<'_>) -> Result<Vec<ChatRow>, String> {
    db.list_chats(engine::now() - 24 * 3600)
}

/// 从 Telegram 重新读取群列表（新加的群会出现）。
#[tauri::command]
async fn refresh_chats(tg: Tg<'_>, db: Store<'_>) -> Result<Vec<ChatRow>, String> {
    let groups = tg.list_groups().await?;
    let rows: Vec<_> = groups.into_iter().map(|g| (g.id, g.title, g.kind.to_string(), g.username)).collect();
    db.upsert_chats(&rows)?;
    db.list_chats(engine::now() - 24 * 3600)
}

#[tauri::command]
async fn set_chat_enabled(db: Store<'_>, eng: Eng<'_>, id: i64, enabled: bool) -> Result<(), String> {
    db.set_chat_enabled(id, enabled)?;
    if enabled {
        eng.request_sync(); // 马上同步新选中的群
    }
    Ok(())
}

#[tauri::command]
async fn sync_now(eng: Eng<'_>) -> Result<(), String> {
    eng.sync_all().await.map_err(|_| "同步失败，请检查网络".to_string())
}

// ===== 设置 =====

#[derive(Serialize, Deserialize)]
struct SettingsForm {
    summary_time: String,
    push_enabled: bool,
    push_manual: bool,
    push_target: Option<String>,
    filter: FilterSettings,
    extra_prompt: String,
    hermes_path: Option<String>,
}

#[derive(Serialize)]
struct SettingsView {
    form: SettingsForm,
    proxy_url: Option<String>,
    autostart: bool,
    hermes_found: Option<String>,
    data_dir: String,
}

fn paths(app: &AppHandle) -> Paths {
    app.state::<Paths>().inner().clone()
}

#[tauri::command]
async fn get_settings(app: AppHandle) -> Result<SettingsView, String> {
    let p = paths(&app);
    let s = Settings::load(&p);
    Ok(SettingsView {
        hermes_found: hermes::locate(s.hermes_path.as_deref()).map(|p| p.display().to_string()),
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        proxy_url: s.proxy_url.clone(),
        data_dir: app.path().app_data_dir().map(|d| d.display().to_string()).unwrap_or_default(),
        form: SettingsForm {
            summary_time: s.summary_time,
            push_enabled: s.push_enabled,
            push_manual: s.push_manual,
            push_target: s.push_target,
            filter: s.filter,
            extra_prompt: s.extra_prompt,
            hermes_path: s.hermes_path,
        },
    })
}

#[tauri::command]
async fn save_settings(app: AppHandle, eng: Eng<'_>, form: SettingsForm) -> Result<(), String> {
    let (h, m) = parse_hm(&form.summary_time).ok_or("推送时间格式不对，应该像 17:00")?;
    let p = paths(&app);
    let mut s = Settings::load(&p);
    s.summary_time = format!("{h:02}:{m:02}");
    s.push_enabled = form.push_enabled;
    s.push_manual = form.push_manual;
    s.push_target = form.push_target.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    s.filter = FilterSettings {
        blocked_keywords: clean_list(form.filter.blocked_keywords),
        blocked_senders: clean_list(form.filter.blocked_senders),
        ..form.filter
    };
    s.extra_prompt = form.extra_prompt.trim().to_string();
    s.hermes_path = form.hermes_path.map(|t| t.trim().trim_matches('"').to_string()).filter(|t| !t.is_empty());
    s.save(&p);
    eng.poke();
    Ok(())
}

fn clean_list(items: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = items.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    out.dedup();
    out
}

#[tauri::command]
async fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let al = app.autolaunch();
    let r = if enabled { al.enable() } else { al.disable() };
    r.map_err(|e| format!("设置开机自启失败：{e}"))?;
    Ok(al.is_enabled().unwrap_or(enabled))
}

#[tauri::command]
async fn check_hermes(app: AppHandle) -> Result<String, String> {
    let s = Settings::load(&paths(&app));
    let exe = hermes::locate(s.hermes_path.as_deref()).ok_or("没找到 hermes.exe")?;
    let v = hermes::version(&exe).await?;
    Ok(format!("{v}\n{}", exe.display()))
}

#[tauri::command]
async fn test_push(eng: Eng<'_>) -> Result<(), String> {
    eng.test_push().await
}

// ===== 摘要 =====

#[tauri::command]
async fn engine_status(eng: Eng<'_>) -> Result<EngineStatus, String> {
    Ok(eng.status())
}

/// range: "since_last" 或小时数，例如 "6"、"24"、"72"
#[tauri::command]
async fn summarize_now(tg: Tg<'_>, db: Store<'_>, eng: Eng<'_>, range: String) -> Result<(), String> {
    if !tg.is_logged_in() {
        return Err("请先登录 Telegram".into());
    }
    if db.enabled_chats()?.is_empty() {
        return Err("还没有选择要总结的群。请先到“群组”里勾选。".into());
    }
    let r = match range.as_str() {
        "since_last" => ManualRange::SinceLast,
        h => ManualRange::Hours(h.parse::<i64>().ok().filter(|h| (1..=168).contains(h)).ok_or("时间范围不对")?),
    };
    eng.request_manual(r);
    Ok(())
}

#[tauri::command]
async fn list_summaries(db: Store<'_>) -> Result<Vec<SummaryRow>, String> {
    db.list_summaries(200)
}

#[tauri::command]
async fn get_summary(db: Store<'_>, id: i64) -> Result<Option<SummaryRow>, String> {
    db.get_summary(id)
}

#[tauri::command]
async fn delete_summary(db: Store<'_>, id: i64) -> Result<(), String> {
    db.delete_summary(id)
}

#[tauri::command]
async fn retry_push(eng: Eng<'_>, id: i64) -> Result<(), String> {
    eng.repush(id).await
}

// ===== 窗口与托盘 =====

/// 打开（或重新创建）主窗口。关闭窗口时界面会被整个释放，只留后台在托盘里运行，以节省内存。
fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    if let Some(cfg) = app.config().app.windows.iter().find(|w| w.label == "main") {
        match tauri::WebviewWindowBuilder::from_config(app, cfg).and_then(|b| b.build()) {
            Ok(w) => {
                let _ = w.set_focus();
            }
            Err(e) => log::error!("打开窗口失败：{e}"),
        }
    }
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "打开群聊摘要", true, None::<&str>)?;
    let now = MenuItem::with_id(app, "summarize", "立即总结", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "退出（停止后台运行）", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &now, &sep, &quit])?;
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("群聊摘要 · 后台运行中")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main(app),
            "summarize" => {
                app.state::<Arc<Engine>>().request_manual(ManualRange::SinceLast);
                show_main(app);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        // 已经在运行时再双击图标：不再开第二个，而是把已有窗口叫出来
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // 数据目录：%APPDATA%\app.tgdigest.desktop\
            let dir = app.path().app_data_dir()?;
            let paths = Paths::new(dir.clone());
            let db = Arc::new(Db::open(&dir.join("data.db")).map_err(|e| e.to_string())?);
            let tg = Arc::new(Telegram::new(app.handle().clone(), paths.clone()));
            let engine = Arc::new(Engine::new(
                app.handle().clone(),
                Arc::clone(&db),
                Arc::clone(&tg),
                paths.clone(),
                dir.join("work"),
            ));

            // 第一次运行时默认打开“开机自启”（之后可在设置里关掉）
            let mut settings = Settings::load(&paths);
            if !settings.autostart_initialized {
                let _ = app.autolaunch().enable();
                settings.autostart_initialized = true;
                settings.save(&paths);
            } else if app.autolaunch().is_enabled().unwrap_or(false) {
                // 重新写一次，确保开机启动的是“现在这个位置”的程序（例如重新安装到了别处）
                let _ = app.autolaunch().enable();
            }

            app.manage(paths);
            app.manage(db);
            app.manage(tg);
            app.manage(Arc::clone(&engine));
            tauri::async_runtime::spawn(engine.run());

            setup_tray(app.handle())?;

            // 开机自启时带 --hidden：只在托盘里运行，不弹窗口
            if !std::env::args().any(|a| a == "--hidden") {
                show_main(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            auth_status,
            save_credentials,
            set_proxy,
            qr_start,
            qr_cancel,
            send_code,
            submit_code,
            submit_password,
            logout,
            list_chats,
            refresh_chats,
            set_chat_enabled,
            sync_now,
            get_settings,
            save_settings,
            set_autostart,
            check_hermes,
            test_push,
            engine_status,
            summarize_now,
            list_summaries,
            get_summary,
            delete_summary,
            retry_push
        ])
        .build(tauri::generate_context!())
        .expect("启动群聊摘要时出错");

    app.run(|_app, event| {
        // 关掉窗口不退出程序：继续在托盘里运行。只有托盘菜单的“退出”才真正退出。
        if let RunEvent::ExitRequested { api, code: None, .. } = event {
            api.prevent_exit();
        }
    });
}

//! Telegram 连接与登录（用你自己的账号）。
//!
//! 登录有两条路：
//! 1. 扫码：后台不断生成登录二维码，手机 Telegram 扫码确认后登录成功；
//! 2. 手机号：发送验证码 → 输入验证码；
//! 两条路都可能在最后要求输入“两步验证密码”。
//!
//! 界面通过 Tauri 命令调用这里的函数，扫码过程中的变化通过事件推给界面：
//! - `login://qr`                新二维码（SVG）
//! - `login://password-required` 需要两步验证密码
//! - `login://success`           登录成功
//! - `login://error`             出错（带中文说明）

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use grammers_client::client::{LoginToken, PasswordToken};
use grammers_client::media::Media;
use grammers_client::message::Message;
use grammers_client::peer::{Peer, User};
use grammers_client::session::types::{PeerAuth, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_client::session::updates::UpdatesLike;
use grammers_client::session::Session as _;
use grammers_client::{tl, Client, InvocationError, SignInError};
use grammers_mtsender::{ConnectionParams, SenderPool};
use serde::Serialize;
use tauri::async_runtime::{spawn, JoinHandle};
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, Mutex, Notify};

use crate::config::{normalize_proxy, AccountInfo, ApiCredentials, Paths, Settings};
use crate::db::MsgRow;
use crate::session_store::PersistentSession;

// ---------- 发给界面的数据 ----------

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// 还没填 api_id / api_hash
    NeedCredentials,
    /// 填了凭证，但还没登录
    NeedLogin,
    /// 已登录
    LoggedIn,
}

#[derive(Serialize, Clone)]
pub struct AuthStatus {
    pub stage: Stage,
    pub account: Option<AccountInfo>,
    pub proxy_url: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum LoginStep {
    Done { account: AccountInfo },
    PasswordRequired { hint: Option<String> },
}

#[derive(Serialize, Clone)]
struct QrPayload {
    svg: String,
    expires_in: u64,
}

#[derive(Serialize, Clone)]
struct PasswordPayload {
    hint: Option<String>,
}

#[derive(Serialize, Clone)]
struct ErrorPayload {
    message: String,
}

#[derive(Serialize, Clone)]
pub struct GroupInfo {
    pub id: i64,
    pub title: String,
    pub kind: &'static str,
    pub username: Option<String>,
}

// ---------- 内部状态 ----------

struct Conn {
    client: Client,
    session: Arc<PersistentSession>,
    creds: ApiCredentials,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.client.disconnect();
        for t in &self.tasks {
            t.abort();
        }
        let _ = self.session.flush();
    }
}

#[derive(Default)]
struct State {
    conn: Option<Conn>,
    pending_code: Option<LoginToken>,
    pending_password: Option<PasswordToken>,
    qr_task: Option<JoinHandle<()>>,
}

pub struct Telegram {
    app: AppHandle,
    paths: Paths,
    state: Mutex<State>,
    /// 手机扫码确认后，Telegram 会推送一个通知，用它叫醒扫码等待。
    qr_scanned: Arc<Notify>,
}

enum QrEnd {
    Done(AccountInfo),
    Password(Option<String>),
}

impl Telegram {
    pub fn new(app: AppHandle, paths: Paths) -> Self {
        Self { app, paths, state: Mutex::new(State::default()), qr_scanned: Arc::new(Notify::new()) }
    }

    // ===== 状态 =====

    /// 当前处于哪一步。不需要联网：已登录的信息来自本地缓存。
    pub async fn status(&self) -> AuthStatus {
        let proxy_url = Settings::load(&self.paths).proxy_url;
        let stage = if ApiCredentials::load(&self.paths).is_none() {
            Stage::NeedCredentials
        } else if self.paths.session().exists() && AccountInfo::load(&self.paths).is_some() {
            Stage::LoggedIn
        } else {
            Stage::NeedLogin
        };
        let account = if stage == Stage::LoggedIn { AccountInfo::load(&self.paths) } else { None };
        AuthStatus { stage, account, proxy_url }
    }

    // ===== 设置 =====

    pub async fn save_credentials(&self, api_id: String, api_hash: String) -> Result<(), String> {
        let creds = ApiCredentials::parse(&api_id, &api_hash)?;
        creds.save(&self.paths)?;
        let mut st = self.state.lock().await;
        abort_qr(&mut st);
        st.conn = None; // 下次用到时用新凭证重新连接
        st.pending_code = None;
        st.pending_password = None;
        Ok(())
    }

    pub async fn set_proxy(&self, proxy_url: Option<String>) -> Result<Option<String>, String> {
        let proxy_url = normalize_proxy(proxy_url)?;
        let mut settings = Settings::load(&self.paths);
        settings.proxy_url = proxy_url.clone();
        settings.save(&self.paths);
        let mut st = self.state.lock().await;
        abort_qr(&mut st);
        st.conn = None; // 下次用到时走新的代理设置
        Ok(proxy_url)
    }

    // ===== 连接 =====

    fn connect(&self, creds: ApiCredentials) -> Conn {
        let settings = Settings::load(&self.paths);
        let session = Arc::new(PersistentSession::load(self.paths.session()));
        let params = ConnectionParams {
            // 会显示在手机 Telegram 的“设置 → 设备”列表里
            device_model: "群聊摘要 (Windows)".into(),
            system_version: "Windows".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            proxy_url: settings.proxy_url,
            ..Default::default()
        };
        let SenderPool { runner, handle, updates } =
            SenderPool::with_configuration(Arc::clone(&session), creds.api_id, params);
        let client = Client::new(handle);

        let runner_task = spawn(runner.run());
        let updates_task = spawn(route_updates(updates, Arc::clone(&self.qr_scanned)));
        let flush_session = Arc::clone(&session);
        let flush_task = spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if let Err(e) = flush_session.flush() {
                    log::warn!("保存登录状态失败：{e}");
                }
            }
        });

        Conn { client, session, creds, tasks: vec![runner_task, updates_task, flush_task] }
    }

    /// 取得（必要时建立）连接，返回可在锁外使用的副本。
    async fn handles(&self) -> Result<(Client, Arc<PersistentSession>, ApiCredentials), String> {
        let mut st = self.state.lock().await;
        if st.conn.is_none() {
            let creds = ApiCredentials::load(&self.paths).ok_or("还没有填写 API 凭证")?;
            st.conn = Some(self.connect(creds));
        }
        let c = st.conn.as_ref().expect("刚刚建立了连接");
        Ok((c.client.clone(), Arc::clone(&c.session), c.creds.clone()))
    }

    // ===== 扫码登录 =====

    pub async fn qr_start(self: &Arc<Self>) -> Result<(), String> {
        self.handles().await?;
        let mut st = self.state.lock().await;
        abort_qr(&mut st);
        let me = Arc::clone(self);
        st.qr_task = Some(spawn(async move {
            match me.qr_run().await {
                Ok(QrEnd::Done(account)) => {
                    let _ = me.app.emit("login://success", account);
                }
                Ok(QrEnd::Password(hint)) => {
                    let _ = me.app.emit("login://password-required", PasswordPayload { hint });
                }
                Err(message) => {
                    let _ = me.app.emit("login://error", ErrorPayload { message });
                }
            }
        }));
        Ok(())
    }

    pub async fn qr_cancel(&self) {
        abort_qr(&mut *self.state.lock().await);
    }

    async fn qr_run(&self) -> Result<QrEnd, String> {
        use tl::enums::auth::LoginToken as LT;

        let (client, session, creds) = self.handles().await?;
        loop {
            let request = tl::functions::auth::ExportLoginToken {
                api_id: creds.api_id,
                api_hash: creds.api_hash.clone(),
                except_ids: Vec::new(),
            };
            let token = match client.invoke(&request).await {
                Ok(LT::Token(t)) => t,
                Ok(LT::Success(s)) => {
                    return self.finish_authorization(&client, &session, s.authorization).await.map(QrEnd::Done);
                }
                Ok(LT::MigrateTo(m)) => {
                    // 你的账号在另一个数据中心：切过去，在那边确认登录。
                    session.set_home_dc_id(m.dc_id).await.map_err(|e| e.to_string())?;
                    match client.invoke(&tl::functions::auth::ImportLoginToken { token: m.token }).await {
                        Ok(LT::Success(s)) => {
                            return self
                                .finish_authorization(&client, &session, s.authorization)
                                .await
                                .map(QrEnd::Done);
                        }
                        Ok(_) => continue,
                        Err(e) if e.is("SESSION_PASSWORD_NEEDED") => return self.password_needed(&client).await,
                        Err(e) => return Err(friendly(&e)),
                    }
                }
                Err(e) if e.is("SESSION_PASSWORD_NEEDED") => return self.password_needed(&client).await,
                Err(e) => return Err(friendly(&e)),
            };

            let url = format!(
                "tg://login?token={}",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&token.token)
            );
            let expires_in = (token.expires as i64 - unix_now()).clamp(5, 60) as u64;
            let _ = self.app.emit("login://qr", QrPayload { svg: qr_svg(&url), expires_in });

            // 等：手机扫码确认（收到通知）或二维码过期，然后重新检查结果 / 换新二维码。
            tokio::select! {
                _ = self.qr_scanned.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(expires_in)) => {}
            }
        }
    }

    async fn password_needed(&self, client: &Client) -> Result<QrEnd, String> {
        let password: tl::types::account::Password = client
            .invoke(&tl::functions::account::GetPassword {})
            .await
            .map_err(|e| friendly(&e))?
            .into();
        let token = PasswordToken::new(password);
        let hint = token.hint().map(str::to_string);
        self.state.lock().await.pending_password = Some(token);
        Ok(QrEnd::Password(hint))
    }

    /// 扫码登录成功后的收尾（手机号登录由 grammers 内部完成同样的事）。
    async fn finish_authorization(
        &self,
        client: &Client,
        session: &PersistentSession,
        authorization: tl::enums::auth::Authorization,
    ) -> Result<AccountInfo, String> {
        let tl::enums::auth::Authorization::Authorization(auth) = authorization else {
            return Err("这个账号需要先在官方 Telegram App 里完成注册".into());
        };
        let tl::enums::User::User(user) = auth.user else {
            return Err("Telegram 返回的账号信息为空，请重试".into());
        };
        session
            .cache_peer(PeerInfo::User {
                id: user.id,
                auth: user.access_hash.map(PeerAuth::from_hash),
                bot: Some(user.bot),
                is_self: Some(true),
            })
            .await
            .map_err(|e| e.to_string())?;
        if let Ok(tl::enums::updates::State::State(s)) = client.invoke(&tl::functions::updates::GetState {}).await {
            let _ = session
                .set_update_state(UpdateState::All(UpdatesState {
                    pts: s.pts,
                    qts: s.qts,
                    date: s.date,
                    seq: s.seq,
                    channels: Vec::new(),
                }))
                .await;
        }
        let account = AccountInfo {
            id: user.id,
            name: join_name(user.first_name.as_deref(), user.last_name.as_deref()),
            username: user.username,
        };
        self.on_logged_in(session, account)
    }

    fn on_logged_in(&self, session: &PersistentSession, account: AccountInfo) -> Result<AccountInfo, String> {
        session.flush_now().map_err(|e| format!("保存登录状态失败：{e}"))?;
        account.save(&self.paths);
        Ok(account)
    }

    // ===== 手机号登录 =====

    pub async fn send_code(&self, phone: String) -> Result<(), String> {
        let phone = normalize_phone(&phone)?;
        let (client, _, creds) = self.handles().await?;
        self.qr_cancel().await;
        let token = client
            .request_login_code(&phone, &creds.api_hash)
            .await
            .map_err(|e| friendly(&e))?;
        self.state.lock().await.pending_code = Some(token);
        Ok(())
    }

    pub async fn submit_code(&self, code: String) -> Result<LoginStep, String> {
        let code: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
        if code.is_empty() {
            return Err("请输入验证码".into());
        }
        let token = self.state.lock().await.pending_code.take().ok_or("请先发送验证码")?;
        let (client, session, _) = self.handles().await?;
        match client.sign_in(&token, &code).await {
            Ok(user) => Ok(LoginStep::Done { account: self.on_logged_in(&session, account_of(&user))? }),
            Err(SignInError::PasswordRequired(pt)) => {
                let hint = pt.hint().map(str::to_string);
                self.state.lock().await.pending_password = Some(pt);
                Ok(LoginStep::PasswordRequired { hint })
            }
            Err(SignInError::InvalidCode) => {
                self.state.lock().await.pending_code = Some(token); // 允许再试
                Err("验证码不对，请再核对一下。".into())
            }
            Err(SignInError::SignUpRequired) => {
                Err("这个手机号还没有注册 Telegram，请先用手机 App 注册。".into())
            }
            Err(SignInError::Other(e)) => {
                if !e.is("PHONE_CODE_EXPIRED") {
                    self.state.lock().await.pending_code = Some(token);
                }
                Err(friendly(&e))
            }
            Err(SignInError::InvalidPassword(_)) => Err("登录失败，请重新开始。".into()),
        }
    }

    // ===== 两步验证密码 =====

    pub async fn submit_password(&self, password: String) -> Result<AccountInfo, String> {
        if password.is_empty() {
            return Err("请输入密码".into());
        }
        let token = self
            .state
            .lock()
            .await
            .pending_password
            .take()
            .ok_or("登录流程已过期，请重新开始")?;
        let (client, session, _) = self.handles().await?;
        match client.check_password(token, password.as_bytes()).await {
            Ok(user) => self.on_logged_in(&session, account_of(&user)),
            Err(SignInError::InvalidPassword(token)) => {
                self.state.lock().await.pending_password = Some(token);
                Err("密码不对，请再试一次。".into())
            }
            Err(SignInError::Other(e)) => Err(friendly(&e)),
            Err(_) => Err("登录失败，请重新开始。".into()),
        }
    }

    // ===== 退出登录 =====

    pub async fn logout(&self) {
        let mut st = self.state.lock().await;
        abort_qr(&mut st);
        st.pending_code = None;
        st.pending_password = None;
        if let Some(conn) = st.conn.take() {
            // 通知 Telegram 注销这台设备（没网就算了，本地照样清掉）。
            let _ = tokio::time::timeout(Duration::from_secs(5), conn.client.sign_out()).await;
            conn.session.wipe();
        } else {
            let _ = std::fs::remove_file(self.paths.session());
        }
        AccountInfo::delete(&self.paths);
    }

    // ===== 群列表（用来验证登录是否真的可用）=====

    /// 读取你加入的群和频道（给界面用：出错时返回中文说明）。
    pub async fn list_groups(&self) -> Result<Vec<GroupInfo>, String> {
        match self.dialogs().await {
            Ok(groups) => Ok(groups),
            Err(FetchError::Offline(msg) | FetchError::Chat(msg)) => Err(msg),
            Err(FetchError::LoggedOut) => {
                self.forget_login().await;
                let _ = self.app.emit("auth://changed", ());
                Err(LOGGED_OUT_MSG.into())
            }
        }
    }

    /// 读取你加入的群和频道，错误按“没网 / 登录失效 / 其他”分类。
    async fn dialogs(&self) -> Result<Vec<GroupInfo>, FetchError> {
        let (client, _, _) = self.handles().await.map_err(FetchError::Chat)?;
        let mut dialogs = client.iter_dialogs();
        let mut groups = Vec::new();
        while let Some(dialog) = dialogs.next().await.map_err(classify)? {
            match dialog.peer() {
                Peer::Group(g) => groups.push(GroupInfo {
                    id: g.id().bot_api_dialog_id_unchecked(),
                    title: g.title().unwrap_or("（未命名群）").to_string(),
                    kind: if g.is_megagroup() { "超级群" } else { "群组" },
                    username: g.username().map(str::to_string),
                }),
                Peer::Channel(c) => groups.push(GroupInfo {
                    id: c.id().bot_api_dialog_id_unchecked(),
                    title: c.title().to_string(),
                    kind: "频道",
                    username: c.username().map(str::to_string),
                }),
                Peer::Community(c) => groups.push(GroupInfo {
                    id: c.id().bot_api_dialog_id_unchecked(),
                    title: c.title().to_string(),
                    kind: "社群",
                    username: None,
                }),
                Peer::User(_) => {}
            }
        }
        Ok(groups)
    }
}

// ---------- 同步群消息 ----------

/// 拉取消息时可能遇到的问题。
pub enum FetchError {
    /// 没网 / 连不上：稍后自动重试
    Offline(String),
    /// 这台电脑的登录在手机上被移除了
    LoggedOut,
    /// 这个群本身有问题（被踢出、群解散等），跳过它
    Chat(String),
}

/// 单次网络请求最多等多久（没网时不至于一直卡住）。
const STEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
pub const LOGGED_OUT_MSG: &str = "这台电脑的登录已失效（可能在手机上被移除了），请重新登录。";
const TIMEOUT_MSG: &str = "连接 Telegram 超时。请检查网络，或在“设置”里配置代理。";

fn classify(err: InvocationError) -> FetchError {
    match &err {
        InvocationError::Rpc(rpc) if rpc.code == 401 => FetchError::LoggedOut,
        InvocationError::Rpc(_) => FetchError::Chat(friendly(&err)),
        _ => FetchError::Offline(friendly(&err)),
    }
}

impl Telegram {
    pub fn is_logged_in(&self) -> bool {
        self.paths.session().exists() && AccountInfo::load(&self.paths).is_some()
    }

    /// 在手机上被移除登录后，清掉本地的登录状态（不联网）。
    pub async fn forget_login(&self) {
        let mut st = self.state.lock().await;
        abort_qr(&mut st);
        if let Some(conn) = st.conn.take() {
            conn.session.wipe();
        } else {
            let _ = std::fs::remove_file(self.paths.session());
        }
        AccountInfo::delete(&self.paths);
    }

    /// 拉取某个群里比 `after_id` 更新的消息（从新到旧翻，翻到旧消息或超过 `not_before` 时间就停）。
    /// 返回按时间排好序的消息，以及看到的最大消息编号。
    pub async fn fetch_new_messages(
        &self,
        chat_id: i64,
        after_id: i32,
        not_before: i64,
        max: usize,
    ) -> Result<(Vec<MsgRow>, i32), FetchError> {
        let (client, session, _) = self.handles().await.map_err(FetchError::Chat)?;
        let peer_id = PeerId::from_bot_api_dialog_id(chat_id).ok_or(FetchError::Chat("无效的群编号".into()))?;
        let mut peer_ref = session.peer_ref(peer_id).await.ok().flatten();
        if peer_ref.is_none() {
            // 本地还没缓存这个群的访问凭据：刷新一次群列表就有了
            tokio::time::timeout(STEP_TIMEOUT, self.dialogs())
                .await
                .map_err(|_| FetchError::Offline(TIMEOUT_MSG.into()))??;
            peer_ref = session.peer_ref(peer_id).await.ok().flatten();
        }
        let peer_ref = peer_ref.ok_or(FetchError::Chat("找不到这个群，可能已经退出了".into()))?;

        let mut iter = client.iter_messages(peer_ref);
        let mut rows = Vec::new();
        let mut max_id = after_id;
        loop {
            let next = tokio::time::timeout(STEP_TIMEOUT, iter.next())
                .await
                .map_err(|_| FetchError::Offline(TIMEOUT_MSG.into()))?;
            match next {
                Ok(Some(msg)) => {
                    if msg.id() <= after_id || msg.date().as_second() < not_before {
                        break;
                    }
                    max_id = max_id.max(msg.id());
                    if msg.action().is_none() {
                        rows.push(to_row(chat_id, &msg));
                    }
                    if rows.len() >= max {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => return Err(classify(e)),
            }
        }
        rows.reverse();
        Ok((rows, max_id))
    }
}

fn to_row(chat_id: i64, msg: &Message) -> MsgRow {
    let (sender_name, sender_username, sender_is_bot) = match msg.sender() {
        Some(Peer::User(u)) => (join_name(u.first_name(), u.last_name()), u.username().map(str::to_string), u.is_bot()),
        Some(p) => (p.name().unwrap_or("").to_string(), p.username().map(str::to_string), false),
        None => (String::new(), None, false),
    };
    MsgRow {
        chat_id,
        msg_id: msg.id(),
        date: msg.date().as_second(),
        sender_id: msg.sender_id().map(|p| p.bot_api_dialog_id_unchecked()),
        sender_name,
        sender_username,
        sender_is_bot: sender_is_bot || msg.via_bot_id().is_some(),
        text: msg.text().to_string(),
        media: msg.media().map(|m| media_label(&m).to_string()),
        reply_to: msg.reply_to_message_id(),
    }
}

fn media_label(media: &Media) -> &'static str {
    match media {
        Media::Photo(_) => "图片",
        Media::Document(_) => "文件",
        Media::Sticker(_) => "贴纸",
        Media::Poll(_) => "投票",
        Media::Contact(_) => "名片",
        Media::Geo(_) | Media::Venue(_) => "位置",
        _ => "附件",
    }
}

// ---------- 辅助函数 ----------

fn abort_qr(st: &mut State) {
    if let Some(t) = st.qr_task.take() {
        t.abort();
    }
}

/// 处理 Telegram 主动推过来的更新。
/// 现在只关心“手机已扫码”；下一阶段会在这里接上“新消息监听”。
async fn route_updates(mut updates: mpsc::Receiver<UpdatesLike>, qr_scanned: Arc<Notify>) {
    while let Some(update) = updates.recv().await {
        if is_login_token_update(&update) {
            qr_scanned.notify_one();
        }
    }
}

fn is_login_token_update(update: &UpdatesLike) -> bool {
    use tl::enums::{Update, Updates};
    match update {
        UpdatesLike::Updates(Updates::UpdateShort(u)) => matches!(u.update, Update::LoginToken),
        UpdatesLike::Updates(Updates::Updates(u)) => u.updates.iter().any(|x| matches!(x, Update::LoginToken)),
        UpdatesLike::Updates(Updates::Combined(u)) => u.updates.iter().any(|x| matches!(x, Update::LoginToken)),
        _ => false,
    }
}

fn qr_svg(data: &str) -> String {
    use qrcode::render::svg;
    match qrcode::QrCode::new(data.as_bytes()) {
        Ok(code) => code
            .render::<svg::Color>()
            .min_dimensions(200, 200)
            .quiet_zone(false)
            .dark_color(svg::Color("#16181D"))
            .light_color(svg::Color("#FFFFFF"))
            .build(),
        Err(_) => String::new(),
    }
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn join_name(first: Option<&str>, last: Option<&str>) -> String {
    let name = [first.unwrap_or(""), last.unwrap_or("")].join(" ").trim().to_string();
    if name.is_empty() { "（未设置名字）".into() } else { name }
}

fn account_of(user: &User) -> AccountInfo {
    AccountInfo {
        id: user.id().bare_id_unchecked(),
        name: join_name(user.first_name(), user.last_name()),
        username: user.username().map(str::to_string),
    }
}

/// 整理手机号：去掉空格、横线、括号，确保以 + 开头。
fn normalize_phone(input: &str) -> Result<String, String> {
    let digits: String = input.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 7 {
        return Err("手机号太短了，请连同国家代码一起填写".into());
    }
    Ok(format!("+{digits}"))
}

/// 把 Telegram 的错误翻译成看得懂的中文。
pub fn friendly(err: &InvocationError) -> String {
    match err {
        InvocationError::Rpc(rpc) => {
            let wait = rpc.value.unwrap_or(0);
            match rpc.name.as_str() {
                "FLOOD_WAIT" | "FLOOD_PREMIUM_WAIT" => {
                    let minutes = (wait as f64 / 60.0).ceil() as u32;
                    if wait < 60 {
                        format!("操作太频繁了，Telegram 要求等 {wait} 秒再试。")
                    } else {
                        format!("操作太频繁了，Telegram 要求等大约 {minutes} 分钟再试。")
                    }
                }
                "API_ID_INVALID" | "API_ID_PUBLISHED_FLOOD" => {
                    "api_id 或 api_hash 不对。请回到第 1 步检查是否复制完整。".into()
                }
                "PHONE_NUMBER_INVALID" => "手机号格式不对，请检查国家代码和号码。".into(),
                "PHONE_NUMBER_BANNED" => "这个手机号已被 Telegram 封禁。".into(),
                "PHONE_NUMBER_FLOOD" => "这个手机号请求验证码太多次了，请稍后再试。".into(),
                "PHONE_CODE_EXPIRED" => "验证码已过期，请重新发送。".into(),
                "PHONE_CODE_INVALID" | "PHONE_CODE_EMPTY" => "验证码不对，请再核对一下。".into(),
                "PASSWORD_HASH_INVALID" => "密码不对，请再试一次。".into(),
                "AUTH_TOKEN_EXPIRED" | "AUTH_TOKEN_INVALID" => "二维码已过期，请重新生成。".into(),
                "AUTH_KEY_UNREGISTERED" | "SESSION_REVOKED" | "USER_DEACTIVATED" => {
                    "这台电脑的登录已失效（可能在手机上被移除了），请重新登录。".into()
                }
                other => format!("Telegram 返回了错误：{other}"),
            }
        }
        _ => "连不上 Telegram 服务器。请检查网络，或点左下角“设置代理”。".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_is_normalized() {
        assert_eq!(normalize_phone("+1 (415) 555-0132").unwrap(), "+14155550132");
        assert_eq!(normalize_phone("+86 138 0000 0000").unwrap(), "+8613800000000");
        assert!(normalize_phone("123").is_err());
    }

    #[test]
    fn qr_is_svg() {
        let svg = qr_svg("tg://login?token=abc");
        assert!(svg.contains("<svg"));
    }

    #[test]
    fn login_token_update_detected() {
        use tl::enums::{Update, Updates};
        let u = UpdatesLike::Updates(Updates::UpdateShort(tl::types::UpdateShort {
            update: Update::LoginToken,
            date: 0,
        }));
        assert!(is_login_token_update(&u));
    }

    /// 联网检查：用一个故意错误的 api_id 连 Telegram，
    /// 如果服务器回复“api_id 无效”，说明网络和加密连接都是通的。
    /// 运行：cargo test -- --ignored telegram_reachable --nocapture
    #[tokio::test]
    #[ignore]
    async fn telegram_reachable() {
        let session = Arc::new(grammers_client::session::storages::MemorySession::default());
        let SenderPool { runner, handle, .. } = SenderPool::new(session, 1);
        let client = Client::new(handle);
        let runner = tokio::spawn(runner.run());
        let request = tl::functions::auth::ExportLoginToken {
            api_id: 1,
            api_hash: "0".repeat(32),
            except_ids: Vec::new(),
        };
        let result = tokio::time::timeout(Duration::from_secs(30), client.invoke(&request)).await;
        client.disconnect();
        runner.abort();
        match result {
            Err(_) => panic!("30 秒内没连上 Telegram"),
            Ok(Err(InvocationError::Rpc(e))) => {
                println!("Telegram 回复：{} → {}", e.name, friendly(&InvocationError::Rpc(e.clone())));
                assert!(e.name.starts_with("API_ID"), "意外的回复：{}", e.name);
            }
            Ok(other) => panic!("意外结果：{other:?}"),
        }
    }
}

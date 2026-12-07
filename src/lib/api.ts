// 界面调用 Rust 后台的统一入口。每个函数对应 src-tauri/src/lib.rs 里的一个命令。
import { invoke } from "@tauri-apps/api/core";

export type Stage = "need_credentials" | "need_login" | "logged_in";

export interface Account {
  id: number;
  name: string;
  username: string | null;
}

export interface AuthStatus {
  stage: Stage;
  account: Account | null;
  proxy_url: string | null;
}

export type LoginStep =
  | { result: "done"; account: Account }
  | { result: "password_required"; hint: string | null };

export interface Chat {
  id: number;
  title: string;
  kind: string;
  username: string | null;
  enabled: boolean;
  last_sync_at: number | null;
  /** 最近 24 小时存下来的消息数 */
  recent_count: number;
}

export interface EngineStatus {
  online: boolean | null;
  syncing: boolean;
  last_sync_at: number | null;
  sync_error: string | null;
  job: string | null;
  manual_pending: boolean;
  next_daily_at: number | null;
}

export interface Summary {
  id: number;
  kind: "daily" | "manual";
  period_start: number;
  period_end: number;
  created_at: number;
  finished_at: number | null;
  status: "running" | "done" | "failed";
  error: string | null;
  chat_count: number;
  message_count: number;
  kept_count: number;
  /** "sent" | "off" | "failed:原因" | null */
  push_status: string | null;
  content: string | null;
}

export interface FilterSettings {
  exclude_bots: boolean;
  drop_noise: boolean;
  min_chars: number;
  blocked_keywords: string[];
  blocked_senders: string[];
}

export interface SettingsForm {
  summary_time: string;
  push_enabled: boolean;
  push_manual: boolean;
  push_target: string | null;
  filter: FilterSettings;
  extra_prompt: string;
  hermes_path: string | null;
}

export interface SettingsView {
  form: SettingsForm;
  proxy_url: string | null;
  autostart: boolean;
  hermes_found: string | null;
  data_dir: string;
}

/** "since_last"（从上一份每日摘要到现在）或小时数 */
export type Range = "since_last" | "6" | "24";

export const api = {
  // 登录
  status: () => invoke<AuthStatus>("auth_status"),
  saveCredentials: (apiId: string, apiHash: string) =>
    invoke<void>("save_credentials", { apiId, apiHash }),
  setProxy: (proxyUrl: string | null) => invoke<string | null>("set_proxy", { proxyUrl }),
  qrStart: () => invoke<void>("qr_start"),
  qrCancel: () => invoke<void>("qr_cancel"),
  sendCode: (phone: string) => invoke<void>("send_code", { phone }),
  submitCode: (code: string) => invoke<LoginStep>("submit_code", { code }),
  submitPassword: (password: string) => invoke<Account>("submit_password", { password }),
  logout: () => invoke<void>("logout"),

  // 群
  listChats: () => invoke<Chat[]>("list_chats"),
  refreshChats: () => invoke<Chat[]>("refresh_chats"),
  setChatEnabled: (id: number, enabled: boolean) => invoke<void>("set_chat_enabled", { id, enabled }),
  syncNow: () => invoke<void>("sync_now"),

  // 摘要
  engineStatus: () => invoke<EngineStatus>("engine_status"),
  summarizeNow: (range: Range) => invoke<void>("summarize_now", { range }),
  listSummaries: () => invoke<Summary[]>("list_summaries"),
  getSummary: (id: number) => invoke<Summary | null>("get_summary", { id }),
  deleteSummary: (id: number) => invoke<void>("delete_summary", { id }),
  retryPush: (id: number) => invoke<void>("retry_push", { id }),

  // 设置
  getSettings: () => invoke<SettingsView>("get_settings"),
  saveSettings: (form: SettingsForm) => invoke<void>("save_settings", { form }),
  setAutostart: (enabled: boolean) => invoke<boolean>("set_autostart", { enabled }),
  checkHermes: () => invoke<string>("check_hermes"),
  testPush: () => invoke<void>("test_push"),
};

/** 后台返回的错误已经是中文说明，这里只是统一取出文字。 */
export function errText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e && typeof e === "object" && "message" in e) return String((e as { message: unknown }).message);
  return String(e);
}

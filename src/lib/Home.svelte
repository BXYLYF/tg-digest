<script lang="ts">
  // 登录后的主界面：左边是导航和运行状态，右边是“摘要 / 群组 / 设置”三个页面。
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { api, type Account, type EngineStatus } from "./api";
  import { ago, fmtTime } from "./format";
  import Summaries from "./Summaries.svelte";
  import Groups from "./Groups.svelte";
  import Settings from "./Settings.svelte";

  let { account, onLogout }: { account: Account; onLogout: () => void } = $props();

  type Tab = "summaries" | "groups" | "settings";
  let tab = $state<Tab>("summaries");
  let status = $state<EngineStatus | null>(null);
  let now = $state(Date.now());
  let confirmLogout = $state(false);

  onMount(() => {
    api.engineStatus().then((s) => (status = s));
    const timer = setInterval(() => (now = Date.now()), 20_000);
    const off = [
      listen<EngineStatus>("engine://status", (e) => (status = e.payload)),
      // 在手机上把这台电脑的登录移除了 → 回到登录页
      listen("auth://changed", () => onLogout()),
    ];
    return () => {
      clearInterval(timer);
      off.forEach((p) => p.then((f) => f()));
    };
  });

  async function logout() {
    if (!confirmLogout) {
      confirmLogout = true;
      setTimeout(() => (confirmLogout = false), 4000);
      return;
    }
    await api.logout();
    onLogout();
  }

  const conn = $derived.by(() => {
    if (!status || status.online === null) return { cls: "idle", text: "等待第一次同步" };
    if (status.syncing) return { cls: "busy", text: "正在同步消息…" };
    if (status.online === false) return { cls: "off", text: "离线 · 联网后自动继续" };
    return {
      cls: "on",
      text: status.last_sync_at ? `已同步 · ${ago(status.last_sync_at, now)}` : "已连接",
    };
  });

  const nav: { id: Tab; label: string; icon: string }[] = [
    { id: "summaries", label: "摘要", icon: "M5 5h14M5 10h14M5 15h9M5 20h6" },
    { id: "groups", label: "群组", icon: "M8 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6Zm8 0a3 3 0 1 0 0-6M2 20c0-3 3-5 6-5s6 2 6 5m2-5c3 0 6 2 6 5" },
    { id: "settings", label: "设置", icon: "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6Zm7.4-3a7.4 7.4 0 0 0-.1-1.3l2-1.6-2-3.4-2.4 1a7.6 7.6 0 0 0-2.2-1.3L14.3 3h-4l-.4 2.5a7.6 7.6 0 0 0-2.2 1.3l-2.4-1-2 3.4 2 1.6a7.4 7.4 0 0 0 0 2.6l-2 1.6 2 3.4 2.4-1a7.6 7.6 0 0 0 2.2 1.3l.4 2.5h4l.4-2.5a7.6 7.6 0 0 0 2.2-1.3l2.4 1 2-3.4-2-1.6c.1-.4.1-.9.1-1.3Z" },
  ];
</script>

<div class="shell">
  <aside>
    <div class="brand">
      <div class="logo" aria-hidden="true">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2.4" stroke-linecap="round"><path d="M4 6h16M4 12h10M4 18h6" /></svg>
      </div>
      <span>群聊摘要</span>
    </div>

    <nav aria-label="主导航">
      {#each nav as n (n.id)}
        <button class="nav" class:active={tab === n.id} aria-current={tab === n.id ? "page" : undefined} onclick={() => (tab = n.id)}>
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={n.icon} /></svg>
          {n.label}
        </button>
      {/each}
    </nav>

    <div class="status" aria-live="polite">
      <div class="line">
        <span class="dot {conn.cls}" aria-hidden="true"></span>
        <span title={status?.sync_error ?? ""}>{conn.text}</span>
      </div>
      {#if status?.job}
        <div class="line job"><span class="spinner small" aria-hidden="true"></span><span>{status.job}</span></div>
      {:else if status?.manual_pending}
        <div class="line job">立即总结：{status.online === false ? "等网络恢复后开始" : "即将开始"}</div>
      {/if}
      {#if status?.next_daily_at}
        <div class="line muted">下次推送 · {fmtTime(status.next_daily_at)}</div>
      {/if}
    </div>

    <div class="account">
      <div class="avatar" aria-hidden="true">{account.name.slice(0, 1)}</div>
      <div class="who">
        <div class="name">{account.name}</div>
        <button class="logout" onclick={logout}>{confirmLogout ? "再点一次确认" : "退出登录"}</button>
      </div>
    </div>
  </aside>

  <main>
    {#if tab === "summaries"}
      <Summaries {status} onGoGroups={() => (tab = "groups")} />
    {:else if tab === "groups"}
      <Groups {status} />
    {:else}
      <Settings />
    {/if}
  </main>
</div>

<style>
  .shell {
    height: 100vh;
    display: flex;
    overflow: hidden;
  }
  aside {
    width: 196px;
    flex: none;
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 16px 12px;
    box-sizing: border-box;
    background: #fff;
    border-right: 1px solid var(--line);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 4px 8px 14px;
    font-weight: 700;
  }
  .logo {
    width: 28px;
    height: 28px;
    border-radius: 8px;
    background: var(--accent);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  nav {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .nav {
    display: flex;
    align-items: center;
    gap: 10px;
    height: 40px;
    padding: 0 10px;
    border: 0;
    border-radius: 8px;
    background: none;
    font: inherit;
    font-size: 14px;
    color: var(--ink-2);
    cursor: pointer;
    text-align: left;
  }
  .nav:hover {
    background: #f1f3f6;
  }
  .nav.active {
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }
  .status {
    margin-top: auto;
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px 10px;
    border-radius: 10px;
    background: var(--bg);
    font-size: 12px;
    line-height: 1.5;
    color: var(--ink-2);
  }
  .line {
    display: flex;
    align-items: flex-start;
    gap: 8px;
  }
  .line.muted {
    color: var(--muted);
  }
  .line.job {
    color: var(--accent);
  }
  .dot {
    width: 8px;
    height: 8px;
    margin-top: 5px;
    flex: none;
    border-radius: 50%;
    background: #b8bec9;
  }
  .dot.on {
    background: var(--ok);
  }
  .dot.off {
    background: var(--err);
  }
  .dot.busy {
    background: var(--accent);
  }
  .spinner.small {
    width: 10px;
    height: 10px;
    margin-top: 3px;
    flex: none;
    border-width: 2px;
  }
  .account {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 6px 0;
    border-top: 1px solid var(--line);
    margin-top: 8px;
  }
  .avatar {
    width: 30px;
    height: 30px;
    flex: none;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 700;
    font-size: 13px;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .who {
    min-width: 0;
  }
  .name {
    font-size: 13px;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .logout {
    padding: 0;
    border: 0;
    background: none;
    font: inherit;
    font-size: 12px;
    color: var(--muted);
    cursor: pointer;
  }
  .logout:hover {
    color: var(--err);
  }
  main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
</style>

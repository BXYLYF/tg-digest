<script lang="ts">
  // “群组”页：勾选要总结的群。勾上后后台会马上开始同步它的消息。
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { api, errText, type Chat, type EngineStatus } from "./api";
  import { ago } from "./format";

  let { status }: { status: EngineStatus | null } = $props();

  let chats = $state<Chat[] | null>(null);
  let loading = $state(false);
  let syncing = $state(false);
  let error = $state("");
  let query = $state("");
  let onlyEnabled = $state(false);
  // 打开页面时的勾选状态：用来决定排序，避免一勾选列表就跳来跳去
  let order = $state<Map<number, number>>(new Map());

  const enabled = $derived((chats ?? []).filter((c) => c.enabled));
  const shown = $derived(
    (chats ?? [])
      .filter((c) => (!onlyEnabled || c.enabled) && c.title.toLowerCase().includes(query.trim().toLowerCase()))
      .sort((a, b) => (order.get(a.id) ?? 99999) - (order.get(b.id) ?? 99999)),
  );

  function remember(list: Chat[]) {
    order = new Map(list.map((c, i) => [c.id, i]));
    chats = list;
  }

  async function refresh() {
    loading = true;
    error = "";
    try {
      remember(await api.refreshChats());
    } catch (e) {
      error = errText(e);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    api.listChats().then((list) => {
      remember(list);
      // 第一次进来本地还没有群列表：从 Telegram 读一次
      if (list.length === 0) refresh();
    });
    const off = [
      listen("chats://changed", async () => {
        const fresh = await api.listChats();
        chats = fresh;
      }),
    ];
    return () => off.forEach((p) => p.then((f) => f()));
  });

  async function toggle(c: Chat) {
    const next = !c.enabled;
    c.enabled = next;
    try {
      await api.setChatEnabled(c.id, next);
    } catch (e) {
      c.enabled = !next;
      error = errText(e);
    }
  }

  async function syncNow() {
    syncing = true;
    error = "";
    try {
      await api.syncNow();
    } catch (e) {
      error = errText(e);
    } finally {
      syncing = false;
    }
  }
</script>

<div class="page">
  <header class="top">
    <div>
      <h1>群组</h1>
      <p class="lead small">
        已选 {enabled.length} 个。勾选的群会在后台每 3 分钟同步一次；新勾选的群会先补最近 24 小时的消息。
      </p>
    </div>
    <div class="row actions">
      <button class="btn secondary" onclick={syncNow} disabled={syncing || !!status?.syncing || enabled.length === 0}>
        {syncing || status?.syncing ? "同步中…" : "立即同步"}
      </button>
      <button class="btn secondary" onclick={refresh} disabled={loading}>{loading ? "读取中…" : "更新群列表"}</button>
    </div>
  </header>

  {#if error}<div class="error banner">{error}</div>{/if}
  {#if status?.sync_error && !error}<div class="note banner">{status.sync_error}</div>{/if}

  <div class="filters">
    <input class="input search" placeholder="搜索群名…" bind:value={query} aria-label="搜索群名" />
    <label class="check">
      <input type="checkbox" bind:checked={onlyEnabled} />
      只看已选
    </label>
  </div>

  <div class="scroll">
    {#if chats && shown.length > 0}
      <ul class="list">
        {#each shown as c (c.id)}
          <li>
            <label class="chat" class:on={c.enabled}>
              <input type="checkbox" checked={c.enabled} onchange={() => toggle(c)} />
              <span class="main">
                <span class="title">{c.title}</span>
                <span class="sub">
                  {#if c.enabled}
                    {#if c.last_sync_at}
                      近 24 小时 {c.recent_count} 条 · {ago(c.last_sync_at)}同步
                    {:else}
                      等待同步…
                    {/if}
                  {:else if c.username}
                    @{c.username}
                  {/if}
                </span>
              </span>
              <span class="kind">{c.kind}</span>
            </label>
          </li>
        {/each}
      </ul>
    {:else if chats && chats.length > 0}
      <div class="box">没有符合条件的群。</div>
    {:else if loading || !chats}
      <div class="loading"><span class="spinner"></span>正在从 Telegram 读取你的群…</div>
    {:else}
      <div class="box">没有找到群组或频道。如果你刚加入新群，点右上角“更新群列表”。</div>
    {/if}
  </div>
</div>

<style>
  .page {
    height: 100%;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .top {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 16px;
    padding: 22px 28px 14px;
  }
  h1 {
    margin: 0 0 4px;
    font-size: 22px;
  }
  .small {
    font-size: 13px;
  }
  .actions {
    flex: none;
  }
  .actions .btn {
    height: 38px;
    font-size: 14px;
    padding: 0 14px;
  }
  .banner {
    margin: 0 28px 12px;
  }
  .filters {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 0 28px 12px;
  }
  .search {
    height: 38px;
    max-width: 320px;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 14px;
    color: var(--ink-2);
    cursor: pointer;
    white-space: nowrap;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 0 28px 28px;
  }
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    background: #fff;
    border: 1px solid var(--line);
    border-radius: 12px;
    overflow: hidden;
  }
  .list li + li {
    border-top: 1px solid var(--line);
  }
  .chat {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 11px 16px;
    cursor: pointer;
  }
  .chat:hover {
    background: #f8f9fb;
  }
  .chat input {
    width: 17px;
    height: 17px;
    flex: none;
    accent-color: var(--accent);
    cursor: pointer;
  }
  .main {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .title {
    font-size: 14px;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sub {
    font-size: 12px;
    color: var(--muted);
    min-height: 1em;
  }
  .chat.on .sub {
    color: var(--ok);
  }
  .kind {
    margin-left: auto;
    flex: none;
    font-size: 12px;
    color: var(--muted);
    background: #eef0f3;
    border-radius: 99px;
    padding: 2px 10px;
  }
  .loading {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--muted);
    font-size: 14px;
  }
</style>

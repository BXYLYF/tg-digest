<script lang="ts">
  // “摘要”页：左边是历史摘要列表，右边是选中那份的全文；顶部是“立即总结”。
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { api, errText, type EngineStatus, type Range, type Summary } from "./api";
  import { fmtPeriod, fmtTime } from "./format";
  import Markdown from "./Markdown.svelte";

  let { status, onGoGroups }: { status: EngineStatus | null; onGoGroups: () => void } = $props();

  let list = $state<Summary[] | null>(null);
  let selectedId = $state<number | null>(null);
  let detail = $state<Summary | null>(null);
  let enabledCount = $state<number | null>(null);
  let range = $state<Range>("since_last");
  let error = $state("");
  let notice = $state("");
  let followNext = false;
  let confirmDelete = $state(false);
  let copied = $state(false);
  let pushing = $state(false);

  const busy = $derived(!!status?.job || !!status?.manual_pending);

  async function loadList() {
    const prevTop = list?.[0]?.id;
    list = await api.listSummaries();
    const top = list[0]?.id;
    if (followNext && top !== undefined && top !== prevTop) {
      followNext = false;
      selectedId = top;
    } else if (selectedId === null || !list.some((s) => s.id === selectedId)) {
      selectedId = top ?? null;
    }
    await loadDetail();
  }

  async function loadDetail() {
    detail = selectedId === null ? null : await api.getSummary(selectedId);
  }

  async function select(id: number) {
    selectedId = id;
    confirmDelete = false;
    copied = false;
    await loadDetail();
  }

  onMount(() => {
    loadList().catch((e) => (error = errText(e)));
    api.listChats().then((c) => (enabledCount = c.filter((x) => x.enabled).length));
    const off = [listen("summaries://changed", () => loadList().catch(() => {}))];
    return () => off.forEach((p) => p.then((f) => f()));
  });

  async function summarize() {
    error = "";
    notice = "";
    try {
      followNext = true;
      await api.summarizeNow(range);
      if (status?.online === false) notice = "现在没有网络，连上网后会自动开始。";
    } catch (e) {
      followNext = false;
      error = errText(e);
    }
  }

  async function remove() {
    if (!detail) return;
    if (!confirmDelete) {
      confirmDelete = true;
      setTimeout(() => (confirmDelete = false), 4000);
      return;
    }
    await api.deleteSummary(detail.id);
    selectedId = null;
    confirmDelete = false;
    await loadList();
  }

  async function copy() {
    if (!detail?.content) return;
    await navigator.clipboard.writeText(detail.content);
    copied = true;
    setTimeout(() => (copied = false), 2000);
  }

  async function retryPush() {
    if (!detail) return;
    pushing = true;
    error = "";
    try {
      await api.retryPush(detail.id);
    } catch (e) {
      error = errText(e);
    } finally {
      pushing = false;
      await loadDetail();
    }
  }

  function title(s: Summary) {
    return s.kind === "daily" ? "每日摘要" : "手动总结";
  }

  function push(s: Summary): { cls: string; text: string } | null {
    if (s.status !== "done" || !s.push_status) return null;
    if (s.push_status === "sent") return { cls: "ok", text: "已推送" };
    if (s.push_status === "off") return { cls: "plain", text: "未推送" };
    return { cls: "err", text: "推送失败" };
  }
</script>

<div class="page">
  <header class="top">
    <div>
      <h1>摘要</h1>
      <p class="lead small">每天 {status?.next_daily_at ? fmtTime(status.next_daily_at).split(" ")[1] : "17:00"} 自动生成并推送到 Telegram，也可以随时手动总结。</p>
    </div>
    <div class="row actions">
      <select class="input select" bind:value={range} aria-label="总结的时间范围" disabled={busy}>
        <option value="since_last">从上一份每日摘要到现在</option>
        <option value="6">最近 6 小时</option>
        <option value="24">最近 24 小时</option>
      </select>
      <button class="btn" onclick={summarize} disabled={busy}>
        {#if status?.job}<span class="spinner white" aria-hidden="true"></span>总结中…{:else if status?.manual_pending}已排队{:else}立即总结{/if}
      </button>
    </div>
  </header>

  {#if error}<div class="error banner">{error}</div>{/if}
  {#if notice}<div class="note banner">{notice}</div>{/if}

  {#if enabledCount === 0}
    <div class="empty">
      <div class="empty-card stack">
        <div>
          <h2>先选择要总结的群</h2>
          <p class="lead">到“群组”页面勾选你想关注的群。勾选后软件会在后台自动同步它们的消息，每天按时帮你总结。</p>
        </div>
        <button class="btn" onclick={onGoGroups}>去选择群组</button>
      </div>
    </div>
  {:else if list && list.length === 0}
    <div class="empty">
      <div class="empty-card stack">
        <div>
          <h2>还没有摘要</h2>
          <p class="lead">
            第一份每日摘要会在 {status?.next_daily_at ? fmtTime(status.next_daily_at) : "下一个推送时间"} 生成。
            想现在就看，点右上角的“立即总结”。
          </p>
        </div>
      </div>
    </div>
  {:else if list}
    <div class="split">
      <ul class="list" aria-label="摘要列表">
        {#each list as s (s.id)}
          {@const p = push(s)}
          <li>
            <button class="item" class:active={s.id === selectedId} onclick={() => select(s.id)}>
              <div class="item-top">
                <span class="item-title">{title(s)}</span>
                {#if s.status === "running"}
                  <span class="tag busy">生成中</span>
                {:else if s.status === "failed"}
                  <span class="tag err">失败</span>
                {:else if p}
                  <span class="tag {p.cls}">{p.text}</span>
                {/if}
              </div>
              <div class="item-sub">{fmtTime(s.period_end)}</div>
              {#if s.status === "done"}
                <div class="item-sub">{s.chat_count} 个群 · 保留 {s.kept_count}/{s.message_count} 条</div>
              {/if}
            </button>
          </li>
        {/each}
      </ul>

      <article class="detail">
        {#if detail}
          <div class="detail-head">
            <div>
              <div class="eyebrow">{title(detail)}</div>
              <div class="period">{fmtPeriod(detail.period_start, detail.period_end)}</div>
            </div>
            <div class="row tools">
              {#if detail.status === "done"}
                {@const p = push(detail)}
                {#if p?.cls === "err"}
                  <button class="btn secondary sm" onclick={retryPush} disabled={pushing}>{pushing ? "推送中…" : "重新推送"}</button>
                {:else if p?.cls === "plain"}
                  <button class="btn secondary sm" onclick={retryPush} disabled={pushing}>{pushing ? "推送中…" : "推送到 Telegram"}</button>
                {/if}
                <button class="btn secondary sm" onclick={copy}>{copied ? "已复制" : "复制"}</button>
              {/if}
              {#if detail.status !== "running"}
                <button class="btn secondary sm danger" onclick={remove}>{confirmDelete ? "确认删除" : "删除"}</button>
              {/if}
            </div>
          </div>

          {#if detail.status === "running"}
            <div class="running">
              <span class="spinner" aria-hidden="true"></span>
              <div>
                <div class="running-title">{status?.job ?? "正在生成…"}</div>
                <div class="lead small">Hermes 一般需要 1–5 分钟。可以先关掉窗口，软件会在后台继续，完成后推送给你。</div>
              </div>
            </div>
          {:else if detail.status === "failed"}
            <div class="error">
              <strong>这次没有生成成功。</strong><br />{detail.error}
              {#if detail.kind === "daily"}<br />每日摘要会在 15 分钟后自动重试。{/if}
            </div>
          {:else}
            {#if detail.push_status?.startsWith("failed:")}
              <div class="error push-err">推送失败：{detail.push_status.slice(7)}</div>
            {/if}
            <Markdown source={detail.content ?? ""} />
          {/if}
        {/if}
      </article>
    </div>
  {:else}
    <div class="empty"><span class="spinner"></span></div>
  {/if}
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
    padding: 22px 28px 16px;
  }
  h1 {
    margin: 0 0 4px;
    font-size: 22px;
  }
  h2 {
    margin: 0 0 8px;
    font-size: 19px;
  }
  .small {
    font-size: 13px;
  }
  .actions {
    flex: none;
  }
  .select {
    width: auto;
    height: 40px;
    font-size: 14px;
    padding: 0 10px;
  }
  .actions .btn {
    height: 40px;
    display: flex;
    align-items: center;
    gap: 8px;
    white-space: nowrap;
  }
  .spinner.white {
    width: 14px;
    height: 14px;
    border-color: rgba(255, 255, 255, 0.4);
    border-top-color: #fff;
  }
  .banner {
    margin: 0 28px 12px;
  }
  .empty {
    flex: 1;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 28px;
  }
  .empty-card {
    max-width: 420px;
    align-items: flex-start;
  }
  .split {
    flex: 1;
    min-height: 0;
    display: flex;
    border-top: 1px solid var(--line);
  }
  .list {
    width: 230px;
    flex: none;
    margin: 0;
    padding: 8px;
    list-style: none;
    overflow-y: auto;
    border-right: 1px solid var(--line);
    box-sizing: border-box;
  }
  .item {
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 10px 12px;
    border: 0;
    border-radius: 8px;
    background: none;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .item:hover {
    background: #eceef2;
  }
  .item.active {
    background: #fff;
    box-shadow: 0 0 0 1px var(--line-2);
  }
  .item-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .item-title {
    font-size: 14px;
    font-weight: 600;
  }
  .item-sub {
    font-size: 12px;
    color: var(--muted);
  }
  .tag {
    flex: none;
    font-size: 11px;
    border-radius: 99px;
    padding: 1px 8px;
    background: #eef0f3;
    color: var(--muted);
  }
  .tag.ok {
    background: var(--ok-soft);
    color: var(--ok);
  }
  .tag.err {
    background: var(--err-soft);
    color: var(--err);
  }
  .tag.busy {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .detail {
    flex: 1;
    min-width: 0;
    overflow-y: auto;
    padding: 20px 28px 40px;
    background: #fff;
  }
  .detail-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 14px;
  }
  .period {
    font-size: 13px;
    color: var(--muted);
    margin-top: 2px;
  }
  .tools {
    flex: none;
    gap: 8px;
  }
  .btn.sm {
    height: 32px;
    padding: 0 12px;
    font-size: 13px;
    font-weight: 500;
  }
  .btn.danger:hover {
    color: var(--err);
  }
  .running {
    display: flex;
    gap: 14px;
    align-items: flex-start;
    padding: 18px;
    border-radius: 12px;
    background: var(--accent-soft);
  }
  .running-title {
    font-weight: 600;
    margin-bottom: 4px;
  }
  .push-err {
    margin-bottom: 12px;
  }
</style>

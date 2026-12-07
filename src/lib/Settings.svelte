<script lang="ts">
  // “设置”页：推送时间、推送开关、过滤规则、给 Hermes 的额外要求、Hermes 位置、代理、开机自启。
  import { onMount } from "svelte";
  import { api, errText, type SettingsView } from "./api";
  import ProxyDialog from "./ProxyDialog.svelte";

  let view = $state<SettingsView | null>(null);
  let keywords = $state("");
  let senders = $state("");
  let error = $state("");
  let saved = $state(false);
  let saving = $state(false);
  let showProxy = $state(false);
  let hermesInfo = $state("");
  let hermesErr = $state("");
  let checking = $state(false);
  let pushMsg = $state("");
  let pushErr = $state("");
  let pushing = $state(false);

  const toList = (s: string) =>
    s
      .split(/[\n,，]/)
      .map((x) => x.trim())
      .filter(Boolean);

  async function load() {
    view = await api.getSettings();
    keywords = view.form.filter.blocked_keywords.join("\n");
    senders = view.form.filter.blocked_senders.join("\n");
  }

  onMount(() => {
    load().catch((e) => (error = errText(e)));
  });

  async function save(e: Event) {
    e.preventDefault();
    if (!view) return;
    saving = true;
    error = "";
    try {
      const form = $state.snapshot(view.form);
      form.filter.blocked_keywords = toList(keywords);
      form.filter.blocked_senders = toList(senders);
      form.filter.min_chars = Math.max(0, Math.min(50, Number(form.filter.min_chars) || 0));
      await api.saveSettings(form);
      await load();
      saved = true;
      setTimeout(() => (saved = false), 2500);
    } catch (err) {
      error = errText(err);
    } finally {
      saving = false;
    }
  }

  async function toggleAutostart() {
    if (!view) return;
    try {
      view.autostart = await api.setAutostart(!view.autostart);
    } catch (e) {
      error = errText(e);
    }
  }

  async function checkHermes() {
    checking = true;
    hermesInfo = "";
    hermesErr = "";
    try {
      hermesInfo = await api.checkHermes();
    } catch (e) {
      hermesErr = errText(e);
    } finally {
      checking = false;
    }
  }

  async function testPush() {
    pushing = true;
    pushMsg = "";
    pushErr = "";
    try {
      await api.testPush();
      pushMsg = "已发送，去 Telegram 看看有没有收到。";
    } catch (e) {
      pushErr = errText(e);
    } finally {
      pushing = false;
    }
  }
</script>

<div class="page">
  <header class="top">
    <h1>设置</h1>
  </header>

  {#if view}
    <form class="scroll" onsubmit={save}>
      <section class="card">
        <h2>每日摘要</h2>
        <div class="grid">
          <label for="time">每天几点总结</label>
          <div>
            <input id="time" type="time" class="input time" bind:value={view.form.summary_time} required />
            <p class="hint">总结“上一份每日摘要之后”到这个时间点的消息。如果那时电脑关着或没网，开机联网后会自动补上。</p>
          </div>

          <span class="label">推送到 Telegram</span>
          <div class="checks">
            <label class="check"><input type="checkbox" bind:checked={view.form.push_enabled} />每日摘要生成后推送给我</label>
            <label class="check" class:disabled={!view.form.push_enabled}>
              <input type="checkbox" bind:checked={view.form.push_manual} disabled={!view.form.push_enabled} />“立即总结”的结果也推送
            </label>
            <p class="hint">通过 Hermes 已经配置好的 Telegram 机器人发送。</p>
          </div>
        </div>
      </section>

      <section class="card">
        <h2>过滤规则</h2>
        <p class="hint top-hint">这是第一层过滤，先用规则去掉明显的水消息；剩下的再交给 Hermes 判断哪些值得写进摘要。</p>
        <div class="grid">
          <span class="label">自动去掉</span>
          <div class="checks">
            <label class="check"><input type="checkbox" bind:checked={view.form.filter.exclude_bots} />机器人发的消息</label>
            <label class="check"><input type="checkbox" bind:checked={view.form.filter.drop_noise} />“哈哈”“666”“收到”、纯表情这类没信息量的消息</label>
            <label class="check inline">
              少于
              <input type="number" min="0" max="50" class="input num" bind:value={view.form.filter.min_chars} aria-label="最少字数" />
              个字的消息
            </label>
          </div>

          <label for="kw">屏蔽关键词</label>
          <div>
            <textarea id="kw" class="input area" rows="3" bind:value={keywords} placeholder={"每行一个，例如：\n免费领取\n加我私聊"}></textarea>
            <p class="hint">含有这些词的消息会被直接去掉（常用来去广告）。</p>
          </div>

          <label for="snd">屏蔽发言人</label>
          <div>
            <textarea id="snd" class="input area" rows="2" bind:value={senders} placeholder="每行一个：名字或 @用户名"></textarea>
          </div>
        </div>
      </section>

      <section class="card">
        <h2>给 Hermes 的额外要求</h2>
        <textarea class="input area" rows="3" bind:value={view.form.extra_prompt} placeholder="可选。例如：重点关注价格变化和活动时间；技术讨论写得详细一些。"></textarea>
      </section>

      <div class="save-bar">
        {#if error}<div class="error">{error}</div>{/if}
        <button type="submit" class="btn" disabled={saving}>{saving ? "保存中…" : saved ? "已保存 ✓" : "保存设置"}</button>
      </div>

      <section class="card">
        <h2>Hermes</h2>
        <div class="grid">
          <span class="label">位置</span>
          <div>
            <div class="mono">{view.hermes_found ?? "没有自动找到 hermes.exe"}</div>
            <input class="input" placeholder="自动查找（一般不用填）" bind:value={view.form.hermes_path} aria-label="hermes.exe 的位置" />
            <p class="hint">填了之后记得点“保存设置”。</p>
          </div>
          <span class="label">检查</span>
          <div class="stack-sm">
            <div class="row">
              <button type="button" class="btn secondary sm" onclick={checkHermes} disabled={checking}>{checking ? "检查中…" : "检查 Hermes 能否运行"}</button>
              <button type="button" class="btn secondary sm" onclick={testPush} disabled={pushing}>{pushing ? "发送中…" : "发一条测试推送"}</button>
            </div>
            {#if hermesInfo}<div class="ok-box mono">{hermesInfo}</div>{/if}
            {#if hermesErr}<div class="error">{hermesErr}</div>{/if}
            {#if pushMsg}<div class="ok-box">{pushMsg}</div>{/if}
            {#if pushErr}<div class="error">{pushErr}</div>{/if}
          </div>
        </div>
      </section>

      <section class="card">
        <h2>运行</h2>
        <div class="grid">
          <span class="label">开机自启</span>
          <div>
            <label class="check"><input type="checkbox" checked={view.autostart} onchange={toggleAutostart} />开机后在后台自动运行（不弹窗口）</label>
            <p class="hint">关掉窗口时软件不会退出，而是留在右下角托盘里继续同步和定时总结。要彻底退出，右键托盘图标选“退出”。</p>
          </div>

          <span class="label">网络代理</span>
          <div class="row center">
            <span class="mono">{view.proxy_url ?? "直连（不用代理）"}</span>
            <button type="button" class="link" onclick={() => (showProxy = true)}>修改</button>
          </div>

          <span class="label">数据位置</span>
          <div class="mono small">{view.data_dir}</div>
        </div>
      </section>
    </form>
  {:else if error}
    <div class="error banner">{error}</div>
  {/if}
</div>

{#if showProxy && view}
  <ProxyDialog
    current={view.proxy_url}
    onClose={() => (showProxy = false)}
    onSaved={(url) => {
      if (view) view.proxy_url = url;
      showProxy = false;
    }}
  />
{/if}

<style>
  .page {
    height: 100%;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .top {
    padding: 22px 28px 12px;
  }
  h1 {
    margin: 0;
    font-size: 22px;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 0 28px 40px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .card {
    background: #fff;
    border: 1px solid var(--line);
    border-radius: 12px;
    padding: 18px 20px;
  }
  h2 {
    margin: 0 0 14px;
    font-size: 15px;
  }
  .grid {
    display: grid;
    grid-template-columns: 110px 1fr;
    gap: 16px 18px;
    align-items: start;
  }
  .grid > label,
  .label {
    font-size: 14px;
    font-weight: 600;
    padding-top: 8px;
  }
  .checks {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 6px;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 14px;
    color: var(--ink-2);
    cursor: pointer;
  }
  .check.disabled {
    color: var(--muted);
  }
  .check input[type="checkbox"] {
    width: 16px;
    height: 16px;
    accent-color: var(--accent);
  }
  .check.inline {
    cursor: default;
  }
  .input.time {
    width: 140px;
    height: 40px;
  }
  .input.num {
    width: 64px;
    height: 32px;
    padding: 0 8px;
  }
  .area {
    height: auto;
    padding: 10px 14px;
    resize: vertical;
    font-size: 14px;
    line-height: 1.6;
  }
  .grid .input:not(.time):not(.num) {
    height: 40px;
  }
  .grid .area {
    height: auto !important;
  }
  .hint {
    margin: 6px 0 0;
    font-size: 12px;
    line-height: 1.6;
    color: var(--muted);
  }
  .top-hint {
    margin: -6px 0 14px;
  }
  .save-bar {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 12px;
  }
  .save-bar .error {
    flex: 1;
  }
  .mono {
    font-family: Consolas, "Microsoft YaHei UI", monospace;
    font-size: 13px;
    color: var(--ink-2);
    word-break: break-all;
    white-space: pre-wrap;
    margin-bottom: 8px;
  }
  .mono.small {
    font-size: 12px;
    padding-top: 9px;
  }
  .row.center {
    align-items: center;
  }
  .row.center .mono {
    margin: 0;
  }
  .stack-sm {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .btn.sm {
    height: 36px;
    padding: 0 14px;
    font-size: 13px;
    font-weight: 500;
  }
  .ok-box {
    font-size: 13px;
    color: var(--ok);
    background: var(--ok-soft);
    border-radius: 10px;
    padding: 10px 14px;
    margin: 0;
  }
  .banner {
    margin: 0 28px;
  }
</style>

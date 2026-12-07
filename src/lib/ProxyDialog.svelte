<script lang="ts">
  // 代理设置弹窗：直连不通 Telegram 时使用。
  import { untrack } from "svelte";
  import { api, errText } from "./api";

  let {
    current,
    onClose,
    onSaved,
  }: { current: string | null; onClose: () => void; onSaved: (url: string | null) => void } = $props();

  let value = $state(untrack(() => current) ?? "");
  let busy = $state(false);
  let error = $state("");

  async function save(url: string | null) {
    busy = true;
    error = "";
    try {
      onSaved(await api.setProxy(url));
    } catch (e) {
      error = errText(e);
    } finally {
      busy = false;
    }
  }

  function submit(e: Event) {
    e.preventDefault();
    save(value);
  }
</script>

<div class="backdrop">
  <form class="dialog stack" onsubmit={submit} aria-labelledby="proxy-title">
    <div>
      <h2 id="proxy-title">网络代理</h2>
      <p class="lead">直连 Telegram 失败时，可以让软件通过本机的代理软件连接。</p>
    </div>
    <div class="field">
      <label for="proxy">SOCKS5 代理地址</label>
      <input id="proxy" class="input" placeholder="例如 127.0.0.1:7890" bind:value />
      <span class="hint">Clash / mihomo 默认通常是 127.0.0.1:7890，可在代理软件里查看“端口”。</span>
    </div>
    {#if error}<div class="error">{error}</div>{/if}
    <div class="row actions">
      {#if current}
        <button type="button" class="link" disabled={busy} onclick={() => save(null)}>不用代理，改为直连</button>
      {/if}
      <span class="spacer"></span>
      <button type="button" class="btn secondary" disabled={busy} onclick={onClose}>取消</button>
      <button type="submit" class="btn" disabled={busy}>保存</button>
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    background: rgba(22, 24, 29, 0.35);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    z-index: 10;
  }
  .dialog {
    width: 100%;
    max-width: 440px;
    background: #fff;
    border-radius: 14px;
    padding: 28px;
    box-shadow: 0 20px 50px rgba(22, 24, 29, 0.18);
  }
  h2 {
    margin: 0 0 6px;
    font-size: 20px;
  }
  .hint {
    font-size: 13px;
    color: var(--muted);
  }
  .actions {
    align-items: center;
  }
  .spacer {
    flex: 1;
  }
</style>

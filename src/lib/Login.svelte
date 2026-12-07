<script lang="ts">
  // 首次登录向导：填 API 凭证 → 扫码 / 手机号登录 →（两步验证）→ 完成。
  import { onDestroy, onMount, untrack } from "svelte";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { api, errText, type Account } from "./api";
  import ProxyDialog from "./ProxyDialog.svelte";

  type Step = "creds" | "qr" | "phone" | "code" | "password" | "done";

  let {
    startAt,
    proxyUrl,
    onDone,
  }: { startAt: "creds" | "qr"; proxyUrl: string | null; onDone: (a: Account) => void } = $props();

  let step = $state<Step>(untrack(() => startAt));
  let busy = $state(false);
  let error = $state("");

  let apiId = $state("");
  let apiHash = $state("");

  let qrSvg = $state("");
  let qrLeft = $state(0);
  let qrError = $state("");

  let countryCode = $state("+1");
  let phone = $state("");
  let code = $state("");
  let resendLeft = $state(0);

  let password = $state("");
  let showPassword = $state(false);
  let passwordHint = $state<string | null>(null);

  let account = $state<Account | null>(null);
  let proxy = $state(untrack(() => proxyUrl));
  let proxyOpen = $state(false);

  const stepNo = $derived(step === "creds" ? 0 : step === "done" ? 2 : 1);
  const steps = [
    { label: "填写 API 凭证", sub: "只需要一次" },
    { label: "登录 Telegram 账号", sub: "扫码或手机号" },
    { label: "完成", sub: "以后自动登录" },
  ];
  const fullPhone = $derived(phone.trim().startsWith("+") ? phone.trim() : `${countryCode} ${phone.trim()}`);

  const unlisteners: UnlistenFn[] = [];
  let ticker: ReturnType<typeof setInterval> | undefined;

  onMount(async () => {
    unlisteners.push(
      await listen<{ svg: string; expires_in: number }>("login://qr", (e) => {
        qrSvg = e.payload.svg;
        qrLeft = e.payload.expires_in;
        qrError = "";
      }),
      await listen<Account>("login://success", (e) => finish(e.payload)),
      await listen<{ hint: string | null }>("login://password-required", (e) => {
        passwordHint = e.payload.hint;
        go("password");
      }),
      await listen<{ message: string }>("login://error", (e) => {
        qrError = e.payload.message;
        qrSvg = "";
      }),
    );
    ticker = setInterval(() => {
      if (qrLeft > 0) qrLeft -= 1;
      if (resendLeft > 0) resendLeft -= 1;
    }, 1000);
    if (step === "qr") startQr();
  });

  onDestroy(() => {
    unlisteners.forEach((u) => u());
    clearInterval(ticker);
    api.qrCancel().catch(() => {});
  });

  function go(next: Step) {
    error = "";
    step = next;
  }

  async function run(action: () => Promise<void>) {
    busy = true;
    error = "";
    try {
      await action();
    } catch (e) {
      error = errText(e);
    } finally {
      busy = false;
    }
  }

  function finish(a: Account) {
    account = a;
    password = "";
    go("done");
  }

  // ----- 第 1 步 -----
  function saveCredentials(e: Event) {
    e.preventDefault();
    run(async () => {
      await api.saveCredentials(apiId, apiHash);
      go("qr");
      await startQr();
    });
  }

  // ----- 扫码 -----
  async function startQr() {
    qrSvg = "";
    qrError = "";
    try {
      await api.qrStart();
    } catch (e) {
      qrError = errText(e);
    }
  }

  async function switchToPhone() {
    await api.qrCancel().catch(() => {});
    go("phone");
  }

  // ----- 手机号 + 验证码 -----
  function sendCode(e?: Event) {
    e?.preventDefault();
    run(async () => {
      await api.sendCode(fullPhone);
      code = "";
      resendLeft = 60;
      go("code");
    });
  }

  function submitCode(e: Event) {
    e.preventDefault();
    run(async () => {
      const r = await api.submitCode(code);
      if (r.result === "done") finish(r.account);
      else {
        passwordHint = r.hint;
        go("password");
      }
    });
  }

  // ----- 两步验证 -----
  function submitPassword(e: Event) {
    e.preventDefault();
    run(async () => finish(await api.submitPassword(password)));
  }

  function proxySaved(url: string | null) {
    proxy = url;
    proxyOpen = false;
    if (step === "qr") startQr();
  }
</script>

<div class="layout">
  <aside>
    <div class="brand">
      <div class="logo" aria-hidden="true">
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round"><path d="M4 6h16M4 12h10M4 18h6" /></svg>
      </div>
      <div>
        <div class="brand-name">群聊摘要</div>
        <div class="brand-sub">首次设置</div>
      </div>
    </div>

    <ol class="steps">
      {#each steps as s, i}
        <li class:done={i < stepNo} class:now={i === stepNo}>
          <span class="dot">{i < stepNo ? "✓" : i + 1}</span>
          <span>
            <span class="step-label">{s.label}</span>
            <span class="step-sub">{s.sub}</span>
          </span>
        </li>
      {/each}
    </ol>

    <div class="aside-foot">
      <div class="privacy">
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><rect x="5" y="11" width="14" height="10" rx="2" /><path d="M8 11V7a4 4 0 0 1 8 0v4" /></svg>
        所有数据只保存在这台电脑上
      </div>
      <button class="link" onclick={() => (proxyOpen = true)}>
        {proxy ? `代理：${proxy.replace("socks5://", "")}` : "连不上 Telegram？设置代理"}
      </button>
    </div>
  </aside>

  <main>
    <div class="panel">
      {#if step === "creds"}
        <form class="stack" onsubmit={saveCredentials}>
          <div>
            <div class="eyebrow">第 1 步，共 3 步</div>
            <h1>填写 Telegram API 凭证</h1>
            <p class="lead">软件要用这两个值和 Telegram 服务器打招呼。只需要填这一次。</p>
          </div>
          <div class="field">
            <label for="apiId">api_id</label>
            <input id="apiId" class="input" placeholder="一串数字，例如 1234567" bind:value={apiId} autocomplete="off" />
          </div>
          <div class="field">
            <label for="apiHash">api_hash</label>
            <input id="apiHash" class="input" placeholder="32 位字母和数字" bind:value={apiHash} autocomplete="off" spellcheck="false" />
          </div>
          <div class="box">
            <div class="box-title">去哪儿拿？（约 2 分钟）</div>
            <div>1. 用浏览器打开 <button type="button" class="inline-link" onclick={() => openUrl("https://my.telegram.org/apps")}>my.telegram.org</button>，用手机号登录</div>
            <div>2. 进入「API development tools」</div>
            <div>3. 应用名随便填（如 mysummary），提交</div>
            <div>4. 把页面上的 App api_id 和 App api_hash 复制到这里</div>
          </div>
          {#if error}<div class="error">{error}</div>{/if}
          <button class="btn" type="submit" disabled={busy || !apiId || !apiHash}>{busy ? "保存中…" : "下一步"}</button>
        </form>
      {:else if step === "qr"}
        <div class="stack">
          <div>
            <div class="eyebrow">第 2 步，共 3 步</div>
            <h1>用手机扫码登录</h1>
            <p class="lead">和电脑版 Telegram 的登录方式一样，不用输验证码。</p>
          </div>
          <div class="qr-row">
            <div class="qr" role="img" aria-label="登录二维码">
              {#if qrSvg}
                {@html qrSvg}
              {:else if qrError}
                <span class="qr-placeholder">二维码生成失败</span>
              {:else}
                <span class="spinner"></span>
              {/if}
            </div>
            <div class="qr-steps">
              <div>1. 打开手机上的 Telegram</div>
              <div>2. 设置 → 设备 → 连接桌面设备</div>
              <div>3. 扫左边的二维码</div>
              {#if qrSvg}
                <div class="pill"><span class="pulse"></span>等待扫码 · {qrLeft} 秒后自动刷新</div>
              {/if}
            </div>
          </div>
          {#if qrError}
            <div class="error">{qrError}</div>
            <div class="row">
              <button class="btn" onclick={startQr}>重新生成二维码</button>
              {#if qrError.includes("api_id")}
                <button class="btn secondary" onclick={() => go("creds")}>回到第 1 步</button>
              {/if}
            </div>
          {/if}
          <button class="link" onclick={switchToPhone}>手机不在身边？改用手机号登录</button>
          <button class="link subtle" onclick={() => { api.qrCancel(); go("creds"); }}>修改 API 凭证</button>
        </div>
      {:else if step === "phone"}
        <form class="stack" onsubmit={sendCode}>
          <div>
            <div class="eyebrow">第 2 步，共 3 步</div>
            <h1>用手机号登录</h1>
            <p class="lead">填你 Telegram 账号绑定的手机号。</p>
          </div>
          <div class="field">
            <label for="phone">手机号</label>
            <div class="row">
              <select class="input cc" aria-label="国家或地区代码" bind:value={countryCode}>
                <option value="+1">+1 美/加</option>
                <option value="+86">+86 中国</option>
                <option value="+852">+852 香港</option>
                <option value="+853">+853 澳门</option>
                <option value="+886">+886 台湾</option>
                <option value="+44">+44 英国</option>
                <option value="+81">+81 日本</option>
                <option value="+65">+65 新加坡</option>
              </select>
              <input id="phone" class="input" placeholder="例如 415 555 0132" bind:value={phone} autocomplete="tel" />
            </div>
          </div>
          <div class="note">验证码会发到你手机上的 <b>Telegram App 里</b>，不是短信，记得打开 App 看。</div>
          {#if error}<div class="error">{error}</div>{/if}
          <button class="btn" type="submit" disabled={busy || !phone.trim()}>{busy ? "发送中…" : "发送验证码"}</button>
          <button type="button" class="link" onclick={() => { go("qr"); startQr(); }}>改用扫码登录</button>
        </form>
      {:else if step === "code"}
        <form class="stack" onsubmit={submitCode}>
          <div>
            <div class="eyebrow">第 2 步，共 3 步</div>
            <h1>输入验证码</h1>
            <p class="lead">验证码已发到 {fullPhone} 的 Telegram App，发件人是官方账号「Telegram」。</p>
          </div>
          <div class="field">
            <label for="code">验证码</label>
            <input id="code" class="input code" inputmode="numeric" maxlength="8" placeholder="• • • • •" bind:value={code} autocomplete="one-time-code" />
          </div>
          {#if error}<div class="error">{error}</div>{/if}
          <button class="btn" type="submit" disabled={busy || !code.trim()}>{busy ? "登录中…" : "登录"}</button>
          <div class="row">
            <button type="button" class="link" disabled={busy || resendLeft > 0} onclick={() => sendCode()}>
              {resendLeft > 0 ? `没收到？${resendLeft} 秒后可重新发送` : "没收到？重新发送"}
            </button>
            <button type="button" class="link" onclick={() => go("phone")}>改手机号</button>
          </div>
        </form>
      {:else if step === "password"}
        <form class="stack" onsubmit={submitPassword}>
          <div>
            <div class="eyebrow">第 2 步，共 3 步</div>
            <h1>输入两步验证密码</h1>
            <p class="lead">你的账号开了两步验证。这是你自己设置的密码，不是刚才的验证码。</p>
          </div>
          <div class="field">
            <label for="pwd">密码</label>
            <div class="row">
              <input id="pwd" class="input" type={showPassword ? "text" : "password"} bind:value={password} autocomplete="current-password" />
              <button type="button" class="link toggle" onclick={() => (showPassword = !showPassword)}>{showPassword ? "隐藏" : "显示"}</button>
            </div>
            {#if passwordHint}<span class="hint">密码提示：{passwordHint}</span>{/if}
          </div>
          {#if error}<div class="error">{error}</div>{/if}
          <button class="btn" type="submit" disabled={busy || !password}>{busy ? "验证中…" : "确认"}</button>
        </form>
      {:else if step === "done" && account}
        <div class="stack">
          <div class="success-icon" aria-hidden="true">
            <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>
          </div>
          <div>
            <div class="eyebrow ok">第 3 步，共 3 步</div>
            <h1>登录成功</h1>
            <p class="lead">已登录为 {account.name}{account.username ? `（@${account.username}）` : ""}</p>
          </div>
          <div class="box">
            <div>· 登录状态已加密存在这台电脑上，以后打开会自动登录</div>
            <div>· 手机上会收到“新设备登录”的提醒，这是正常的</div>
            <div>· 想换号或退出：在主界面右上角退出登录</div>
          </div>
          <button class="btn" onclick={() => account && onDone(account)}>进入软件</button>
        </div>
      {/if}
    </div>
  </main>
</div>

{#if proxyOpen}
  <ProxyDialog current={proxy} onClose={() => (proxyOpen = false)} onSaved={proxySaved} />
{/if}

<style>
  .layout {
    min-height: 100vh;
    display: flex;
  }
  aside {
    width: 280px;
    flex: none;
    box-sizing: border-box;
    background: #fff;
    border-right: 1px solid var(--line);
    padding: 28px 24px;
    display: flex;
    flex-direction: column;
    gap: 36px;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .logo {
    width: 34px;
    height: 34px;
    border-radius: 9px;
    background: var(--accent);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .brand-name {
    font-size: 15px;
    font-weight: 700;
  }
  .brand-sub {
    font-size: 12px;
    color: var(--muted);
  }
  .steps {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 22px;
  }
  .steps li {
    display: flex;
    gap: 14px;
    align-items: flex-start;
    color: var(--muted);
  }
  .dot {
    width: 28px;
    height: 28px;
    flex: none;
    box-sizing: border-box;
    border-radius: 50%;
    border: 1.5px solid var(--line-2);
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 13px;
    font-weight: 600;
  }
  .now .dot {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .done .dot {
    border-color: var(--accent);
    background: var(--accent);
    color: #fff;
  }
  .step-label {
    display: block;
    font-size: 14px;
    font-weight: 600;
  }
  .now .step-label,
  .done .step-label {
    color: var(--ink);
  }
  .step-sub {
    display: block;
    font-size: 12px;
    margin-top: 3px;
  }
  .aside-foot {
    margin-top: auto;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .privacy {
    display: flex;
    gap: 8px;
    align-items: center;
    font-size: 12px;
    color: var(--muted);
  }
  .aside-foot .link {
    font-size: 13px;
    text-align: left;
  }
  main {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 40px 32px;
    overflow-y: auto;
  }
  .panel {
    width: 100%;
    max-width: 460px;
  }
  .box-title {
    font-weight: 600;
    color: var(--ink);
    margin-bottom: 6px;
  }
  .inline-link {
    border: 0;
    padding: 0;
    background: none;
    font: inherit;
    color: var(--accent);
    cursor: pointer;
    text-decoration: underline;
  }
  .qr-row {
    display: flex;
    gap: 24px;
    align-items: center;
    flex-wrap: wrap;
  }
  .qr {
    width: 200px;
    height: 200px;
    box-sizing: border-box;
    padding: 12px;
    background: #fff;
    border: 1px solid var(--line);
    border-radius: 12px;
    display: flex;
    align-items: center;
    justify-content: center;
    flex: none;
  }
  .qr :global(svg) {
    width: 100%;
    height: 100%;
  }
  .qr-placeholder {
    font-size: 13px;
    color: var(--muted);
  }
  .qr-steps {
    flex: 1 1 180px;
    font-size: 14px;
    line-height: 1.9;
    color: var(--ink-2);
  }
  .pill {
    margin-top: 10px;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    color: var(--muted);
    background: #eef0f3;
    border-radius: 99px;
    padding: 2px 12px;
  }
  .pulse {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--accent);
    animation: pulse 1.4s ease-in-out infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.3;
    }
  }
  .link.subtle {
    color: var(--muted);
    font-size: 13px;
    margin-top: -12px;
  }
  .cc {
    width: 130px;
    flex: none;
  }
  .code {
    font-size: 22px;
    letter-spacing: 10px;
    text-align: center;
    height: 56px;
  }
  .toggle {
    flex: none;
    padding: 0 8px;
  }
  .hint {
    font-size: 13px;
    color: var(--muted);
  }
  .success-icon {
    width: 52px;
    height: 52px;
    border-radius: 50%;
    background: var(--ok-soft);
    color: var(--ok);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .eyebrow.ok {
    color: var(--ok);
  }
  @media (max-width: 760px) {
    .layout {
      flex-direction: column;
    }
    aside {
      width: auto;
      border-right: 0;
      border-bottom: 1px solid var(--line);
    }
  }
</style>

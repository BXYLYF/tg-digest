<script lang="ts">
  // 入口：根据登录状态决定显示“登录向导”还是“主界面”。
  import { onMount } from "svelte";
  import { api, type AuthStatus } from "$lib/api";
  import Home from "$lib/Home.svelte";
  import Login from "$lib/Login.svelte";

  let status = $state<AuthStatus | null>(null);

  async function refresh() {
    status = await api.status();
  }

  onMount(refresh);
</script>

{#if !status}
  <div class="boot"><span class="spinner"></span></div>
{:else if status.stage === "logged_in" && status.account}
  <Home account={status.account} onLogout={refresh} />
{:else}
  <Login
    startAt={status.stage === "need_login" ? "qr" : "creds"}
    proxyUrl={status.proxy_url}
    onDone={(account) => status && (status = { ...status, stage: "logged_in", account })}
  />
{/if}

<style>
  .boot {
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
  }
</style>

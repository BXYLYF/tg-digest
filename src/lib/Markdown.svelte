<script lang="ts" module>
  import MarkdownIt from "markdown-it";

  // html: false —— 摘要里如果混进了 HTML 代码，只当普通文字显示，不会被执行。
  const md = new MarkdownIt({ html: false, linkify: true, breaks: true });
</script>

<script lang="ts">
  // 把 Hermes 写的 Markdown 摘要显示成排好版的文字。点击链接用系统浏览器打开。
  import { openUrl } from "@tauri-apps/plugin-opener";

  let { source }: { source: string } = $props();

  const html = $derived(md.render(source));

  function onclick(e: MouseEvent) {
    const a = (e.target as HTMLElement | null)?.closest("a");
    if (!a) return;
    e.preventDefault();
    const href = a.getAttribute("href") ?? "";
    if (/^https?:\/\//i.test(href)) openUrl(href);
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="md" {onclick}>{@html html}</div>

<style>
  .md {
    font-size: 15px;
    line-height: 1.75;
    color: var(--ink-2);
    word-break: break-word;
  }
  .md :global(h1) {
    font-size: 22px;
    margin: 0 0 6px;
    color: var(--ink);
  }
  .md :global(h2) {
    font-size: 17px;
    margin: 26px 0 8px;
    padding-bottom: 6px;
    border-bottom: 1px solid var(--line);
    color: var(--ink);
  }
  .md :global(h3) {
    font-size: 15px;
    margin: 18px 0 6px;
    color: var(--ink);
  }
  .md :global(blockquote) {
    margin: 0 0 8px;
    padding: 0;
    color: var(--muted);
    font-size: 13px;
  }
  .md :global(blockquote p) {
    margin: 0;
  }
  .md :global(ul),
  .md :global(ol) {
    margin: 6px 0;
    padding-left: 22px;
  }
  .md :global(li) {
    margin: 4px 0;
  }
  .md :global(li::marker) {
    color: var(--muted);
  }
  .md :global(p) {
    margin: 8px 0;
  }
  .md :global(a) {
    color: var(--accent);
    text-decoration: none;
    cursor: pointer;
  }
  .md :global(a:hover) {
    text-decoration: underline;
  }
  .md :global(strong) {
    color: var(--ink);
  }
  .md :global(code) {
    font-family: Consolas, monospace;
    font-size: 13px;
    background: #eef0f3;
    border-radius: 4px;
    padding: 1px 5px;
  }
  .md :global(table) {
    border-collapse: collapse;
    margin: 10px 0;
    font-size: 14px;
  }
  .md :global(th),
  .md :global(td) {
    border: 1px solid var(--line);
    padding: 6px 10px;
    text-align: left;
  }
  .md :global(hr) {
    border: 0;
    border-top: 1px solid var(--line);
    margin: 18px 0;
  }
</style>

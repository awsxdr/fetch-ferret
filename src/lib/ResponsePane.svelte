<script lang="ts">
  import CodeEditor from "./CodeEditor.svelte";
  import type { Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();
  let section = $state<"Body" | "Headers">("Body");

  const formatted = $derived.by(() => {
    const body = tab.response?.body ?? "";
    // Only for display. Very large bodies are left as they arrived.
    if (body.length < 1_000_000) {
      try {
        return { text: JSON.stringify(JSON.parse(body), null, 2), language: "json" };
      } catch {
        /* not JSON */
      }
    }
    return { text: body, language: "text" };
  });

  function size(bytes: number) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  }
</script>

{#if tab.sending}
  <p class="empty">Sending…</p>
{:else if tab.sendError}
  <pre class="error">{tab.sendError}</pre>
{:else if tab.response}
  {@const r = tab.response}
  <div class="summary">
    <strong class:ok={r.status < 400} class:bad={r.status >= 400}>{r.status} {r.statusText}</strong>
    <span>{r.durationMs} ms</span>
    <span>{size(r.size)}</span>
    <nav>
      <button class:selected={section === "Body"} onclick={() => (section = "Body")}>Body</button>
      <button class:selected={section === "Headers"} onclick={() => (section = "Headers")}>
        Headers ({r.headers.length})
      </button>
    </nav>
  </div>
  {#if section === "Headers"}
    <div class="headers">
      <table>
        <tbody>
          {#each r.headers as [name, value], i (i)}
            <tr><th>{name}</th><td>{value}</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else if r.binary}
    <p class="empty">Binary response, {size(r.size)}.</p>
  {:else}
    {#if r.truncated}<p class="note">Showing the first 2 MB of {size(r.size)}.</p>{/if}
    {#key r}
      <CodeEditor value={formatted.text} language={formatted.language} readonly />
    {/key}
  {/if}
{:else}
  <p class="empty">Press Send or Ctrl+Enter to see a response.</p>
{/if}

<style>
  .summary {
    display: flex;
    gap: 14px;
    align-items: center;
    margin-bottom: 8px;
  }
  .ok {
    color: #2e9e5b;
  }
  .bad,
  .error {
    color: #d14b4b;
  }
  nav {
    margin-left: auto;
  }
  nav button {
    border-color: transparent;
    background: none;
  }
  nav button.selected {
    background: var(--hover);
  }
  .empty,
  .note {
    color: var(--muted);
    margin: 0 0 8px;
  }
  .error {
    white-space: pre-wrap;
    margin: 0;
    font-family: var(--mono);
    overflow: auto;
  }
  .headers {
    overflow: auto;
    flex: 1;
    min-height: 0;
  }
  table {
    border-collapse: collapse;
    font-family: var(--mono);
    font-size: 12px;
  }
  th,
  td {
    text-align: left;
    vertical-align: top;
    padding: 3px 12px 3px 0;
  }
  th {
    color: var(--muted);
    font-weight: 500;
  }
  td {
    word-break: break-all;
  }
</style>

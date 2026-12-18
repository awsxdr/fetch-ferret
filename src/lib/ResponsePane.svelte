<script lang="ts">
  import CodeEditor from "./CodeEditor.svelte";
  import ConsoleView from "./ConsoleView.svelte";
  import StreamPane from "./StreamPane.svelte";
  import TestsView from "./TestsView.svelte";
  import { api } from "./api";
  import { store, type Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();
  let chosen = $state<"Body" | "Headers" | "Tests" | "Console" | "History">("Body");

  // What this request has sent since the app started.
  const sent = $derived(store.histories[tab.path] ?? []);

  const passed = $derived(tab.tests.filter((t) => t.passed).length);
  const failed = $derived(tab.tests.length - passed);

  const available = $derived([
    ...(tab.response ? (["Body", "Headers"] as const) : []),
    ...(tab.tests.length ? (["Tests"] as const) : []),
    ...(tab.console.length ? (["Console"] as const) : []),
    ...(sent.length ? (["History"] as const) : []),
  ]);
  // The tab the user picked, unless the latest run has nothing to show there.
  const section = $derived(available.includes(chosen) ? chosen : available[0]);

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

  const time = (at: number) =>
    new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });

  function size(bytes: number) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  }
</script>

{#if tab.draft.kind !== "http"}
  <StreamPane {tab} />
{:else if tab.sending}
  <p class="empty">Sending…</p>
{:else if tab.response || tab.sendError || tab.tests.length || tab.console.length || sent.length}
  <div class="summary">
    {#if tab.response}
      {@const r = tab.response}
      <strong class:ok={r.status < 400} class:bad={r.status >= 400}>
        {r.status}
        {r.statusText}
      </strong>
      <span>{r.durationMs} ms</span>
      <span>{size(r.size)}</span>
    {:else if tab.sendError || tab.tests.length || tab.console.length}
      <strong class="bad">No response</strong>
    {/if}
    <nav>
      {#each available as name (name)}
        <button class:selected={section === name} onclick={() => (chosen = name)}>
          {#if name === "Headers"}
            Headers ({tab.response?.headers.length})
          {:else if name === "Tests"}
            Tests
            <span class:ok={failed === 0} class:bad={failed > 0}>{passed}/{tab.tests.length}</span>
          {:else if name === "Console"}
            Console ({tab.console.length})
          {:else if name === "History"}
            History ({sent.length})
          {:else}
            {name}
          {/if}
        </button>
      {/each}
    </nav>
  </div>
  {#if tab.sendError}<pre class="error" role="alert">{tab.sendError}</pre>{/if}

  {#if section === "Headers" && tab.response}
    <div class="scroll">
      <table>
        <tbody>
          {#each tab.response.headers as [name, value], i (i)}
            <tr><th>{name}</th><td>{value}</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else if section === "Tests"}
    <TestsView tests={tab.tests} />
  {:else if section === "Console"}
    <ConsoleView lines={tab.console} />
  {:else if section === "History"}
    <div class="scroll" data-request-history>
      <p class="note">
        Everything this request has sent since the app started. Secrets are masked until you ask to
        see them.
        <button class="link" onclick={() => api.clearHistory(tab.path)}>Clear</button>
      </p>
      <ul class="sends">
        {#each sent as h (h.id)}
          <li>
            <button
              data-history={h.id}
              onclick={() => (store.dialog = { kind: "history", id: h.id })}
            >
              <span class="when">{time(h.at)}</span>
              <span
                class="status"
                class:ok={!h.failed && (h.status ?? 0) < 400}
                class:bad={h.failed || (h.status ?? 0) >= 400}
              >
                {h.failed ? "Failed" : h.status}
              </span>
              {#if h.durationMs !== null}<span class="muted">{h.durationMs} ms</span>{/if}
              {#if h.nested}<span class="muted">run by a script</span>{/if}
              <span class="url muted" title={h.url}>{h.url}</span>
            </button>
          </li>
        {/each}
      </ul>
    </div>
  {:else if tab.response}
    {@const r = tab.response}
    {#if r.binary}
      <p class="empty">Binary response, {size(r.size)}.</p>
    {:else}
      {#if r.truncated}<p class="note">Showing the first 2 MB of {size(r.size)}.</p>{/if}
      {#key r}
        <CodeEditor value={formatted.text} language={formatted.language} readonly />
      {/key}
    {/if}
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
    display: flex;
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
    margin: 0 0 8px;
    font-family: var(--mono);
    overflow: auto;
    max-height: 40%;
    flex-shrink: 0;
  }
  .scroll {
    overflow: auto;
    flex: 1;
    min-height: 0;
  }
  .link {
    border: 0;
    background: none;
    color: var(--accent);
    padding: 0 4px;
  }
  .sends {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .sends button {
    display: flex;
    gap: 12px;
    align-items: baseline;
    width: 100%;
    text-align: left;
    border: 0;
    border-radius: 0;
    background: none;
    padding: 4px 6px;
  }
  .sends button:hover {
    background: var(--hover);
  }
  .status {
    font: 600 12px var(--mono);
  }
  .muted {
    color: var(--muted);
    font-size: 12px;
  }
  .url {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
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

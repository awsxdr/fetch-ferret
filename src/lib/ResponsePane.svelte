<script lang="ts">
  import CodeEditor from "./CodeEditor.svelte";
  import type { Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();
  let chosen = $state<"Body" | "Headers" | "Tests" | "Console">("Body");

  const passed = $derived(tab.tests.filter((t) => t.passed).length);
  const failed = $derived(tab.tests.length - passed);

  const available = $derived([
    ...(tab.response ? (["Body", "Headers"] as const) : []),
    ...(tab.tests.length ? (["Tests"] as const) : []),
    ...(tab.console.length ? (["Console"] as const) : []),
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

  function size(bytes: number) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  }
</script>

{#if tab.sending}
  <p class="empty">Sending…</p>
{:else if tab.response || tab.sendError || tab.tests.length || tab.console.length}
  <div class="summary">
    {#if tab.response}
      {@const r = tab.response}
      <strong class:ok={r.status < 400} class:bad={r.status >= 400}>
        {r.status}
        {r.statusText}
      </strong>
      <span>{r.durationMs} ms</span>
      <span>{size(r.size)}</span>
    {:else}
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
    <ul class="scroll tests">
      {#each tab.tests as t, i (i)}
        <li class:fail={!t.passed}>
          <span class="mark" class:ok={t.passed} class:bad={!t.passed}>{t.passed ? "✓" : "✗"}</span>
          <div>
            <span data-test={t.name}>{t.name}</span>
            <span class="source">{t.script}</span>
            {#if !t.passed}<pre class="why">{t.message}</pre>{/if}
          </div>
        </li>
      {/each}
    </ul>
  {:else if section === "Console"}
    <div class="scroll console">
      {#each tab.console as line, i (i)}
        <div class="line {line.level}">
          <span class="source">{line.script}</span>
          <pre>{line.text}</pre>
        </div>
      {/each}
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
  .tests {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .tests li {
    display: flex;
    gap: 8px;
    padding: 3px 0;
  }
  .mark {
    font-weight: 700;
    width: 1.2em;
    flex-shrink: 0;
  }
  .source {
    color: var(--muted);
    font-size: 11px;
    margin-left: 8px;
  }
  pre {
    margin: 0;
    font-family: var(--mono);
    font-size: 12px;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .why {
    color: #d14b4b;
    margin-top: 2px;
  }
  .console {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    column-gap: 12px;
    align-content: start;
  }
  .console .line {
    display: contents;
  }
  .console .line .source,
  .console .line pre {
    padding: 2px 0;
    border-bottom: 1px solid var(--border);
  }
  .console .line .source {
    margin: 0;
  }
  .line.warn pre {
    color: #b8860b;
  }
  .line.error pre {
    color: #d14b4b;
  }
  .line.info pre,
  .line.debug pre {
    color: var(--muted);
  }
</style>

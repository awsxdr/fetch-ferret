<script lang="ts">
  import { api, type HistoryEntry } from "./api";
  import CodeEditor from "./CodeEditor.svelte";
  import Modal from "./Modal.svelte";
  import { store } from "./store.svelte";

  let { id }: { id: number } = $props();

  let entry = $state<HistoryEntry | null>(null);
  let revealed = $state(false);
  let error = $state<string | null>(null);
  let section = $state<"Request" | "Response">("Response");

  $effect(() => {
    const wanted = revealed;
    api.historyEntry(id, wanted).then(
      (found) => {
        entry = found;
        if (!found) error = "That request is no longer in the history.";
      },
      (e) => (error = String(e)),
    );
  });

  function pretty(body: string) {
    if (body.length > 1_000_000) return { text: body, language: "text" };
    try {
      return { text: JSON.stringify(JSON.parse(body), null, 2), language: "json" };
    } catch {
      return { text: body, language: "text" };
    }
  }

  async function reopen() {
    const request = await api.historySource(id);
    if (!request) return;
    store.newRequest(request.kind, request);
    store.dialog = null;
  }

  async function remove() {
    await api.deleteHistory(id);
    store.dialog = null;
  }

  const time = (at: number) => new Date(at).toLocaleString();
</script>

<Modal title="Request history" onclose={() => (store.dialog = null)} width={900}>
  {#if error}
    <p class="bad">{error}</p>
  {:else if entry}
    {@const r = entry.request}
    <div class="summary">
      <strong class="method">{r.method}</strong>
      <code class="url" title={r.url}>{r.url}</code>
      {#if entry.response}
        <strong class:ok={entry.response.status < 400} class:bad={entry.response.status >= 400}>
          {entry.response.status}
          {entry.response.statusText}
        </strong>
        <span>{entry.response.durationMs} ms</span>
      {:else}
        <strong class="bad">Failed</strong>
      {/if}
    </div>
    <div class="meta">
      {time(entry.at)} · {entry.environment ?? "Default"} environment
      {#if entry.nested}· run by a script{/if}
    </div>
    <div class="actions">
      <nav>
        {#each ["Response", "Request"] as const as name (name)}
          <button class:selected={section === name} onclick={() => (section = name)}>{name}</button>
        {/each}
      </nav>
      <button
        title={revealed
          ? "Hide secret values again"
          : "Show the real value of secrets in this request"}
        onclick={() => (revealed = !revealed)}
        data-reveal
      >
        {revealed ? "Hide secrets" : "Show secrets"}
      </button>
      <button title="Opens what was written, with {'{{variables}}'} unexpanded" onclick={reopen}>
        Open as new request
      </button>
      <button onclick={remove}>Delete</button>
    </div>
    {#if revealed}
      <p class="warn">Secret values are showing.</p>
    {/if}

    <div class="body">
      {#if section === "Request"}
        <h3>Headers</h3>
        {#if r.headers.length}
          <table>
            <tbody>
              {#each r.headers as h, i (i)}<tr><th>{h.name}</th><td>{h.value}</td></tr>{/each}
            </tbody>
          </table>
        {:else}
          <p class="muted">None.</p>
        {/if}
        {#if r.auth}
          <h3>Auth</h3>
          <table>
            <tbody>
              <tr><th>type</th><td>{r.auth.kind}</td></tr>
              {#each r.auth.fields as [name, value] (name)}<tr>
                  <th>{name}</th><td>{value}</td>
                </tr>{/each}
            </tbody>
          </table>
        {/if}
        {#if r.body && (r.body.content || r.body.fields.length)}
          <h3>Body</h3>
          {#if r.body.fields.length}
            <table>
              <tbody>
                {#each r.body.fields as f, i (i)}<tr><th>{f.name}</th><td>{f.value}</td></tr>{/each}
              </tbody>
            </table>
          {:else}
            {@const p = pretty(r.body.content)}
            <div class="code"><CodeEditor value={p.text} language={p.language} readonly /></div>
          {/if}
        {/if}
      {:else if entry.error}
        <p class="bad pre">{entry.error}</p>
      {:else if entry.response}
        {@const res = entry.response}
        {#if res.binary}
          <p class="muted">Binary response, {res.size} bytes.</p>
        {:else}
          {@const p = pretty(res.body)}
          <div class="code"><CodeEditor value={p.text} language={p.language} readonly /></div>
        {/if}
        <h3>Headers</h3>
        <table>
          <tbody>
            {#each res.headers as [name, value], i (i)}<tr>
                <th>{name}</th><td>{value}</td>
              </tr>{/each}
          </tbody>
        </table>
      {/if}
    </div>
  {/if}
</Modal>

<style>
  .summary {
    display: flex;
    gap: 12px;
    align-items: baseline;
  }
  .url {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--mono);
  }
  .meta {
    color: var(--muted);
    font-size: 12px;
  }
  .actions {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  nav {
    display: flex;
    margin-right: auto;
  }
  nav button {
    border-color: transparent;
    background: none;
  }
  nav button.selected {
    background: var(--hover);
  }
  .body {
    overflow: auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
    height: 52vh;
  }
  h3 {
    margin: 4px 0 0;
    font-size: 11px;
    font-weight: 600;
    color: var(--muted);
    text-transform: uppercase;
  }
  .code {
    display: flex;
    flex-direction: column;
    min-height: 160px;
    max-height: 100%;
    flex: 1;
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
    padding: 2px 12px 2px 0;
  }
  th {
    color: var(--muted);
    font-weight: 500;
    white-space: nowrap;
  }
  td {
    word-break: break-all;
  }
  .ok {
    color: #2e9e5b;
  }
  .bad {
    color: #d14b4b;
  }
  .warn {
    margin: 0;
    color: #c2571a;
    font-size: 12px;
  }
  .muted {
    color: var(--muted);
    margin: 0;
  }
  .pre {
    white-space: pre-wrap;
    font-family: var(--mono);
  }
</style>

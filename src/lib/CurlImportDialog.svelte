<script lang="ts">
  import { api, type CurlImport, type CurlShell } from "./api";
  import { shellName, shells } from "./curlShells";
  import Modal from "./Modal.svelte";
  import { store } from "./store.svelte";

  let text = $state("");
  /** How the command was written, or empty to work it out. */
  let chosen = $state<CurlShell | "">("");
  let result = $state<CurlImport | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const [command, shell] = [text, chosen];
    if (!command.trim()) {
      result = null;
      error = null;
      return;
    }
    let stale = false;
    const timer = setTimeout(async () => {
      try {
        const found = await api.parseCurl(command, shell || null);
        if (!stale) [result, error] = [found, null];
      } catch (e) {
        if (!stale) [result, error] = [null, String(e)];
      }
    }, 150);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  });

  function create() {
    if (!result) return;
    store.newRequest("http", result.request);
    store.dialog = null;
  }
</script>

<Modal title="New request from a curl command" onclose={() => (store.dialog = null)} width={760}>
  <p class="note">
    Paste a command from Bash, PowerShell or Command Prompt, or from your browser's "Copy as cURL".
    It's read here and never run.
  </p>
  <!-- svelte-ignore a11y_autofocus -->
  <textarea
    autofocus
    spellcheck="false"
    rows="9"
    aria-label="curl command"
    placeholder="curl https://api.example.com/orders -H 'Authorization: Bearer …'"
    bind:value={text}></textarea>
  <div class="row">
    <label>
      Written for
      <select aria-label="Shell" bind:value={chosen}>
        <option value="">Work it out</option>
        {#each shells as [value, label] (value)}
          <option {value}>{label}</option>
        {/each}
      </select>
    </label>
    {#if result}
      <span class="muted" data-curl-shell>Read as {shellName(result.shell)}.</span>
    {/if}
  </div>
  {#if error}<p class="bad" role="alert" data-curl-error>{error}</p>{/if}
  {#if result}
    <div class="found" data-curl-result>
      <strong>{result.request.method}</strong>
      <code title={result.request.url}>{result.request.url}</code>
      <span class="muted">
        {result.request.headers.length} header{result.request.headers.length === 1
          ? ""
          : "s"}{result.request.body ? `, ${result.request.body.kind} body` : ""}{result.request
          .auth
          ? `, ${result.request.auth.kind} auth`
          : ""}
      </span>
    </div>
    {#if result.notes.length}
      <ul class="notes" data-curl-notes>
        {#each result.notes as note (note)}<li>{note}</li>{/each}
      </ul>
    {/if}
  {/if}
  <div class="actions">
    <button class="primary" disabled={!result} onclick={create} data-curl-create>
      Create request
    </button>
    <button onclick={() => (store.dialog = null)}>Cancel</button>
  </div>
</Modal>

<style>
  .note,
  .muted {
    color: var(--muted);
    margin: 0;
  }
  textarea {
    font-family: var(--mono);
    font-size: 12px;
    resize: vertical;
  }
  .row {
    display: flex;
    gap: 12px;
    align-items: center;
  }
  .found {
    display: flex;
    gap: 10px;
    align-items: baseline;
    min-width: 0;
  }
  code {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .notes {
    margin: 0;
    padding-left: 18px;
    color: var(--muted);
    font-size: 12px;
    max-height: 22vh;
    overflow: auto;
  }
  .bad {
    color: #d14b4b;
    margin: 0;
  }
  .actions {
    display: flex;
    gap: 8px;
  }
</style>

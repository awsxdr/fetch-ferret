<script lang="ts">
  import { api, type CurlExport, type CurlShell } from "./api";
  import { defaultShell, rememberShell, setCommand, shells } from "./curlShells";
  import Modal from "./Modal.svelte";
  import { store } from "./store.svelte";

  const tab = store.active;

  let shell = $state<CurlShell>(defaultShell());
  let reveal = $state(false);
  let result = $state<CurlExport | null>(null);
  let error = $state<string | null>(null);
  let copied = $state(false);

  $effect(() => {
    if (!tab) return;
    const [chosen, withSecrets] = [shell, reveal];
    let stale = false;
    copied = false;
    api
      .exportCurl(tab.untitled ? null : tab.path, $state.snapshot(tab.draft), chosen, withSecrets)
      .then(
        (found) => {
          if (!stale) [result, error] = [found, null];
        },
        (e) => {
          if (!stale) [result, error] = [null, String(e)];
        },
      );
    return () => (stale = true);
  });

  function choose(next: CurlShell) {
    shell = next;
    rememberShell(next);
  }

  async function copy() {
    if (!result) return;
    await navigator.clipboard.writeText(result.command);
    copied = true;
  }
</script>

<Modal title="Copy as curl" onclose={() => (store.dialog = null)} width={760}>
  <div class="row">
    <label>
      For
      <select
        aria-label="Shell"
        value={shell}
        onchange={(e) => choose(e.currentTarget.value as CurlShell)}
      >
        {#each shells as [value, label] (value)}
          <option {value}>{label}</option>
        {/each}
      </select>
    </label>
    <label class="check">
      <input type="checkbox" bind:checked={reveal} data-curl-reveal />
      Include secret values
    </label>
  </div>
  {#if reveal}
    <p class="warn" data-curl-warning>
      The command has your real secrets in it. Don't paste it anywhere you wouldn't paste them.
    </p>
  {/if}
  {#if error}<p class="bad" role="alert" data-curl-error>{error}</p>{/if}
  {#if result}
    <pre data-curl-command>{result.command}</pre>
    {#if result.variables.length}
      <div class="vars" data-curl-variables>
        <p class="muted">
          The secrets aren't in the command. It reads them from environment variables, which you set
          before running it:
        </p>
        <pre class="small">{result.variables.map((v) => setCommand(shell, v)).join("\n")}</pre>
      </div>
    {/if}
    {#if result.notes.length}
      <ul class="notes" data-curl-notes>
        {#each result.notes as note (note)}<li>{note}</li>{/each}
      </ul>
    {/if}
  {/if}
  <div class="actions">
    <button class="primary" disabled={!result} onclick={copy} data-curl-copy>
      {copied ? "Copied" : "Copy"}
    </button>
    <button onclick={() => (store.dialog = null)}>Close</button>
  </div>
</Modal>

<style>
  .row {
    display: flex;
    gap: 16px;
    align-items: center;
  }
  .check {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  pre {
    margin: 0;
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
    font: 12px var(--mono);
    white-space: pre-wrap;
    word-break: break-all;
    max-height: 40vh;
    overflow: auto;
    user-select: text;
  }
  .small {
    max-height: 14vh;
  }
  .muted {
    color: var(--muted);
    margin: 0 0 6px;
  }
  .warn {
    color: #c2571a;
    margin: 0;
    font-size: 12px;
  }
  .notes {
    margin: 0;
    padding-left: 18px;
    color: var(--muted);
    font-size: 12px;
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

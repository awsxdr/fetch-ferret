<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";
  import { api, type PostmanImport, type PostmanReportItem } from "./api";
  import Modal from "./Modal.svelte";
  import { store } from "./store.svelte";

  let paths = $state<string[]>([]);
  let preview = $state<PostmanImport | null>(null);
  let destination = $state<string | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);

  const name = (path: string) => path.split(/[\\/]/).pop() ?? path;

  async function chooseFiles() {
    const chosen = await open({
      multiple: true,
      filters: [{ name: "Postman exports", extensions: ["json"] }],
    });
    if (!chosen?.length) return;
    paths = chosen;
    preview = null;
    error = null;
    try {
      preview = await api.postmanPreview(paths);
    } catch (e) {
      error = String(e);
    }
  }

  async function chooseFolder() {
    const chosen = await open({ directory: true });
    if (typeof chosen === "string") destination = chosen;
  }

  function start() {
    if (!destination) return;
    const [files, folder] = [paths, destination];
    store.confirmDiscard(store.tabs, async () => {
      busy = true;
      error = null;
      try {
        store.show(await api.postmanImport(files, folder));
        store.dialog = null;
      } catch (e) {
        error = String(e);
      } finally {
        busy = false;
      }
    });
  }

  const groups: [PostmanReportItem["kind"], string, string][] = [
    [
      "skipped",
      "Not imported",
      "These couldn't be converted, so they're missing from the project.",
    ],
    ["changed", "Changed", "These were imported, but not exactly as they were."],
    ["note", "Worth knowing", ""],
  ];
  const of = (kind: PostmanReportItem["kind"]) =>
    preview?.report.filter((r) => r.kind === kind) ?? [];
</script>

<Modal title="Import a Postman collection" onclose={() => (store.dialog = null)} width={820}>
  <p class="note">
    Choose a collection exported as Collection v2.1 (or v2.0), and any environments and globals that
    go with it. They become a new project in an empty folder. Nothing in Postman is changed.
  </p>
  <div class="row">
    <button onclick={chooseFiles} data-postman-files>Choose files…</button>
    <span class="muted">
      {#if paths.length}{paths.map(name).join(", ")}{:else}No files chosen{/if}
    </span>
  </div>
  {#if error}<p class="bad" role="alert" data-postman-error>{error}</p>{/if}
  {#if preview}
    <p class="summary" data-postman-summary>
      <strong>{preview.name}</strong>:
      {preview.requests} request{preview.requests === 1 ? "" : "s"}, {preview.folders} folder{preview.folders ===
      1
        ? ""
        : "s"}, {preview.environments} environment{preview.environments === 1 ? "" : "s"},
      {preview.variables} variable{preview.variables === 1 ? "" : "s"}
      {#if preview.secrets}({preview.secrets} secret, with no values){/if}
    </p>
    <div class="report" data-postman-report>
      {#each groups as [kind, title, why] (kind)}
        {#if of(kind).length}
          <details open={kind !== "note"} data-report={kind}>
            <summary>{title} ({of(kind).length})</summary>
            {#if why}<p class="muted">{why}</p>{/if}
            <ul>
              {#each of(kind) as item, i (i)}
                <li>
                  {#if item.subject}<code>{item.subject}</code>{/if}
                  {item.message}
                  {#if item.detail}<pre>{item.detail}</pre>{/if}
                </li>
              {/each}
            </ul>
          </details>
        {/if}
      {/each}
      {#if !preview.report.length}<p class="muted">Everything was converted.</p>{/if}
    </div>
    <div class="row">
      <button onclick={chooseFolder} data-postman-folder>Choose the project folder…</button>
      <span class="muted" title={destination ?? ""}>
        {destination ?? "A new or empty folder, which becomes the project"}
      </span>
    </div>
  {/if}
  <div class="actions">
    <button
      class="primary"
      disabled={!preview || !destination || busy}
      onclick={start}
      data-postman-import
    >
      {busy ? "Importing…" : "Import"}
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
  .row {
    display: flex;
    gap: 12px;
    align-items: center;
    min-width: 0;
  }
  .row .muted {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .summary {
    margin: 0;
  }
  .report {
    overflow: auto;
    max-height: 38vh;
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px 10px;
  }
  summary {
    cursor: pointer;
    font-weight: 600;
  }
  ul {
    margin: 4px 0 8px;
    padding-left: 18px;
    font-size: 12px;
  }
  li {
    margin-bottom: 4px;
  }
  code {
    font-family: var(--mono);
    margin-right: 4px;
  }
  pre {
    margin: 4px 0;
    padding: 6px 8px;
    border: 1px solid var(--border);
    border-radius: 4px;
    font: 11px var(--mono);
    white-space: pre-wrap;
    max-height: 120px;
    overflow: auto;
    user-select: text;
  }
  .bad {
    color: #d14b4b;
    margin: 0;
    white-space: pre-wrap;
  }
  .actions {
    display: flex;
    gap: 8px;
  }
</style>

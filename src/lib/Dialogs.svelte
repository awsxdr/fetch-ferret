<script lang="ts">
  import { api } from "./api";
  import AuthEditor from "./AuthEditor.svelte";
  import CodeEditor from "./CodeEditor.svelte";
  import type { ScopeConfig } from "./bindings/ScopeConfig";
  import Params from "./Params.svelte";
  import { store } from "./store.svelte";
  import CookiesDialog from "./CookiesDialog.svelte";
  import AboutDialog from "./AboutDialog.svelte";
  import AddRequestDialog from "./AddRequestDialog.svelte";
  import CurlCopyDialog from "./CurlCopyDialog.svelte";
  import CurlImportDialog from "./CurlImportDialog.svelte";
  import HistoryDialog from "./HistoryDialog.svelte";
  import PostmanDialog from "./PostmanDialog.svelte";
  import SettingsDialog from "./SettingsDialog.svelte";
  import VariablesDialog from "./VariablesDialog.svelte";

  const dialog = $derived(store.dialog);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let name = $state("");

  // Scope editor
  let config = $state<ScopeConfig | null>(null);
  let base: string | null = null;
  let section = $state("Headers");

  $effect(() => {
    const current = store.dialog;
    error = null;
    busy = false;
    config = null;
    section = "Headers";
    name =
      current?.kind === "rename"
        ? current.path.replace(/\.http\.yaml$/, "")
        : current?.kind === "renameCollection"
          ? current.name
          : "";
    if (current?.kind === "scope") {
      api.loadScope(current.file).then(
        (loaded) => {
          if (store.dialog !== current) return;
          config = loaded.config;
          base = loaded.source;
        },
        (e) => (error = String(e)),
      );
    }
  });

  async function run(action: () => Promise<unknown>, close = true) {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await action();
      if (close) store.dialog = null;
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }

  function saveScope(file: string) {
    run(async () => {
      if (!config) return;
      const result = await api.saveScope(file, base, $state.snapshot(config));
      if (result.status === "conflict")
        throw "This file changed on disk while you were editing it. Cancel and open it again.";
      store.changed();
    });
  }

  function submit(event: SubmitEvent) {
    event.preventDefault();
    const current = store.dialog;
    if (current?.kind === "rename") run(() => store.rename(current.path, name));
    else if (current?.kind === "delete") run(() => store.deleteRequest(current.path));
    else if (current?.kind === "newEnvironment") run(() => store.createEnvironment(name));
    else if (current?.kind === "newCollection") run(() => store.createCollection(name));
    else if (current?.kind === "renameCollection")
      run(() => store.renameCollection(current.name, name));
    else if (current?.kind === "deleteCollection") run(() => store.deleteCollection(current.name));
    else if (current?.kind === "scope") saveScope(current.file);
  }
</script>

{#if dialog?.kind === "variables"}
  <VariablesDialog />
{:else if dialog?.kind === "history"}
  <HistoryDialog id={dialog.id} />
{:else if dialog?.kind === "cookies"}
  <CookiesDialog />
{:else if dialog?.kind === "settings"}
  <SettingsDialog />
{:else if dialog?.kind === "addRequest"}
  <AddRequestDialog />
{:else if dialog?.kind === "about"}
  <AboutDialog />
{:else if dialog?.kind === "postman"}
  <PostmanDialog />
{:else if dialog?.kind === "curlImport"}
  <CurlImportDialog />
{:else if dialog?.kind === "curlCopy"}
  <CurlCopyDialog />
{:else if dialog}
  <div class="backdrop">
    <form class="modal" class:wide={dialog.kind === "scope"} role="dialog" onsubmit={submit}>
      {#if dialog.kind === "rename"}
        <label>
          Rename to
          <!-- svelte-ignore a11y_autofocus -->
          <input autofocus spellcheck="false" bind:value={name} />
        </label>
        <p class="hint">Use / to move it into a folder.</p>
        {#if error}<p class="error">{error}</p>{/if}
        <div class="actions">
          <button class="primary" disabled={!name.trim() || busy}>Rename</button>
          <button type="button" onclick={() => (store.dialog = null)}>Cancel</button>
        </div>
      {:else if dialog.kind === "delete"}
        <p>Move <code>{dialog.path}</code> to the recycle bin?</p>
        {#if error}<p class="error">{error}</p>{/if}
        <div class="actions">
          <button class="primary" disabled={busy}>Delete</button>
          <button type="button" onclick={() => (store.dialog = null)}>Cancel</button>
        </div>
      {:else if dialog.kind === "newCollection"}
        <label>
          New collection
          <!-- svelte-ignore a11y_autofocus -->
          <input autofocus placeholder="Checkout flow" spellcheck="false" bind:value={name} />
        </label>
        <p class="hint">A list of requests to run one after another. You choose which ones next.</p>
        {#if error}<p class="error">{error}</p>{/if}
        <div class="actions">
          <button class="primary" disabled={!name.trim() || busy}>Create</button>
          <button type="button" onclick={() => (store.dialog = null)}>Cancel</button>
        </div>
      {:else if dialog.kind === "renameCollection"}
        <label>
          Rename the collection to
          <!-- svelte-ignore a11y_autofocus -->
          <input autofocus spellcheck="false" bind:value={name} />
        </label>
        {#if error}<p class="error">{error}</p>{/if}
        <div class="actions">
          <button class="primary" disabled={!name.trim() || busy}>Rename</button>
          <button type="button" onclick={() => (store.dialog = null)}>Cancel</button>
        </div>
      {:else if dialog.kind === "deleteCollection"}
        <p>
          Move the collection <code>{dialog.name}</code> to the recycle bin? The requests in it aren't
          touched.
        </p>
        {#if error}<p class="error">{error}</p>{/if}
        <div class="actions">
          <button class="primary" disabled={busy}>Delete</button>
          <button type="button" onclick={() => (store.dialog = null)}>Cancel</button>
        </div>
      {:else if dialog.kind === "newEnvironment"}
        <label>
          New environment
          <!-- svelte-ignore a11y_autofocus -->
          <input autofocus placeholder="staging" spellcheck="false" bind:value={name} />
        </label>
        {#if error}<p class="error">{error}</p>{/if}
        <div class="actions">
          <button class="primary" disabled={!name.trim() || busy}>Create</button>
          <button type="button" onclick={() => (store.dialog = null)}>Cancel</button>
        </div>
      {:else if dialog.kind === "scope"}
        <h2>{dialog.file === "project.yaml" ? "Project settings" : "Folder settings"}</h2>
        <p class="hint">
          {dialog.file === "project.yaml"
            ? "Used by every request in the project, unless a folder or request says otherwise."
            : "Used by every request in this folder, unless a request says otherwise."}
        </p>
        {#if config}
          <nav>
            {#each ["Headers", "Auth", "Pre", "Post"] as s (s)}
              <button type="button" class:selected={section === s} onclick={() => (section = s)}>
                {s}
              </button>
            {/each}
          </nav>
          <div class="body">
            {#if section === "Headers"}
              <Params bind:items={config.headers} />
            {:else if section === "Auth"}
              <AuthEditor
                bind:auth={config.auth}
                inherit={dialog.file === "project.yaml" ? "Not set" : "Inherit"}
              />
            {:else}
              <p class="hint">
                Runs {section === "Pre" ? "before" : "after"} the Pre or Post script of every request
                {dialog.file === "project.yaml" ? "in the project" : "in this folder"}. A Pre script
                that calls <code>await run("auth/login")</code> is how to log in automatically.
              </p>
              <div class="code">
                {#if section === "Pre"}
                  <CodeEditor bind:value={config.scripts.pre} language="javascript" script="pre" />
                {:else}
                  <CodeEditor
                    bind:value={config.scripts.post}
                    language="javascript"
                    script="post"
                  />
                {/if}
              </div>
            {/if}
          </div>
        {:else if !error}
          <p class="hint">Loading…</p>
        {/if}
        {#if error}<p class="error">{error}</p>{/if}
        <div class="actions">
          <button class="primary" disabled={!config || busy}>Save</button>
          <button type="button" onclick={() => (store.dialog = null)}>Cancel</button>
        </div>
      {/if}
    </form>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: rgb(0 0 0 / 0.35);
    z-index: 10;
  }
  .modal {
    background: Canvas;
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 16px 20px;
    min-width: 340px;
    max-width: calc(100vw - 40px);
    max-height: calc(100vh - 40px);
    display: flex;
    flex-direction: column;
    gap: 12px;
    box-sizing: border-box;
  }
  .modal.wide {
    width: 720px;
  }
  .body {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-height: 120px;
    overflow: auto;
  }
  .code {
    display: flex;
    flex-direction: column;
    height: 260px;
  }
  h2 {
    margin: 0;
    font-size: 14px;
  }
  p {
    margin: 0;
  }
  label {
    display: grid;
    gap: 8px;
  }
  nav {
    display: flex;
    gap: 2px;
  }
  nav button {
    border-color: transparent;
    background: none;
  }
  nav button.selected {
    background: var(--hover);
  }
  .actions {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
  }
  .hint {
    color: var(--muted);
  }
  .error {
    color: #d14b4b;
  }
</style>

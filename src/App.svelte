<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { onMount } from "svelte";
  import Dialogs from "./lib/Dialogs.svelte";
  import Icon from "./lib/Icon.svelte";
  import RequestEditor from "./lib/RequestEditor.svelte";
  import ResponsePane from "./lib/ResponsePane.svelte";
  import Tree from "./lib/Tree.svelte";
  import { isDirty, store, tabName } from "./lib/store.svelte";

  let name = $state("");
  let newMenu = $state(false);
  // Start each naming dialog with an empty box.
  const namingId = $derived(store.naming?.tab.id);
  $effect(() => {
    if (namingId) name = "";
  });

  function submitName(event: SubmitEvent) {
    event.preventDefault();
    store.confirmName(name);
  }

  function keydown(event: KeyboardEvent) {
    const tab = store.active;
    if (event.key === "Escape" && newMenu) {
      newMenu = false;
      return;
    }
    if (event.key === "Escape" && store.naming) return store.cancelName();
    // The variables dialog handles Escape itself, as it may have unsaved changes.
    if (
      event.key === "Escape" &&
      store.dialog &&
      store.dialog.kind !== "variables" &&
      store.dialog.kind !== "settings"
    )
      return void (store.dialog = null);
    if (!tab || store.pending || store.naming || store.dialog || !(event.ctrlKey || event.metaKey))
      return;
    if (event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      if (tab.draft.kind === "http") store.send(tab);
      else store.connect(tab);
    } else if (event.key.toLowerCase() === "s") {
      event.preventDefault();
      if ((isDirty(tab) || tab.untitled) && !tab.conflict) store.save(tab);
    }
  }

  onMount(() => {
    store.init();
    let timer: ReturnType<typeof setTimeout>;
    // One save or `git pull` produces a burst of events; wait for it to settle.
    const changes = listen("project-changed", () => {
      clearTimeout(timer);
      timer = setTimeout(() => store.sync(), 150);
    });
    const win = getCurrentWindow();
    const closing = win.onCloseRequested((event) => {
      if (!store.tabs.some(isDirty)) return;
      event.preventDefault();
      // Already asking where to save something: let that finish first.
      if (store.naming) return;
      store.confirmDiscard(store.tabs, () => win.destroy());
    });
    return () => {
      changes.then((off) => off());
      closing.then((off) => off());
    };
  });
</script>

<svelte:window onkeydowncapture={keydown} onclick={() => (newMenu = false)} />

{#if !store.project}
  <div class="welcome">
    <h1>FetchFerret</h1>
    <div class="actions">
      <button onclick={() => store.choose("create")}>New project</button>
      <button class="primary" onclick={() => store.choose("open")}>Open project</button>
      <button onclick={() => (store.dialog = { kind: "postman" })}>Import from Postman</button>
    </div>
    <p>A project is a folder. To create one, pick (or make) an empty folder.</p>
    {#if store.error}<p class="error">{store.error}</p>{/if}
  </div>
{:else}
  <div class="app">
    <aside>
      <header>
        <strong title={store.project.root}>{store.project.name}</strong>
        <button
          class="icon"
          title="New project"
          aria-label="New project"
          onclick={() => store.choose("create")}
        >
          <Icon name="new-project" />
        </button>
        <button
          class="icon"
          title="Open project"
          aria-label="Open project"
          onclick={() => store.choose("open")}
        >
          <Icon name="open-project" />
        </button>
        <button
          class="icon"
          title="Import a Postman collection"
          aria-label="Import a Postman collection"
          onclick={() => (store.dialog = { kind: "postman" })}
        >
          <Icon name="import" />
        </button>
        <button
          class="icon"
          title="Settings: proxy and certificates"
          aria-label="Settings"
          onclick={() => (store.dialog = { kind: "settings" })}
        >
          <Icon name="gear" />
        </button>
      </header>
      <div class="environment">
        <select
          aria-label="Environment"
          value={store.environment ?? ""}
          onchange={(e) => {
            const value = e.currentTarget.value;
            if (value === "/new") {
              e.currentTarget.value = store.environment ?? "";
              store.dialog = { kind: "newEnvironment" };
            } else store.selectEnvironment(value || null);
          }}
        >
          <option value="">Default</option>
          {#each store.project.environments as env (env)}
            <option>{env}</option>
          {/each}
          <option value="/new">New environment…</option>
        </select>
        <button
          class="icon"
          title="Variables"
          aria-label="Variables"
          onclick={() => (store.dialog = { kind: "variables" })}
        >
          <Icon name="variables" />
        </button>
        <button
          class="icon"
          title="Cookies"
          aria-label="Cookies"
          onclick={() => (store.dialog = { kind: "cookies" })}
        >
          <Icon name="cookie" />
        </button>
        <button
          class="icon"
          title="Project settings"
          aria-label="Project settings"
          onclick={() => (store.dialog = { kind: "scope", file: "project.yaml" })}
        >
          <Icon name="settings" />
        </button>
      </div>
      {#each store.warnings as warning (warning)}
        <p class="warning">{warning}</p>
      {/each}
      <div class="tree"><Tree nodes={store.project.tree} /></div>
      <div class="new">
        <button
          aria-haspopup="menu"
          aria-expanded={newMenu}
          onclick={(e) => {
            e.stopPropagation();
            newMenu = !newMenu;
          }}
        >
          + New request
        </button>
        {#if newMenu}
          <div class="menu" role="menu">
            {#each [["http", "HTTP request"], ["sse", "Server-sent events"], ["ws", "WebSocket"]] as const as [kind, label] (kind)}
              <button
                role="menuitem"
                onclick={() => {
                  newMenu = false;
                  store.newRequest(kind);
                }}
              >
                {label}
              </button>
            {/each}
            <hr />
            <button
              role="menuitem"
              data-curl-import
              onclick={() => {
                newMenu = false;
                store.dialog = { kind: "curlImport" };
              }}
            >
              From a curl command…
            </button>
          </div>
        {/if}
      </div>
    </aside>
    <main>
      <div class="tabs">
        {#each store.tabs as tab (tab.id)}
          <div class="tab" class:active={tab.path === store.activePath}>
            <button title={tab.path} onclick={() => (store.activePath = tab.path)}>
              {tabName(tab)}{isDirty(tab) ? " ●" : ""}
            </button>
            <button aria-label="Close tab" onclick={() => store.close(tab)}>×</button>
          </div>
        {/each}
      </div>
      {#if store.error}<div class="banner error">{store.error}</div>{/if}
      {#if store.active}
        {@const tab = store.active}
        {#if tab.loadError}
          <div class="banner error">This file can't be read at the moment: {tab.loadError}</div>
        {/if}
        {#if tab.gitConflict}
          <div class="gitconflict">
            <h2>This file has merge conflicts</h2>
            <p>
              Resolve them in git or your editor. The request will reappear here as soon as the file
              is fixed{isDirty(tab) ? ", and your unsaved edits will still be here" : ""}.
            </p>
          </div>
        {/if}
        {#if tab.conflict}
          <div class="conflict">
            <p>
              {tab.conflict.disk === null
                ? "This file was deleted while it was open."
                : "This file changed on disk while you had unsaved edits."}
            </p>
            <div class="versions">
              {#if tab.conflict.disk !== null}
                <div>
                  <h3>On disk</h3>
                  <pre>{tab.conflict.disk}</pre>
                </div>
              {/if}
              <div>
                <h3>Yours</h3>
                <pre>{tab.conflict.mine}</pre>
              </div>
            </div>
            <div class="actions">
              <button onclick={() => store.useDisk(tab)}>
                {tab.conflict.disk === null ? "Close it" : "Use the version on disk"}
              </button>
              <button
                title={tab.conflict.disk === null
                  ? "Create the file again with your version"
                  : "Replaces the whole request with your version, including fields you didn't edit"}
                onclick={() => store.save(tab, tab.conflict!.disk)}
              >
                {tab.conflict.disk === null ? "Recreate it" : "Overwrite with mine"}
              </button>
            </div>
          </div>
        {/if}
        {#if !tab.gitConflict}
          {#key tab.id}
            <div class="split">
              <section><RequestEditor {tab} /></section>
              <section><ResponsePane {tab} /></section>
            </div>
          {/key}
        {/if}
      {:else}
        <p class="empty">Select a request, or create one.</p>
      {/if}
    </main>
  </div>
{/if}

<Dialogs />

{#if store.pending}
  <div class="backdrop">
    <div class="modal" role="dialog" aria-label="Unsaved changes">
      <p>Save changes to {store.pending.tabs.map((t) => t.untitled ?? t.path).join(", ")}?</p>
      <div class="actions">
        <button class="primary" onclick={() => store.resolvePending("save")}>Save</button>
        <button onclick={() => store.resolvePending("discard")}>Discard</button>
        <button onclick={() => store.resolvePending("cancel")}>Cancel</button>
      </div>
    </div>
  </div>
{/if}

{#if store.naming}
  <div class="backdrop">
    <form class="modal" role="dialog" aria-label="Save request" onsubmit={submitName}>
      <label>
        Save {store.naming.tab.untitled} as
        <!-- svelte-ignore a11y_autofocus -->
        <input autofocus placeholder="orders/create-order" spellcheck="false" bind:value={name} />
      </label>
      <p class="hint">Use / to put it in a folder.</p>
      {#if store.naming.error}<p class="error">{store.naming.error}</p>{/if}
      <div class="actions">
        <button class="primary" disabled={!name.trim() || store.naming.busy}>Save</button>
        <button type="button" onclick={() => store.cancelName()}>Cancel</button>
      </div>
    </form>
  </div>
{/if}

<style>
  .welcome {
    height: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
  }
  .welcome p {
    color: var(--muted);
  }
  .actions {
    display: flex;
    gap: 8px;
    justify-content: center;
  }
  .app {
    display: grid;
    grid-template-columns: 250px 1fr;
    height: 100%;
  }
  aside {
    display: flex;
    flex-direction: column;
    border-right: 1px solid var(--border);
    min-height: 0;
  }
  aside header {
    display: flex;
    gap: 4px;
    align-items: center;
    padding: 8px;
  }
  aside header strong {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .environment {
    display: flex;
    gap: 4px;
    padding: 0 8px 8px;
  }
  .environment select {
    flex: 1;
    min-width: 0;
  }
  .warning {
    margin: 0 8px 8px;
    color: #d14b4b;
    font-size: 12px;
  }
  .gitconflict {
    margin: auto;
    text-align: center;
    max-width: 420px;
  }
  .gitconflict h2 {
    font-size: 15px;
  }
  .gitconflict p {
    color: var(--muted);
  }
  .tree {
    flex: 1;
    overflow: auto;
  }
  .new {
    margin: 8px;
    position: relative;
  }
  .new > button {
    width: 100%;
  }
  .menu {
    position: absolute;
    bottom: 100%;
    left: 0;
    right: 0;
    margin-bottom: 4px;
    display: flex;
    flex-direction: column;
    background: Canvas;
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 4px;
    z-index: 5;
    box-shadow: 0 4px 14px rgb(0 0 0 / 0.18);
  }
  .menu button {
    border: 0;
    background: none;
    text-align: left;
    padding: 6px 8px;
  }
  .menu hr {
    width: 100%;
    margin: 4px 0;
    border: 0;
    border-top: 1px solid var(--border);
  }
  .menu button:hover {
    background: var(--hover);
  }
  form label {
    display: grid;
    gap: 8px;
    min-width: 320px;
  }
  .modal .hint {
    color: var(--muted);
    margin: 6px 0 12px;
  }
  main {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .tabs {
    display: flex;
    overflow-x: auto;
    border-bottom: 1px solid var(--border);
    min-height: 33px;
  }
  .tab {
    display: flex;
    border-right: 1px solid var(--border);
  }
  .tab.active {
    background: var(--hover);
  }
  .tab button {
    border: 0;
    border-radius: 0;
    background: none;
    white-space: nowrap;
  }
  .split {
    flex: 1;
    min-height: 0;
    display: grid;
    /* Without this the column grows to fit the longest line of the response. */
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: 1fr 1fr;
  }
  section {
    display: flex;
    flex-direction: column;
    min-height: 0;
    padding: 10px;
  }
  section + section {
    border-top: 1px solid var(--border);
  }
  .empty {
    color: var(--muted);
    margin: auto;
  }
  .banner {
    padding: 8px 10px;
    border-bottom: 1px solid var(--border);
  }
  .error {
    color: #d14b4b;
  }
  .conflict {
    padding: 10px;
    border-bottom: 1px solid var(--border);
    background: var(--hover);
  }
  .conflict p {
    margin: 0 0 8px;
  }
  .versions {
    display: flex;
    gap: 10px;
    margin-bottom: 8px;
  }
  .versions > div {
    flex: 1;
    min-width: 0;
  }
  .versions h3 {
    margin: 0 0 4px;
    font-size: 11px;
    color: var(--muted);
  }
  .versions pre {
    margin: 0;
    max-height: 150px;
    overflow: auto;
    font: 12px var(--mono);
  }
  .backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: rgb(0 0 0 / 0.35);
  }
  .modal {
    background: Canvas;
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 16px 20px;
    max-width: 420px;
  }
  .modal p {
    margin-top: 0;
  }
</style>

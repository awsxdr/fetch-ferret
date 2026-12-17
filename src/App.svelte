<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { onMount } from "svelte";
  import Icon from "./lib/Icon.svelte";
  import RequestEditor from "./lib/RequestEditor.svelte";
  import ResponsePane from "./lib/ResponsePane.svelte";
  import Tree from "./lib/Tree.svelte";
  import { isDirty, store, tabName } from "./lib/store.svelte";

  let name = $state("");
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
    if (event.key === "Escape" && store.naming) return store.cancelName();
    if (!tab || store.pending || store.naming || !(event.ctrlKey || event.metaKey)) return;
    if (event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      store.send(tab);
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

<svelte:window onkeydowncapture={keydown} />

{#if !store.project}
  <div class="welcome">
    <h1>FetchFerret</h1>
    <div class="actions">
      <button onclick={() => store.choose("create")}>New project</button>
      <button class="primary" onclick={() => store.choose("open")}>Open project</button>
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
      </header>
      <div class="tree"><Tree nodes={store.project.tree} /></div>
      <button class="new" onclick={() => store.newRequest()}>+ New request</button>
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
              <button onclick={() => store.save(tab, tab.conflict!.disk)}>
                {tab.conflict.disk === null ? "Recreate it" : "Overwrite with mine"}
              </button>
            </div>
          </div>
        {/if}
        {#key tab.id}
          <div class="split">
            <section><RequestEditor {tab} /></section>
            <section><ResponsePane {tab} /></section>
          </div>
        {/key}
      {:else}
        <p class="empty">Select a request, or create one.</p>
      {/if}
    </main>
  </div>
{/if}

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
  .tree {
    flex: 1;
    overflow: auto;
  }
  .new {
    margin: 8px;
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

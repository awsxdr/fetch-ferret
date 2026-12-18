<script lang="ts">
  import { flatten, stageName } from "./collections";
  import Modal from "./Modal.svelte";
  import { store } from "./store.svelte";

  let filter = $state("");
  let added = $state(0);
  const collection = store.activeCollectionTab;

  const all = $derived(flatten(store.project?.tree ?? []));
  const shown = $derived(
    all.filter((r) => r.path.toLowerCase().includes(filter.trim().toLowerCase())),
  );

  function add(path: string) {
    if (!collection) return;
    store.addStage(collection, path);
    added++;
  }
</script>

<Modal
  title="Add requests to {collection?.name ?? ''}"
  onclose={() => (store.dialog = null)}
  width={560}
>
  <p class="note">
    Choose a request to add it to the end of the list. It can be added again to run it more than
    once.
  </p>
  <!-- svelte-ignore a11y_autofocus -->
  <input
    autofocus
    placeholder="Filter requests"
    aria-label="Filter requests"
    spellcheck="false"
    bind:value={filter}
  />
  <ul data-requests>
    {#each shown as r (r.path)}
      <li>
        <button onclick={() => add(r.path)} data-add-request={r.path}>
          <span class="method {r.kind === 'http' ? r.method : r.kind}">
            {r.kind === "http" ? (r.method ?? "!") : r.kind}
          </span>
          <span>{stageName(r.path)}</span>
        </button>
      </li>
    {:else}
      <li class="none">No requests match.</li>
    {/each}
  </ul>
  <div class="actions">
    <button class="primary" onclick={() => (store.dialog = null)}>Done</button>
    {#if added}<span class="note" data-added>{added} added</span>{/if}
  </div>
</Modal>

<style>
  .note {
    color: var(--muted);
    margin: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 45vh;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  li button {
    display: flex;
    gap: 10px;
    width: 100%;
    text-align: left;
    border: 0;
    border-radius: 0;
    background: none;
    padding: 6px 10px;
  }
  li button:hover {
    background: var(--hover);
  }
  .none {
    padding: 8px 10px;
    color: var(--muted);
  }
  .method {
    font: 600 10px var(--mono);
    color: var(--muted);
    min-width: 38px;
  }
  .GET {
    color: #2e9e5b;
  }
  .POST {
    color: #c98a12;
  }
  .PUT,
  .PATCH {
    color: #3b7dd8;
  }
  .DELETE {
    color: #d14b4b;
  }
  .actions {
    display: flex;
    gap: 12px;
    align-items: center;
  }
</style>

<script lang="ts">
  import type { TreeNode } from "./bindings/TreeNode";
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";
  import Self from "./Tree.svelte";

  let { nodes, depth = 0 }: { nodes: TreeNode[]; depth?: number } = $props();
</script>

{#each nodes as node (node.path)}
  {#if node.kind === "folder"}
    <details open>
      <summary style:padding-left="{8 + depth * 14}px">
        {node.name}
        {#if node.conflicted}<span class="warn" title="_folder.yaml has merge conflicts">
            !
          </span>{/if}
        <span class="actions">
          <button
            title="Folder settings"
            aria-label="Settings for {node.path}"
            onclick={(e) => {
              e.preventDefault();
              store.dialog = { kind: "scope", file: `requests/${node.path}/_folder.yaml` };
            }}
          >
            <Icon name="settings" />
          </button>
        </span>
      </summary>
      <Self nodes={node.children} depth={depth + 1} />
    </details>
  {:else}
    <div class="row" class:active={store.activePath === node.path}>
      <button
        class="item"
        style:padding-left="{8 + depth * 14}px"
        disabled={node.kind !== "http"}
        title={node.conflicted
          ? "This file has merge conflicts"
          : node.kind === "http"
            ? node.path
            : "WebSocket and SSE requests arrive in milestone 5"}
        onclick={() => store.openRequest(node.path)}
      >
        {#if node.conflicted}
          <span class="method warn">!!</span>
        {:else}
          <span class="method {node.method}">
            {node.kind === "http" ? (node.method ?? "!") : node.kind}
          </span>
        {/if}
        <span class="name">{node.name}</span>
      </button>
      {#if node.kind === "http"}
        <span class="actions">
          <button
            title="Rename"
            aria-label="Rename {node.path}"
            onclick={() => (store.dialog = { kind: "rename", path: node.path })}
          >
            <Icon name="rename" />
          </button>
          <button
            title="Delete"
            aria-label="Delete {node.path}"
            onclick={() => (store.dialog = { kind: "delete", path: node.path })}
          >
            <Icon name="delete" />
          </button>
        </span>
      {/if}
    </div>
  {/if}
{/each}

<style>
  summary {
    position: relative;
    padding-block: 4px;
    cursor: pointer;
  }
  .row {
    position: relative;
  }
  .row:hover,
  .row.active {
    background: var(--hover);
  }
  .actions {
    position: absolute;
    right: 4px;
    top: 0;
    bottom: 0;
    display: flex;
    align-items: center;
    opacity: 0;
  }
  summary:hover .actions,
  .row:hover .actions,
  .actions:focus-within {
    opacity: 1;
  }
  .actions button {
    display: grid;
    place-items: center;
    padding: 2px 3px;
    border-color: transparent;
    background: var(--hover);
  }
  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .warn {
    color: #d14b4b;
    font-weight: 700;
  }
  .item {
    display: flex;
    gap: 8px;
    align-items: baseline;
    width: 100%;
    border: 0;
    border-radius: 0;
    background: none;
    text-align: left;
    padding-block: 4px;
  }
  .method {
    width: 46px;
    flex-shrink: 0;
    font: 600 10px var(--mono);
    text-transform: uppercase;
    color: var(--muted);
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
</style>

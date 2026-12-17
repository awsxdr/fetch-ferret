<script lang="ts">
  import type { TreeNode } from "./bindings/TreeNode";
  import { store } from "./store.svelte";
  import Self from "./Tree.svelte";

  let { nodes, depth = 0 }: { nodes: TreeNode[]; depth?: number } = $props();
</script>

{#each nodes as node (node.path)}
  {#if node.kind === "folder"}
    <details open>
      <summary style:padding-left="{8 + depth * 14}px">{node.name}</summary>
      <Self nodes={node.children} depth={depth + 1} />
    </details>
  {:else}
    <button
      class="item"
      class:active={store.activePath === node.path}
      style:padding-left="{8 + depth * 14}px"
      disabled={node.kind !== "http"}
      title={node.kind === "http" ? node.path : "WebSocket and SSE requests arrive in milestone 5"}
      onclick={() => store.openRequest(node.path)}
    >
      <span class="method {node.method}">
        {node.kind === "http" ? (node.method ?? "!") : node.kind}
      </span>
      {node.name}
    </button>
  {/if}
{/each}

<style>
  summary {
    padding-block: 4px;
    cursor: pointer;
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
  .item:hover:not(:disabled),
  .item.active {
    background: var(--hover);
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

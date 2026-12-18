<script lang="ts">
  import type { Snippet } from "svelte";

  let {
    title,
    onclose,
    width = 820,
    children,
  }: { title: string; onclose: () => void; width?: number; children: Snippet } = $props();
</script>

<div class="backdrop">
  <div
    class="modal"
    role="dialog"
    aria-label={title}
    style:width="min({width}px, calc(100vw - 40px))"
  >
    <button class="close" title="Close" aria-label="Close" onclick={onclose}>×</button>
    <h2>{title}</h2>
    {@render children()}
  </div>
</div>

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
    position: relative;
    background: Canvas;
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 16px 20px;
    max-height: calc(100vh - 40px);
    display: flex;
    flex-direction: column;
    gap: 12px;
    box-sizing: border-box;
    min-height: 0;
  }
  h2 {
    margin: 0;
    font-size: 14px;
    padding-right: 32px;
  }
  .close {
    position: absolute;
    top: 8px;
    right: 8px;
    border-color: transparent;
    background: none;
    font-size: 20px;
    line-height: 1;
    padding: 3px 8px;
  }
</style>

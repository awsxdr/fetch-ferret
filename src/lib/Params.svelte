<script lang="ts">
  import type { Param } from "./bindings/Param";

  let { items = $bindable(), files = false }: { items: Param[]; files?: boolean } = $props();
</script>

<div class="params">
  {#each items as p, i (i)}
    <div class="row" class:off={p.disabled}>
      <input
        type="checkbox"
        title="Enabled"
        bind:checked={() => !p.disabled, (v) => (p.disabled = !v)}
      />
      <input placeholder="Name" spellcheck="false" bind:value={p.name} />
      <input
        placeholder={p.file ? "Path relative to the project" : "Value"}
        spellcheck="false"
        bind:value={p.value}
      />
      {#if files}
        <label><input type="checkbox" bind:checked={p.file} /> File</label>
      {/if}
      <button type="button" title="Remove" onclick={() => items.splice(i, 1)}>×</button>
    </div>
  {/each}
  <div>
    <button
      type="button"
      onclick={() => items.push({ name: "", value: "", disabled: false, file: false })}
    >
      + Add
    </button>
  </div>
</div>

<style>
  .params {
    display: flex;
    flex-direction: column;
    gap: 6px;
    overflow: auto;
  }
  .row {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .row input:not([type="checkbox"]) {
    flex: 1;
    min-width: 0;
    font-family: var(--mono);
  }
  .off input:not([type="checkbox"]) {
    opacity: 0.45;
  }
</style>

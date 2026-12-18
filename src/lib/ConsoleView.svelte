<script lang="ts">
  import type { ConsoleLine } from "./bindings/ConsoleLine";

  let { lines }: { lines: ConsoleLine[] } = $props();
</script>

<div class="console">
  {#each lines as line, i (i)}
    <div class="line {line.level}">
      <span class="source">{line.script}</span>
      <pre>{line.text}</pre>
    </div>
  {/each}
</div>

<style>
  .console {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    column-gap: 12px;
    align-content: start;
    overflow: auto;
    flex: 1;
    min-height: 0;
  }
  .line {
    display: contents;
  }
  .source,
  pre {
    padding: 2px 0;
    border-bottom: 1px solid var(--border);
  }
  .source {
    color: var(--muted);
    font-size: 11px;
    margin: 0;
  }
  pre {
    margin: 0;
    font-family: var(--mono);
    font-size: 12px;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .warn pre {
    color: #b8860b;
  }
  .error pre {
    color: #d14b4b;
  }
  .info pre,
  .debug pre {
    color: var(--muted);
  }
</style>

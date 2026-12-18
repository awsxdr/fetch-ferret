<script lang="ts">
  import type { TestResult } from "./bindings/TestResult";

  let { tests }: { tests: TestResult[] } = $props();
</script>

<ul class="tests">
  {#each tests as t, i (i)}
    <li>
      <span class="mark" class:ok={t.passed} class:bad={!t.passed}>{t.passed ? "✓" : "✗"}</span>
      <div>
        <span data-test={t.name}>{t.name}</span>
        <span class="source">{t.script}</span>
        {#if !t.passed}<pre class="why">{t.message}</pre>{/if}
      </div>
    </li>
  {/each}
</ul>

<style>
  .tests {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
    flex: 1;
    min-height: 0;
  }
  li {
    display: flex;
    gap: 8px;
    padding: 3px 0;
  }
  .mark {
    font-weight: 700;
    width: 1.2em;
    flex-shrink: 0;
  }
  .ok {
    color: #2e9e5b;
  }
  .bad {
    color: #d14b4b;
  }
  .source {
    color: var(--muted);
    font-size: 11px;
    margin-left: 8px;
  }
  pre {
    margin: 0;
    font-family: var(--mono);
    font-size: 12px;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .why {
    color: #d14b4b;
    margin-top: 2px;
  }
</style>

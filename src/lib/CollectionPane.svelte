<script lang="ts">
  import type { StageResult } from "./bindings/StageResult";
  import type { StageStatus } from "./bindings/StageStatus";
  import CodeEditor from "./CodeEditor.svelte";
  import { flatten, stageName, stagePath, type CollectionTab } from "./collections";
  import ConsoleView from "./ConsoleView.svelte";
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";
  import TestsView from "./TestsView.svelte";

  let { collection }: { collection: CollectionTab } = $props();

  const requests = $derived(new Map(flatten(store.project?.tree ?? []).map((e) => [e.path, e])));
  const run = $derived(collection.run);
  const running = $derived(run.active !== null);
  const stages = $derived(collection.draft.stages);

  /** The result being shown: the one that was picked, or else the latest. */
  const shown = $derived.by(() => {
    if (run.selected !== null) return run.selected;
    for (let i = run.results.length - 1; i >= 0; i--) if (run.results[i]) return i;
    return null;
  });
  const result = $derived(shown === null ? undefined : run.results[shown]);

  let section = $state<"Body" | "Headers" | "Tests" | "Console">("Body");

  const glyph: Record<StageStatus | "running", string> = {
    passed: "✓",
    failed: "✕",
    error: "!",
    skipped: "–",
    notRun: "·",
    running: "…",
  };
  const words: Record<StageStatus, string> = {
    passed: "Passed",
    failed: "Failed",
    error: "Error",
    skipped: "Skipped",
    notRun: "Not run",
  };

  function statusOf(i: number): StageStatus | "running" | null {
    if (run.current === i) return "running";
    return run.results[i]?.status ?? null;
  }

  function pretty(body: string) {
    if (body.length < 1_000_000) {
      try {
        return { text: JSON.stringify(JSON.parse(body), null, 2), language: "json" };
      } catch {
        /* not JSON */
      }
    }
    return { text: body, language: "text" };
  }

  const size = (n: number) =>
    n < 1024
      ? `${n} B`
      : n < 1048576
        ? `${(n / 1024).toFixed(1)} KB`
        : `${(n / 1048576).toFixed(1)} MB`;
  const took = (ms: number) => (ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`);

  const body = $derived(result?.response ? pretty(result.response.body) : null);
  const passed = $derived(result?.tests.filter((t) => t.passed).length ?? 0);
  const failedTests = $derived((result?.tests.length ?? 0) - passed);

  // Moving by dragging, as well as with the buttons.
  let dragging = $state<number | null>(null);
  // The gap the item would drop into: 0 is above the first row, `stages.length` below the last.
  let gap = $state<number | null>(null);
  // Dropping where it already is changes nothing, so no line is drawn there.
  const slot = $derived(
    dragging !== null && gap !== null && gap !== dragging && gap !== dragging + 1 ? gap : null,
  );

  function aim(e: DragEvent, i: number) {
    e.preventDefault();
    const box = (e.currentTarget as HTMLElement).getBoundingClientRect();
    gap = e.clientY < box.top + box.height / 2 ? i : i + 1;
  }

  function drop() {
    // Taking the item out shifts everything below it up by one.
    if (dragging !== null && gap !== null) {
      store.moveStage(collection, dragging, gap > dragging ? gap - 1 : gap);
    }
    dragging = gap = null;
  }

  function setDelay(value: string) {
    collection.draft.delay = value.trim() ? value : null;
  }

  const label = (r: StageResult | undefined) => (r ? words[r.status] : "");
</script>

<div class="pane">
  <div class="bar">
    <strong class="name" title="collections/{collection.name}.yaml">{collection.name}</strong>
    {#if running}
      <button onclick={() => store.stopRun(collection)} data-stop>Stop</button>
    {:else}
      <button
        class="primary"
        title="Ctrl+Enter"
        disabled={!stages.length}
        onclick={() => store.runCollection(collection)}
        data-run
      >
        Run
      </button>
    {/if}
    <label class="option">
      <input type="checkbox" bind:checked={collection.draft.stopOnFailure} data-stop-on-failure />
      Stop at the first failure
    </label>
    <label
      class="option"
      title="A request with no tests of its own fails if the response is 400 or more"
    >
      <input type="checkbox" bind:checked={collection.draft.failOnHttpError} data-fail-on-http />
      Also fail on 4xx and 5xx
    </label>
    <label class="option">
      Wait
      <input
        class="delay"
        placeholder="0 ms"
        aria-label="Delay between requests"
        spellcheck="false"
        value={collection.draft.delay ?? ""}
        oninput={(e) => setDelay(e.currentTarget.value)}
      />
      between requests
    </label>
    <button
      class="icon"
      title="Save (Ctrl+S)"
      aria-label="Save"
      disabled={collection.changedOnDisk}
      onclick={() => store.saveCollection(collection)}
    >
      <Icon name="save" />
    </button>
  </div>

  {#if collection.changedOnDisk}
    <div class="banner" data-changed-on-disk>
      <p>This collection changed on disk while you had unsaved edits.</p>
      <button onclick={() => store.reloadCollection(collection)}>Use the version on disk</button>
      <button onclick={() => store.overwriteCollection(collection)}>Overwrite with mine</button>
    </div>
  {/if}
  {#if collection.saveError}<div class="banner bad" role="alert">{collection.saveError}</div>{/if}
  {#if run.error}<div class="banner bad" role="alert" data-run-error>{run.error}</div>{/if}

  <div class="columns">
    <section class="list">
      <div class="head">
        <span>
          {stages.length} request{stages.length === 1 ? "" : "s"}
          {#if running}· running {Math.min((run.current ?? run.results.length) + 1, stages.length)} of
            {stages.length}{/if}
        </span>
        <button disabled={running} onclick={() => (store.dialog = { kind: "addRequest" })} data-add>
          + Add request
        </button>
      </div>
      {#if run.summary}
        {@const s = run.summary}
        <p class="summary" class:ok={s.failed + s.errors === 0 && !s.cancelled} data-summary>
          <strong>
            {#if s.cancelled}Stopped{:else if s.failed + s.errors === 0}Passed{:else}Failed{/if}
          </strong>
          · {s.passed} passed{#if s.failed}, {s.failed} failed{/if}{#if s.errors}, {s.errors} with errors{/if}{#if s.skipped},
            {s.skipped} skipped{/if}{#if s.notRun}, {s.notRun} not run{/if}
          · {s.testsPassed} tests passed{#if s.testsFailed}, {s.testsFailed} failed{/if}
          · {took(s.durationMs)}
        </p>
      {/if}
      {#if stages.length}
        <ol>
          {#each stages as stage, i (i)}
            {@const path = stagePath(stage.run)}
            {@const entry = requests.get(path)}
            {@const status = statusOf(i)}
            <li
              class:selected={shown === i}
              class:dragging={dragging === i}
              class:before={slot === i}
              class:after={slot === i + 1 && i === stages.length - 1}
              data-stage={i}
              draggable={!running}
              ondragstart={() => (dragging = i)}
              ondragover={(e) => aim(e, i)}
              ondrop={(e) => {
                e.preventDefault();
                drop();
              }}
              ondragend={() => (dragging = gap = null)}
            >
              <span class="number">{i + 1}</span>
              <button class="row" onclick={() => (run.selected = i)} title={path}>
                <span
                  class="method {entry ? (entry.kind === 'http' ? entry.method : entry.kind) : ''}"
                >
                  {entry ? (entry.kind === "http" ? (entry.method ?? "!") : entry.kind) : "?"}
                </span>
                <span class="path">{stageName(path)}</span>
                {#if !entry}<span class="missing">not found</span>{/if}
                {#if status}
                  <span
                    class="state {status}"
                    class:spin={status === "running"}
                    data-status={status}
                    title={status === "running" ? "Running" : words[status]}
                  >
                    {glyph[status]}
                  </span>
                {/if}
                {#if run.results[i]?.durationMs}
                  <span class="ms">{took(run.results[i]!.durationMs)}</span>
                {/if}
              </button>
              <span class="tools">
                <button
                  aria-label="Move {stageName(path)} up"
                  title="Move up"
                  disabled={running || i === 0}
                  onclick={() => store.moveStage(collection, i, i - 1)}
                >
                  ↑
                </button>
                <button
                  aria-label="Move {stageName(path)} down"
                  title="Move down"
                  disabled={running || i === stages.length - 1}
                  onclick={() => store.moveStage(collection, i, i + 1)}
                >
                  ↓
                </button>
                <button
                  aria-label="Run {stageName(path)} again here"
                  title="Duplicate, to run it again after this"
                  disabled={running}
                  onclick={() => store.duplicateStage(collection, i)}
                >
                  ⧉
                </button>
                <button
                  aria-label="Remove {stageName(path)}"
                  title="Remove from the collection"
                  disabled={running}
                  onclick={() => store.removeStage(collection, i)}
                >
                  ×
                </button>
              </span>
            </li>
          {/each}
        </ol>
      {:else}
        <p class="empty" data-empty>
          This collection has no requests yet. Add some, and drag them into the order they should
          run in. A request can be in it more than once.
        </p>
      {/if}
    </section>

    <section class="detail" data-detail>
      {#if result}
        <div class="summaryline">
          <strong class="state {result.status}">{label(result)}</strong>
          <code title={result.path}>{stageName(result.path)}</code>
          {#if result.response}
            <span class:ok={result.response.status < 400} class:bad={result.response.status >= 400}>
              {result.response.status}
              {result.response.statusText}
            </span>
            <span class="muted">
              {result.response.durationMs} ms · {size(result.response.size)}
            </span>
          {/if}
          <button class="link" onclick={() => store.openRequest(result.path)}>
            Open the request
          </button>
        </div>
        {#if result.message}<pre class="message" data-message>{result.message}</pre>{/if}
        {#if result.status === "notRun"}
          <p class="muted">The run stopped before it got here.</p>
        {:else}
          <nav>
            {#each ["Body", "Headers", "Tests", "Console"] as const as name (name)}
              {#if (name === "Body" || name === "Headers") && result.response}
                <button class:selected={section === name} onclick={() => (section = name)}>
                  {name === "Headers" ? `Headers (${result.response.headers.length})` : name}
                </button>
              {:else if name === "Tests" && result.tests.length}
                <button class:selected={section === name} onclick={() => (section = name)}>
                  Tests
                  <span class:ok={failedTests === 0} class:bad={failedTests > 0}>
                    {passed}/{result.tests.length}
                  </span>
                </button>
              {:else if name === "Console" && result.console.length}
                <button class:selected={section === name} onclick={() => (section = name)}>
                  Console ({result.console.length})
                </button>
              {/if}
            {/each}
          </nav>
          {#if section === "Tests" && result.tests.length}
            <TestsView tests={result.tests} />
          {:else if section === "Console" && result.console.length}
            <ConsoleView lines={result.console} />
          {:else if section === "Headers" && result.response}
            <div class="scroll">
              <table>
                <tbody>
                  {#each result.response.headers as [name, value], i (i)}
                    <tr><th>{name}</th><td>{value}</td></tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {:else if result.response && body}
            {#if result.response.binary}
              <p class="muted">Binary response, {size(result.response.size)}.</p>
            {:else}
              {#if result.response.truncated}
                <p class="muted">
                  Showing the start of the response. All of it is in the request's History.
                </p>
              {/if}
              {#key result}
                <CodeEditor value={body.text} language={body.language} readonly />
              {/key}
            {/if}
          {:else if result.tests.length}
            <TestsView tests={result.tests} />
          {/if}
        {/if}
      {:else if running}
        <p class="muted">Running…</p>
      {:else}
        <p class="muted">
          Run the collection to see how each request did. Pick a request in the list to see its
          response, tests and console.
        </p>
      {/if}
    </section>
  </div>
</div>

<style>
  .pane {
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1;
  }
  .bar {
    display: flex;
    gap: 14px;
    align-items: center;
    padding: 8px;
    flex-wrap: wrap;
  }
  .name {
    margin-right: 4px;
  }
  .option {
    display: flex;
    gap: 6px;
    align-items: center;
    font-size: 12px;
  }
  .delay {
    width: 64px;
    font-family: var(--mono);
  }
  .banner {
    display: flex;
    gap: 10px;
    align-items: center;
    padding: 6px 10px;
    margin: 0 8px 6px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  .banner p {
    margin: 0;
    flex: 1;
  }
  .bad {
    color: #d14b4b;
  }
  .ok {
    color: #2e9e5b;
  }
  .columns {
    display: grid;
    grid-template-columns: minmax(280px, 40%) minmax(0, 1fr);
    gap: 10px;
    padding: 0 8px 8px;
    min-height: 0;
    flex: 1;
  }
  .list,
  .detail {
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border);
    border-radius: 6px;
    overflow: auto;
  }
  .head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 6px 8px;
    border-bottom: 1px solid var(--border);
    color: var(--muted);
  }
  .summary {
    margin: 0;
    padding: 6px 8px;
    border-bottom: 1px solid var(--border);
    color: #d14b4b;
    font-size: 12px;
  }
  .summary.ok {
    color: #2e9e5b;
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow: auto;
  }
  li {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 6px;
    border-bottom: 1px solid var(--border);
  }
  li.selected {
    background: var(--hover);
  }
  li.dragging {
    opacity: 0.4;
  }
  li.before {
    box-shadow: inset 0 2px 0 var(--accent);
  }
  li.after {
    box-shadow: inset 0 -2px 0 var(--accent);
  }
  .number {
    color: var(--muted);
    font-size: 11px;
    width: 18px;
    text-align: right;
  }
  .row {
    flex: 1;
    min-width: 0;
    display: flex;
    gap: 8px;
    align-items: center;
    text-align: left;
    border: 0;
    background: none;
    padding: 6px 4px;
    cursor: grab;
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
  .path {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .missing {
    color: #d14b4b;
    font-size: 11px;
  }
  .state {
    font-weight: 700;
    min-width: 14px;
    text-align: center;
  }
  .state.passed {
    color: #2e9e5b;
  }
  .state.failed,
  .state.error {
    color: #d14b4b;
  }
  .state.skipped,
  .state.notRun {
    color: var(--muted);
  }
  .state.running {
    color: var(--accent);
  }
  .spin {
    animation: pulse 1s ease-in-out infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.25;
    }
  }
  .ms,
  .muted {
    color: var(--muted);
    font-size: 11px;
  }
  .tools {
    display: flex;
  }
  .tools button {
    border: 0;
    background: none;
    padding: 2px 5px;
    color: var(--muted);
  }
  .tools button:hover:not(:disabled) {
    color: inherit;
  }
  .empty {
    color: var(--muted);
    padding: 12px;
    margin: 0;
  }
  .detail {
    padding: 8px 10px;
    gap: 8px;
  }
  .summaryline {
    display: flex;
    gap: 10px;
    align-items: baseline;
    flex-wrap: wrap;
  }
  .link {
    border: 0;
    background: none;
    color: var(--accent);
    margin-left: auto;
  }
  .message {
    margin: 0;
    white-space: pre-wrap;
    font: 12px var(--mono);
    color: #d14b4b;
    max-height: 30%;
    overflow: auto;
  }
  nav {
    display: flex;
  }
  nav button {
    border-color: transparent;
    background: none;
  }
  nav button.selected {
    background: var(--hover);
  }
  .scroll {
    overflow: auto;
    flex: 1;
    min-height: 0;
  }
  table {
    border-collapse: collapse;
    font: 12px var(--mono);
  }
  th,
  td {
    text-align: left;
    vertical-align: top;
    padding: 3px 12px 3px 0;
  }
  th {
    color: var(--muted);
    font-weight: 500;
  }
  td {
    word-break: break-all;
  }
</style>

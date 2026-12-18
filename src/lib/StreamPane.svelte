<script lang="ts">
  import Composer from "./Composer.svelte";
  import ConsoleView from "./ConsoleView.svelte";
  import EventLog from "./EventLog.svelte";
  import type { Tab } from "./store.svelte";
  import TestsView from "./TestsView.svelte";

  let { tab }: { tab: Tab } = $props();
  let chosen = $state<"Log" | "Tests" | "Console">("Log");

  const passed = $derived(tab.tests.filter((t) => t.passed).length);
  const failed = $derived(tab.tests.length - passed);
  const available = $derived([
    "Log" as const,
    ...(tab.tests.length ? (["Tests"] as const) : []),
    ...(tab.console.length ? (["Console"] as const) : []),
  ]);
  const section = $derived(available.includes(chosen) ? chosen : "Log");

  const conn = $derived(tab.log.state);
  const status = $derived.by(() => {
    switch (conn.kind) {
      case "idle":
        return "Not connected";
      case "connecting":
        return "Connecting…";
      case "open":
        return "Connected";
      case "reconnecting":
        return `Reconnecting in ${Math.ceil(conn.inMs / 1000)} s (attempt ${conn.attempt})`;
      case "closed":
        return "Closed";
    }
  });
</script>

<div class="summary">
  <strong
    class:ok={conn.kind === "open"}
    class:bad={conn.kind === "closed" && !!tab.sendError}
    data-status={conn.kind}
  >
    {status}
  </strong>
  <nav>
    {#each available as name (name)}
      <button class:selected={section === name} onclick={() => (chosen = name)}>
        {#if name === "Tests"}
          Tests <span class:ok={failed === 0} class:bad={failed > 0}>
            {passed}/{tab.tests.length}
          </span>
        {:else if name === "Console"}
          Console ({tab.console.length})
        {:else}
          {name}
        {/if}
      </button>
    {/each}
  </nav>
</div>
{#if tab.sendError}<pre class="error" role="alert">{tab.sendError}</pre>{/if}

{#if section === "Tests"}
  <TestsView tests={tab.tests} />
{:else if section === "Console"}
  <ConsoleView lines={tab.console} />
{:else}
  <EventLog {tab} />
  {#if tab.draft.kind === "ws"}<Composer {tab} />{/if}
{/if}

<style>
  .summary {
    display: flex;
    gap: 14px;
    align-items: center;
    margin-bottom: 8px;
  }
  .ok {
    color: #2e9e5b;
  }
  .bad,
  .error {
    color: #d14b4b;
  }
  nav {
    margin-left: auto;
    display: flex;
  }
  nav button {
    border-color: transparent;
    background: none;
  }
  nav button.selected {
    background: var(--hover);
  }
  .error {
    white-space: pre-wrap;
    margin: 0 0 8px;
    font-family: var(--mono);
    overflow: auto;
    max-height: 40%;
    flex-shrink: 0;
  }
</style>

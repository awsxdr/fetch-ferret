<script lang="ts">
  import type { Event as StreamEvent } from "./bindings/Event";
  import CodeEditor from "./CodeEditor.svelte";
  import { store, type Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();
  const log = $derived(tab.log);

  const ROW = 24;
  type Filter = "all" | "received" | "sent" | "system";
  let filter = $state<Filter>("all");
  let search = $state("");
  let scroller = $state<HTMLDivElement>();
  let scrollTop = $state(0);
  let height = $state(300);
  /** Keep the newest event in view, until the user scrolls up to read. */
  let follow = $state(true);

  const system = (e: StreamEvent) => !["received", "sent"].includes(e.kind);
  const shown = $derived.by(() => {
    const text = search.trim().toLowerCase();
    return log.events.filter((e) => {
      if (filter === "system" ? !system(e) : filter !== "all" && e.kind !== filter) return false;
      return !text || e.data.toLowerCase().includes(text) || e.label.toLowerCase().includes(text);
    });
  });
  const first = $derived(Math.max(0, Math.floor(scrollTop / ROW) - 4));
  const last = $derived(Math.min(shown.length, Math.ceil((scrollTop + height) / ROW) + 4));
  const visible = $derived(shown.slice(first, last));
  const selected = $derived(log.events.find((e) => e.seq === log.selected) ?? null);

  $effect(() => {
    void shown.length;
    if (follow && scroller) scroller.scrollTop = scroller.scrollHeight;
  });

  function onscroll() {
    if (!scroller) return;
    scrollTop = scroller.scrollTop;
    follow = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < ROW;
  }

  const icons: Record<string, string> = {
    received: "↓",
    sent: "↑",
    open: "●",
    close: "○",
    error: "✕",
    info: "ⓘ",
  };

  function time(at: number) {
    const d = new Date(at);
    const two = (n: number, w = 2) => String(n).padStart(w, "0");
    return `${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}.${two(d.getMilliseconds(), 3)}`;
  }

  const preview = (e: StreamEvent) => e.data.replace(/\s+/g, " ").slice(0, 300);

  function pretty(e: StreamEvent) {
    if (e.binary || e.data.length > 1_000_000) return { text: e.data, language: "text" };
    try {
      return { text: JSON.stringify(JSON.parse(e.data), null, 2), language: "json" };
    } catch {
      return { text: e.data, language: "text" };
    }
  }

  function size(bytes: number) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  }

  const copy = (text: string) => navigator.clipboard?.writeText(text);

  function keydown(event: KeyboardEvent) {
    const i = shown.findIndex((e) => e.seq === log.selected);
    const move = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (!move) return;
    event.preventDefault();
    const next = shown[Math.min(shown.length - 1, Math.max(0, i + move))];
    if (next) {
      log.selected = next.seq;
      follow = false;
    }
  }
</script>

<div class="log">
  <div class="tools">
    <select aria-label="Show" bind:value={filter}>
      <option value="all">All</option>
      <option value="received">Received</option>
      <option value="sent">Sent</option>
      <option value="system">Connection</option>
    </select>
    <input type="search" placeholder="Filter" aria-label="Filter events" bind:value={search} />
    <span class="count" data-count>
      {shown.length === log.events.length
        ? `${log.events.length} events`
        : `${shown.length} of ${log.events.length}`}
    </span>
    <button disabled={!log.events.length} onclick={() => store.clearLog(tab)}>Clear</button>
  </div>

  {#if log.dropped}
    <p class="dropped" data-dropped>
      {log.dropped.toLocaleString()} older events were dropped to keep the last 10,000.
    </p>
  {/if}

  <div
    class="scroller"
    role="listbox"
    tabindex="0"
    aria-label="Events"
    bind:this={scroller}
    bind:clientHeight={height}
    {onscroll}
    onkeydown={keydown}
  >
    {#if !shown.length}
      <p class="empty">
        {log.events.length ? "No events match." : "Nothing yet. Connect to see events."}
      </p>
    {:else}
      <div class="space" style:height="{shown.length * ROW}px">
        {#each visible as e, i (e.seq)}
          <button
            class="row {e.kind}"
            class:selected={e.seq === log.selected}
            style:top="{(first + i) * ROW}px"
            style:height="{ROW}px"
            role="option"
            aria-selected={e.seq === log.selected}
            data-seq={e.seq}
            data-kind={e.kind}
            onclick={() => (log.selected = e.seq === log.selected ? null : e.seq)}
          >
            <span class="when">{time(e.at)}</span>
            <span class="icon" aria-hidden="true">{icons[e.kind]}</span>
            {#if e.kind === "received" || e.kind === "sent"}
              <span class="label">{e.label}</span>
            {/if}
            <span class="text">{preview(e)}</span>
            {#if e.truncated}<span class="size">{size(e.size)}</span>{/if}
          </button>
        {/each}
      </div>
    {/if}
  </div>

  {#if selected}
    <div class="detail" data-detail>
      <div class="head">
        <strong>{selected.kind === "received" ? "Received" : selected.kind}</strong>
        <span>{selected.label}</span>
        {#if selected.id}<span>id {selected.id}</span>{/if}
        <span>{time(selected.at)}</span>
        {#if selected.kind === "received" || selected.kind === "sent"}
          <span>{size(selected.size)}</span>
        {/if}
        <button onclick={() => copy(selected.data)}>Copy</button>
      </div>
      {#if selected.truncated}
        <p class="dropped">
          Showing the first 1 MB of {size(selected.size)}.
        </p>
      {/if}
      {#if selected.kind === "open"}
        <table>
          <tbody>
            <tr><th>Status</th><td>{selected.data}</td></tr>
            {#each selected.headers as [name, value], i (i)}
              <tr><th>{name}</th><td>{value}</td></tr>
            {/each}
          </tbody>
        </table>
      {:else}
        {#key selected.seq}
          {@const p = pretty(selected)}
          <CodeEditor value={p.text} language={p.language} readonly />
        {/key}
      {/if}
    </div>
  {/if}
</div>

<style>
  .log {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
    gap: 6px;
  }
  .tools {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .tools input {
    flex: 1;
    min-width: 0;
  }
  .count {
    color: var(--muted);
    font-size: 12px;
    white-space: nowrap;
  }
  .dropped {
    margin: 0;
    color: #c2571a;
    font-size: 12px;
  }
  .scroller {
    flex: 1 1 55%;
    min-height: 60px;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: 6px;
    position: relative;
  }
  .space {
    position: relative;
  }
  .empty {
    margin: 10px;
    color: var(--muted);
  }
  .row {
    position: absolute;
    left: 0;
    right: 0;
    display: flex;
    gap: 8px;
    align-items: center;
    padding: 0 8px;
    border: none;
    border-radius: 0;
    background: none;
    text-align: left;
    font-family: var(--mono);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    box-sizing: border-box;
  }
  .row:hover {
    background: var(--hover);
  }
  .row.selected {
    background: color-mix(in srgb, var(--accent, #7a4f2d) 22%, transparent);
  }
  .when {
    color: var(--muted);
    flex-shrink: 0;
  }
  .icon {
    width: 1em;
    text-align: center;
    flex-shrink: 0;
  }
  .received .icon {
    color: #2e9e5b;
  }
  .sent .icon {
    color: #3b7dd8;
  }
  .error .icon,
  .error .text {
    color: #d14b4b;
  }
  .info .text,
  .close .text {
    color: var(--muted);
  }
  .label {
    background: var(--hover);
    border-radius: 4px;
    padding: 0 5px;
    font-size: 11px;
    flex-shrink: 0;
  }
  .text {
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .size {
    margin-left: auto;
    color: var(--muted);
    flex-shrink: 0;
  }
  .detail {
    flex: 1 1 40%;
    min-height: 80px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .head {
    display: flex;
    gap: 12px;
    align-items: center;
    color: var(--muted);
    font-size: 12px;
  }
  .head strong {
    color: inherit;
    text-transform: capitalize;
  }
  .head button {
    margin-left: auto;
  }
  table {
    border-collapse: collapse;
    font-family: var(--mono);
    font-size: 12px;
    overflow: auto;
  }
  th,
  td {
    text-align: left;
    vertical-align: top;
    padding: 2px 12px 2px 0;
  }
  th {
    color: var(--muted);
    font-weight: 500;
  }
  td {
    word-break: break-all;
  }
</style>

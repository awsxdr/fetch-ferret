<script lang="ts">
  import { store, type Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();

  let kind = $state<"text" | "json">("text");
  let text = $state("");
  let problem = $state<string | null>(null);
  const connected = $derived(tab.log.state.kind === "open");

  function pick(index: string) {
    const message = tab.draft.messages[Number(index)];
    if (!message) return;
    kind = message.kind;
    text = message.content;
    problem = null;
  }

  async function send() {
    if (!connected || !text) return;
    if (kind === "json") {
      try {
        JSON.parse(text);
      } catch {
        // `{{variables}}` aren't JSON until they're substituted, so this only warns.
        if (!text.includes("{{")) return void (problem = "That isn't valid JSON.");
      }
    }
    problem = null;
    await store.sendMessage(tab, text);
  }
</script>

<div class="composer">
  <div class="line">
    <select aria-label="Message type" bind:value={kind}>
      <option value="text">Text</option>
      <option value="json">JSON</option>
    </select>
    <select
      aria-label="Saved messages"
      disabled={!tab.draft.messages.length}
      value=""
      onchange={(e) => {
        pick(e.currentTarget.value);
        e.currentTarget.value = "";
      }}
    >
      <option value="">{tab.draft.messages.length ? "Saved message…" : "No saved messages"}</option>
      {#each tab.draft.messages as m, i (i)}
        <option value={i}>{m.name || `Message ${i + 1}`}</option>
      {/each}
    </select>
    {#if problem}<span class="problem">{problem}</span>{/if}
    <button class="primary" disabled={!connected || !text} title="Ctrl+Enter" onclick={send}>
      Send
    </button>
  </div>
  <textarea
    aria-label="Message to send"
    placeholder={connected ? "Type a message to send" : "Connect to send messages"}
    rows="3"
    spellcheck="false"
    bind:value={text}
    onkeydown={(e) => {
      if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        e.stopPropagation();
        send();
      }
    }}></textarea>
</div>

<style>
  .composer {
    display: grid;
    gap: 6px;
  }
  .line {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .line button {
    margin-left: auto;
  }
  .problem {
    color: #d14b4b;
    font-size: 12px;
  }
  textarea {
    resize: vertical;
    font-family: var(--mono);
    font-size: 12px;
  }
</style>

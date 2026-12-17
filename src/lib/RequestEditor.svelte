<script lang="ts">
  import { api } from "./api";
  import type { BodyType } from "./bindings/BodyType";
  import CodeEditor from "./CodeEditor.svelte";
  import Icon from "./Icon.svelte";
  import Params from "./Params.svelte";
  import { isDirty, store, type Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();

  const sections = ["Params", "Headers", "Body", "Pre", "Post", "Tests", "Settings", "Docs"];
  let section = $state("Params");
  const methods = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
  const bodyTypes: BodyType[] = ["json", "text", "xml", "form", "multipart", "file"];

  function setBodyType(value: string) {
    if (!value) tab.draft.body = null;
    else if (tab.draft.body) tab.draft.body.kind = value as BodyType;
    else tab.draft.body = { kind: value as BodyType, content: "", fields: [] };
  }

  const triState = (v: string) => (v === "" ? null : v === "true");
</script>

<div class="bar">
  <select aria-label="Method" bind:value={tab.draft.method}>
    {#each methods.includes(tab.draft.method) ? methods : [...methods, tab.draft.method] as m (m)}
      <option>{m}</option>
    {/each}
  </select>
  <input
    class="url"
    placeholder="https://api.example.com/orders"
    spellcheck="false"
    bind:value={tab.draft.url}
  />
  {#if tab.sending}
    <button onclick={() => api.cancel(tab.sending!)}>Cancel</button>
  {:else}
    <button class="primary" title="Ctrl+Enter" onclick={() => store.send(tab)}>Send</button>
  {/if}
  <button
    class="icon"
    title="Save (Ctrl+S)"
    aria-label="Save"
    disabled={(!isDirty(tab) && !tab.untitled) || !!tab.conflict}
    onclick={() => store.save(tab)}
  >
    <Icon name="save" />
  </button>
</div>

<nav>
  {#each sections as s (s)}
    <button class:selected={section === s} onclick={() => (section = s)}>{s}</button>
  {/each}
</nav>

<div class="content">
  {#if section === "Params"}
    <Params bind:items={tab.draft.query} />
  {:else if section === "Headers"}
    <Params bind:items={tab.draft.headers} />
  {:else if section === "Body"}
    <label>
      Type
      <select
        value={tab.draft.body?.kind ?? ""}
        onchange={(e) => setBodyType(e.currentTarget.value)}
      >
        <option value="">none</option>
        {#each bodyTypes as t (t)}<option>{t}</option>{/each}
      </select>
    </label>
    {#if tab.draft.body}
      {@const kind = tab.draft.body.kind}
      {#if kind === "form" || kind === "multipart"}
        <Params bind:items={tab.draft.body.fields} files={kind === "multipart"} />
      {:else if kind === "file"}
        <input placeholder="Path relative to the project" bind:value={tab.draft.body.content} />
      {:else}
        <CodeEditor bind:value={tab.draft.body.content} language={kind} />
      {/if}
    {/if}
  {:else if section === "Pre" || section === "Post" || section === "Tests"}
    <p class="note">Scripts are saved with the request, but won't run until milestone 4.</p>
    {#if section === "Pre"}
      <CodeEditor bind:value={tab.draft.scripts.pre} language="javascript" />
    {:else if section === "Post"}
      <CodeEditor bind:value={tab.draft.scripts.post} language="javascript" />
    {:else}
      <CodeEditor bind:value={tab.draft.scripts.tests} language="javascript" />
    {/if}
  {:else if section === "Settings"}
    <div class="settings">
      <label>
        Timeout
        <input
          placeholder="30s"
          value={tab.draft.settings.timeout ?? ""}
          oninput={(e) => (tab.draft.settings.timeout = e.currentTarget.value || null)}
        />
      </label>
      <label>
        Follow redirects
        <select
          value={String(tab.draft.settings.followRedirects ?? "")}
          onchange={(e) => (tab.draft.settings.followRedirects = triState(e.currentTarget.value))}
        >
          <option value="">default (yes)</option>
          <option value="true">yes</option>
          <option value="false">no</option>
        </select>
      </label>
      <label>
        Verify TLS certificates
        <select
          value={String(tab.draft.settings.verifyTls ?? "")}
          onchange={(e) => (tab.draft.settings.verifyTls = triState(e.currentTarget.value))}
        >
          <option value="">default (yes)</option>
          <option value="true">yes</option>
          <option value="false">no</option>
        </select>
      </label>
    </div>
  {:else}
    <CodeEditor bind:value={tab.draft.docs} />
  {/if}
</div>

<style>
  .bar {
    display: flex;
    gap: 6px;
  }
  .url {
    flex: 1;
    min-width: 0;
    font-family: var(--mono);
  }
  nav {
    display: flex;
    gap: 2px;
    margin-block: 8px;
  }
  nav button {
    border-color: transparent;
    background: none;
  }
  nav button.selected {
    background: var(--hover);
  }
  .content {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .note {
    margin: 0;
    color: var(--muted);
  }
  .settings {
    display: grid;
    gap: 10px;
    max-width: 340px;
  }
  .settings label {
    display: grid;
    gap: 4px;
  }
</style>

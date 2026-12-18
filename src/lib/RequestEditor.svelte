<script lang="ts">
  import { api } from "./api";
  import AuthEditor from "./AuthEditor.svelte";
  import OAuthStatus from "./OAuthStatus.svelte";
  import type { BodyType } from "./bindings/BodyType";
  import type { InheritedHeader } from "./bindings/InheritedHeader";
  import CodeEditor from "./CodeEditor.svelte";
  import Icon from "./Icon.svelte";
  import Params from "./Params.svelte";
  import { isDirty, store, type Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();

  const kind = $derived(tab.draft.kind);
  const streams = $derived(kind !== "http");
  // A WebSocket has messages to send where the other kinds have a body.
  const sections = $derived([
    "Params",
    "Headers",
    "Auth",
    kind === "ws" ? "Messages" : "Body",
    "Pre",
    "Post",
    "Tests",
    "Settings",
    "Docs",
  ]);
  let section = $state("Params");

  let inherited = $state<InheritedHeader[]>([]);
  $effect(() => {
    const headers = $state.snapshot(tab.draft.headers);
    const path = tab.untitled ? null : tab.path;
    void store.revision;
    let stale = false;
    api.inheritedHeaders(path, headers).then(
      (found) => {
        if (!stale) inherited = found;
      },
      // A broken project or folder file is already reported under the URL bar.
      () => {
        if (!stale) inherited = [];
      },
    );
    return () => {
      stale = true;
    };
  });

  function origin(file: string) {
    if (file === "project.yaml") return "project";
    const folder = file.replace(/^requests\/?/, "").replace(/\/?_folder\.yaml$/, "");
    return folder ? `${folder}/` : "requests/";
  }

  let problem = $state<string | null>(null);
  $effect(() => {
    const request = $state.snapshot(tab.draft);
    const path = tab.untitled ? null : tab.path;
    void store.revision;
    let stale = false;
    const timer = setTimeout(async () => {
      const found = request.url ? await api.check(path, request).catch(String) : null;
      if (!stale) problem = found;
    }, 250);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  });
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
  {#if kind === "ws"}
    <span class="kind ws" title="WebSocket">WS</span>
  {:else}
    {#if kind === "sse"}<span class="kind sse" title="Server-sent events">SSE</span>{/if}
    <select aria-label="Method" bind:value={tab.draft.method}>
      {#each methods.includes(tab.draft.method) ? methods : [...methods, tab.draft.method] as m (m)}
        <option>{m}</option>
      {/each}
    </select>
  {/if}
  <input
    class="url"
    placeholder={kind === "ws"
      ? "wss://api.example.com/live"
      : kind === "sse"
        ? "https://api.example.com/events"
        : "https://api.example.com/orders"}
    spellcheck="false"
    bind:value={tab.draft.url}
  />
  {#if !streams}
    {#if tab.sending}
      <button onclick={() => api.cancel(tab.sending!)}>Cancel</button>
    {:else}
      <button class="primary" title="Ctrl+Enter" onclick={() => store.send(tab)}>Send</button>
    {/if}
  {:else if tab.sending}
    <button onclick={() => api.cancel(tab.sending!)}>Cancel</button>
  {:else if tab.log.active}
    <button title="Close the connection" onclick={() => store.disconnect(tab)}>Disconnect</button>
  {:else}
    <button class="primary" title="Ctrl+Enter" onclick={() => store.connect(tab)}>
      {tab.log.state.kind === "closed" ? "Reconnect" : "Connect"}
    </button>
    {#if tab.draft.scripts.tests.trim()}
      <button
        title="Runs the Tests script, which connects by itself"
        onclick={() => store.runTest(tab)}
      >
        Run test
      </button>
    {/if}
  {/if}
  {#if kind !== "ws"}
    <button
      title="Copy this request as a curl command"
      aria-label="Copy as curl"
      onclick={() => (store.dialog = { kind: "curlCopy" })}
    >
      curl
    </button>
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

{#if problem}
  <div class="problem">
    <span>{problem}</span>
    {#if problem.startsWith("unresolved variables")}
      <button onclick={() => (store.dialog = { kind: "variables" })}>Variables</button>
    {/if}
  </div>
{/if}

<nav>
  {#each sections as s (s)}
    <button class:selected={section === s} onclick={() => (section = s)}>{s}</button>
  {/each}
</nav>

<div class="content">
  {#if section === "Params"}
    <Params bind:items={tab.draft.query} />
  {:else if section === "Headers"}
    <div class="headers">
      {#if inherited.length}
        <div class="inherited">
          <h4>Inherited</h4>
          {#each inherited as h, i (i)}
            <div class="row">
              <input readonly aria-label="Inherited header name" value={h.name} />
              <input readonly aria-label="Value of inherited header {h.name}" value={h.value} />
              <span title={h.file}>from {origin(h.file)}</span>
            </div>
          {/each}
          <h4>This request</h4>
        </div>
      {/if}
      <Params bind:items={tab.draft.headers} />
    </div>
  {:else if section === "Auth"}
    <div class="authpane">
      <AuthEditor bind:auth={tab.draft.auth} inherit="Inherit" />
      <OAuthStatus {tab} />
    </div>
  {:else if section === "Messages"}
    <div class="messages">
      <p class="note">
        Saved messages to send once connected. Pick one in the box under the log, or send it from
        here. <code>{"{{variables}}"}</code> are filled in when it's sent.
      </p>
      {#each tab.draft.messages as message, i (i)}
        <div class="message">
          <div class="line">
            <input aria-label="Message name" placeholder="Name" bind:value={message.name} />
            <select aria-label="Message type" bind:value={message.kind}>
              <option value="text">Text</option>
              <option value="json">JSON</option>
            </select>
            <button
              type="button"
              disabled={tab.log.state.kind !== "open" || !message.content}
              onclick={() => store.sendMessage(tab, message.content)}
            >
              Send
            </button>
            <button
              type="button"
              aria-label="Remove {message.name || `message ${i + 1}`}"
              onclick={() => tab.draft.messages.splice(i, 1)}
            >
              ×
            </button>
          </div>
          <textarea
            aria-label="Content of {message.name || `message ${i + 1}`}"
            rows="3"
            spellcheck="false"
            bind:value={message.content}></textarea>
        </div>
      {/each}
      <div>
        <button
          type="button"
          onclick={() => tab.draft.messages.push({ name: "", kind: "text", content: "" })}
        >
          + Add message
        </button>
      </div>
    </div>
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
    <p class="note">
      {#if section === "Tests" && streams}
        Runs when you press Run test. Connect with <code>await socket.connect()</code>, then
        <code>socket.send(...)</code>, <code>await socket.expect(m =&gt; ...)</code> and
        <code>socket.close()</code>. Pre runs before it, and Post after the connection closes.
      {:else if section === "Pre"}
        Runs before the request is sent, after the project's and folders' Pre scripts. Change the
        request with <code>req</code>, or call <code>skip("reason")</code> to skip it when another
        script runs it with <code>run()</code>.
      {:else if section === "Post"}
        Runs after the response arrives. Use <code>res</code> and
        <code>vars.set("name", value)</code> to keep values for other requests.
      {:else}
        Checks on the response, written with <code>test("name", () =&gt; ...)</code> and
        <code>expect(...)</code>.
      {/if}
    </p>
    {#if section === "Pre"}
      <CodeEditor
        bind:value={tab.draft.scripts.pre}
        language="javascript"
        script="pre"
        streaming={streams}
      />
    {:else if section === "Post"}
      <CodeEditor
        bind:value={tab.draft.scripts.post}
        language="javascript"
        script="post"
        streaming={streams}
      />
    {:else}
      <CodeEditor
        bind:value={tab.draft.scripts.tests}
        language="javascript"
        script="tests"
        streaming={streams}
      />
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
      {#if streams}
        <label class="check">
          <input
            type="checkbox"
            checked={tab.draft.settings.autoReconnect ?? false}
            onchange={(e) => (tab.draft.settings.autoReconnect = e.currentTarget.checked || null)}
          />
          Reconnect automatically when the connection drops
        </label>
      {/if}
      <label>
        Use the cookie jar
        <select
          value={String(tab.draft.settings.cookies ?? "")}
          onchange={(e) => (tab.draft.settings.cookies = triState(e.currentTarget.value))}
        >
          <option value="">default (yes)</option>
          <option value="true">yes</option>
          <option value="false">no</option>
        </select>
      </label>
      <label class:hidden={kind === "ws"}>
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
  .authpane {
    overflow: auto;
    min-height: 0;
  }
  .bar {
    display: flex;
    gap: 6px;
  }
  .url {
    flex: 1;
    min-width: 0;
    font-family: var(--mono);
  }
  .problem {
    display: flex;
    gap: 10px;
    align-items: center;
    margin-top: 6px;
    color: #c2571a;
  }
  .problem button {
    padding: 3px 8px;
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
  .headers {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-height: 0;
    overflow: auto;
  }
  .inherited {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .inherited h4 {
    margin: 4px 0 0;
    font-size: 11px;
    font-weight: 500;
    color: var(--muted);
  }
  .inherited .row {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .inherited input {
    flex: 1;
    min-width: 0;
    font-family: var(--mono);
    color: var(--muted);
    background: var(--hover);
  }
  .inherited span {
    width: 110px;
    flex-shrink: 0;
    font-size: 11px;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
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
  .settings label.check {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .settings label.hidden {
    display: none;
  }
  .kind {
    align-self: center;
    font: 600 11px var(--mono);
    padding: 2px 6px;
    border-radius: 4px;
    background: var(--hover);
  }
  .kind.sse {
    color: #8a5fd1;
  }
  .kind.ws {
    color: #17a2a2;
  }
  .messages {
    display: flex;
    flex-direction: column;
    gap: 10px;
    overflow: auto;
    min-height: 0;
  }
  .message {
    display: grid;
    gap: 4px;
  }
  .message .line {
    display: flex;
    gap: 6px;
  }
  .message .line input {
    flex: 1;
    min-width: 0;
  }
  .message textarea {
    font-family: var(--mono);
    font-size: 12px;
    resize: vertical;
  }
</style>

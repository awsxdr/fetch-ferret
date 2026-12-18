<script lang="ts">
  import { open as pickFile } from "@tauri-apps/plugin-dialog";
  import { api, type NetworkSettings } from "./api";
  import Modal from "./Modal.svelte";
  import { store } from "./store.svelte";

  let settings = $state<NetworkSettings | null>(null);
  let original = $state("");
  let problems = $state<string[]>([]);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let confirmingClose = $state(false);
  let password = $state("");
  let passwordSet = $state(false);

  async function load() {
    try {
      const loaded = await api.networkSettings();
      settings = loaded;
      original = JSON.stringify(loaded);
      passwordSet = await api.proxyPasswordSet();
    } catch (e) {
      error = String(e);
    }
  }
  load();

  const dirty = $derived(!!settings && JSON.stringify(settings) !== original);

  async function browse(done: (path: string) => void, title: string) {
    const path = await pickFile({
      title,
      directory: false,
      multiple: false,
      filters: [{ name: "Certificates and keys", extensions: ["pem", "crt", "cer", "der", "key"] }],
    });
    if (typeof path === "string") done(path);
  }

  async function save() {
    if (!settings || busy) return;
    busy = true;
    error = null;
    try {
      problems = await api.saveNetworkSettings($state.snapshot(settings));
      original = JSON.stringify(settings);
      confirmingClose = false;
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }

  async function setPassword(value: string | null) {
    await api.setProxyPassword(value);
    passwordSet = value !== null;
    password = "";
  }

  function close() {
    if (dirty && !confirmingClose) confirmingClose = true;
    else store.dialog = null;
  }
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && close()} />

<Modal title="Settings" onclose={close} width={780}>
  {#if settings}
    <p class="note">These are saved on this machine only, not in your projects.</p>
    <div class="scroll">
      <section>
        <h3>Proxy</h3>
        <div class="modes" role="radiogroup" aria-label="Proxy">
          {#each [["system", "Use the system's proxy settings"], ["none", "No proxy"], ["custom", "Custom proxy"]] as const as [mode, label] (mode)}
            <label class="radio">
              <input
                type="radio"
                name="proxy-mode"
                value={mode}
                checked={settings.proxy.mode === mode}
                onchange={() => settings && (settings.proxy.mode = mode)}
              />
              {label}
            </label>
          {/each}
        </div>
        {#if settings.proxy.mode === "custom"}
          <div class="grid">
            <label>
              Address
              <input
                placeholder="http://proxy.example.com:8080"
                spellcheck="false"
                bind:value={settings.proxy.url}
              />
            </label>
            <label>
              Username <span class="muted">(optional)</span>
              <input autocomplete="off" spellcheck="false" bind:value={settings.proxy.username} />
            </label>
            <div class="password">
              <label>
                Password <span class="muted">(this session only)</span>
                <input
                  type="password"
                  autocomplete="off"
                  placeholder={passwordSet ? "Set for this session" : "Type it each session"}
                  bind:value={password}
                />
              </label>
              <button disabled={!password} onclick={() => setPassword(password)}>Set</button>
              {#if passwordSet}<button onclick={() => setPassword(null)}>Clear</button>{/if}
            </div>
            <label class="wide">
              Don't use the proxy for <span class="muted">(comma separated)</span>
              <input
                placeholder="internal.example.com, *.local, 10.0.0.0/8"
                spellcheck="false"
                bind:value={settings.proxy.noProxy}
              />
            </label>
          </div>
          <p class="muted">
            Local addresses (localhost and 127.0.0.1) never use it. WebSocket connections don't use
            a custom proxy yet.
          </p>
        {/if}
      </section>

      <section>
        <h3>Certificate authorities</h3>
        <p class="muted">
          Extra authorities to trust, for APIs behind a private or corporate certificate. PEM or DER
          files.
        </p>
        {#each Array.from(settings.caFiles.keys()) as i (i)}
          <div class="row">
            <input
              aria-label="Certificate authority file"
              spellcheck="false"
              bind:value={settings.caFiles[i]}
            />
            <button
              onclick={() =>
                browse(
                  (p) => settings && (settings.caFiles[i] = p),
                  "Choose a certificate authority",
                )}
            >
              Browse…
            </button>
            <button aria-label="Remove" onclick={() => settings?.caFiles.splice(i, 1)}>×</button>
          </div>
        {/each}
        <div>
          <button onclick={() => settings?.caFiles.push("")}>+ Add a certificate authority</button>
        </div>
      </section>

      <section>
        <h3>Client certificates</h3>
        <p class="muted">
          For APIs that ask you to prove who you are (mutual TLS). Each is sent only to the hosts
          it's for. The key must be an unencrypted PEM file. If yours is encrypted, decrypt a copy
          with <code>openssl pkey</code>.
        </p>
        {#each settings.clientCerts as cert, i (i)}
          <div class="cert">
            <label>
              Host <span class="muted">(api.example.com or *.example.com)</span>
              <input spellcheck="false" bind:value={cert.host} />
            </label>
            <div class="row">
              <input
                aria-label="Certificate file"
                placeholder="Certificate (PEM)"
                spellcheck="false"
                bind:value={cert.cert}
              />
              <button onclick={() => browse((p) => (cert.cert = p), "Choose the certificate")}>
                Browse…
              </button>
            </div>
            <div class="row">
              <input
                aria-label="Key file"
                placeholder="Private key (PEM)"
                spellcheck="false"
                bind:value={cert.key}
              />
              <button onclick={() => browse((p) => (cert.key = p), "Choose the private key")}>
                Browse…
              </button>
              <button aria-label="Remove" onclick={() => settings?.clientCerts.splice(i, 1)}>
                ×
              </button>
            </div>
          </div>
        {/each}
        <div>
          <button onclick={() => settings?.clientCerts.push({ host: "", cert: "", key: "" })}>
            + Add a client certificate
          </button>
        </div>
      </section>
    </div>

    {#if problems.length}
      <div class="problems" role="alert">
        <strong>Saved, but there's a problem:</strong>
        <ul>
          {#each problems as p (p)}<li>{p}</li>{/each}
        </ul>
      </div>
    {/if}
    {#if error}<p class="bad">{error}</p>{/if}
    <footer>
      {#if confirmingClose}
        <span>You have unsaved changes.</span>
        <button onclick={() => (store.dialog = null)}>Discard them</button>
        <button onclick={() => (confirmingClose = false)}>Keep editing</button>
      {/if}
      <button class="primary" disabled={!dirty || busy} onclick={save}>Save</button>
    </footer>
  {:else if error}
    <p class="bad">{error}</p>
  {/if}
</Modal>

<style>
  .note {
    margin: 0;
    color: var(--muted);
  }
  .scroll {
    overflow: auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    gap: 18px;
    max-height: 60vh;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  h3 {
    margin: 0;
    font-size: 13px;
  }
  .modes {
    display: flex;
    gap: 16px;
    flex-wrap: wrap;
  }
  .radio {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
  }
  .grid label,
  .cert label {
    display: grid;
    gap: 4px;
  }
  .wide {
    grid-column: 1 / -1;
  }
  .password {
    display: flex;
    gap: 6px;
    align-items: end;
  }
  .password label {
    flex: 1;
  }
  .row {
    display: flex;
    gap: 6px;
  }
  .row input {
    flex: 1;
    min-width: 0;
    font-family: var(--mono);
  }
  .cert {
    display: grid;
    gap: 6px;
    padding: 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  .muted {
    color: var(--muted);
    font-weight: 400;
    margin: 0;
    font-size: 12px;
  }
  .problems {
    color: #c2571a;
  }
  .problems ul {
    margin: 4px 0 0;
    padding-left: 18px;
  }
  .bad {
    color: #d14b4b;
  }
  footer {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
    align-items: center;
  }
</style>

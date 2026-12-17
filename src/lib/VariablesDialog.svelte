<script lang="ts">
  import { api } from "./api";
  import type { ScopeConfig } from "./bindings/ScopeConfig";
  import type { VarDecl } from "./bindings/VarDecl";
  import type { VariableInfo } from "./bindings/VariableInfo";
  import { store } from "./store.svelte";

  /** Key of the Default environment in `files`. Real environment names are never empty. */
  const DEFAULT = "";
  type File = { file: string; base: string | null; original: string; config: ScopeConfig };

  let files = $state<Record<string, File>>({});
  let loaded = $state(false);
  let editing = $state(store.environment ?? DEFAULT);
  let infos = $state<VariableInfo[]>([]);
  let typing = $state<Record<string, string>>({});
  let error = $state<string | null>(null);
  let busy = $state(false);
  let confirmingClose = $state(false);
  let creating = $state(false);
  let newName = $state("");

  const fileFor = (env: string) => (env ? `environments/${env}.yaml` : "project.yaml");
  const label = (env: string) => env || "Default";

  async function read(env: string): Promise<File> {
    const { config, source } = await api.loadScope(fileFor(env));
    return { file: fileFor(env), base: source, original: JSON.stringify(config), config };
  }

  async function load() {
    const envs = [DEFAULT, ...(store.project?.environments ?? [])];
    try {
      const read_ = await Promise.all(envs.map(read));
      files = Object.fromEntries(envs.map((env, i) => [env, read_[i]]));
      loaded = true;
    } catch (e) {
      error = String(e);
    }
  }
  load();

  $effect(() => {
    void store.revision;
    const env = editing;
    api.variables(env || null).then(
      (found) => {
        if (env === editing) infos = found;
      },
      (e) => (error = String(e)),
    );
  });

  const environments = $derived(Object.keys(files));
  const declared = $derived(files[DEFAULT]?.config.vars ?? []);
  const dirty = $derived(Object.values(files).some((f) => JSON.stringify(f.config) !== f.original));
  /** Variables that an environment file mentions but Default doesn't declare. */
  const orphans = $derived.by(() => {
    const known = new Set(declared.map((v) => v.name));
    const found: { name: string; env: string; secret: boolean }[] = [];
    for (const [env, f] of Object.entries(files)) {
      if (env === DEFAULT) continue;
      for (const v of f.config.vars) {
        if (!known.has(v.name) && !found.some((o) => o.name === v.name))
          found.push({ name: v.name, env, secret: v.secret });
      }
    }
    return found;
  });

  /** Values that scripts have set in this environment this session. */
  const scripted = $derived(infos.filter((i) => i.source?.kind === "script"));

  async function clearScripted(name: string) {
    error = null;
    try {
      await api.clearScriptValue(editing || null, name);
      store.changed();
    } catch (e) {
      error = String(e);
    }
  }

  const override = (name: string) => files[editing].config.vars.find((v) => v.name === name);

  function setOverride(name: string, key: "value" | "env", value: string | null) {
    const vars = files[editing].config.vars;
    let decl = vars.find((v) => v.name === name);
    if (!decl) {
      if (value === null) return;
      vars.push({ name, value: null, env: null, secret: false });
      decl = vars[vars.length - 1];
    }
    decl[key] = value;
    if (decl.value === null && !decl.env) vars.splice(vars.indexOf(decl), 1);
  }

  function rename(decl: VarDecl, name: string) {
    for (const [env, f] of Object.entries(files)) {
      if (env === DEFAULT) continue;
      for (const v of f.config.vars) if (v.name === decl.name) v.name = name;
    }
    decl.name = name;
  }

  function remove(index: number) {
    const [{ name }] = files[DEFAULT].config.vars.splice(index, 1);
    for (const [env, f] of Object.entries(files)) {
      if (env !== DEFAULT) f.config.vars = f.config.vars.filter((v) => v.name !== name);
    }
  }

  function add(name = "", secret = false) {
    files[DEFAULT].config.vars.push({ name, value: null, env: null, secret });
    editing = DEFAULT;
  }

  function prepared(env: string, config: ScopeConfig): ScopeConfig {
    const out = $state.snapshot(config);
    const secrets = new Set(declared.filter((v) => v.secret).map((v) => v.name));
    for (const v of out.vars) {
      v.env = v.env?.trim() || null;
      if (secrets.has(v.name)) v.value = null;
      if (env === DEFAULT) {
        if (!v.secret && !v.env) v.value ??= "";
      } else {
        v.secret = false;
      }
    }
    if (env !== DEFAULT) out.vars = out.vars.filter((v) => v.value !== null || v.env);
    return out;
  }

  async function save() {
    if (busy) return;
    error = null;
    const names = declared.map((v) => v.name);
    if (names.some((n) => !n.trim())) return void (error = "Every variable needs a name.");
    const invalid = names.find((n) => !/^[\p{L}\p{N}_.-]+$/u.test(n));
    if (invalid !== undefined)
      return void (error = `"${invalid}" can only contain letters, numbers, _ - and .`);
    const duplicate = names.find((n, i) => names.indexOf(n) !== i);
    if (duplicate) return void (error = `"${duplicate}" is declared twice.`);

    busy = true;
    try {
      const changes = Object.entries(files)
        .filter(([, f]) => JSON.stringify(f.config) !== f.original)
        .map(([env, f]) => ({ file: f.file, base: f.base, config: prepared(env, f.config) }));
      await api.saveScopes(changes);
      await load();
      store.changed();
      confirmingClose = false;
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }

  function close() {
    if (dirty && !confirmingClose) confirmingClose = true;
    else store.dialog = null;
  }

  async function createEnvironment() {
    const name = newName.trim();
    if (!name) return;
    error = null;
    try {
      await api.createEnvironment(name);
      files[name] = await read(name);
      store.project = await api.refreshProject();
      editing = name;
      creating = false;
      newName = "";
    } catch (e) {
      error = String(e);
    }
  }

  async function setSecret(name: string, value: string | null) {
    error = null;
    try {
      await api.setSecret(editing || null, name, value);
      delete typing[name];
      store.changed();
    } catch (e) {
      error = String(e);
    }
  }

  function status(info: VariableInfo) {
    switch (info.source?.kind) {
      case "typed":
        return "typed this session";
      case "script":
        return "set by a script";
      case "systemEnv":
        return `from ${info.source.name}`;
      case "dotEnv":
        return `from ${info.source.name} in ${info.source.file}`;
      default:
        return "no value";
    }
  }
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && close()} />

{#snippet secretValue(name: string)}
  {@const info = infos.find((i) => i.name === name && i.secret)}
  {#if !info}
    <span class="muted">Save to type a value</span>
  {:else}
    <div class="secret">
      {#if info.source}
        <span class="masked">••••••</span>
        <span class="muted status">{status(info)}</span>
      {:else}
        <span class="missing status">no value</span>
      {/if}
      {#if info.source?.kind === "typed"}
        <button onclick={() => setSecret(name, null)}>Clear</button>
      {:else}
        <input
          type="password"
          placeholder="Type for this session"
          autocomplete="off"
          aria-label="Value of {name} for this session"
          bind:value={() => typing[name] ?? "", (x) => (typing[name] = x)}
          onkeydown={(e) => e.key === "Enter" && typing[name] && setSecret(name, typing[name])}
        />
        <button disabled={!typing[name]} onclick={() => setSecret(name, typing[name])}>Set</button>
      {/if}
    </div>
  {/if}
{/snippet}

<div class="backdrop">
  <div class="modal" role="dialog" aria-label="Variables">
    <button class="close" title="Close" aria-label="Close" onclick={close}>×</button>
    <aside>
      <h3>Environments</h3>
      {#each environments as env (env)}
        <button
          class="env"
          class:selected={editing === env}
          data-env={label(env)}
          onclick={() => (editing = env)}
        >
          {label(env)}
          {#if env === (store.environment ?? DEFAULT)}<span class="active">in use</span>{/if}
        </button>
      {/each}
      {#if creating}
        <!-- svelte-ignore a11y_autofocus -->
        <input
          autofocus
          class="new-name"
          placeholder="staging"
          aria-label="New environment name"
          spellcheck="false"
          bind:value={newName}
          onkeydown={(e) => e.key === "Enter" && createEnvironment()}
        />
      {:else}
        <button class="env muted" onclick={() => (creating = true)}>+ New</button>
      {/if}
    </aside>

    <section>
      <header>
        <h2>{label(editing)}</h2>
        <p class="muted">
          {editing
            ? "Anything you leave empty comes from Default."
            : "Every variable is declared here. Other environments can override these."}
        </p>
      </header>

      {#if loaded}
        <div class="grid" class:with-controls={!editing}>
          <span class="head">Name</span>
          <span class="head">Value</span>
          <span class="head">From env var</span>
          {#if !editing}<span class="head">Secret</span><span></span>{/if}

          {#each declared as decl, i (i)}
            {#if !editing}
              <input
                data-var={decl.name}
                data-field="name"
                placeholder="Name"
                spellcheck="false"
                bind:value={() => decl.name, (x) => rename(decl, x)}
              />
              {#if decl.secret}
                {@render secretValue(decl.name)}
              {:else}
                <input
                  data-var={decl.name}
                  data-field="value"
                  placeholder="Value"
                  spellcheck="false"
                  bind:value={() => decl.value ?? "", (x) => (decl.value = x)}
                />
              {/if}
              <input
                data-var={decl.name}
                data-field="env"
                placeholder="None"
                spellcheck="false"
                bind:value={() => decl.env ?? "", (x) => (decl.env = x || null)}
              />
              <input
                type="checkbox"
                data-var={decl.name}
                data-field="secret"
                aria-label="{decl.name} is a secret"
                bind:checked={decl.secret}
              />
              <button title="Remove from every environment" onclick={() => remove(i)}>×</button>
            {:else}
              {@const own = override(decl.name)}
              <code class="name">{decl.name}</code>
              {#if decl.secret}
                {@render secretValue(decl.name)}
              {:else}
                <div class="cell">
                  <input
                    data-var={decl.name}
                    data-field="value"
                    placeholder={decl.value ?? ""}
                    spellcheck="false"
                    bind:value={() => own?.value ?? "", (x) => setOverride(decl.name, "value", x)}
                  />
                  {#if own?.value != null}
                    <button
                      title="Use the value from Default"
                      aria-label="Reset value of {decl.name}"
                      onclick={() => setOverride(decl.name, "value", null)}
                    >
                      ↺
                    </button>
                  {/if}
                </div>
              {/if}
              <div class="cell">
                <input
                  data-var={decl.name}
                  data-field="env"
                  placeholder={!decl.secret && own?.value != null ? "None" : (decl.env ?? "None")}
                  spellcheck="false"
                  bind:value={() => own?.env ?? "", (x) => setOverride(decl.name, "env", x || null)}
                />
                {#if own?.env}
                  <button
                    title="Use the env var from Default"
                    aria-label="Reset env var of {decl.name}"
                    onclick={() => setOverride(decl.name, "env", null)}
                  >
                    ↺
                  </button>
                {/if}
              </div>
            {/if}
          {/each}
        </div>

        {#if declared.length === 0}
          <p class="muted">No variables yet.</p>
        {/if}
        <div>
          <button onclick={() => add()}>+ Add variable</button>
        </div>

        {#if scripted.length}
          <div class="scripted" aria-label="Set by scripts">
            <h4>Set by scripts</h4>
            <p class="muted">
              These win over everything above until you clear them, and are forgotten when the app
              closes.
            </p>
            {#each scripted as info (info.name)}
              <div class="scripted-row" data-scripted={info.name}>
                <code>{info.name}</code>
                <span class="value">{info.secret ? "••••••" : info.value}</span>
                <span class="muted">{info.declared ? "" : "not declared"}</span>
                {#if !info.declared}
                  <button title="Add it to the variables above" onclick={() => add(info.name)}>
                    Declare
                  </button>
                {:else}
                  <span></span>
                {/if}
                <button onclick={() => clearScripted(info.name)}>Clear</button>
              </div>
            {/each}
          </div>
        {/if}

        {#each orphans as orphan (orphan.name)}
          <div class="orphan">
            <span>
              <code>{orphan.name}</code> is in {orphan.env} but not in Default, so it isn't being used.
            </span>
            <button onclick={() => add(orphan.name, orphan.secret)}>Add to Default</button>
          </div>
        {/each}
      {/if}

      {#each store.warnings as warning (warning)}
        <p class="missing">{warning}</p>
      {/each}
      {#if error}<p class="missing">{error}</p>{/if}

      <footer>
        {#if confirmingClose}
          <span>You have unsaved changes.</span>
          <button onclick={() => (store.dialog = null)}>Discard them</button>
          <button onclick={() => (confirmingClose = false)}>Keep editing</button>
        {/if}
        <button class="primary" disabled={!dirty || busy} onclick={save}>Save</button>
      </footer>
    </section>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: rgb(0 0 0 / 0.35);
    z-index: 10;
  }
  .close {
    position: absolute;
    top: 8px;
    right: 8px;
    z-index: 1;
    border-color: transparent;
    background: none;
    font-size: 20px;
    line-height: 1;
    padding: 3px 8px;
  }
  .modal {
    position: relative;
    background: Canvas;
    border: 1px solid var(--border);
    border-radius: 10px;
    width: min(980px, calc(100vw - 40px));
    height: min(560px, calc(100vh - 40px));
    display: grid;
    grid-template-columns: 180px minmax(0, 1fr);
    overflow: hidden;
  }
  aside {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 14px 8px;
    border-right: 1px solid var(--border);
    overflow: auto;
  }
  h3 {
    margin: 0 8px 8px;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--muted);
  }
  .env {
    display: flex;
    align-items: baseline;
    gap: 6px;
    text-align: left;
    border-color: transparent;
    background: none;
  }
  .env.selected {
    background: var(--hover);
  }
  .active {
    margin-left: auto;
    font-size: 10px;
    color: var(--muted);
  }
  .new-name {
    min-width: 0;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 16px 18px;
    overflow: auto;
    min-width: 0;
  }
  h2 {
    margin: 0 0 3px;
    font-size: 14px;
  }
  p {
    margin: 0;
  }
  .muted {
    color: var(--muted);
  }
  .missing {
    color: #d14b4b;
  }
  .grid {
    display: grid;
    grid-template-columns: minmax(90px, 1fr) minmax(0, 2fr) minmax(0, 1.3fr);
    gap: 6px 8px;
    align-items: center;
  }
  .grid.with-controls {
    grid-template-columns: minmax(90px, 1fr) minmax(0, 2fr) minmax(0, 1.3fr) auto auto;
  }
  .grid input:not([type="checkbox"]) {
    min-width: 0;
    font-family: var(--mono);
  }
  .grid input[type="checkbox"] {
    justify-self: center;
  }
  .head {
    font-size: 11px;
    color: var(--muted);
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .cell,
  .secret {
    display: flex;
    gap: 4px;
    align-items: center;
    min-width: 0;
  }
  .cell input,
  .secret input {
    flex: 1;
    min-width: 0;
  }
  .status {
    font-size: 12px;
    white-space: nowrap;
  }
  .masked {
    font-family: var(--mono);
  }
  .scripted {
    display: grid;
    gap: 6px;
  }
  .scripted h4,
  .scripted p {
    margin: 0;
  }
  .scripted-row {
    display: grid;
    grid-template-columns: minmax(80px, 160px) minmax(0, 1fr) auto auto auto;
    gap: 10px;
    align-items: center;
  }
  .scripted-row .value {
    font-family: var(--mono);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .orphan {
    display: flex;
    gap: 10px;
    align-items: center;
    color: #c2571a;
  }
  footer {
    display: flex;
    gap: 8px;
    justify-content: flex-end;
    align-items: center;
    margin-top: auto;
  }
</style>

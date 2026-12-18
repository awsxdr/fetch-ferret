<script lang="ts">
  import { api, type CookieInfo } from "./api";
  import Modal from "./Modal.svelte";
  import { store } from "./store.svelte";

  let cookies = $state<CookieInfo[]>([]);
  let shown = $state<Record<string, boolean>>({});
  let error = $state<string | null>(null);

  const id = (c: CookieInfo) => `${c.domain}\t${c.path}\t${c.name}`;

  async function load() {
    try {
      cookies = await api.cookies();
    } catch (e) {
      error = String(e);
    }
  }
  load();

  async function remove(c: CookieInfo) {
    await api.deleteCookie(c.domain, c.path, c.name);
    await load();
  }

  let adding = $state(false);
  let form = $state({ url: "", name: "", value: "", path: "/", secure: false, httpOnly: false });
  let addError = $state<string | null>(null);

  async function add(e: SubmitEvent) {
    e.preventDefault();
    addError = null;
    try {
      await api.addCookie({ ...form });
      form = { url: "", name: "", value: "", path: "/", secure: false, httpOnly: false };
      adding = false;
      await load();
    } catch (err) {
      addError = String(err);
    }
  }

  async function clear() {
    await api.clearCookies();
    await load();
  }

  function toggle(c: CookieInfo) {
    shown[id(c)] = !shown[id(c)];
  }

  const expires = (c: CookieInfo) =>
    c.expires === null ? "when the app closes" : new Date(c.expires).toLocaleString();
</script>

<Modal title="Cookies" onclose={() => (store.dialog = null)} width={900}>
  <p class="note">
    Cookies from responses are sent on later requests to the same sites, like a browser. These
    belong to the <strong>{store.environment ?? "Default"}</strong> environment and are forgotten when
    the app closes. A request can opt out in its Settings tab.
  </p>
  {#if error}<p class="bad">{error}</p>{/if}
  {#if adding}
    <form class="add" onsubmit={add} data-add-cookie>
      <label>
        Site
        <input
          bind:value={form.url}
          placeholder="https://api.example.com"
          aria-label="Cookie site"
          required
        />
      </label>
      <label>
        Name
        <input bind:value={form.name} aria-label="Cookie name" required />
      </label>
      <label>
        Value
        <input bind:value={form.value} aria-label="Cookie value" />
      </label>
      <label>
        Path
        <input bind:value={form.path} aria-label="Cookie path" />
      </label>
      <label class="check"><input type="checkbox" bind:checked={form.secure} /> Secure</label>
      <label class="check"><input type="checkbox" bind:checked={form.httpOnly} /> HttpOnly</label>
      <button type="submit">Add</button>
      <button type="button" onclick={() => ((adding = false), (addError = null))}>Cancel</button>
    </form>
    {#if addError}<p class="bad" role="alert">{addError}</p>{/if}
  {:else}
    <div class="actions">
      <button onclick={() => (adding = true)} data-add-cookie-open>Add a cookie</button>
    </div>
  {/if}
  {#if cookies.length}
    <div class="scroll">
      <table>
        <thead>
          <tr>
            <th>Domain</th><th>Path</th><th>Name</th><th>Value</th><th>Expires</th><th></th><th
            ></th>
          </tr>
        </thead>
        <tbody>
          {#each cookies as c (id(c))}
            <tr data-cookie={c.name}>
              <td>{c.domain}{c.hostOnly ? "" : " (and subdomains)"}</td>
              <td>{c.path}</td>
              <td>{c.name}</td>
              <td class="value">
                {#if shown[id(c)]}
                  {c.value}
                {:else}
                  ••••••
                {/if}
                <button class="link" onclick={() => toggle(c)}>
                  {shown[id(c)] ? "Hide" : "Show"}
                </button>
              </td>
              <td>{expires(c)}</td>
              <td class="flags">
                {[c.secure ? "Secure" : "", c.httpOnly ? "HttpOnly" : ""]
                  .filter(Boolean)
                  .join(", ")}
              </td>
              <td>
                <button onclick={() => remove(c)} aria-label="Delete {c.name}">Delete</button>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <div class="actions"><button onclick={clear}>Clear all</button></div>
  {:else}
    <p class="muted" data-empty>No cookies yet.</p>
  {/if}
</Modal>

<style>
  .note {
    margin: 0;
    color: var(--muted);
  }
  .scroll {
    overflow: auto;
    max-height: 55vh;
  }
  table {
    border-collapse: collapse;
    font-size: 12px;
    width: 100%;
  }
  th,
  td {
    text-align: left;
    padding: 4px 10px 4px 0;
    vertical-align: baseline;
  }
  th {
    color: var(--muted);
    font-weight: 500;
  }
  .value {
    font-family: var(--mono);
    word-break: break-all;
  }
  .link {
    border: 0;
    background: none;
    color: var(--accent);
    padding: 0 4px;
  }
  .flags {
    color: var(--muted);
  }
  .add {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: end;
  }
  .add label {
    display: flex;
    flex-direction: column;
    gap: 2px;
    font-size: 12px;
    color: var(--muted);
  }
  .add .check {
    flex-direction: row;
    align-items: center;
    gap: 4px;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
  }
  .muted {
    color: var(--muted);
  }
  .bad {
    color: #d14b4b;
  }
</style>

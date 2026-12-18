<script lang="ts">
  import { api, type OAuthStatus } from "./api";
  import { store, type Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();

  let status = $state<OAuthStatus | null>(null);
  /** Why the status can't be told yet, such as a variable with no value. */
  let unknown = $state<string | null>(null);
  let working = $state<string | null>(null);
  let failure = $state<string | null>(null);

  const path = $derived(tab.untitled ? null : tab.path);

  $effect(() => {
    // Looked at again when the auth settings, the environment or a request's outcome changes.
    void [JSON.stringify(tab.draft.auth), store.environment, store.authTick];
    const request = $state.snapshot(tab.draft);
    api.oauthStatus(path, request).then(
      (found) => {
        status = found;
        unknown = null;
      },
      (e) => {
        status = null;
        unknown = String(e);
      },
    );
  });

  async function signIn() {
    const id = crypto.randomUUID();
    working = id;
    failure = null;
    try {
      status = await api.oauthSignIn(id, path, $state.snapshot(tab.draft));
    } catch (e) {
      failure = String(e);
    } finally {
      working = null;
    }
  }

  async function signOut() {
    failure = null;
    await api.oauthSignOut(path, $state.snapshot(tab.draft));
    store.authTick++;
  }

  function when(at: number) {
    const minutes = Math.round((at - Date.now()) / 60000);
    if (minutes < 1) return "in under a minute";
    if (minutes < 120) return `in ${minutes} min`;
    return `at ${new Date(at).toLocaleString()}`;
  }

  const browser = $derived(status?.grant === "authorizationCode");
</script>

{#if status}
  <div class="oauth" data-oauth>
    <p class="state" data-oauth-state>
      {#if status.signedIn}
        <strong class="ok">{browser ? "Signed in" : "Has a token"}</strong>
        {#if status.expiresAt}· runs out {when(status.expiresAt)}{:else}· no expiry given{/if}
        {#if status.scope}· scope {status.scope}{/if}
      {:else if status.canRefresh}
        <strong>Token expired</strong> · it will be renewed when a request is sent
      {:else}
        <strong>{browser ? "Not signed in" : "No token yet"}</strong>
        · {browser
          ? "sending a request opens your browser to sign in"
          : "one is fetched when a request is sent"}
      {/if}
    </p>
    <div class="buttons">
      {#if working}
        <button onclick={() => api.cancel(working!)}>Cancel</button>
        <span class="muted">{browser ? "Waiting for the browser…" : "Asking for a token…"}</span>
      {:else}
        <button onclick={signIn} data-oauth-sign-in>
          {#if browser}
            {status.signedIn ? "Sign in again" : "Sign in"}
          {:else}
            {status.signedIn ? "Get a new token" : "Get a token"}
          {/if}
        </button>
        {#if status.signedIn || status.canRefresh}
          <button onclick={signOut} data-oauth-sign-out>Forget the token</button>
        {/if}
      {/if}
    </div>
    {#if failure}<p class="bad" role="alert">{failure}</p>{/if}
    <p class="muted">
      Tokens are kept in memory only, and are forgotten when the app closes.
      {#if browser}
        The browser is sent back to <code>http://127.0.0.1:8765/callback</code>, using the redirect
        port above if it's changed. Register that address with the provider.
      {/if}
    </p>
  </div>
{:else if unknown}
  <p class="muted" data-oauth-unknown>{unknown}</p>
{/if}

<style>
  .oauth {
    display: grid;
    gap: 8px;
    max-width: 440px;
    margin-top: 8px;
    padding-top: 10px;
    border-top: 1px solid var(--border);
  }
  p {
    margin: 0;
  }
  .buttons {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .muted {
    color: var(--muted);
  }
  .ok {
    color: #2e9e5b;
  }
  .bad {
    color: #d14b4b;
    white-space: pre-wrap;
  }
</style>

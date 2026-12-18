<script lang="ts">
  import type { Auth } from "./bindings/Auth";

  let { auth = $bindable(), inherit }: { auth: Auth | null; inherit: string } = $props();

  const kinds = [
    ["none", "None"],
    ["basic", "Basic"],
    ["bearer", "Bearer token"],
    ["apikey", "API key"],
    ["awsv4", "AWS Signature v4"],
    ["oauth2", "OAuth 2"],
  ];
  const fields: Record<string, [string, string][]> = {
    basic: [
      ["username", "Username"],
      ["password", "Password"],
    ],
    bearer: [["token", "Token"]],
    apikey: [
      ["key", "Name"],
      ["value", "Value"],
    ],
    oauth2: [
      ["tokenUrl", "Token URL"],
      ["authUrl", "Authorization URL"],
      ["clientId", "Client ID"],
      ["clientSecret", "Client secret (optional for browser sign-in)"],
      ["scope", "Scope (optional)"],
      ["audience", "Audience (optional)"],
      ["redirectPort", "Redirect port"],
    ],
    awsv4: [
      ["accessKey", "Access key"],
      ["secretKey", "Secret key"],
      ["sessionToken", "Session token (optional)"],
      ["region", "Region"],
      ["service", "Service"],
    ],
  };

  function setKind(kind: string) {
    auth = kind ? { kind, fields: [] } : null;
  }

  const get = (key: string) => auth?.fields.find(([k]) => k === key)?.[1] ?? "";

  const oauthCode = $derived(auth?.kind === "oauth2" && get("grant") === "authorizationCode");
  // OAuth 2 has fields that only one grant uses.
  const shown = $derived(
    (fields[auth?.kind ?? ""] ?? []).filter(
      ([key]) => !["authUrl", "redirectPort"].includes(key) || oauthCode,
    ),
  );
  const hints: Record<string, string> = {
    tokenUrl: "https://auth.example.com/oauth/token",
    authUrl: "https://auth.example.com/oauth/authorize",
    redirectPort: "8765",
    scope: "read write",
  };

  function set(key: string, value: string) {
    if (!auth) return;
    const found = auth.fields.find(([k]) => k === key);
    if (found) found[1] = value;
    else auth.fields.push([key, value]);
  }
</script>

<div class="auth">
  <label>
    Type
    <select
      aria-label="Auth type"
      value={auth?.kind ?? ""}
      onchange={(e) => setKind(e.currentTarget.value)}
    >
      <option value="">{inherit}</option>
      {#each kinds as [value, label] (value)}
        <option {value}>{label}</option>
      {/each}
      {#if auth && !kinds.some(([k]) => k === auth?.kind)}
        <option value={auth.kind}>{auth.kind} (not supported yet)</option>
      {/if}
    </select>
  </label>
  {#if auth}
    {#if auth.kind === "oauth2"}
      <label>
        Grant
        <select
          aria-label="OAuth 2 grant"
          value={get("grant") || "clientCredentials"}
          onchange={(e) => set("grant", e.currentTarget.value)}
        >
          <option value="clientCredentials">Client credentials</option>
          <option value="authorizationCode">Authorization code (sign in with a browser)</option>
        </select>
      </label>
    {/if}
    {#each shown as [key, label] (key)}
      <label>
        {label}
        <input
          data-field={key}
          spellcheck="false"
          placeholder={hints[key] ?? ""}
          value={get(key)}
          oninput={(e) => set(key, e.currentTarget.value)}
        />
      </label>
    {/each}
    {#if auth.kind === "oauth2"}
      <label>
        Send the client's credentials
        <select
          aria-label="Client authentication"
          value={get("clientAuth") || "basic"}
          onchange={(e) => set("clientAuth", e.currentTarget.value)}
        >
          <option value="basic">In a Basic header</option>
          <option value="body">In the request body</option>
        </select>
      </label>
    {/if}
    {#if auth.kind === "apikey"}
      <label>
        Send in
        <select value={get("in") || "header"} onchange={(e) => set("in", e.currentTarget.value)}>
          <option value="header">Header</option>
          <option value="query">Query string</option>
        </select>
      </label>
    {/if}
    {#if auth.kind in fields}
      <p>
        These are saved in the project. For credentials, use a secret variable such as
        <code>{"{{apiToken}}"}</code>.
      </p>
    {/if}
  {/if}
</div>

<style>
  .auth {
    display: grid;
    gap: 10px;
    align-content: start;
    max-width: 440px;
    overflow: auto;
  }
  label {
    display: grid;
    gap: 4px;
  }
  input {
    font-family: var(--mono);
  }
  p {
    margin: 0;
    color: var(--muted);
  }
</style>

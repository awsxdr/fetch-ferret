<script lang="ts">
  import type { Auth } from "./bindings/Auth";

  let { auth = $bindable(), inherit }: { auth: Auth | null; inherit: string } = $props();

  const kinds = [
    ["none", "None"],
    ["basic", "Basic"],
    ["bearer", "Bearer token"],
    ["apikey", "API key"],
    ["awsv4", "AWS Signature v4"],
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
    {#each fields[auth.kind] ?? [] as [key, label] (key)}
      <label>
        {label}
        <input
          data-field={key}
          spellcheck="false"
          value={get(key)}
          oninput={(e) => set(key, e.currentTarget.value)}
        />
      </label>
    {/each}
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

# FetchFerret: Design Document

**Status:** Agreed for v1. Ready to build.
**Version:** 1.0 (2026-12-17)
**License:** MIT, open source

Key decisions are summarised in [section 13](#13-decisions). This is a living document: if implementation shows something here is wrong, change it here in the same piece of work.

---

## 1. Summary

A fast, lightweight, cross-platform desktop app for building, running and testing API requests. Projects are folders of plain text files that live happily in git, alongside the code they exercise.

## 2. Principles

1. **The files are the source of truth.** There is no database of requests and no import step to open a project. If it isn't in the folder, it isn't part of the project.
2. **A diff should read like the change that was made.** Editing one header produces a one-line diff. Opening or running a request produces no diff at all.
3. **Safe to commit by default.** The app never persists secret values, and never writes history, responses or UI state into the project folder. The only secrets that belong on disk are ones the user puts in a gitignored `.env` file themselves.
4. **Local only.** No accounts, no sync, no telemetry. The only network traffic is what the user's requests and scripts cause. (Update checks, if added, are opt-in.)
5. **Fast.** Speed is a feature and a reason this exists. See [performance targets](#11-performance-targets).

## 3. Scope

### v1
- HTTP, WebSocket and SSE requests
- File-based projects with nested folders
- Environments and `{{variables}}`
- Pre-request, post-response and test scripts on individual requests
- Auth: None, Basic, Bearer, API key, OAuth 2, AWS SigV4
- Secrets from environment variables, `.env` files, or typed in each session
- Postman import
- Paste curl to create a request; copy a request as curl
- Request history with timings (current session only)
- Cookie jar, proxy settings, self-signed and custom certificates

### v2
- Collection runner. *Built: see section 6.5.*
- Stage-based end-to-end tests: standalone test files with a visual, reorderable list of requests and code stages
- Headless CLI for running collections and requests in CI. *Built: see section 6.8.*
- OpenAPI import
- Response diffing between runs or environments
- GraphQL with schema introspection
- MCP server so coding agents can run and debug saved requests

### Post-v2 options
Not planned, but possible later:
- Importing Postman scripts (`pm.*`), by translation or a compatibility layer

### Non-goals
- Cloud sync, accounts, team workspaces
- Mock servers
- Monitoring or scheduled runs
- API documentation hosting
- A built-in git client

## 4. Project format

### 4.1 Layout

A project is a single folder. A request is a single file. Folders in the UI are folders on disk.

```
orders-api/
├── project.yaml                  # name, Default environment, project-wide headers and auth
├── .env                          # optional, gitignored
├── .env.staging                  # optional, gitignored
├── .gitignore
├── environments/
│   ├── local.yaml
│   └── staging.yaml
├── collections/                  # lists of requests to run in order
│   └── checkout-flow.yaml
├── requests/
│   ├── auth/
│   │   ├── _folder.yaml          # headers, auth, pre/post scripts inherited by children
│   │   ├── login.http.yaml
│   │   └── refresh-token.http.yaml
│   └── orders/
│       ├── create-order.http.yaml
│       ├── order-events.sse.yaml
│       └── live-updates.ws.yaml
├── scripts/                      # shared JS modules
│   └── signing.js
└── files/                        # upload fixtures, referenced by relative path
    └── sample-invoice.pdf
```

The request type is in the file extension, so it's visible in a file listing or a PR's changed-files view without opening anything.

A project can be its own repository or a subfolder of an existing one (e.g. `my-service/api-tests/`). The app makes no assumptions about where `.git` is.

### 4.2 Request files

HTTP:

```yaml
method: POST
url: "{{baseUrl}}/orders"

query:
  notify: "true"

headers:
  X-Request-Source: fetchferret

auth:
  type: bearer
  token: "{{token}}"

body:
  type: json
  content: |
    {
      "customerId": "{{customerId}}",
      "items": [{ "sku": "ABC-123", "qty": 2 }]
    }

scripts:
  post: |
    vars.set("orderId", res.json().id);
  tests: |
    test("order created", () => expect(res.status).toBe(201));

docs: |
  Creates an order for the current test customer.
```

SSE takes everything an HTTP request does: method, query, headers, auth, body, settings and scripts. Many streaming APIs, such as LLM completions, are POSTs with a JSON body. Only the response differs. The app asks for `Accept: text/event-stream` unless the request sets its own.

```yaml
method: GET
url: "{{baseUrl}}/orders/{{orderId}}/events"
settings:
  autoReconnect: true       # default false
```

The `messages` and `autoReconnect` keys belong to streaming requests. A WebSocket file has no `method` or `body`. `autoReconnect` is for both SSE and WebSockets, and isn't written to an `.http.yaml` file.

WebSocket:

```yaml
url: "{{wsUrl}}/orders/live"
messages:
  - name: Subscribe
    type: json
    content: |
      { "action": "subscribe", "orderId": "{{orderId}}" }
  - name: Ping
    type: text
    content: ping
```

Headers and query params need to support duplicate keys and disabled entries. The map form above is the shorthand for the common case; the app switches to a list only when needed:

```yaml
query:
  - { name: tag, value: urgent }
  - { name: tag, value: export }
  - { name: debug, value: "1", disabled: true }
```

`body.type` is one of `json`, `text`, `xml`, `form`, `multipart` or `file`. Omitting `body` sends no body. File paths are relative to the project root.

A request can override transport defaults where it needs to:

```yaml
settings:
  timeout: 10s              # default 30s
  followRedirects: false    # default true
  verifyTls: false          # default true
  cookies: false            # use the cookie jar, default true
```

### 4.3 Project and folder files

`project.yaml` and `_folder.yaml` share a shape. Everything is optional except `format` and `name` in `project.yaml`.

```yaml
# project.yaml
format: 1                   # project format version, for future migrations
name: Orders API

vars:
  apiVersion: v2

headers:
  Accept: application/json

auth:
  type: bearer
  token: "{{accessToken}}"

scripts:
  pre: |
    await run("auth/login");
```

A `_folder.yaml` has no `format` or `name`, and may also have `order`.

Inheritance, from project to folders to request:

- **Headers** are merged by name, case-insensitively. The nearest definition wins. A disabled header switches off an inherited header of the same name.
- **Auth** is not merged. The nearest `auth` block is used as a whole, and `auth: { type: none }` opts out of an inherited one. An `Authorization` header written on the request beats inherited auth that would set that header. Requests with an API key header or AWS auth don't follow redirects to another origin.
- **Variables** are defined by the project and its environments, not by folders. See [section 5](#5-variables-environments-and-secrets).
- **Scripts** don't override each other. They all run, in the order given in [section 6.1](#61-script-types-and-lifecycle).

### 4.4 Rules for git-friendliness

- **The file name is the request's identity.** No generated UUIDs. A rename in the app is a rename on disk.
- **No volatile fields.** No `updatedAt`, last-run time, last status or app version.
- **Deterministic output.** Keys are always written in the same order, with the same indentation, LF line endings and a trailing newline.
- **Empty sections are omitted.** A simple GET is a two-line file.
- **Only save real changes.** Selecting, viewing or running a request never writes to it.
- **Multi-line content uses block scalars**, so bodies and scripts diff line by line and never appear as one escaped string.
- **Preserve what we don't own.** Comments and hand formatting in untouched parts of a file survive a save from the UI. See [how files are saved](#how-files-are-saved).
- **No central index.** Adding a request touches only that request's file, so two people adding requests on different branches don't conflict. Requests sort alphabetically by default; a folder can set an explicit `order` in its `_folder.yaml`.

#### How files are saved

An existing file is never re-serialised. We parse it with `saphyr-parser` to find the byte range of the field that changed, replace that range, and leave every other byte as it was.

- Multi-line values are written as literal block scalars where one can hold the value exactly, and as double-quoted strings otherwise (e.g. a leading tab, or multiple trailing newlines).
- Before anything is written to disk, the result is reparsed and compared with the intended data. If they differ, the save fails with an error and the file is left alone.

This was chosen after a spike (2026-12-17). `yaml-edit` 0.3.6 preserved data but changed quote styles and blank lines, and `yamlpatch` 1.33.1 silently changed the indentation of an edited JSON body. A 150-line prototype of the approach above produced byte-exact output for all 11 test edits, with LF, CRLF and non-ASCII content, and passed 300,000 randomised value edits.

Cases the prototype got wrong or didn't cover, which the real implementation needs tests for:

- A comment on a block scalar's header line (`content: | # note`) must survive an edit. The reparse check won't catch this, as comments aren't data.
- Adding a key to a file with no final newline.
- Removing the last key in a mapping should remove the parent key, not leave it empty.
- Adding a key to a flow mapping (`headers: { A: one }`).
- Sequences, converting headers or query between map and list form, and inserting new keys in canonical order.
- saphyr's span for a quoted scalar includes any trailing comment, so the end of the scalar has to be found separately.

### 4.5 What lives outside the project

| Data | Location |
|---|---|
| Secret values typed into the app | Memory only, gone when the app closes |
| Non-secret values set by scripts, for declared variables | App data, per project and environment |
| Values set by scripts, for undeclared variables | Memory only |
| Cookies | Memory only, per project and environment |
| Request history and responses | Memory only, per project |
| Selected environment, open tabs, layout | App data |
| Recent projects, app settings, proxy config | App data |

`.env` files are the one local-only thing that lives inside the project folder. New projects are created with a `.gitignore` containing `.env` and `.env.*`, and the app warns if it finds a `.env` file that git would not ignore.

### 4.6 External changes

A file containing git conflict markers is flagged, and can't be edited or sent until it's resolved in git. FetchFerret doesn't try to merge.

The app watches the project folder. After a `git pull`, branch switch or edit in another editor, the UI updates in place. If a file changes on disk while it has unsaved edits in the app, the user is shown both versions and chooses; nothing is silently overwritten.

Closing a tab or the app with unsaved requests prompts to save or discard them.

## 5. Variables, environments and secrets

A variable uses the selected environment's value if it has one, otherwise the value from the Default environment. Either can be read from an env var.

### 5.1 Environments

There is always a **Default** environment, stored in `project.yaml`. It declares every variable that exists. Other environments are files in `environments/`, and can only override variables that Default declares, so every environment shows the same list.

```yaml
# project.yaml (the Default environment)
vars:
  apiVersion: v2                 # shorthand for { value: v2 }
  baseUrl:
    env: ORDERS_URL              # use this env var if it's set
    value: http://localhost:5000 # otherwise use this
  token:
    secret: true
    env: ORDERS_TOKEN            # optional; without it, the value is typed in
```

```yaml
# environments/production.yaml
vars:
  baseUrl: https://api.example.com
  token:
    env: ORDERS_PROD_TOKEN
```

An environment can override a variable's value, the env var it's read from, or both. Whether a variable is a secret is decided by Default alone.

Folders can set headers and auth, but don't define variables.

### 5.2 Resolving

A value that a script has set this session beats everything below, for secrets and normal variables alike (see 5.4). Otherwise, for a normal variable, the first of these that has a value wins:

1. The env var linked by the selected environment
2. The selected environment's value
3. The env var linked by Default, if the selected environment doesn't link its own
4. Default's value

So in the example above, `production` always uses `https://api.example.com`, even on a machine where `ORDERS_URL` is set to something else.

"Env var" means a system environment variable if one is set, then `.env.<environment>`, then `.env`.

### 5.3 Secrets

A secret variable:

- is **never persisted by the app**, and can't have a value in any project file
- uses a value typed in for this session if there is one, otherwise its env var
- reads the env var linked by the selected environment if it links one, otherwise the one linked by Default. **If the environment's own env var isn't set, there is no value.** It never falls back to Default's secret, which could send a development token to production.
- is masked in the UI, and must be typed in again after a restart if it has no env var

Typed values belong to one environment. This includes, later, tokens obtained by scripts or OAuth 2 flows: if they're secret, they live in memory only.

### 5.4 Undeclared variables

A script can set a variable that isn't declared. It's usable by later requests, is never persisted, and is gone when the app closes. The UI lists these separately, each with a **Declare** button that adds it to the Default environment, with the option to mark it secret.

Values set by scripts are never persisted, whether or not the variable is declared or secret: they live in memory and are gone when the app closes. A script-set value applies to the selected environment only (so logging in to staging doesn't give production a token), takes precedence over every other source, and never touches project files, so running a request never creates a git diff. The Variables dialog lists these values under "Set by scripts", each with a Clear button, so it's always clear why an edited value isn't taking effect.

### 5.5 `.env` files

`.env` in the project root applies to every environment. `.env.<environment>` (e.g. `.env.staging`) applies to that environment and takes precedence over `.env`. They're only read for names that a variable links to. The app watches and reloads them, and warns if git wouldn't ignore them.

### 5.6 Resolution details

An unresolved `{{variable}}` blocks sending, and is never sent as literal text by accident. Unresolved names are listed under the URL bar as you type. (Highlighting them inline in the editor is still to do.)

Only values written in a project file can themselves contain `{{variables}}`. Values from secrets, system environment variables and `.env` files are used exactly as they are.

Built-in dynamic values: `{{$uuid}}`, `{{$timestamp}}`, `{{$isoDate}}`, `{{$randomInt}}`.

## 6. Scripting

JavaScript, executed in an embedded QuickJS runtime on the Rust side. Scripts have no filesystem or process access and run with time and memory limits.

### 6.1 Script types and lifecycle

A request has three optional scripts:

- **Pre** runs before the request is sent. It can modify the request, or skip it.
- **Post** runs after the response arrives, whenever the request runs. This is where values are saved for other requests.
- **Tests** asserts things about this request's response.

Folders and the project can have Pre and Post scripts, which wrap every request inside them. For a request in `requests/orders/`:

1. Project `pre`
2. Folder `pre` (outermost to innermost)
3. Request `pre`
4. Resolve variables and auth, **send**
5. Request `post`
6. Folder `post` (innermost to outermost)
7. Project `post`
8. Request `tests`

### 6.2 The script API

| Object | Purpose |
|---|---|
| `req` | The request: `method`, `url`, `query`, `headers` (objects) and `body` (text). Changes made in a Pre script are sent. In Post and Tests it's the request as it was sent, and changes are ignored. |
| `res` | `status`, `statusText`, `ok`, `headers` (lower-case names), `header(name)`, `time`, `size`, `text()`, `json()`. Available in Post and Tests. |
| `vars` | `get(name)`, `set(name, value)`, `unset(name)`. See below. |
| `env` | `env.name`: the selected environment, or `Default`. |
| `run(path)` | Execute another saved request. See 6.4. |
| `skip(reason)` | Skip this request. See 6.4. |
| `test(name, fn)`, `expect(value)` | Named tests with Jest-style assertions. `fn` can be async. |
| `crypto` | `hash(alg, text, enc)`, `hmac(alg, key, text, enc)`, `base64Encode`, `base64Decode`, `randomUUID()`. Algorithms are `md5`, `sha1`, `sha256` and `sha512`; encodings are `hex` (the default), `base64` and `base64url`. |
| `console` | `log`, `info`, `debug`, `warn` and `error`. Output goes to the Console tab of the response pane, labelled with the script that wrote it. |

The script editors autocomplete all of this, including `res.` members and `expect(...).` matchers. They only offer what the script can use: no `res` in a Pre script, and `skip` only in Pre. The list lives in `src/lib/scriptApi.ts` and needs updating with the API.

In script editors, Tab accepts a suggestion while the list is open and otherwise indents, with Shift+Tab to outdent. To leave the editor with the keyboard, press Escape and then Tab, or press Ctrl+M to turn Tab-moves-focus on or off. This keeps Tab-to-indent from being a keyboard trap. In other editors, such as request bodies, Tab moves focus as usual, except that with several lines selected it indents them and Shift+Tab outdents them. Collapsing the selection, or pressing Escape then Tab, gets out. There's deliberately no on-screen hint yet.

Shared code is imported from the project: `import { sign } from "scripts/signing.js"`. Files in `scripts/` can import each other with relative paths. Nothing outside `scripts/` can be imported.

`expect` has `toBe`, `toEqual`, `toBeTruthy`, `toBeFalsy`, `toBeNull`, `toBeUndefined`, `toBeDefined`, `toBeGreaterThan`, `toBeGreaterThanOrEqual`, `toBeLessThan`, `toBeLessThanOrEqual`, `toContain`, `toHaveLength`, `toMatch`, `toHaveProperty`, `toMatchObject` and `toThrow`, each also available after `.not`.

**`vars`**

- `vars.get(name)` returns the value a request would get, with nested `{{variables}}` expanded, following the normal resolution order (section 5.2). It returns `undefined` if nothing has a value, and throws if a nested reference can't be resolved. Secrets are readable.
- `vars.set(name, value)` stores text. Numbers and booleans are converted; `undefined`, `null` and objects are refused with an error, rather than quietly storing `"undefined"` or `"[object Object]"`. Use `JSON.stringify` for structured data.
- `vars.unset(name)` removes a value that a script set, so the variable goes back to its normal sources. It's the script equivalent of the Clear button.
- Values set by scripts are never persisted, whatever kind of variable they are. They apply to the selected environment only, win over every other source, and never touch project files. They're listed in the Variables dialog as "Set by scripts", with a Clear button, and a Declare button for variables the project doesn't declare.

**What `req` holds in a Pre script**

`req` is the request as written, with `{{variables}}` unexpanded, and without the headers and auth it inherits from the project and folders. Variables are only substituted after every Pre script has run, so that a Pre script can set a variable the request uses. Setting a header in `req.headers` overrides an inherited header with the same name. Anything a script leaves alone is saved exactly as it was, so a script that adds one header doesn't reorder the rest. Disabled headers and parameters aren't shown to scripts. Form, multipart and file bodies aren't exposed.

**Errors**

A script error names the script and line, such as `request pre:3`. A failing Pre script stops the request before it's sent. A failing Post script keeps the response and stops later scripts, including Tests. Console output and test results up to the failure are always kept. A rejected promise that nothing handles is an error.

### 6.3 Tests for streaming requests

SSE and WebSocket requests don't have a single response, so they're tested with a single sequential script in `scripts.tests`:

```yaml
url: "{{wsUrl}}/orders/live"

scripts:
  tests: |
    await socket.connect();

    await socket.send({ action: "subscribe" });
    await socket.expect(m => m.type === "subscribed", { timeout: "2s" });

    const order = await run("orders/create-order");

    const event = await socket.expect(m => m.type === "order.created");
    test("notifies about the new order", () => {
      expect(event.orderId).toBe(order.json().id);
    });

    await socket.close();
```

- `socket` only exists in the Tests script of a streaming request.
- `await socket.connect()` opens the connection and resolves with the handshake response (`status`, `headers`). A script that doesn't close the connection doesn't leave it open.
- `socket.send(data)` sends text, or an object as JSON. SSE connections can't send, and say so.
- `socket.expect(predicate, { timeout })` waits for a message the predicate accepts and returns it. The predicate gets the message, parsed as JSON if it is JSON and as text if not, and an info object: `{ event, id, binary, raw }`. `timeout` is a number of milliseconds or a string such as `"2s"`, `"500ms"` or `"1m"`, and defaults to 5 seconds. A timeout says what did arrive instead, such as `no message matched within 2s. 3 other messages arrived. The last was {...}`. A connection that closes first says so.
- Messages that arrive between steps are buffered, so a fast reply isn't missed. `expect` takes the next message that hasn't been looked at, so messages it skips are gone, and those after a match are kept for the next `expect`.
- Manual use needs no script. **Connect** opens a live event log; **Run test** executes the script.
- Pre runs before the connection is opened, and Post runs after it closes, in both modes. In a Post script `res` is the handshake response, with `res.messages`: everything the server sent, each with `data` (parsed as JSON if it is JSON), `event`, `id` and `binary`. Post doesn't run if the connection never opened, or if the run was cancelled.
- Script time limits don't count time spent waiting on the network. `expect` and `run` have their own timeouts. `run()` is available in a streaming Tests script, and calls HTTP requests.

**Connections**

- A connection stays open until you disconnect, the server closes it or it fails. There's no idle timeout. The request's `timeout` covers connecting only.
- Nothing reconnects behind your back unless the request's `autoReconnect` setting is on (Settings tab). A closed connection shows what happened, and **Reconnect** reopens it. With the setting on, a dropped connection reconnects after the server's `retry` interval for SSE (3 seconds if it gave none) or a doubling delay from 1 second up to 30 seconds for WebSockets, which starts over after a connection that lasted 10 seconds. SSE sends `Last-Event-ID`. A 4xx reply other than 408 or 429, or a request that can't be sent at all, stops it, because retrying won't help. Closing the connection stops it, including while it waits.
- The Pre scripts don't run again on a reconnect, and neither do the Post scripts until the connection is finally closed.
- WebSocket pings are answered automatically. Binary frames are shown as a hex preview with their size. Text and JSON messages can be sent. `{{variables}}` in a saved message are filled in when it's sent.
- AWS signature auth isn't supported for WebSockets, and says so rather than being ignored. TLS verification can be turned off per request, as for HTTP. `wss://` uses the same TLS stack and root certificates as HTTP, but hasn't been tested against a real TLS server yet, and neither has turning verification off for it.
- Closing a tab, or opening another project, closes its connections.

**The event log**

- Everything lives in memory only. The last 10,000 events are kept; older ones are dropped and the log says how many. A message over 1 MB is shown cut off, with its real size, though scripts get all of it.
- Events reach the UI in batches of about 30 ms, so a busy stream doesn't flood it. The list only draws the rows in view.
- Each event has a time, a direction, a label (an SSE event name, or `text` or `binary`), and its data. Select one to see it in full, pretty-printed if it's JSON. The open event shows the response headers. The log can be filtered by direction and searched, and cleared.

### 6.4 Calling other requests

`run(path)` executes another saved HTTP request, including its Pre and Post scripts, and returns its response. It's available in all scripts, HTTP and streaming. The called request's Tests do not run.

The path is relative to `requests/`, without the type suffix: `run("auth/login")` is `requests/auth/login.http.yaml`. Because it only targets HTTP requests, a `.ws.yaml` with the same base name isn't ambiguous. Renaming a request in the app warns about scripts that reference the old path.

`run()` always resolves to an object with a `skipped` boolean. If the request skipped itself, that object has `skipped: true` and the `reason`, and no response fields.

A request can call `skip(reason)` from its Pre script, or from a folder's or the project's. This only takes effect when the request is being run by something else; pressing Send on it directly always sends it, the script carries on, and the console notes that `skip()` was ignored. In a Post or Tests script it does nothing. A skipped request is not sent, its Post script doesn't run, and it doesn't count as a failure.

```yaml
scripts:
  pre: |
    if (vars.get("accessToken")) skip("Already logged in");
  post: |
    vars.set("accessToken", res.json().access_token);
```

In v1, this is how auth is automated: a folder's Pre script calls `await run("auth/login")`. If `login` itself inherits that Pre script, its nested call to `login` is detected and returns `{ skipped: true, reason: "it's already running" }`, so it doesn't recurse. The same applies to any request that is already running further up the chain, so requests that call each other stop going round. Calls nested more than 8 deep are an error.

The project's and folders' Pre and Post scripts run for the called request as well. Its console output and tests are labelled with its path, such as `auth/login: request post`. If the called request fails, `run()` throws an error that names it, and the caller fails unless it catches that.

```yaml
# requests/_folder.yaml
scripts:
  pre: |
    await run("auth/login");
    const token = vars.get("token");
    if (token) req.headers["Authorization"] = "Bearer " + token;
```

### 6.5 Collections

A collection is an ordered list of requests that already exist, run one after another. It's a file in `collections/`, named for the collection.

```yaml
# collections/checkout-flow.yaml
stopOnFailure: false           # optional, on by default: stop at the first request that fails
failOnHttpError: false         # optional: a 4xx or 5xx fails a request that has no tests
delay: 250ms                   # optional: wait between requests
stages:
  - run: auth/login
  - run: orders/create-order
  - run: orders/get-order
  - run: orders/get-order      # a request can be in a collection more than once
  - run: orders/live.ws.yaml   # non-HTTP requests keep their suffix
```

- **A project can have as many collections as it likes**, and a request can be in several of them, or in one more than once. A bare `- orders/list` is as good as `- run: orders/list`. Edits keep the file's comments and layout, like every other file.
- **Each request runs as if it were sent by hand**: its Pre and Post scripts, the folder's and the project's, its Tests, `run()` and `skip()`. Each one is in that request's own History.
- **What a script sets stays in the run.** A run starts with what's been typed this session but none of what scripts set, whether by earlier runs or by sending requests by hand, so that a run behaves the same each time. What it sets is there for the later requests in the same run, and is thrown away when it ends. Cookies and OAuth 2 tokens are the exception, because they belong to the session as a whole.
- **A request fails** if its script throws, it can't be sent, or a test fails. A 4xx or 5xx response alone doesn't, as in Postman, Insomnia and Bruno, because a request may well expect a 404. With `failOnHttpError` it fails a request that has no tests of its own, and one with tests is judged by them. A request that can't be found, or has merge conflicts, is an error.
- **Stopping at the first failure** marks the rest "not run". The run can be stopped by hand too, and the request being sent is cancelled.
- A streaming request is run through its Tests script, which opens the connection itself, and is skipped, with a reason, if it has none.
- A run uses the collection as it's shown, saved or not.

**The tab.** A collection opens in its own tab, listed under Collections in the sidebar and created from File > New > Collection…. The list on the left is the requests, with their method and, as a run goes, what became of each (passed, failed, error, skipped, not run) and how long it took. Requests are added from a picker, moved with their buttons or by dragging, duplicated to run again, and removed. Picking a request shows its response, headers, tests and console on the right, and a summary above the list says how the run went. Editing the list while a run is going isn't allowed, and editing it afterwards clears the results, which would no longer line up. Ctrl+Enter runs, and Ctrl+S saves.

**End-to-end tests (later).** Stage-based tests grow out of collections, in the same files. The `stages` list is where they go: a stage that is code rather than a request, a per-stage switch for a request's own tests, and `always` for a stage that runs even after a failure. "Create a collection from this request" would make single-endpoint tests cheap to start. The same core runs collections for the command line.

### 6.6 Trust

Projects are assumed to be trusted. There is no trust prompt or approval step for scripts or for reading environment variables. This can be revisited if projects start being opened from unknown sources.

### 6.7 How scripts are executed

Each script gets its own thread, QuickJS runtime and context, via `rquickjs`. A request called with `run()` executes its own scripts the same way.

- Scripts are evaluated as ES modules, which gives us both `import` and top-level `await`. The module resolver only allows imports from the project's `scripts/` folder.
- The CPU time limit is enforced by an interrupt handler reading a clock that only advances while the script's future is being polled. Time spent awaiting the network is free, and a loop after an `await` is still stopped.
- `test()` accepts async functions. Pending tests and un-awaited `run()` calls are drained before the script is considered finished. Without this, a failing async test is reported as passing and an un-awaited `run()` silently never completes.
- `skip()` ends the script with the same uncatchable interrupt as the time limit. A normal exception isn't enough, as user code can catch it and keep running.

This was validated by a spike (2026-12-17) on Windows with `rquickjs` 0.15.0, covering all of the above plus memory limits, infinite recursion, catastrophic regexes, cancellation, buffered `socket.expect()` and isolation between scripts. Overhead was about 0.45 ms per script, including creating the thread and runtime.

Milestone 4 built this, and added tests for what the spike didn't cover: mutating `req`, `console`, `crypto`, relative imports between files in `scripts/` and recursion detection for `run()`.

Limits are 5 seconds of CPU time, 64 MB of memory and, as a backstop for a script that waits on something that never happens, 10 minutes overall. They aren't configurable yet. Console output is cut off after 2000 lines per script. Pressing Cancel stops a run, including a script that is waiting.

Console output is passed up as each line is written, so output from a script and from the requests it runs stays in the order it happened. Tests are reported in the order they were registered.

The "unresolved variables" notice under the URL bar can't tell whether a missing variable will be set by a Pre script, so it stays quiet when the request, its folders or the project have one.

### 6.8 The command line

`ferret` is a second program over the same core, in `crates/cli`. It has no window and no WebView, so it starts quickly and installs on a headless CI machine. It's released as a plain archive for each platform, next to the installers.

- `ferret run <collection>` runs a collection as the app does. `ferret send <request>...` runs one or more requests in order and prints their response bodies on stdout, with the progress on stderr so a pipe gets only the response. Both take `--project`, `--env`, `--var`, `--junit`, `--json` and overrides for the collection's options.
- **Exit codes** are 0 for a pass, 1 for a failed or errored request, 2 when it couldn't start, and 130 when interrupted. They are part of the interface: changing one is a major version.
- **Reports** are JUnit XML, which CI systems show as test results (a test suite for each request, a test case for each test, and a request with no tests is a test case of its own), and JSON. Neither holds response bodies or headers unless `--include-responses` asks, because reports get uploaded and shared and responses can hold secrets.
- **Secrets** come from environment variables and `.env` files, which is what the project's variables already say. There's nothing to type in, and no option to put a secret on the command line, where other programs can see it. `--var` is for values that aren't secret.
- **A run starts empty.** It has none of the app's history, cookies, OAuth tokens, typed-in secrets, proxy or certificate settings, which belong to the person at the machine. The system proxy still applies. OAuth 2 sign-in needs a browser and so isn't available, though client credentials works.
- `send` is a collection of the requests named, so it has the same rules for failure, tests, scripts and variables as everything else.

## 7. Architecture

```
┌─────────────────────────────────────────┐
│  Webview (TypeScript)                   │
│  UI, editors, view state                │
└──────────────────┬──────────────────────┘
                   │ Tauri commands + channels
┌──────────────────┴──────────────────────┐
│  Tauri shell (thin)                     │
└──────────────────┬──────────────────────┘
┌──────────────────┴──────────────────────┐
│  core (Rust library, no Tauri deps)     │
│  project · vars · http · sse · ws       │
│  auth · scripting · env · import       │
└─────────────────────────────────────────┘
```

All logic lives in `core`, which knows nothing about Tauri or the UI. The CLI (section 6.8) and the v2 MCP server then become thin front ends over the same code, and a request behaves identically in all three.

### Proposed libraries

| Concern | Choice |
|---|---|
| Async runtime | tokio |
| HTTP and SSE | reqwest (+ a small SSE parser) |
| WebSockets | tokio-tungstenite |
| YAML parsing | saphyr-parser (with our own span-based editing) |
| Scripting | rquickjs |
| `.env` parsing | dotenvy |
| File watching | notify |
| UI framework | Svelte 5 |
| Code editors | CodeMirror 6 |
| Rust/TS shared types | ts-rs (tauri-specta was the original pick, but is still a release candidate) |

## 8. User interface

Three panes, with a command palette for everything.

```
┌──────────────┬───────────────────────────────┐
│ orders-api   │ create-order ●  │  login      │
│ [staging ▾]  ├───────────────────────────────┤
│              │ POST ▾  {{baseUrl}}/orders  ▶ │
│ ▾ auth       │ Params Headers Auth Body      │
│    login     │ Pre Post Tests Docs           │
│    refresh   │                               │
│ ▾ orders     │   { "customerId": ... }       │
│    create  ● │                               │
│    events    ├───────────────────────────────┤
│    live      │ 201 Created   142 ms   1.2 KB │
│              │ Body Headers Tests Console    │
│ History      │                               │
│              │   { "id": "ord_981" }         │
└──────────────┴───────────────────────────────┘
```

- `Ctrl/Cmd+P` to jump to any request by fuzzy name or URL
- `Ctrl/Cmd+Enter` to send
- `Ctrl/Cmd+S` to save, with a clear unsaved indicator
- Response pane can sit below or to the right
- WebSocket and SSE responses show a filterable, timestamped event log. A WebSocket has a box under the log to send messages, with its saved messages to pick from.
- **+ New** opens a menu: HTTP request, Server-sent events or WebSocket, a curl command, or a collection
- Light and dark themes, following the OS by default

### 8.1 History

Every HTTP request that is sent is recorded, including ones run by a script with `run()` (marked as such), and ones that fail. Streaming connections aren't recorded. The history is in memory, per project, and is gone when the app closes.

- **History belongs to each request.** A request's response pane has a History tab listing what that request has sent, newest first, with time, status and duration. A request run by another request's script is filed under the request that was run. An untitled request keeps its history until its tab closes, and it moves to the file when the request is saved or renamed. Selecting an entry shows the request as it was sent and the response.
- **Secrets are masked.** The request shows `••••••` wherever a secret variable's value was used, and for values a script set for a variable the project doesn't declare, which are usually tokens. This is worked out while the variables are substituted, so a value that differs each time, such as `{{$uuid}}`, is shown as it was actually sent. **Show secrets** reveals the real values until switched back. Responses aren't masked, because the app can't know what in them is secret.
- **Open as new request** opens what was written, with `{{variables}}` unexpanded, in an unsaved tab.
- Each request keeps its last 50 sends, and about 64 MB is kept overall, oldest first. Entries can be deleted, or one request's history cleared.

### 8.2 Cookies

Cookies from responses are stored and sent on later matching requests, like a browser. Each project and environment has its own jar, in memory only. The Cookies dialog lists them by domain, with values hidden until asked for, and cookies can be deleted or cleared. A request can opt out in its Settings tab. Cookies come from `Set-Cookie` response headers, which needs no HTML, so there's no page for JavaScript to set them from. A cookie can also be added by hand in the dialog, and a `Cookie` header written by hand is left alone. Scripts can use the jar: `cookies.get(name, site?)`, `cookies.all()`, `cookies.set(name, value, { url, path?, secure?, httpOnly? })`, `cookies.delete(name, site?)` and `cookies.clear()`. The jar also applies to server-sent events, and to WebSocket handshakes, which both send cookies and store the ones the server sets.

### 8.3 Settings: proxy and certificates

These are saved on this machine, in the app's data folder, and never in a project. Certificate file paths differ per machine, and a client key is sensitive.

- **Proxy:** the system's settings (the default, which follows the proxy environment variables and, on Windows, the system setting), none, or a custom proxy with a bypass list. Localhost and 127.0.0.1 always skip a custom proxy. A proxy password is a secret, so it's typed each session and never saved. WebSockets don't use a custom proxy yet, and the log says so.
- **Certificate authorities:** extra PEM or DER files to trust, for every request.
- **Client certificates** (mutual TLS): a certificate and key per host, matched exactly or as `*.example.com`. The key must be an unencrypted PEM file, and an encrypted one is refused with advice on decrypting a copy. PKCS#12 files aren't supported.
- Saving checks the files and reports anything wrong, such as a missing file, without blocking the save.
- Custom authorities and client certificates apply to HTTP, SSE and WebSockets alike, and `verifyTls: false` works for all three. These paths are tested against real TLS servers, including mutual TLS and `wss://`.

### 8.4 OAuth 2

An `oauth2` auth block gets an access token before the request is sent and sends it as a bearer token. It can be set on a request, a folder or the project, and is inherited like any other auth. Two grants are supported, and nothing else is planned for v1.

```yaml
auth:
  type: oauth2
  grant: clientCredentials        # or authorizationCode; clientCredentials if left out
  tokenUrl: https://auth.example.com/oauth/token
  authUrl: https://auth.example.com/oauth/authorize   # authorization code only
  clientId: my-client
  clientSecret: "{{clientSecret}}"                    # a secret variable, never the value itself
  scope: read write               # optional
  audience: https://api.example.com   # optional, sent as `audience`
  redirectPort: "8765"            # authorization code only; 8765 if left out, 0 for any free port
  clientAuth: basic               # or body: where the client id and secret are sent
```

- **Client credentials:** a token is fetched when a request needs one, and again when it's about to run out. Servers that don't say how long it lasts have the token kept until it's forgotten.
- **Authorization code with PKCE:** sending a request with no token opens the system browser at `authUrl`, with a `S256` code challenge and an unguessable `state`. The provider sends the browser back to `http://127.0.0.1:<redirectPort>/callback`, which the app listens on only while signing in, and which has to be registered with the provider. A reply with the wrong `state` is turned away. The code is then exchanged, with the verifier, for a token. Waiting stops after five minutes, or when the request is cancelled. A client with no secret sends only its id, as a public client does.
- **Refreshing:** an expired token with a refresh token is renewed quietly. If the server refuses, the token is dropped and a new one is asked for, which may mean signing in again.
- **Tokens are secrets.** Access and refresh tokens are kept in memory for the project and environment, are never written to disk or shown (the Auth tab only says whether there's a token and when it runs out), and are gone when the app closes. They stay out of history, including **Show secrets**, and aren't visible to scripts. Different clients, scopes and environments have their own tokens.
- The Auth tab of a request shows the state and has **Sign in** (or **Get a token**) and **Forget the token** buttons, including for a request that inherits its auth. Requests sent at the same time share one sign-in.
- Token requests use the same proxy, certificates and `verifyTls` setting as the request they're for. Errors say what the provider said, and never include the client secret or the token URL.
- Streaming requests (SSE and WebSockets) get their token the same way.
- Only Bearer tokens are supported. A token the server rejects isn't retried automatically: use **Forget the token**.

### 8.5 curl in and out

**Paste a curl command** (+ New > From a curl command) to make a request. It's read and never run.

- Bash, PowerShell and Windows' Command Prompt all quote differently, so the pasted command is read the way its shell would. The shell is worked out from the text and can be chosen. Browsers' "Copy as cURL" for Windows, with its `^"` for every quote, is read as Command Prompt. `curl.exe` commands with backticks, `$env:` or `@'...'@` here-strings are read as PowerShell. `$'...'` from browsers is read as Bash.
- A shell's environment variables, `$TOKEN`, `$env:TOKEN` and `%TOKEN%`, become `{{TOKEN}}` variables, and the notes say so.
- Supported: the method, URL, headers, `-d` and its variants, `--json`, `--data-urlencode`, `-F`, `-G`, `-I`, `-T`, `-u`, `--oauth2-bearer`, `--aws-sigv4`, `-A`, `-e`, `-b`, `-k`, `-L`, `--max-time`. The body type comes from the Content-Type. `-L` matters: curl doesn't follow redirects without it, so neither does the imported request.
- Headers the client sets itself, such as `Accept-Encoding` and `Host`, are left out. Anything unsupported, such as a proxy, certificates or `-o`, is ignored and listed in the notes. Nothing is dropped silently.

**Copy as curl** (the `curl` button next to Save) writes the request as a command for Bash, PowerShell 7.3+, Windows PowerShell 5.1 or Command Prompt, remembering the last choice and defaulting to what suits the computer.

- Variables are filled in, and what the request inherits is included, so that it runs on its own.
- **Secrets are not in the command.** They're written as environment variables of the same name, `"${NAME}"`, `${env:NAME}` or `%NAME%`, and the dialog lists what to set before running it. **Include secret values** puts the real ones in, with a warning. OAuth 2 tokens are never copied.
- Each shell needs its own quoting, and the Windows shells hand their arguments to `curl.exe` differently: PowerShell 7.3+ passes them on as they are, Windows PowerShell 5.1 loses double quotes unless they're written `\"`, and Command Prompt writes `^"` and `^&` so that its own idea of quoting doesn't get in the way. A body with line breaks, which Command Prompt can't carry, has its JSON put on one line, or is sent from a file.
- The quoting is tested by running the commands: Git Bash, PowerShell 7, Windows PowerShell 5.1 and Command Prompt are started with real `curl.exe` against a local server, and with awkward text in headers, bodies, forms and queries, what arrives is compared with what was meant. A shell that isn't installed is skipped.

### 8.6 The menu bar

The menu is the system's own: the bar at the top of the screen on macOS and in the window elsewhere. That makes it reachable by keyboard and with a screen reader without work of ours, and it shows each shortcut. An item does nothing itself. It tells the page which item it is, and the page does what the button for it would.

- **File:** New ▸ (Project…, Request ▸ HTTP request, Server-sent events request, WebSocket request, From a curl command…, then Environment…), Open project…, Import ▸ Postman collection…, Save, Rename…, Delete…, Close tab, and on Windows and Linux Settings… and Exit.
- **Edit:** Undo, Redo, Cut, Copy, Paste, Select All, then Copy as curl command…
- **Project:** Variables…, Project settings…, Cookies…
- **Help:** About, on Windows and Linux. Other importers will be added under Import.
- **macOS** follows its own convention instead: About, Settings… (⌘,) and Quit are in the application menu, and there's a Window menu. Quit asks about unsaved work, as closing the window does.
- Shortcuts: Ctrl+N a new HTTP request, Ctrl+Shift+N a new project, Ctrl+O open a project, Ctrl+S save, Ctrl+W close the tab, Ctrl+, Settings (⌘ on macOS). Ctrl+Enter sends, and is on the request bar rather than in a menu.
- An item that doesn't apply is greyed out: most of them without a project, and Save, Rename, Delete, Close tab and Copy as curl without a request open. Rename and Delete need a saved request, and Copy as curl isn't offered for a WebSocket.
- What's left on screen is what's used all the time: the project's name, the environment and its Variables button, + New, and on a request Send and Save. The icons for the project actions, cookies, settings and importing, and the curl button, are in the menu instead.
- The About box shows the name, version, licence and the project's address. A list of third-party licences will go there when there is one.

### 8.7 Collections

See section 6.5. The sidebar lists them below the request tree, a tab edits and runs each one, and File > New > Collection… and + New > Collection… make one. Rename, Delete, Save and Close tab in the File menu act on the open collection as on a request.

## 9. Postman import

The import button in the sidebar (or on the welcome screen) imports a Postman collection, and any environments and globals exported with it, as a new project in an empty folder. Collection v2.1 and v2.0 are read. A preview says what it will make and what can't be converted before anything is written.

- Folders, requests, query parameters, headers, bodies (raw JSON, XML and text, form, multipart, file and GraphQL), auth and variables map directly. Postman's `{{variables}}` are the same syntax, and its dynamic variables `{{$guid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}` and `{{$randomInt}}` become `{{$uuid}}`, `{{$timestamp}}`, `{{$isoDate}}` and `{{$randomInt}}`.
- Auth: bearer, basic, API key, AWS Signature and OAuth 2 (client credentials, and authorization code, which always uses PKCE and says which redirect address to register). Anything else, such as digest or NTLM, inherits from above instead, and is reported.
- Collection and folder auth become the project's and the folder's. Collection variables become the project's variables. Environments become environment files, and globals become project variables. Folder variables are promoted to project variables if they don't clash with one, because folders can't define variables.
- **Secrets are never written into the project.** A variable Postman calls secret, or whose name says it is (password, secret, token, API key), is declared as a secret with no value. A credential written straight into a request, such as a bearer token or an `Authorization` header, becomes a secret variable with no value, and the same credential used twice is one variable. The report says each time.
- **Scripts are not imported**, because they use `pm.*`. The code of a request's scripts is kept in the request's Docs, so that it can be translated by hand, and the report lists every request, folder and collection that had scripts.
- Names that can't be a file or folder name are changed, and duplicates numbered. Empty folders are skipped, and saved example responses aren't imported. Every import produces a report of what was skipped, changed or worth knowing, with nothing dropped silently.
- The project folder must be new or empty, and nothing is ever written into one that has files in it.

## 10. Milestones

Milestone 0 is repository and tooling setup. Each milestone after it ends with something usable or proven.

0. **Foundations.** Tauri + Svelte skeleton, Rust workspace, linting, formatting, test runners, CI.
1. **Spike.** Prove comment-preserving YAML round-trips and QuickJS embedding. *Done: see sections 4.4 and 6.7.*
2. **HTTP client.** Open a folder, edit and send requests, save to disk, file watching. *Done.*
3. **Variables.** Environments, secrets, `.env` files, inheritance, auth types except OAuth 2. Also renaming and deleting requests, and flagging merge conflicts. *Done.*
4. **Scripting.** Pre, Post and Tests scripts, `run`, `skip`, console. *Done.*
5. **Streaming.** SSE and WebSockets, including the event log and `socket` test API. *Done.*
6. **Daily driver.** History, cookies, proxy and certs, OAuth 2, curl in/out, Postman import. **This completes v1.** Done in three parts. *All three parts are done: history, cookies, proxy and certificates; OAuth 2; and curl and Postman import.*
7. **v2**, in an order to be decided after using v1 for a while. *The collection runner is done.*

## 11. Performance targets

Initial targets, to be measured from milestone 2 onward:

| Metric | Target |
|---|---|
| Cold start to usable | < 1 s |
| Open a project with 500 requests | < 500 ms |
| Switch between requests | < 50 ms |
| Overhead added to a request (no scripts) | < 10 ms |
| 50 MB response | UI stays responsive |
| Installer size | < 30 MB |

## 12. Risks

| Risk | Mitigation |
|---|---|
| Editing YAML without destroying comments or formatting | Resolved by spike: span-based text edits, verified by reparsing before every write. See section 4.4. |
| Tauri uses a different webview per OS (WebKitGTK on Linux is the weakest) | Windows first. Keep the UI conventional, and build macOS and Linux in CI from the first milestone. They aren't considered supported until someone has run the app on them. |
| Large responses can freeze a webview | Hold bodies in Rust and send the UI only what it displays. |
| GUI apps don't always inherit shell environment variables, especially on macOS | `.env` files as a source; show clearly in the UI when a named variable wasn't found. |
| OAuth 2 has many flows and provider quirks | v1 supports client credentials and authorization code with PKCE only. |

## 13. Decisions

All made 2026-12-17.

- **File format is YAML.**
- **Scripts are stored inline in the request file**, to keep everything about a request together. Shared code still goes in `scripts/`.
- **`secret` is a single flag, and secrets are never persisted by the app.** They come from environment variables or `.env` files, or are typed in (or set by a script) each session. No keychain.
- **Every variable is declared in the Default environment**, and other environments override its value, its env var link, or both. There are no folder variables or app-managed per-machine overrides.
- **Scripts can set undeclared variables**, which can be converted to declared ones from the UI.
- **Nothing a script sets is persisted.** Script-set values live in memory, per environment, win over every other source, and are listed with a Clear button in the Variables dialog.
- **`.env` files are supported** as a variable source.
- **UI framework is Svelte 5.**
- **Windows first**, with macOS and Linux following.
- **Open source under the MIT license.**
- **Postman scripts are not imported.** Listed as a post-v2 option.
- **Projects are assumed trusted.** No approval step for scripts or environment variable access.
- **Request history is memory-only**, including responses. It is gone when the app closes.
- **Cookies are memory-only.**
- **Streaming tests are a single sequential script.**
- **An SSE request takes everything an HTTP request does**, including a body, so that POST-based streaming APIs work.
- **Connections don't reconnect unless a request's `autoReconnect` setting is on.** Otherwise a closed connection shows what happened and offers Reconnect.
- **The event log keeps the last 10,000 events**, in memory only.
- **New requests are created from a menu** that asks for the type.
- **Certificates and the proxy are configured per machine**, in app settings, not in the project. Secrets in history are masked by default. Cookies are automatic, with a viewer and a per-request opt-out.
- **Requests have Pre, Post and Tests scripts.** Tests are about that request's own response. `run()` and `skip()` are available for calling and skipping requests.
- **Stage-based tests are end-to-end tests in their own files, and are v2.** They will be the primary, visual mechanism for chaining requests.
- **The name is FetchFerret.**
- **Collections are first-class files**, lists of existing requests that can be reordered, with a request allowed more than once, and what a run's scripts set stays in the run.
- **Versions are semantic**, starting at 0.1.0. See section 14.

## 14. Versioning

The app uses [semantic versioning](https://semver.org), written `MAJOR.MINOR.PATCH`, and a release is tagged `v` followed by the version, such as `v0.1.0`. The version lives in the workspace `Cargo.toml` and `package.json`, and a script keeps them together.

- **Major:** a change that breaks the project file format, the scripting API or, from v2, the command line.
- **Minor:** new features.
- **Patch:** fixes.
- **Before 1.0.0** any release may make a breaking change, and it bumps the minor number. 1.0.0 is the promise that those three won't break without a major version, and it will be made once someone besides the authors has used them for a while. The first release is **0.1.0**.
- **No pre-release suffixes** such as `-beta.1`, which the Windows installer builder rejects. A build for testing is a normal version, marked as a pre-release on GitHub.
- **The project file format has its own version**, `format: 1` in `project.yaml`, which changes only when the format does. The app should refuse to open, or warn about, a project with a newer format than it knows.
- A release's notes say when it changes the project file format or the scripting API.

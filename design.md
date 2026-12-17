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
- Collection runner
- Stage-based end-to-end tests: standalone test files with a visual, reorderable list of requests and code stages
- Headless CLI for running tests in CI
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

SSE:

```yaml
method: GET
url: "{{baseUrl}}/orders/{{orderId}}/events"
headers:
  Accept: text/event-stream
```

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

For a normal variable, the first of these that has a value wins:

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

Non-secret values set by scripts for declared variables are persisted on this machine, per environment, and are shown in the UI with a way to clear them. How they sit alongside the sources above is to be designed in milestone 4.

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

### 6.2 API sketch

| Object | Purpose |
|---|---|
| `req` | Method, URL, headers, body. Mutable in `pre`. |
| `res` | Status, headers, timings, `text()`, `json()`. Available in `post` and `tests`. |
| `vars` | `get`, `set`, `unset` runtime variables. |
| `env` | Read-only access to the selected environment. |
| `run` | Execute another saved request. See 6.4. |
| `skip` | Skip this request, with an optional reason. See 6.4. |
| `test`, `expect` | Named tests with Jest-style assertions. |
| `crypto` | Hashing, HMAC, base64, for request signing. |
| `console` | Output goes to a console panel in the app. |

Shared code is imported from the project: `import { sign } from "scripts/signing.js"`.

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

- `expect` waits for a matching message and fails after a timeout. Messages that arrive between steps are buffered, so a fast reply isn't missed.
- SSE uses the same API without `send`.
- Manual use needs no script. **Connect** opens a live event log; **Run test** executes the script.
- Pre runs before the connection is opened and Post runs after it closes, in both modes.
- Script time limits don't count time spent waiting on the network. `expect` and `run` have their own timeouts.

### 6.4 Calling other requests

`run(path)` executes another saved HTTP request, including its Pre and Post scripts, and returns its response. It's available in all scripts, HTTP and streaming. The called request's Tests do not run.

The path is relative to `requests/`, without the type suffix: `run("auth/login")` is `requests/auth/login.http.yaml`. Because it only targets HTTP requests, a `.ws.yaml` with the same base name isn't ambiguous. Renaming a request in the app warns about scripts that reference the old path.

`run()` always resolves to an object with a `skipped` boolean. If the request skipped itself, that object has `skipped: true` and the `reason`, and no response fields.

A request can call `skip(reason)` from its Pre script. This only takes effect when the request is being run by something else; pressing Send on it directly always sends it. A skipped request is not sent, its Post script doesn't run, and it doesn't count as a failure.

```yaml
scripts:
  pre: |
    if (vars.get("accessToken")) skip("Already logged in");
  post: |
    vars.set("accessToken", res.json().access_token);
```

In v1, this is how auth is automated: a folder's Pre script calls `await run("auth/login")`. If `login` itself inherits that Pre script, the nested call to `login` must be detected and ignored so it doesn't recurse.

### 6.5 End-to-end tests (v2)

Multi-request tests will be their own files, not attached to a request. Current sketch, to be designed properly after v1 has been in use:

```yaml
# tests/orders/cancel-order.test.yaml
stages:
  - run: auth/login
  - run: orders/create-order
  - run: orders/cancel-order
  - run: orders/get-order
  - name: Order is cancelled
    code: |
      test("status is cancelled", () => expect(res.json().status).toBe("cancelled"));
  - run: test-data/reset
    always: true
```

- Stages are a draggable list of saved requests and code blocks.
- Requests bring their Pre and Post scripts with them, including `skip()`.
- A request's own Tests run by default, with a per-stage toggle to turn them off.
- A failure stops the run, except for stages marked `always`.
- "Create test from this request" makes single-endpoint integration tests cheap to start.

### 6.6 Trust

Projects are assumed to be trusted. There is no trust prompt or approval step for scripts or for reading environment variables. This can be revisited if projects start being opened from unknown sources.

### 6.7 How scripts are executed

Each script gets its own thread, QuickJS runtime and context, via `rquickjs`. A request called with `run()` executes its own scripts the same way.

- Scripts are evaluated as ES modules, which gives us both `import` and top-level `await`. The module resolver only allows imports from the project's `scripts/` folder.
- The CPU time limit is enforced by an interrupt handler reading a clock that only advances while the script's future is being polled. Time spent awaiting the network is free, and a loop after an `await` is still stopped.
- `test()` accepts async functions. Pending tests and un-awaited `run()` calls are drained before the script is considered finished. Without this, a failing async test is reported as passing and an un-awaited `run()` silently never completes.
- `skip()` ends the script with the same uncatchable interrupt as the time limit. A normal exception isn't enough, as user code can catch it and keep running.

This was validated by a spike (2026-12-17) on Windows with `rquickjs` 0.15.0, covering all of the above plus memory limits, infinite recursion, catastrophic regexes, cancellation, buffered `socket.expect()` and isolation between scripts. Overhead was about 0.45 ms per script, including creating the thread and runtime.

Not covered by the spike, and needing tests in milestone 4: mutating `req`, `console`, `crypto`, relative imports between files in `scripts/`, and recursion detection for `run()`.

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

All logic lives in `core`, which knows nothing about Tauri or the UI. The v2 CLI and MCP server then become thin front ends over the same code, and a request behaves identically in all three.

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
- WebSocket and SSE responses show a filterable, timestamped event log
- Light and dark themes, following the OS by default

## 9. Postman import

Imports Postman Collection v2.1 and environment exports into a new project folder.

- Folders, requests, auth and variables map directly.
- Variables Postman marks as secret are declared with `secret: true`. Their values are not imported.
- Scripts are not imported. The import report lists the requests and folders that had them.
- Every import produces a report of what was converted, changed or skipped. Nothing is dropped silently.

## 10. Milestones

Milestone 0 is repository and tooling setup. Each milestone after it ends with something usable or proven.

0. **Foundations.** Tauri + Svelte skeleton, Rust workspace, linting, formatting, test runners, CI.
1. **Spike.** Prove comment-preserving YAML round-trips and QuickJS embedding. *Done: see sections 4.4 and 6.7.*
2. **HTTP client.** Open a folder, edit and send requests, save to disk, file watching. *Done.*
3. **Variables.** Environments, secrets, `.env` files, inheritance, auth types except OAuth 2. Also renaming and deleting requests, and flagging merge conflicts. *Done.*
4. **Scripting.** Pre, Post and Tests scripts, `run`, `skip`, console.
5. **Streaming.** SSE and WebSockets, including the event log and `socket` test API.
6. **Daily driver.** History, cookies, proxy and certs, OAuth 2, curl in/out, Postman import. **This completes v1.**
7. **v2**, in an order to be decided after using v1 for a while.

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
- **Scripts can set undeclared variables**, which are not persisted and can be converted to declared ones from the UI.
- **`.env` files are supported** as a variable source.
- **UI framework is Svelte 5.**
- **Windows first**, with macOS and Linux following.
- **Open source under the MIT license.**
- **Postman scripts are not imported.** Listed as a post-v2 option.
- **Projects are assumed trusted.** No approval step for scripts or environment variable access.
- **Request history is memory-only**, including responses. It is gone when the app closes.
- **Cookies are memory-only.**
- **Streaming tests are a single sequential script.**
- **Requests have Pre, Post and Tests scripts.** Tests are about that request's own response. `run()` and `skip()` are available for calling and skipping requests.
- **Stage-based tests are end-to-end tests in their own files, and are v2.** They will be the primary, visual mechanism for chaining requests.
- **The name is FetchFerret.**

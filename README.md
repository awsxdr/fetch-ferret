# FetchFerret

A fast, lightweight, git-friendly API client for HTTP, WebSockets and SSE.

**Early development.** Requests are plain YAML files in a project folder, so they review well in git. You can send HTTP requests, open SSE and WebSocket connections with a live event log, and use environments, variables, secrets and auth. JavaScript scripts run before and after requests and can test them. It can run collections of requests in order, with their tests, in the app or from the command line. It keeps a history per request and a cookie jar, supports proxies, custom certificates and OAuth 2, and can import from Postman or curl and copy a request as a curl command for Bash, PowerShell or Command Prompt. See [design.md](design.md) for the plan.

**Free to use, including commercially, with no support.** FetchFerret is [MIT-licensed](#license-cost-and-support): use it at work, in a company, or in a product, at no cost. It comes as it is, and nobody offers support for it.

## Download

Installers are attached to each [release](https://github.com/awsxdr/fetch-ferret/releases).

- **Windows** is the platform this is built and tested on.
- **macOS and Linux** builds are provided, but nobody has run them yet, so they might not work.
- **The builds aren't code-signed**, so Windows SmartScreen and macOS Gatekeeper will warn about them. The release notes say how to get past that.

## Using FetchFerret

### A project is a folder

A project is a folder, and every request is a file in it, so the whole thing lives in git alongside your code. Nothing is stored anywhere else, apart from a few per-machine settings (the selected environment, proxy and certificates).

1. **File > New > Project…** makes a project in a folder you choose. **File > Open project…** (Ctrl+O) opens an existing one. The app opens the last project again next time.
2. **File > New > Request > HTTP request** (Ctrl+N), or **+ New** at the bottom of the sidebar, makes a request. Server-sent events and WebSocket requests are in the same menu, and so is making one from a pasted curl command. Folders in the sidebar are folders on disk.
3. Type a URL, add headers, auth or a body, and press **Send** (Ctrl+Enter). Save with Ctrl+S. A dot on a tab means it has unsaved changes.

The response pane has the body, headers, the results of your tests, what scripts logged, and a **History** of earlier responses for that request. History, cookies and anything a script sets are kept in memory only, and are gone when the app closes.

```
my-project/
├── project.yaml          # name, variables, headers and auth for everything
├── environments/         # staging.yaml, production.yaml...
├── collections/          # lists of requests to run in order
├── requests/             # one file per request, in folders
│   └── orders/create-order.http.yaml
└── scripts/              # JavaScript shared by your scripts
```

### Variables, environments and secrets

Write `{{name}}` in a URL, header or body to use a variable. Open **Project > Variables…** to see them. Unresolved names are listed under the URL bar, and a request that has one isn't sent. `{{$uuid}}`, `{{$timestamp}}`, `{{$isoDate}}` and `{{$randomInt}}` are always available.

- Variables are declared in `project.yaml` (the **Default** environment). Another environment, such as `staging`, only overrides their values. Pick one from the selector under the project name.
- A variable can read its value from an environment variable, or from a `.env` file in the project (`.env`, or `.env.staging` for one environment). Add those files to `.gitignore`: the app warns if you haven't.
- **Secrets** (tokens, passwords, keys) are never saved by the app, and a project file can't hold a value for one. A secret comes from an environment variable or `.env`, or you type it in each time the app starts.

### Scripts and tests

A request can have **Pre**, **Post** and **Tests** scripts in JavaScript, and so can folders and the project. Pre runs before the request is sent, Post after the response arrives, and Tests checks it:

```js
// Post: keep the token for the next request
vars.set("token", res.json().token);

// Tests
test("created", () => expect(res.status).toBe(201));
test("has an id", () => expect(res.json().id).toBeDefined());
```

The editors suggest what's available as you type. A script can call another saved request with `run("auth/login")`, skip a request, hash and sign with `crypto`, and import code from the project's `scripts/` folder. Values a script sets last until the app closes and are never written to a file.

### Streaming

A **Server-sent events** request shows its events in a log as they arrive. A **WebSocket** request does the same, and has a box under the log to send messages, with saved messages to choose from. Both can have tests, which can wait for and check events.

### Running several requests

**File > New > Collection…** makes a **collection**: a list of existing requests to run one after another. Add requests from the picker, drag them into order, and add one more than once if you need to. Press **Run** to see each result, its tests, response and console. A collection can stop at the first failure (the default), fail on 4xx and 5xx responses, and wait between requests. What a run sets in variables is kept to that run.

The same collection runs in CI with [`ferret`](#command-line).

### Bringing things in and taking them out

- **File > Import > Postman collection…** turns a Postman export into a project, and says what couldn't be converted. Secrets in the export are never written to files.
- **File > New > Request > From a curl command…** reads a pasted curl command. It's never run.
- **Edit > Copy as curl command…** copies a request for Bash, PowerShell or Command Prompt. Secrets become references to environment variables instead of their values.

### Other settings

**File > Settings…** (Ctrl+,) has the proxy and the extra certificates to trust. **Project > Cookies…** shows the cookie jar. **Project > Project settings…** edits the project's headers, auth and scripts.

## Command line

`ferret` runs collections and requests without the app, so they can be a step in CI. It's a separate download on each release (`FetchFerret-cli-<version>-<platform>`), with no installer and nothing else to install.

```sh
ferret run "Checkout flow" --env staging --junit results.xml
ferret send orders/get-order --env staging      # prints the response body
```

- It finds the project from the current folder upwards, or use `--project <dir>` (also `FETCHFERRET_PROJECT`). `--env` is also `FETCHFERRET_ENV`.
- The exit code is **0** when everything passed, **1** when a request failed or hit an error, **2** when it couldn't start (no project, no such collection, a bad option) and **130** when interrupted.
- Progress is printed as it goes. `--junit <file>` writes JUnit XML, which GitHub, GitLab, Jenkins and Azure DevOps show as test results, and `--json <file>` writes JSON. Neither has response bodies or headers unless you add `--include-responses`, because they can hold secrets.
- It uses the collection's options, and `--stop-on-failure[=false]`, `--fail-on-http-error` and `--delay` override them.
- **Secrets come from environment variables or a `.env` file**, as the project declares them. Nothing is saved, and `--var NAME=VALUE` is for values that aren't secret, since a command line is visible to other programs.
- A run starts with nothing from the app: no cookies, tokens, history or typed-in secrets, and the proxy and certificate settings in the app aren't used (the system proxy is). OAuth 2 sign-in through a browser isn't possible, though client credentials works.

```yaml
# GitHub Actions
- run: ferret run "Checkout flow" --env staging --junit results.xml
  env:
    STAGING_API_KEY: ${{ secrets.STAGING_API_KEY }}
```

## Development

You'll need:

- [Node.js](https://nodejs.org) 26 (pinned in `.node-version`, which [fnm](https://github.com/Schniz/fnm) picks up automatically)
- [Rust](https://rustup.rs) (rustup installs the version pinned in `rust-toolchain.toml`)
- The [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS

```sh
npm install
npm run tauri dev
```

| Command                                  |                                                               |
| ---------------------------------------- | ------------------------------------------------------------- |
| `npm run tauri dev`                      | Run the app with hot reload                                   |
| `npm run tauri build`                    | Build the app and installers                                  |
| `npm run check`                          | Type-check TypeScript and Svelte                              |
| `npm run lint`                           | Prettier and ESLint                                           |
| `npm run format`                         | Format frontend and Rust code                                 |
| `npm test`                               | Frontend tests                                                |
| `cargo test --workspace`                 | Rust tests. Also regenerates the types in `src/lib/bindings/` |
| `cargo clippy --workspace --all-targets` | Rust lints                                                    |
| `npm run clean`                          | Delete the build output of our own crates (see below)         |

### Keeping `target/` small

Rust builds are big, and cargo never removes old ones. This project keeps them modest:

- The app crate is built as a plain `rlib`. Tauri's template also builds a static library and a `cdylib` for mobile, which alone was about 1 GB per debug build.
- Debug builds keep line numbers but not full debug information (`[profile.dev]` in `Cargo.toml`).
- On Windows, rust-analyzer shares `target/` with cargo by default, and they lock each other's files. `.vscode/settings.json` gives it its own folder, `target/rust-analyzer`.

A normal day's work comes to under 10 GB. If it creeps up, `npm run clean` deletes the build output of our own crates, which is where old variants pile up, and the dependencies stay cached, so the next build takes about a minute. `cargo clean` deletes everything.

## Releasing

Versions are [semantic](https://semver.org): `MAJOR.MINOR.PATCH`, with a tag such as `v0.2.0`. A breaking change to the project file format or the scripting API is a major version, new features are minor, and fixes are patches. Until 1.0.0, a breaking change bumps the minor number instead. Don't use suffixes such as `-beta.1`, which the Windows installer rejects: a build for testing is a normal version, marked as a pre-release on GitHub. If a release changes the project file format or the scripting API, say so in its notes. Section 14 of [design.md](design.md) has the full rules.

The version lives in the workspace `Cargo.toml` (Tauri names the installers from it) and `package.json`. A script keeps them together:

```sh
node scripts/version.mjs 0.2.0     # set it everywhere
git commit -am "Release 0.2.0"
git tag v0.2.0
git push origin main v0.2.0
```

Pushing the tag runs the [Release workflow](.github/workflows/release.yml), which checks that the tag matches the version, builds installers for Windows, macOS and Linux, and attaches them to a **draft** release. The files are named `FetchFerret-<version>-<platform>.<ext>`, such as `FetchFerret-0.2.0-windows-x64-setup.exe`, `FetchFerret-0.2.0-linux-x64.AppImage` and `FetchFerret-0.2.0-macos.dmg`. Edit the draft's notes (the starting text is [.github/release-notes.md](.github/release-notes.md)) and publish it when you're happy.

To try the build without releasing anything, run the workflow by hand from the Actions tab. The installers are attached to that run.

## Layout

| Path           |                                                 |
| -------------- | ----------------------------------------------- |
| `src/`         | Svelte 5 + TypeScript UI                        |
| `src-tauri/`   | Tauri shell, kept thin                          |
| `crates/core/` | All application logic, with no Tauri dependency |
| `scripts/`     | Release tooling                                 |

## How AI was used

FetchFerret is built with a lot of help from AI. Most of the code, the tests and the documentation were written by Claude, Anthropic's AI model, working through Claude Code. The maintainer sets the direction, makes the design decisions, and tries out and reviews the results. Commits made this way end with a `Co-Authored-By: Claude` line, so they can be found in the history.

What that means for you:

- **Automated tests and checks cover a lot of it** (the repository has hundreds of tests, and CI runs them on Windows, macOS and Linux), but passing tests aren't an audit. Nobody independent has reviewed the code, and that includes the parts that handle secrets, certificates and OAuth 2 tokens.
- **Treat it as you would any early software**: try it on something that doesn't matter before you rely on it, and don't point it at a production system you can't afford to break.
- **Anything you put in the app stays on your machine.** Nothing in it calls an AI service, and it doesn't send your requests, responses or project anywhere other than the servers you send them to.

## License, cost and support

FetchFerret is released under the [MIT License](LICENSE). It's **free to use for any purpose, including commercial use**, with no fee, no account and no limit on the number of people or projects. You can also modify it and redistribute it, as long as the licence text stays with it.

**No support is offered.** It comes as it is, with no warranty and no promise that it works for you, that bugs will be fixed, or that questions will be answered. You're welcome to [report a problem](https://github.com/awsxdr/fetch-ferret/issues) or send a fix, but there's no guarantee of a reply. If you rely on it for something important, keep that in mind and consider pinning to a version you've tested.

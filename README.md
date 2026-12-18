# FetchFerret

A fast, lightweight, git-friendly API client for HTTP, WebSockets and SSE.

**Early development.** Requests are plain YAML files in a project folder, so they review well in git. You can send HTTP requests, open SSE and WebSocket connections with a live event log, and use environments, variables, secrets and auth. JavaScript scripts run before and after requests and can test them. It can run collections of requests in order, with their tests, in the app or from the command line. It keeps a history per request and a cookie jar, supports proxies, custom certificates and OAuth 2, and can import from Postman or curl and copy a request as a curl command for Bash, PowerShell or Command Prompt. See [design.md](design.md) for the plan.

## Download

Installers are attached to each [release](https://github.com/awsxdr/fetch-ferret/releases).

- **Windows** is the platform this is built and tested on.
- **macOS and Linux** builds are provided, but nobody has run them yet, so they might not work.
- **The builds aren't code-signed**, so Windows SmartScreen and macOS Gatekeeper will warn about them. The release notes say how to get past that.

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

## License

[MIT](LICENSE)

# FetchFerret

A fast, lightweight, git-friendly API client for HTTP, WebSockets and SSE.

**Early development.** Requests are plain YAML files in a project folder, so they review well in git. You can send HTTP requests, open SSE and WebSocket connections with a live event log, and use environments, variables, secrets and auth. JavaScript scripts run before and after requests and can test them. It can run collections of requests in order, with their tests. It keeps a history per request and a cookie jar, supports proxies, custom certificates and OAuth 2, and can import from Postman or curl and copy a request as a curl command for Bash, PowerShell or Command Prompt. See [design.md](design.md) for the plan.

## Download

Installers are attached to each [release](https://github.com/awsxdr/fetch-ferret/releases).

- **Windows** is the platform this is built and tested on.
- **macOS and Linux** builds are provided, but nobody has run them yet, so they might not work.
- **The builds aren't code-signed**, so Windows SmartScreen and macOS Gatekeeper will warn about them. The release notes say how to get past that.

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

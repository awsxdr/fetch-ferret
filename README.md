# FetchFerret

A fast, lightweight, git-friendly API client for HTTP, WebSockets and SSE.

**Early development.** You can build, send and save HTTP requests, with environments, variables, secrets and auth. Scripts, WebSockets and SSE are still to come. See [design.md](design.md) for the plan.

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

## Layout

| Path           |                                                 |
| -------------- | ----------------------------------------------- |
| `src/`         | Svelte 5 + TypeScript UI                        |
| `src-tauri/`   | Tauri shell, kept thin                          |
| `crates/core/` | All application logic, with no Tauri dependency |

## License

[MIT](LICENSE)

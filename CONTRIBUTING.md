# Contributing to FetchFerret

Thanks for thinking about it. A few things first, so your time isn't wasted.

**There is no support, and there are no promises.** FetchFerret is free to use and comes as it is. Issues and pull requests are welcome, but they may wait a long time for a reply, and some will be declined. That's not a judgement of your work. It's what a small project with one maintainer can do.

## Before you start

- **Open an issue first for anything bigger than a small fix.** It's much better to hear "that's not going to fit" before you've written it than after.
- **Read [design.md](design.md).** It says what the project is for, what's planned and what's deliberately left out (the "Non-goals" in section 3). A pull request for something on that list will be declined, however well it's done.
- **Small fixes** (a typo, a clear bug with an obvious fix) can go straight to a pull request.

## Setting up

The README's [Development](README.md#development) section has what you need to install and the commands to build and run the app.

## Before you push

CI runs these, and so should you:

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run lint
npm run check
npm test
```

`cargo test` also regenerates the TypeScript types in `src/lib/bindings/`. If it changes them, commit the result.

## What matters here

These are the rules that a change is most likely to be held up on.

- **Secrets are never persisted.** A secret is read from an environment variable or typed in each session. It must never reach a project file, a history entry, a log line, an error message or a report. If you add somewhere that data is written, say what keeps secrets out of it.
- **Logic lives in `crates/core`.** It knows nothing about Tauri or the UI, so the app, the `ferret` command and anything built later behave the same. `src-tauri` stays a thin shell, and the UI shows and edits what core provides.
- **Types shared with the UI come from Rust**, through ts-rs, not by hand.
- **Project files stay friendly to git.** One request per file, stable key order, comments kept when the app edits a file, and running a request never changes a file.
- **A change comes with a test.** For a bug, a test that fails without the fix.
- **A change to the project file format, the scripting API or the `ferret` command line needs a note in your pull request**, because it decides the next version number (section 14 of design.md).
- **Windows comes first.** The macOS and Linux builds haven't been run by anyone yet. If you can try one, that alone is a useful contribution.

## Pull requests

- Keep each one to a single idea. Two small pull requests are easier to review than one large one.
- Explain **why** the change is wanted, not only what it does.
- Show how you tried it. For a UI change, a screenshot helps.
- Don't reformat code you aren't changing.

## Reporting a problem

Use the bug report form when you [open an issue](https://github.com/awsxdr/fetch-ferret/issues/new/choose). The app's version is in **Help > About**. A project that shows the problem, trimmed down and with nothing private in it, is worth more than a description.

**Security problems** (anything that could leak a secret or let a project file run code it shouldn't) shouldn't go in a public issue. Use [GitHub's private vulnerability reporting](https://github.com/awsxdr/fetch-ferret/security/advisories/new) instead.

## Licence

By contributing, you agree that your work is released under the project's [MIT License](LICENSE). There's no contributor agreement to sign.

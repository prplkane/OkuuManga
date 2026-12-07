# Contributing to OkuuManga

Bug reports, reader feedback and pull requests are welcome. Choose **Report a problem** under **Settings → About OkuuManga**, or open the [GitHub issue forms](https://github.com/prplkane/OkuuManga/issues/new/choose).

For a bug, include the OkuuManga version, your operating system and version (Windows or macOS), the steps you took, and what you expected and observed. Find the app version in Settings, or give the installer filename or release tag for an older build. If a reader was involved, include its model and firmware if known. The **Reader feedback** form also welcomes compatibility results and notes from a second reading session.

## Trying OkuuManga on a Kobo

On your first visit, import a chapter, convert it, send it to your Kobo and read a few pages. On your next visit, try sending just the next chapter, then reopen the first one. In **Reader feedback**, tell us where you needed help, whether each chapter appeared once and whether the first chapter reopened at your saved place.

## Set up

[Building and testing](../docs/development.md) lists the prerequisites, the repository layout and the packaged-app checks.

```sh
pnpm install --frozen-lockfile
cargo fmt --all -- --check
cargo test --workspace --locked
pnpm typecheck
pnpm test
```

## Making a change

- Keep a pull request to one behavior. Explain what a reader would notice and how you checked it.
- Put domain decisions in the Rust crates so the CLI and the desktop app behave the same way.
- Test with temporary libraries, synthetic archives and simulated reader folders. Keep real book files, reader backups and personal paths out of fixtures, logs and screenshots.
- Choose the check by what could break. A new filename case needs its resulting chapter order checked. A change to saved data needs a reopen and an interrupted retry.
- For interface work, run the affected interaction with the keyboard in both themes. [Desktop styles](../docs/design.md) describes the tokens and focus rules.
- Update the [user guide](../docs/usage.md) when behavior changes.

Any change that writes to a reader must keep the preview-then-apply flow: show the exact change first, refuse a stale review and save a catalog backup before writing.

## License

Contributions are accepted under the project's [MIT license](../LICENSE).

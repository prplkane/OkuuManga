# Contributing to OkuuManga

Bug reports, reader compatibility notes and pull requests are welcome. For a bug, include the app version, your Windows version, the reader model and firmware, and the steps that led to the problem.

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

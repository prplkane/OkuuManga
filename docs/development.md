# Building and testing OkuuManga

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/okuu-core` | Shared book and reader types, the SQLite library, reader profiles, natural ordering and cover thumbnails. |
| `crates/okuu-converter` | Archive reading, the page image pipeline, the KEPUB writer and conversion previews. |
| `crates/okuu-metadata` | Filename and ComicInfo parsing, AniList and MangaDex lookups, volume packing and batch import. |
| `crates/okuu-sources` | The resumable download queue, MangaDex discovery and OPDS, Komga and Kavita catalogs. |
| `crates/okuu-kobo` | Kobo detection, catalog backups, reviewed USB sync and collections. |
| `crates/okuu-readers` | The reader catalog for Kobo and mounted folders, organization suggestions, author evidence and eject. |
| `crates/okuu-cli` | The `okuu` command line, which runs the same workflows as the desktop app. |
| `apps/desktop` | The Tauri shell in `src-tauri` and the React interface in `src`. |
| `scripts` | Windows checks that drive the packaged app. |
| `docs` | The user guide, acceptance checklist and style reference. |

Domain decisions live in the Rust crates so that the CLI and the desktop app behave the same way.

## Build and verify

Pull requests and pushes to `main` run Rust formatting, the Rust workspace tests, desktop type checking and desktop tests on Windows and Apple Silicon macOS. Release builds run the Rust and desktop tests on both platforms before packaging.

Install the [Tauri desktop prerequisites](https://v2.tauri.app/start/prerequisites/), Rust, Node.js and pnpm. The release workflow uses Rust 1.98.1, Node 24 and pnpm 10.27.0.

```sh
pnpm install --frozen-lockfile
cargo fmt --all -- --check
cargo test --workspace --locked
pnpm test
pnpm --filter @okuu/desktop exec tauri build --ci --bundles nsis
```

On Windows the installer is under `target/release/bundle/nsis/`. To exercise the package on an account without an existing installation, generate the synthetic book with `cargo run --locked -p okuu-cli -- hardware-fixture out/sample`. Install the test drivers with `python -m pip install playwright==1.58.0 pywin32==311`, then run `python scripts/test_windows_installer.py <setup.exe> out/sample/okuu-clara-bw-test-source.cbz`. The check opens the installed WebView2 app, uses its file picker, converts the sample, reopens the library and uninstalls. On a clean account, add `--shortcuts` to exercise the Start menu and Desktop shortcuts as well.

## Conversion performance on Windows

Build the CLI with `cargo build --release --locked -p okuu-cli`. With Python 3.11 or newer, Pillow and psutil, run `python scripts/test_conversion_performance.py target/release/okuu.exe`. The test checks a 300 MB peak working set on two synthetic 200-page books, verifies the detailed export and compares two status reads on a simulated Kobo. It reports conversion times separately because CPU load varies. Allow about 1 GB of temporary space.

## Windows beta and packaged-app checks

To build and test the My Reader Windows beta from the repository root, run the commands below in PowerShell. The simulated Kobo checks also use Pillow and the Windows English OCR language. The installer test uses empty app-data directories and checks that Windows has no existing OkuuManga installation. It launches the installed executable for transfer, reconnect, cover review, author collections and undo.

```powershell
pnpm.cmd --filter @okuu/desktop exec tauri build --ci --bundles nsis --config src-tauri/windows-beta.conf.json '--' --locked
cargo run --locked -p okuu-cli -- hardware-fixture out/sample
python scripts/test_windows_installer.py target/release/bundle/nsis/OkuuManga_0.1.7-beta.1_x64-setup.exe out/sample/okuu-clara-bw-test-source.cbz --shortcuts --simulated-kobo --expect-version 0.1.7-beta.1
```

For a side-by-side installer, append `--config src-tauri/windows-beta-side-by-side.conf.json` to the beta build command. Windows registers this package as **OkuuManga Beta**. It has a separate library, conversion cache and shortcut. Pass `--side-by-side` to the installer check for this package.

Run `python scripts/test_library_beta.py target/release/okuu-desktop.exe` with Pillow, Playwright and pywin32 to verify batch recovery, shared series edits and duplicate replacement handling, and compare the displayed preview to exported page images in both themes.

Run `python scripts/test_library_transfer_ui.py target/release/okuu-desktop.exe` to check that Library selection stays in place and that Send from Library shows the correct covers, explains each action and sends exactly the reviewed volumes. The test uses a disposable Library and simulated Kobo. Add `--screenshots <folder>` to save the light and dark views.

To test cover views and opening-page matching on Windows, install Pillow alongside those test drivers and enable an English OCR language in Windows. Run `python scripts/test_reader_views.py target/release/okuu-desktop.exe`. It opens a synthetic Kobo, checks both layouts and themes with the keyboard, and compares the reader files before and after review.

Run `python scripts/test_saved_catalogs.py target/release/okuu-desktop.exe` to verify named catalog connections in an isolated profile. It tests key replacement, restart, nested catalog navigation, downloading, duplicate requests and removing a connection after import.

Run `python scripts/test_reader_shelves.py target/release/okuu-desktop.exe` to check saved series, Kobo collections and in-place book editing. The test opens a chapter far down the catalog, measures its position through preview and cancellation, approves one title edit per theme, and reopens the app to verify the saved changes and browsing preferences.

Run `python scripts/test_discover_beta.py target/release/okuu-desktop.exe` to exercise OPDS catalog navigation, duplicate requests and resuming a direct CBZ download after restart. Add `--live-mangadex` to search for Ubunchu!, download chapter 1 and inspect its converted title, page count and creator. This optional check contacts MangaDex.

Run `python scripts/test_reader_management.py target/release/okuu-desktop.exe` for the packaged collection, author and undo workflows. It also approves author collection suggestions on a simulated Kobo and compares the complete book and bookmark records after restarting. Run `powershell -NoProfile -File scripts/test_reader_eject.ps1` for Windows volume-release, refusal and drive-reuse checks.

## Release builds

Run **Desktop release** in Actions to build a Windows x64 installer and an Apple Silicon disk image. Windows acceptance runs on a second Windows VM using the packaged installer. Download the `windows-x64` artifact for the tested installer and checksum. A matching version tag such as `v0.2.0` also prepares a draft release after the builds and installer check pass. [Workflow](../.github/workflows/release.yml)

Before a release, run `python scripts/third_party_notices.py` and commit the notices file if it changed. The script needs `cargo install --locked cargo-about` and an installed pnpm workspace. It stops if a dependency uses a license that is missing from `apps/desktop/src-tauri/about.toml`.

For Windows Azure Artifact Signing, set the repository variables `WINDOWS_SIGNING_ENDPOINT`, `WINDOWS_SIGNING_ACCOUNT` and `WINDOWS_SIGNING_PROFILE` and the secrets `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET` and `AZURE_TENANT_ID`. For an EV certificate installed on a signing runner, set `WINDOWS_BUILD_RUNNER` to its label and `WINDOWS_CERTIFICATE_THUMBPRINT` to the certificate thumbprint. For Apple Developer ID signing and notarization, set the variable `APPLE_SIGNING_IDENTITY` and the secrets `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_ID`, `APPLE_PASSWORD` and `APPLE_TEAM_ID`. The Apple password is app-specific. Early macOS builds use a local signature and can prompt under Gatekeeper. [Windows signing](https://v2.tauri.app/distribute/sign/windows/) · [Apple signing and notarization](https://v2.tauri.app/distribute/sign/macos/)

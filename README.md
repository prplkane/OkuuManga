# OkuuManga

OkuuManga brings manga imports, chapter downloads, volume packing, e-reader conversion and reviewed USB transfers into one desktop app. The built-in converter targets Kobo. The My Reader tab can also browse books on readers that mount as folders.

[![Download for Windows](https://img.shields.io/github/v/release/prplkane/OkuuManga?label=Download%20for%20Windows&style=for-the-badge&color=BA3425)](https://github.com/prplkane/OkuuManga/releases/latest)
[![Download for macOS](https://img.shields.io/github/v/release/prplkane/OkuuManga?label=Download%20for%20macOS&style=for-the-badge&color=BA3425)](https://github.com/prplkane/OkuuManga/releases/latest)

[![Tests](https://github.com/prplkane/OkuuManga/actions/workflows/tests.yml/badge.svg)](https://github.com/prplkane/OkuuManga/actions/workflows/tests.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

![The Library tab with four series shown as covers and the details of the selected book](docs/assets/library.png)

- **Library** imports CBZ, ZIP and 7z archives or image folders, packs chapters into volumes and converts them to KEPUB with a side-by-side page preview.
- **Discover** downloads chapters from MangaDex, OPDS catalogs such as Suwayomi, Komga and Kavita, or a direct CBZ link through one resumable queue.
- **My Reader** previews every USB transfer before it runs, browses the series and collections saved on the reader, and suggests series, author collections and author credits for review.

Original imports are kept unchanged. Changes to a Kobo catalog are previewed first and saved with a backup.

## Install on Windows

Open the Windows x64 file ending in `-setup.exe`. It installs for the current user and adds OkuuManga to the Start menu. Setup uses the installed Microsoft Edge WebView2 runtime or downloads it if needed. Early builds are unsigned, so Windows may show an unknown-publisher or SmartScreen prompt. Compare the installer with the SHA-256 supplied with the same build.

Windows Settings can uninstall the app. The default uninstall preserves the local library and converted books.

## macOS

Each release also includes a disk image for Apple Silicon Macs, the file ending in `.dmg`. It is unsigned, so macOS may refuse to open it until you allow it in System Settings. The macOS build has had less testing than the Windows build.

## Quick start

1. In **Settings**, choose your reader model.
2. In **Library**, import a CBZ and choose **Convert**.
3. Connect the reader over USB, open **My Reader** and choose **Refresh readers**.
4. Select the volume, choose **Preview sync**, review the transfer and choose **Apply reviewed sync**.
5. Once the transfer finishes, eject the reader before unplugging it. On Windows, choose **Eject reader** and wait for **Safe to unplug**. On macOS, click the eject icon beside the Kobo under **Locations** in Finder and wait for it to disappear from the sidebar.

## Documentation

- [User guide](docs/usage.md) covers Library, Discover and My Reader.
- [Building and testing](docs/development.md) covers the repository layout, checks and release builds.
- [Acceptance checklist](docs/kobo-acceptance.md) lists the Windows, macOS and Kobo checks for a release.
- [Desktop styles](docs/design.md) describes the palette, tokens and keyboard focus rules.
- [Report a bug or share reader feedback](https://github.com/prplkane/OkuuManga/issues/new/choose). The same link and your app version are under **Settings → About OkuuManga**.

## Build from source

Install the [Tauri desktop prerequisites](https://v2.tauri.app/start/prerequisites/), Rust, Node.js and pnpm. The release workflow uses Rust 1.98.1, Node 24 and pnpm 10.27.0.

```sh
pnpm install --frozen-lockfile
cargo fmt --all -- --check
cargo test --workspace --locked
pnpm test
pnpm --filter @okuu/desktop exec tauri build --ci --bundles nsis
```

On Windows the installer is under `target/release/bundle/nsis/`.

## License

OkuuManga’s original code is MIT licensed. The installer includes the project license, the SIL Open Font License for IBM Plex and notices for the bundled third-party software. [MIT license](LICENSE) · [IBM Plex license](apps/desktop/src/styles/fonts/OFL.txt) · [Third-party notices](apps/desktop/src-tauri/licenses/THIRD-PARTY-NOTICES.txt)

OkuuManga is an independent project. It is not affiliated with or endorsed by Rakuten Kobo, MangaDex, AniList, Komga, Kavita or Suwayomi.

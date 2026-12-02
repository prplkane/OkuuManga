# Security

## Reporting a problem

Please report a suspected vulnerability privately. On the repository's **Security** tab, choose **Report a vulnerability** and describe what you found, the version you used and the steps to reproduce it. Please leave real book files, reader backups and server keys out of the report. A synthetic archive from `okuu hardware-fixture` is enough for most cases.

Reports about the latest release are in scope.

## What the app touches

- Original imports are read and never modified.
- A change to a Kobo catalog is previewed first and written together with a backup on this computer.
- Komga and Kavita keys are kept in the operating system's credential store. The library database holds no keys.
- Online lookups and downloads contact AniList, MangaDex and the catalog servers you add. Each request identifies itself as `OkuuManga/<version>`.

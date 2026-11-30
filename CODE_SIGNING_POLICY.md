# Code signing policy

Windows releases of Forge (`Forge-Setup-<version>.exe`, `forge.exe`, `forged.exe` and `forge-desktop.exe`) are to be signed once the project's application is accepted:

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

## What is signed

Only programs built from this repository's source by its GitHub Actions release workflow (`.github/workflows/release.yml`) on GitHub-hosted runners. Nothing built elsewhere, and no third-party programs, are signed with this certificate.

## Team roles

- Committers and reviewers: the [repository owner](../../graphs/contributors). Every change from anyone else is reviewed by them before it is merged.
- Approvers: the repository owner approves each signing request by hand.

All team members use multi-factor authentication on GitHub and SignPath.

## Privacy

Forge does not collect or send any data about you or your use of it. It talks only to the model servers, services and websites you configure, and, once a day, to GitHub to check for a new release (turn this off with `check = false` under `[update]` in `forge.toml`). Your tasks, memory and settings stay on your PC.

## Uninstalling

Forge can be removed in Windows Settings, under Apps. This removes the programs; your data folder is kept and can be deleted by hand.

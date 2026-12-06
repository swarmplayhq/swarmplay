# SwarmPlay — notes for Claude

Rust + Slint console-style game launcher (~47k lines in `src/`, UI in `ui/*.slint`). Linux first;
a Windows x86_64 port of the launcher (not SwarmPlayOS) is in progress: plan and status in
[docs/WINDOWS.md](docs/WINDOWS.md).

## Read only what the task needs

| Task touches | Read |
|---|---|
| Finding where something lives | [docs/MODULES.md](docs/MODULES.md) (one line per file + platform status), NOT a repo-wide grep |
| Windows port | [docs/WINDOWS.md](docs/WINDOWS.md) — update its checklist when a step lands |
| Linux host build/install/release (Bazzite, distrobox) | the `swarmplay` skill |
| UI layout, AppState, Motion tokens | [ui/README.md](ui/README.md) |
| Translated words | [i18n/GLOSSARY.md](i18n/GLOSSARY.md) |
| Deep internals (torrents, catalogs, installer formats) | the matching section of [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) (43 KB: grep the heading, don't read it whole) |

## Rules

- Every change goes through a PR into `main` from `fix/<name>` or `feat/<name>`; one topic per branch.
  Always pass `--repo swarmplayhq/swarmplay` to `gh` (never AzrakHQ/azrak-launcher). Merge with `--merge`.
- Git identity (repo-local): `Matheus Martucci Rodrigues <88255921+m1theusr@users.noreply.github.com>`.
- Every visible text goes through `@tr("…")` (Slint) / `tr!("…")` (Rust), with pt_BR in
  `i18n/pt_BR/LC_MESSAGES/swarmplay.po`. No format specs inside; use `crate::i18n::num/date/clock`.
- UI changes aren't done until screenshots were looked at (Linux: `scripts/ui_matrix.py`).
- `src/installer.rs` is the security boundary for untrusted downloads: run `/security-review` and
  `/code-review` on changes to it. Never weaken `system_resolved()`.
- Platform code: put OS-specific code behind `#[cfg(unix)]` / `#[cfg(windows)]` in small functions
  (or `src/platform/…` style modules), keep shared logic portable, and hide Linux-only features in the
  UI on Windows instead of showing broken rows. Record the status in docs/MODULES.md.
- Style: dense one-line `ensure!`/`match` arms, comments that say why, tests named as sentences.

## Build

- Linux (Bazzite host): inside the `azrak-dev` distrobox, `scripts/check.sh` (build + tests + screens).
- Windows: rustup `stable-x86_64-pc-windows-msvc` + VS Build Tools (C++ workload);
  `cargo build --release --locked`, `cargo test --locked`. Status of what compiles: docs/WINDOWS.md.
- Release: `.github/workflows/release.yml` builds assets when a GitHub release is published.

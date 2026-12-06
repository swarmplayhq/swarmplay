---
name: swarmplay
description: Build, test, install and release SwarmPlay (github.com/swarmplayhq/swarmplay, website swarmplayhq.github.io from github.com/swarmplayhq/swarmplayhq.github.io), the user's Rust/Slint console-style game launcher, on their Bazzite machine. Use when asked to rebuild/reinstall SwarmPlay, debug its install/library problems, change the launcher's code, or publish a release.
---

# SwarmPlay

> Host check: this skill describes the Linux (Bazzite + distrobox) host. On the Windows PC
> (`c:\Users\Matheus Rodrigues\Documents\swarmplay`), follow CLAUDE.md and docs/WINDOWS.md instead;
> the PR workflow, translations and review rules below still apply.

SwarmPlay began as a fork of Azrak Launcher (MIT; its copyright stays in LICENSE). Since 2026-12-02
it is its own project: no merges from upstream, and SwarmPlay's name everywhere: binary and Cargo
package `swarmplay`, data folders `~/.config/swarmplay`, `~/.local/share/swarmplay`, `~/.cache/swarmplay`
(the old `azrak` ones are moved on the first start, a link left at the old name: `util::move_legacy_dirs`),
markers `.swarmplay-owned` / `.swarmplay-game.json` (the old `.azrak-…` names are still read, never
written), `SWARMPLAY_*` environment variables, SwarmPlayOS, and the game catalog on this repo's
`catalog` branch (`update::REPO`).

- Source: `~/Projects/swarmplay` (`origin` = swarmplayhq/swarmplay; the `upstream` remote, AzrakHQ/azrak-launcher, is history only).
- Installed binary: `~/.local/bin/swarmplay` (previous one kept as `swarmplay.previous`). Menu entry: `~/.local/share/applications/swarmplay.desktop`.
- User data: config `~/.config/swarmplay/config.json`, download jobs `~/.config/swarmplay/transfers/jobs.json`,
  install records `~/.config/swarmplay/installs/jobs.json`, emulators `~/.local/share/swarmplay`, cache `~/.cache/swarmplay`.
- Logs: the launcher logs to stderr, which lands in the user journal:
  `journalctl --user --since today --no-pager | grep 'swarmplay.desktop'`. Install failures are NOT logged there;
  they are in the UI and in `~/.config/swarmplay/installs/jobs.json` (`error` field).

## Change workflow (the user's rule)

Every fix or customization goes through a pull request into `main`:

1. `git checkout main && git pull --ff-only origin main && git checkout -b fix/<short-name>` (or `feat/<short-name>`).
2. Make the change with tests; build and run the full suite (below). One topic per branch, one commit per logical change.
3. `git push -u origin <branch>` and open the PR, always passing the repo explicitly (`gh` may otherwise pick the
   old upstream): `gh pr create --repo swarmplayhq/swarmplay --base main --head <branch> ...`
   (summary + test plan; end the body with the Claude Code attribution line).
4. Merge with a merge commit, `gh pr merge <n> --repo swarmplayhq/swarmplay --merge`, then sync local `main`
   and install the build.

Never push to or open PRs on `AzrakHQ/azrak-launcher`.

Git identity in this repo: `Matheus Martucci Rodrigues <88255921+m1theusr@users.noreply.github.com>` (repo-local config).

## Host facts that matter

- Bazzite (Fedora Atomic): `/home` is a root-owned symlink to `var/home`, `$HOME=/home/m1theusr`.
  The installer walks paths with `O_NOFOLLOW`; `system_resolved()` in `src/installer.rs` follows only
  root-owned links in root-owned, non-world-writable folders. Don't weaken that check; extend it.
- The host has no Rust toolchain or `-devel` packages. Build inside the `azrak-dev` distrobox
  (Ubuntu 22.04 = same glibc 2.35 baseline as upstream releases). Rust lives in `~/.cargo` (shared home).
  If the box is missing, recreate it:
  ```bash
  distrobox create --yes --name azrak-dev --image docker.io/library/ubuntu:22.04
  distrobox enter azrak-dev -- bash -lc 'sudo apt-get update && sudo apt-get install -y build-essential pkg-config libfontconfig1-dev libxkbcommon-dev curl git nodejs && (command -v cargo || curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal)'
  ```

## Build and test

While working, one command builds, runs the tests and shoots the screens (tests and screens side by
side), in about 2–3 minutes; a UI edit rebuilds in under a minute:

```bash
distrobox enter azrak-dev -- bash -c 'cd ~/Projects/swarmplay && scripts/check.sh'   # or: scripts/check.sh 1280x720 1920x1080
```

It uses the `quick` profile (Cargo.toml: our code unoptimised and incremental, libraries fully optimised
and built once, shared with the tests) and links with mold (`sudo apt install mold` in the box).
Group a whole area's work in one PR and run this once at the end, not after every step.

Only the build to install is a release build (~3 min), once per PR, after check.sh passed:

```bash
distrobox enter azrak-dev -- bash -c 'cd ~/Projects/swarmplay && ~/.cargo/bin/cargo build --release --locked'
```

Report test failures with their output; never install a build whose tests fail.

## Install (or reinstall) the build

The launcher must be closed first or it keeps running the old binary (Settings → Quit, or Ctrl+Q).

```bash
pgrep -x swarmplay && echo "close SwarmPlay first"   # ask the user to quit it; don't kill it while a game/install runs
install -Dm755 ~/.local/bin/swarmplay ~/.local/bin/swarmplay.previous 2>/dev/null || true
install -Dm755 ~/Projects/swarmplay/target/release/swarmplay ~/.local/bin/swarmplay
~/.local/bin/swarmplay --version
```

Rollback: `mv ~/.local/bin/swarmplay.previous ~/.local/bin/swarmplay`.

## Self-update and releases

`src/update.rs`: `REPO` (swarmplayhq/swarmplay) is where self-update looks (`SWARMPLAY_UPDATE_REPO`
overrides) and where the game catalog is read (`catalog` branch, built daily by
`.github/workflows/catalog.yml`). `.github/workflows/release.yml` builds the
`swarmplay-linux-x86_64.tar.gz` asset when a release is published (see the release-flow notes).

## Changes that must stay

1. `system_resolved()` + its use in `Dir::absolute` (`src/installer.rs`): installs work when `$HOME` is under a system symlink.
2. `existing_pc_game()` in `src/library.rs`: PC games installed some other way (a top-level `start`/`start.sh`/… script)
   show in the Library without writing a manifest into their folder.
3. The legacy names (`LEGACY_*` in util.rs, downloads.rs, installer.rs, pcgame.rs, games.rs): folders and games
   from before the rename keep working; the installer reserves both marker names.

## Screenshots (required for UI changes)

Never call a UI change done without looking at it. `scripts/ui_matrix.py` runs the real launcher on a
hidden X display with a throwaway home seeded from `~/.cache/swarmplay` and shoots 12 screens to
`dist/ui-matrix/<size>/` (check.sh runs it on the quick build; `SWARMPLAY_BIN` picks the binary,
the release one by default). Run it in the box WITHOUT the host's Wayland variables, or winit opens
the window on the user's real desktop instead of Xvfb:

```bash
distrobox enter azrak-dev -- env -u WAYLAND_DISPLAY python3 ~/Projects/swarmplay/scripts/ui_matrix.py 1920x1080
```

The run is isolated from the real SwarmPlay: its own runtime folder (the `swarmplay --overlay` socket),
pictures folder and desktop (`XDG_CURRENT_DESKTOP=XFCE`, no session bus), and `SWARMPLAY_NO_PAD=1` so it never
reads (or, with the overlay open, grabs) the real controller. The last steps play a stand-in game (a full-screen
picture) and drive the in-game overlay with `swarmplay --overlay` / `--screenshot`. The launcher's log is copied to
`dist/ui-matrix/<size>/launcher.log`; `UI_MATRIX_KEEP=1` keeps the run's folder (a ~2 GB copy of the cache, the
artwork linked, in /tmp: delete it after). `--lang pt_BR` shoots the same screens in Portuguese to
`dist/ui-matrix/pt_BR/<size>/` (check.sh runs both); `scripts/ui_audit.py --lang pt_BR` looks for cut-off highlights in it.
Look at the Portuguese ones too: its texts run 20–30% longer.

Never start the launcher for a test through `distrobox enter … bash -l…`: the login shell sets
`WAYLAND_DISPLAY=wayland-0` again and the window opens on the user's real desktop. In a shell, run
`unset WAYLAND_DISPLAY XDG_SESSION_TYPE` first. The window's class/app id is `swarmplay` (main.rs).

Box packages it needs (once): `xvfb xfwm4 xdotool imagemagick libgl1-mesa-dri libegl1 libxkbcommon-x11-0
libxcursor1 libxrandr2 libxi6 libx11-xcb1`. Take a "before" set on `main`, an "after" set on the branch,
compare the PNGs (Read them), and say in the PR what changed on screen.

## Translations (English + Brazilian Portuguese)

Every visible text goes through the translation: `@tr("…")` in `ui/*.slint` and `ui/screens/*.slint`, `tr!("…")` (crate `tr`, the same
syntax) in Rust; plurals `tr!("{n} game" | "{n} games" % n)`; no format specs inside (`crate::i18n::num`,
`::date`, `::clock` format values). Values saved in config stay English keys, shown through a `label()` with
`tr!` literals. Not translated: game titles, paths, raw OS errors (after a translated label), logs, test texts.
One catalog, `i18n/pt_BR/LC_MESSAGES/swarmplay.po`, built into the binary; English is the source text. Words follow
`i18n/GLOSSARY.md` (the console's Brazilian terms). After adding or changing texts, in the box (it has gettext,
`xtr`, `slint-tr-extractor`):

```bash
distrobox enter azrak-dev -- bash -c 'cd ~/Projects/swarmplay && scripts/i18n.sh extract'   # new texts come in empty
```

then translate the empty `msgstr`s in the .po. `scripts/i18n.sh check` (run by check.sh) fails on an untranslated
text or a translation whose `{…}` differ from the English. The language switches live (Settings → Launcher →
Language → `App::relocalize`): anything new pushed to the window must be rebuilt there too.

## First-run setup (src/onboard.rs)

A new install (no settings file, or one with `setup_done: false`) goes through a full-screen setup before
the start screen; a settings file from before the setup existed counts as set up (config.rs). Each page
shows Settings' own rows, picked by `SId` (`onboard::wants`), and changes them through
`settings_activate`/`settings_change`, so a new Settings row is in the setup by adding its `SId` there.
`SWARMPLAY_ONBOARD=1` shows it on any start, `=all` with every page (Controller and Internet too);
`scripts/ui_matrix.py --onboard` shoots every page to `dist/ui-matrix/onboard/` (check.sh runs it).
Settings → Launcher → Set up again opens it any time.

## Style

Match the surrounding code: dense one-line `ensure!`/`match` arms, comments that say why in plain words,
tests named as sentences. The general `rust-skills` guidelines apply only where they don't fight this style;
the UI's layout (AppState, screens, Motion tokens) is in `ui/README.md`.

## Review

For changes to `src/installer.rs` (it is the security boundary for untrusted downloads) run `/security-review`
and `/code-review` before installing.

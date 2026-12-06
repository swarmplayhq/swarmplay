# Windows port (launcher only)

Goal: `swarmplay-windows-x86_64.zip` attached to every GitHub release, built by CI, that runs on
Windows 10/11 x64 and updates itself. SwarmPlayOS stays Linux-only. Per-file details: docs/MODULES.md.

**Status (keep this current; it's the only record if a machine is lost — push often):**
- Start: 2026-12-06, from `main` @ d79dba1 (v1.52.1). An earlier attempt on Linux was lost unpushed.
- Current phase: 0

## Decisions
- Toolchain: `x86_64-pc-windows-msvc`. Build and test on the Windows PC; CI `windows-latest` builds the release.
- Shape: one codebase. OS code behind `#[cfg(unix)]`/`#[cfg(windows)]` in small functions; Linux-only
  modules compile to stubs that report "not available" (`usable() == false`), and their UI rows are hidden.
- Linux-only crates (`ksni`, and `libc` where it's only for unix calls) move to `[target.'cfg(unix)'.dependencies]`;
  Windows APIs through `windows-sys` (or small crates: `dirs`, `gilrs`, `cpal`, `tray-icon`, `opener`, `self_replace`, `sysinfo`).
- Linux behaviour must not change: every phase still passes `scripts/check.sh` on Linux (CI ubuntu job).
- Not in v1: Gamescope, MangoHud HUD, Wine pads, PS4 PKG extraction (pkgx/Landlock/pkgguard), Wake-on-LAN,
  SwarmPlayOS screens. Exclusive-fullscreen overlay is impossible without hooking; v1 overlay works over borderless games only.

## Open questions (ask the user)
- v1 feature cut: is the in-game overlay and remote play (Sunshine/Tailscale) needed in the first release?
- Packaging: portable zip only, or also an Inno Setup installer (Start Menu, uninstall)?
- Code signing: unsigned exe triggers SmartScreen "unknown publisher". Sign later (cert cost) or accept?
- KytyPS5: does it publish a Windows build? (shadPS4 does: `shadps4-win64-*.zip`.)

## Phases (one PR each unless noted; tick when merged)

**0. Machine setup (Windows PC)**
- [ ] `winget install Rustlang.Rustup Microsoft.VisualStudio.2022.BuildTools GitHub.cli OpenJS.NodeJS.LTS Python.Python.3.12`
      (Build Tools: "Desktop development with C++" workload), `rustup default stable-msvc`
- [ ] `gh auth login`; repo-local git identity (see CLAUDE.md)
- [ ] `cargo build` on Linux still green (sanity: nothing changed yet)

**1. It compiles on Windows** (`feat/windows-build`) — stubs only, no features
- [ ] build.rs: pkgguard only when `CARGO_CFG_TARGET_OS == "linux"`; pkgx `include_bytes!` gated
- [ ] Cargo.toml target sections (ksni, libc users)
- [ ] `#[cfg(unix)]` on every `std::os::unix`/`libc::` call; Windows stubs return Unavailable/None
- [ ] gate whole modules: gamescope, overlay_host, perf_hud, wine_pads, sandbox, pkgx, os/* (keep the shared text field)
- [ ] CI: `cargo check --locked` + `cargo test --locked` on `windows-latest` in ci.yml (stops regressions from here on)
- Done when: `cargo build --release` produces `swarmplay.exe` and the window opens.

**2. Runs as a Windows app** (`feat/windows-core`)
- [ ] util paths → `dirs`: config/data `%APPDATA%\swarmplay`, cache `%LOCALAPPDATA%\swarmplay\cache`; one helper used by update.rs/pkgx.rs too
- [ ] ipc: named pipe + single-instance; app.rs signals → winit close/`SetConsoleCtrlHandler`
- [ ] `windows_subsystem = "windows"` (no console), exe icon + version info (`winres`/`embed-resource`)
- [ ] `xdg-open` → `opener`; time via `localtime_s` or `time` crate
- [ ] gamepad: `gilrs` backend behind the existing gamepad API (Guide/PS button, battery)
- [ ] audio: `cpal` sink for UI sounds/music

**3. Games work** (`feat/windows-games`)
- [ ] storage/folder_pick/downloads: drive letters, free space, volume ids
- [ ] pcgame/sessions: run `.exe` with its folder as cwd, Job Object for stop/kill-tree, Toolhelp32 detection, SetForegroundWindow on switch
- [ ] repack: native `setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /DIR=…` in a Job Object, wait for job empty
- [ ] games.rs move/copy (MoveFileEx no-replace)
- [ ] installer.rs Windows backend (handle-relative, reject reparse points, name sanitizing) → `/security-review` + `/code-review`
- [ ] rar.rs UTF-16 `wchar_t`; libarchive on Windows (bundle `archive.dll` or crates)
- [ ] shad.rs Windows asset; kyty.rs if a Windows build exists

**4. Desktop polish** (`feat/windows-desktop`)
- [ ] tray (`tray-icon`), autostart (HKCU Run), toasts, Power menu (SetSuspendState / shutdown)
- [ ] sound volume (IAudioEndpointVolume), battery, monitors via winit, pc.rs via `sysinfo` + `vulkan-1.dll`
- [ ] Settings: hide Linux-only rows; reword "On Linux" labels; pt_BR texts (`scripts/i18n.sh`)

**5. Release** (`feat/windows-release`)
- [ ] update.rs: Windows asset name, zip unpack, rename-aside replace, spawn+exit restart, `.old.exe` cleanup at start
- [ ] release.yml: `windows-x86_64` job → `swarmplay-windows-x86_64.zip` + `.sha256` (exe, README, licenses via package-licenses.mjs)
- [ ] README/site: Windows install section; first release tagged as a minor bump
- [ ] smoke test on a clean Windows VM/PC: install from zip, download+install a game, play, self-update to a test tag

**Later:** overlay (topmost window + capture via gdigrab/WGC), remote play (Sunshine/Tailscale on Windows), installer (Inno Setup), signing.

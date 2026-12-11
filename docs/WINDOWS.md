# Windows port (launcher only)

Goal: `swarmplay-windows-x86_64.zip` attached to every GitHub release, built by CI, that runs on
Windows 10/11 x64 and updates itself. SwarmPlayOS stays Linux-only. Per-file details: docs/MODULES.md.

**Status (keep this current; it's the only record if a machine is lost — push often):**
- Start: 2026-12-06, from `main` @ d79dba1 (v1.52.1). An earlier attempt on Linux was lost unpushed.
- Current phase: 6 (installer, `feat/windows-installer`, v1.53.3); phases 1–5 merged: PRs #101, #102, #103, #105 (3b), #104 (4), #106 (5)
- This PC: Rust (CARGO_HOME/RUSTUP_HOME) and build output (CARGO_TARGET_DIR) live on `D:\dev` (the SSD is small);
  set those three env vars in every shell before `cargo`.

## Decisions
- Toolchain: `x86_64-pc-windows-msvc`. Build and test on the Windows PC; CI `windows-latest` builds the release.
- Shape: one codebase. OS code behind `#[cfg(unix)]`/`#[cfg(windows)]` in small functions; Linux-only
  modules compile to stubs that report "not available" (`usable() == false`), and their UI rows are hidden.
- How (since phase 1): shared code imports `crate::sys::{fs, ffi, process, libc}` instead of `std::os::unix`/`libc`
  (identical on Unix; Windows stand-ins in src/sys.rs). A module too Unix-bound to gate line by line gets a Windows
  twin in `src/stubs/` with the same public API, chosen in main.rs by `#[cfg_attr(not(unix), path = "stubs/…")]`.
  Most Linux-only modules (gamescope, overlay_host, perf_hud, wine_pads, os/*) compile as they are on Windows: their
  commands just fail at run time; hiding their UI rows is phase 4.
- Linux-only crates (`ksni`, and `libc` where it's only for unix calls) move to `[target.'cfg(unix)'.dependencies]`;
  Windows APIs through `windows-sys` (or small crates: `dirs`, `gilrs`, `cpal`, `tray-icon`, `opener`, `self_replace`, `sysinfo`).
- Linux behaviour must not change: every phase still passes `scripts/check.sh` on Linux (CI ubuntu job).
- Not in v1: Gamescope, MangoHud HUD, Wine pads, PS4 PKG extraction (pkgx/Landlock/pkgguard), Wake-on-LAN,
  SwarmPlayOS screens. Exclusive-fullscreen overlay is impossible without hooking; v1 overlay works over borderless games only.

## Answered (2026-12-06: the user took the recommendations)
- v1 without the in-game overlay and remote play; portable zip only; unsigned (SmartScreen warning accepted).
- 2026-12-10: an installer too (the user expected one): Inno Setup 6, per user (`PrivilegesRequired=lowest`, no UAC,
  default `%LOCALAPPDATA%\Programs\SwarmPlay`, folder page always shown so another drive can be picked), fixed AppId,
  en + pt_BR. The zip stays: self-update downloads it and replaces the exe in place, whichever way it was installed.
- Still to check: does KytyPS5 publish a Windows build? (shadPS4 does: `shadps4-win64-*.zip`.)

## Phases (one PR each unless noted; tick when merged)

**0. Machine setup (Windows PC)**
- [x] `winget install Rustlang.Rustup Microsoft.VisualStudio.2022.BuildTools GitHub.cli OpenJS.NodeJS.LTS Python.Python.3.12`
      (Build Tools: `--override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`),
      `rustup default stable-msvc`. The VS installer needs its UAC prompt accepted, and took ~40 min.
- [x] `gh auth login`; repo-local git identity (see CLAUDE.md); `core.autocrlf false` (the repo is LF)
- [x] Linux stays green: the ubuntu CI job on every PR is the Linux gate (no Linux box here)

**1. It compiles on Windows** (`feat/windows-build`) — stubs only, no features
- [x] build.rs: pkgguard only when `CARGO_CFG_TARGET_OS == "linux"` (empty file elsewhere, so pkgx's `include_bytes!` stays)
- [x] Cargo.toml target sections: ksni unix-only; `windows-sys` 0.61 for Windows
- [x] src/sys.rs (see Decisions); `#[cfg(unix)]` + Windows versions where the Unix call has no stand-in
      (exit signals, evdev pads, getifaddrs, memfd probe, dlopen → `vulkan-1.dll`, renameat2 → MoveFileExW)
- [x] stubs: installer (records work; installing/deleting says "not available on Windows yet"; replaced by the real backend in phase 3), sandbox; ipc is real (named pipe)
- [x] CI: `windows-latest` job (`cargo build --release --locked`, `cargo test --release --locked`) in ci.yml
- Done when: `cargo build --release` produces `swarmplay.exe` and the window opens.

**2. Runs as a Windows app** (`feat/windows-core`)
- [x] paths (util.rs): settings `%APPDATA%\swarmplay`, emulators `%LOCALAPPDATA%\swarmplay\data`, cache
      `%LOCALAPPDATA%\swarmplay\cache`, home = `USERPROFILE` (no crate needed). update.rs's menu icon (XDG_DATA_HOME)
      is phase 5; remote/tailnet/background still name XDG folders (phase 4).
- [x] ipc: named pipe + single-instance (done in phase 1)
- [x] renderer: Windows uses femtovg (OpenGL) like Linux since 1.53.1; the processor (`winit-software`)
      ran full screen at a few fps. The early white window no longer happens (Windows 11 + NVIDIA).
      `SLINT_BACKEND=winit-software` forces the processor on a machine whose OpenGL can't draw it.
- [x] app.rs: Ctrl+C, Ctrl+Break and a closing console close it the usual way (SetConsoleCtrlHandler). Logoff/shutdown (`WM_ENDSESSION`) still ends it without the clean close: later
- [x] release builds are `windows_subsystem = "windows"`; they print to the terminal they were started from (AttachConsole), else to `%LOCALAPPDATA%\swarmplay\swarmplay.log` (previous run: `swarmplay.previous.log`). Icon `assets/swarmplay.ico` (rendered from the SVG) + version info, from build.rs via embed-resource
- [x] `xdg-open` → `util::shell_open` (ShellExecuteW) on Windows; local time via `localtime_s` (src/sys.rs, phase 1)
- [x] gamepad: gilrs (Windows.Gaming.Input) behind the same API; the Guide button of Xbox pads through XInputGetStateEx (WGI hides it). No exclusive grab on Windows. Pad battery: phase 4
- [x] audio: WASAPI through cpal (`audio::wasapi`), resampled to the device's rate and channels

**3. Games work** (3a `feat/windows-games`: everything but the installer; 3b: installer/rar/libarchive)
- [x] storage/folder_pick/downloads: drive letters, free space, volume serials as drive ids (src/winsys.rs)
- [x] pcgame/sessions: run `.exe` with its folder as cwd, Job Object for stop/kill-tree, WM_CLOSE then end the job, SetForegroundWindow on switch
- [x] repack: native `setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /DIR=…` in a Job Object, done when the job empties (or 20 s after setup.exe while only its after-install wizards remain); QuickSFV ended; its own DirectX/VC++ steps run as on Windows; setup.exe manifests that require administrator (most FitGirl repacks, error 740) are started again with ShellExecuteExW "runas": UAC is the person's to accept, the process is waited on (outside the job; cancel or a full drive say "close it yourself"), a declined prompt says so
- [x] games.rs move/copy (MoveFileEx no-replace; volume serial as the drive)
- [x] installer.rs Windows backend (handle-relative, reject reparse points, name sanitizing) → `/security-review` + `/code-review`
- [x] rar.rs UTF-16 `wchar_t`; libarchive on Windows → pure-Rust zip/7z/tar(.gz) (installer/walk.rs); bz2/xz/zst tarballs refused
  - Residual: unrar opens RAR volumes by path (not pinned; needs write access to the user's own download); folders reached through a mount-point reparse point are refused; PKG and YSI non-RAR payloads refused; a folder made while run elevated is owned by Administrators (the elevated token's default owner) and is refused by later normal runs. Hardening: what the installer makes gets a protected DACL (user + SYSTEM + Administrators, as Linux's 0700/0600); 8.3-looking archive names (`~` + digit) refused; 7z decoders capped at 1 GiB
- [x] shad.rs `shadps4-win64-*.zip`; kyty.rs `*-Windows-x64.zip` (both unpacked whole, `current` and Kyty's data folders as junctions)
- Known gaps (3a): emulators started outside SwarmPlay aren't detected on Windows (no command lines of other programs); a game/installer whose manifest demands administrator rights gets a clear error (no UAC elevation yet); shadPS4's save folder on Windows not verified (trophies.rs still reads the Linux one)

**4. Desktop polish** (`feat/windows-desktop`)
- [x] tray: Shell_NotifyIcon by hand (no tray-icon/muda crates: windows-sys already has it), click = Open, the same menu, back after Explorer restarts
- [x] autostart: HKCU Run value `SwarmPlay` = `"<exe>" --background`; notifications: the tray icon's (Windows shows them as toasts), click = Open
- [x] Power menu: rest = SetSuspendState (sleep, not hibernate), off/restart = `shutdown /s|/r /t 0` with no console window
- [x] sound volume, mute, mic mute (IAudioEndpointVolume through COM by hand); laptop battery (GetSystemPowerStatus) and pad batteries (gilrs); monitors (EnumDisplayMonitors); pc.rs and bug reports from the registry, cpuid and GlobalMemoryStatusEx (no `sysinfo` crate)
- [x] Settings: Linux-only rows (and sections left empty) hidden; "on Linux" texts have Windows versions (compat results follow `compat::Os::HERE`); pt_BR by hand (no gettext here)
- [ ] later: versions.rs/pcgame wording for Windows games ("Runs with Wine…") once phase 3a lands; output device switching (no public API)

**5. Release** (`feat/windows-release`)
- [x] update.rs: asset `swarmplay-windows-x86_64.zip` (GitHub digest or `.sha256`, as on Linux); only
      `…/swarmplay.exe` is taken out of it, to a name update.rs picks (an entry's path is never used); test-run with
      `--version`; the running exe renamed aside to `swarmplay.old*.exe` (MoveFileEx, no replace), the new one moved in,
      the old one put back if that fails; `swarmplay.previous.exe` kept for a manual rollback; `swarmplay.old*.exe`
      deleted at the next start (`update::after_start`). Writable check by writing a probe file (access() can't tell on
      Windows). Restart: spawn + exit, with `SWARMPLAY_REPLACES=<pid>:<start time>` so the new one waits for the old one to end
      (`update::wait_for_previous`) instead of handing itself over to it through the pipe.
- [x] release.yml: `windows-x86_64` job → `swarmplay-windows-x86_64.zip` (folder `swarmplay-windows-x86_64/` with the exe,
      README, LICENSE, licenses/) + `.sha256`; zipped with Windows' own `tar.exe`. `package-licenses.mjs --target=…`
      (Windows-only crates: clipboard-win, dasp_sample via upstream; gilrs/gilrs-core as README statements).
- [x] README: Windows install section
- [x] first release tagged as a minor bump (v1.53.0, #107)
- [ ] smoke test on a clean Windows VM/PC: install from zip, download+install a game, play, self-update to a test tag

**Known gaps in v1**
- ◂ ▸ arrows render blank in the Sound help on Windows
- Downloads subtitle still mentions VPN
- Wine wording in versions.rs not reworded for Windows games
- sound output device switching not on Windows
- overlay and remote play not on Windows yet
- PS4 PKG installs off

**6. Installer** (`feat/windows-installer`)
- [x] `packaging/windows/swarmplay.iss` → `SwarmPlay-Setup-x86_64.exe` (+ `.sha256`), built in release.yml's `windows-x86_64`
      job by `iscc /DAppVersion=<Cargo.toml version>` from the folder the zip is made of (choco installs Inno Setup if the runner lacks it)
- [x] Start menu shortcut, optional desktop one (unchecked task), "Launch SwarmPlay" at the end; `CloseApplications=yes`
      (Restart Manager closes a running SwarmPlay on upgrade/uninstall); icon `assets/swarmplay.ico`
- [x] uninstall: deletes self-update's leftovers (`swarmplay.old*.exe`, `swarmplay.previous.exe`, `.swarmplay-update`) and the HKCU
      Run value `SwarmPlay` when it starts this install's exe; keeps `%APPDATA%\swarmplay`, `%LOCALAPPDATA%\swarmplay` and games
- [x] tested here: silent install to a D: folder, shortcut, HKCU uninstall entry, `--version`, silent uninstall
- [ ] first release with it: v1.53.3

**Later:** overlay (topmost window + capture via gdigrab/WGC), remote play (Sunshine/Tailscale on Windows), signing.

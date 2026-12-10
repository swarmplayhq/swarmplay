# Module map

One line per file: what it does, and its Windows status. Use this before grepping.
**Win**: `P` portable · `W` needs a Windows implementation (what to use) · `L` Linux-only, gate out / hide on Windows · `✓` done.
Update the Win column when a port step lands (docs/WINDOWS.md has the plan).

## Core, paths, config
| File | What | Win |
|---|---|---|
| main.rs | entry, CLI flags (`--overlay`, `--overlay-host`, `--probe-gpu`, `--supports`), module list | ✓ release = windowed subsystem; prints to the parent terminal or `swarmplay.log` (`find_somewhere_to_print`); `raise_open_files` no-op |
| sys.rs | `crate::sys::{fs, ffi, process, libc}`: on Unix exactly `std::os::unix` + the `libc` crate; on Windows stand-ins (symlink → Unsupported, uid/dev/ino 0, `statvfs` via GetDiskFreeSpaceExW, `kill` via TerminateProcess, `localtime_r` with `tm_gmtoff`) | ✓ use it, not `std::os::unix`/bare `libc`, in shared code |
| stubs/ | Windows builds of Linux-only modules, picked in main.rs with `#[cfg_attr(not(unix), path = "stubs/…")]`: sandbox (confine refuses) | ✓ |
| app.rs (5k) | App state, navigation, events, UI thread | ✓ Ctrl+C/console close via SetConsoleCtrlHandler, `open_url` via `util::shell_open`; W: WM_ENDSESSION; gamescope fallbacks L |
| util.rs | paths, logging, HTTP, text, `shell_open` (Windows) | ✓ Windows paths: `%APPDATA%/swarmplay`, `%LOCALAPPDATA%/swarmplay/{data,cache}`, home = USERPROFILE; legacy move skipped |
| config.rs | settings JSON | P (gate chmod 0600; hide `game_gamescope`, wine pads) |
| i18n.rs, words.rs | languages, player wording | P |
| ipc.rs | `swarmplay --overlay/--home` → running instance, unix socket | ✓ per-user named pipe `\\.\pipe\swarmplay-<user>` (also the single-instance check) |
| update.rs | self-update from GitHub releases; asset `swarmplay-linux-x86_64.tar.gz` / `swarmplay-windows-x86_64.zip` | ✓ Windows: zip's exe only, running exe renamed aside (`swarmplay.old*.exe`, removed next start), rollback, restart = spawn + exit with `SWARMPLAY_REPLACES` |
| frame_stats.rs | draw smoothness log | P |
| build.rs | Slint compile, .mo, pkgguard.so | ✓ pkgguard only on Linux (an empty file elsewhere) |

## UI glue (Slint models, screens)
| File | What | Win |
|---|---|---|
| present.rs | app state → Slint models | P ("On Linux" labels to reword) |
| settings.rs | Settings sheet | P; hide rows: gamescope, wine pads, SYSTEM, perf HUD |
| onboard.rs | first-run setup | P |
| boot.rs, intro.rs, welcome.rs | start screen, power-on animation, Home first tile | P |
| store.rs, game_library.rs, game_groups.rs, versions.rs | Store, Library, grouping, per-platform versions | P |
| library.rs, library_layout.rs | installed-game scan, Library geometry | P |
| search.rs, search_keys.rs, keypad.rs | search + on-screen keyboard | P |
| profiles.rs, profile_card.rs, profile_page.rs, avatar.rs, theme.rs | profiles, themes | P |
| toast.rs | notifications | P |
| control_center.rs | bottom panel | P (its cards use sound.rs / os) |
| download_ui.rs, setup_ui.rs, install_ui.rs, repack_ui.rs, pc_ui.rs, kyty_ui.rs, shad_ui.rs, remote_ui.rs | UI for those modules | P (follow their module) |
| images.rs, psn.rs, trophies.rs, results.rs, compat.rs | artwork, metadata, trophies, Kyty reports | P; compat's sysinfo (/proc, lspci) → `sysinfo` crate, filter `os-windows` |
| trailer.rs | libmpv trailers (dlopen) | W: load `libmpv-2.dll` |

## Catalog, downloads, installs
| File | What | Win |
|---|---|---|
| catalog.rs | RuTracker catalogs | P (PC "linux" source means native Windows games here) |
| downloads.rs (3k) | librqbit torrents | free space ✓ (`GetDiskFreeSpaceExW` via sys), `drive()` ✓ volume serial + root, names/links ✓; allocated size = length |
| vpn.rs | bind torrents to a VPN interface | W: `GetAdaptersAddresses`, bind by IP (no SO_BINDTODEVICE); drop nmcli import |
| installer.rs (2.9k) + installer/{unix,windows,walk}.rs | **security boundary**: offline extraction through pinned dir handles that never follow links; libarchive (Linux) | ✓: windows.rs = `NtCreateFile` relative to the parent handle + `FILE_OPEN_REPARSE_POINT`/`OBJ_DONT_REPARSE`, reparse points refused, `FILE_CREATE`, rename without replace, owner SID check, Windows name rules + case collisions; walk.rs = zip/7z/tar(.gz) in pure Rust on the pinned handles; archive symlinks and PKG refused on Windows |
| package.rs | can a release be installed (by file names) | P |
| rar.rs | unrar_sys | ✓ (`wchar_t` UTF-16 on Windows; volumes named through the pinned folder's final path) |
| exfat.rs, pfs.rs, sfo.rs | exFAT / PFS images, param.sfo | P |
| repack.rs | Inno Setup repacks via Wine | ✓ native `setup.exe /VERYSILENT …` in a Job Object (Wine helpers unix-only) |
| pcgame.rs | how a PC game starts, manifest | ✓ only `.exe` chosen on Windows, `which` with PATHEXT |
| games.rs | installed games, move/copy | ✓ MoveFileExW (no replace), volume serial as drive; a game holding links can't be copied |
| storage.rs | Settings → Storage, free space, drives | ✓ drive letters, volume serial as id/UUID, names (label + letter) |
| folder_pick.rs | drive/folder picker (lsblk, udisksctl) | ✓ home + drive letters, no mount step; its "not mounted" texts still Linux wording |
| pkgx.rs, pkgguard.c, sandbox.rs | PS4 PKG extract under Landlock + LD_PRELOAD guard | L (v1: PKG installs off on Windows; sandbox stub refuses) |

## Games, sessions, emulators
| File | What | Win |
|---|---|---|
| sessions.rs | launch/stop/switch games; xdotool, /proc, killpg, umu/wine | ✓ direct exe, Job Object as the process group, WM_CLOSE, SetForegroundWindow; outside emulators not detected |
| platform.rs | PS5/PS4/PC per game | P |
| shad.rs | shadPS4 download (`shadps4-linux*.zip` AppImage); zip reader | ✓ `shadps4-win64-*.zip` unpacked whole (`unzip_all`), `current` junction |
| kyty.rs | KytyPS5 download (Linux tar.gz) | ✓ `*-Windows-x64.zip`, `kyty_emulator.exe`, junctions for `current` and data folders |
| winsys.rs | Windows only: processes (Toolhelp), Job Objects, windows, drives/volumes, junctions | ✓ |
| pc.rs | CPU/RAM/GPU check (/proc, libvulkan) | W: `sysinfo`; Vulkan probe ✓ `vulkan-1.dll` |
| pc_pads.rs | Feral ports' prefs (L); Goldberg controller rename (P) | L/P |
| wine_pads.rs | winebus in system.reg | L |
| gamescope.rs | games inside Gamescope, capture | L |
| perf_hud.rs | MangoHud | L |

## Overlay, input, media, sound, desktop
| File | What | Win |
|---|---|---|
| overlay.rs | desktop detection, raise overlay (GNOME/KWin/xdotool), ffmpeg x11grab | W (new): `Desktop::Windows`, topmost window + SetForegroundWindow; capture gdigrab/WGC. No exclusive-fullscreen |
| overlay_host.rs | overlay inside Gamescope's X display | L |
| overlay_ui.rs | in-game panel | W: notify-send→toast; SIGSTOP pause → drop/NtSuspendProcess |
| gamepad.rs | raw evdev + EVIOCGRAB (Linux); gilrs + XInputGetStateEx Guide (Windows, `gamepad::win`) | ✓ no exclusive grab on Windows |
| audio.rs | synthesized UI sounds; ALSA dlopen (Linux), WASAPI via cpal (`audio::wasapi`, Windows) | ✓ |
| sound.rs | volume/mute via pactl | W: `IAudioEndpointVolume` |
| music.rs | Home music synthesis | P |
| media.rs | screenshots/recordings gallery | W: known folders (now `~/Pictures` under USERPROFILE), bundle ffmpeg; opening files ✓ |
| battery.rs | /sys power_supply | W: `GetSystemPowerStatus`, pad battery via gilrs/XInput |
| tray.rs | ksni tray over D-Bus | W: `tray-icon` + `muda` (ksni is a unix-only dependency ✓; Windows `Handle` stub) |
| background.rs | autostart (.desktop), hide on close | W: HKCU `Run` key, toasts |
| display.rs | monitors via xrandr | W: winit `available_monitors()` |
| remote.rs | Sunshine (flatpak/AppImage, systemctl) | W: Sunshine Windows install/service, `GetComputerNameW` |
| remote_wake.rs | Wake-on-LAN via nmcli | L for v1 (hide) |
| tailnet.rs | Tailscale tgz + systemd | W: detect `tailscale.exe` (installed service) |
| os/ (mod, install, system, system_ui, wifi_join) | SwarmPlayOS only | L (keep wifi_join's text `field` component) |
| os/power.rs | Power menu (also on desktops) | W: SetSuspendState, `shutdown /s|/r /t 0`; move out of `os` |

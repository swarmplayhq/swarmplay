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
| build.rs | Slint compile, .mo, pkgguard.so, frame generation layer | ✓ pkgguard only on Linux, the layer only on Linux x86_64 (an empty file elsewhere) |

## UI glue (Slint models, screens)
| File | What | Win |
|---|---|---|
| present.rs | app state → Slint models | P ("On Linux" labels to reword) |
| settings.rs | Settings: its sections, their pages (`SECTIONS`, `PAGES`, `place`) and rows | ✓ `linux_only()` rows (Gamescope, frame generation, MangoHud, Wine pads, PC pad, overlay, remote play, VPN) and the sections they empty are dropped on Windows |
| onboard.rs | first-run setup | P |
| boot.rs, intro.rs, welcome.rs | start screen, the arrival after the setup (docs/ONBOARDING.md), power-on animation, Home first tile | P |
| store.rs, game_library.rs, game_groups.rs, versions.rs | Store, Library, grouping, per-platform versions | P |
| away.rs | games on a drive that's out: written down (config `drive-games.json`, pictures in data `drive-art`) while it's in, shown dimmed with "Connect …" while it isn't; which drives left or came back, asked by downloads.rs too | P |
| wishlist.rs | games to download later: the heart (Game Hub, Options menu), the Store's third tab, one list per profile | P |
| library.rs, library_layout.rs | installed-game scan, Library geometry | P |
| search.rs, search_keys.rs, keypad.rs | search + on-screen keyboard | P |
| hub_page.rs | the Game Hub's Activity cards (trophies, play time, captures, files), the trailer's card, the technical details in groups, L2/R2 there (present.rs `push_hub` builds the rest) | P |
| profiles.rs, profile_card.rs, profile_page.rs, avatar.rs, theme.rs | profiles (the page's sections, a game's trophy list and its sorting; `grid_move`: moving through a grid of any width), themes | P |
| toast.rs | notifications | ✓ desktop notices while hidden: the tray icon's notification (a Windows toast), click = Open |
| control_center.rs | the row of icons over any screen, and cards for what's going on | P (its sound, network and controller use sound.rs / os) |
| flow.rs | leaving a layer (its fade, what's pressed meanwhile), a game starting and the way back to its tile, asking before closing one | P |
| download_ui.rs, setup_ui.rs, install_ui.rs, repack_ui.rs, pc_ui.rs, kyty_ui.rs, shad_ui.rs, remote_ui.rs | UI for those modules | P (follow their module) |
| images.rs, psn.rs, trophies.rs, results.rs, compat.rs | artwork, metadata, trophies, Kyty reports | P; compat ✓ `Os::HERE`: on Windows the lists' Windows results count (fields `on_linux`/`linux` mean "this system"), reports say Windows, system info from the registry |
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
| repack.rs | Inno Setup repacks via Wine; the installed game checked against its own MD5 list | ✓ native `setup.exe /VERYSILENT …` in a Job Object; setup.exe that asks for administrator rights (740) is restarted with `ShellExecuteExW` "runas" (the person accepts UAC; waited on, can't be ended from here) (Wine helpers unix-only) |
| pcgame.rs | how a PC game starts, manifest | ✓ only `.exe` chosen on Windows, `which` with PATHEXT |
| game_settings.rs | one game's own settings (`Config::for_game`, its page), hidden games | ✓ (on Windows no line applies yet, so the page isn't offered; hiding works) |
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
| winsys.rs | Windows only: processes (Toolhelp), Job Objects, windows, drives/volumes, junctions, `no_console` | ✓ |
| windesk.rs | Windows only: wide strings, registry get/set/delete (autostart, this PC, compat) | ✓ |
| pc.rs | CPU/RAM/GPU check (/proc, libvulkan) | ✓ CPU name/vendor from the registry, cores (GetLogicalProcessorInformation), x86-64-v3 (cpuid), RAM (GlobalMemoryStatusEx); Vulkan probe `vulkan-1.dll` |
| pc_pads.rs | Feral ports' prefs (L); Goldberg controller rename (P) | L/P |
| wine_pads.rs | winebus in system.reg | L |
| gamescope.rs | games inside Gamescope: its arguments (`Look`), frame limit (`Pace`), what the installed one takes (`Caps`), capture | L |
| picture.rs | Settings → Game picture: frame limit, upscaling, VRR, HDR | L (no rows elsewhere) |
| edid.rs | what a display says it can do (HDR, VRR), from /sys/class/drm | L |
| perf_hud.rs | MangoHud | L |
| framegen.rs, framegen/ | frame generation: installing the Vulkan layer and its config (how many, quality, pace); the layer itself (own crate, see FRAMEGEN.md) | L |

## Overlay, input, media, sound, desktop
| File | What | Win |
|---|---|---|
| overlay.rs | desktop detection, raise overlay (GNOME/KWin/xdotool), ffmpeg x11grab | W (new): `Desktop::Windows`, topmost window + SetForegroundWindow; capture gdigrab/WGC. No exclusive-fullscreen |
| overlay_host.rs | overlay inside Gamescope's X display (drawn by the CPU), and what the panel is sent (`OvState`) for both windows | L |
| overlay_ui.rs | in-game panel (the Control Center's icons, cards and sheets over the game) and the Create menu; `ov_save_recent` | W (later: no Windows overlay in v1; its Settings rows are hidden, the GNOME-helper notice is Linux-only) |
| gamepad.rs | taps, holds, double taps and held directions gathering speed (shared); raw evdev + EVIOCGRAB (Linux), or stand-ins from a folder (`SWARMPLAY_PADS`); gilrs + XInputGetStateEx Guide (Windows, `gamepad::win`) | ✓ no exclusive grab on Windows |
| pad_ui.rs, mic_ui.rs | Settings → Controllers (batteries, vibration, the PS button's hold) and the screen that tries a controller's buttons (ui/screens/pad-test.slint), what every controller press goes through first (`on_pad_press`); Settings → Sound → Microphone and the test sound | ✓ (no vibration, no microphone page) |
| haptics.rs | vibration in menus, felt from the sounds a controller's press sets off; evdev force feedback on a thread of its own | L (`available` says no) |
| pad_kind.rs | whose buttons are shown: the family of the controller in hand (or Settings' choice), sentences naming a button (`pick`, `keys`), what each Linux driver does its own way (`Who`: X/Y codes, trigger axes, Share) | ✓ gilrs' vendor id and name |
| audio.rs | synthesized UI sounds, each at its role's loudness; the mixer (one press one sound, runs of moves softer, music fades); ALSA dlopen (Linux), WASAPI via cpal (`audio::wasapi`, Windows), or a file (`SWARMPLAY_SOUND_FILE`) | ✓ |
| sound.rs | which music plays when (`music_update`), sounds over a game; volume/mute via pactl | ✓ IAudioEndpointVolume (COM by hand, `sound::endpoint`) for volume, mute, mic mute; no output switching (Windows has no public API) |
| music.rs | Home's and the setup's music, and a piece composed for each installed game (name → notes, genres → mood) | P |
| media.rs | screenshots/recordings gallery: by date (`lay_out`, `step`), Options, deleting several, the viewer's layers | show in folder: D-Bus FileManager1 / the folder in Explorer; Pictures/Videos ✓ known folders (SHGetKnownFolderPath); capture: later (overlay); opening files ✓ |
| battery.rs | /sys power_supply | ✓ laptop: GetSystemPowerStatus; pads: gilrs `power_info` (gamepad.rs `batteries`, `battery_of`) |
| tray.rs | ksni tray over D-Bus | ✓ Shell_NotifyIcon (no crate): click = Open, menu Open/downloads/Quit, back after Explorer restarts; `tray::notify` for toasts |
| background.rs | autostart (.desktop), hide on close, the window to the front or out of the way of a game (made anew or minimized on Wayland, where nothing else can) | ✓ HKCU `…\CurrentVersion\Run` value `SwarmPlay` = `"<exe>" --background`; hide on close as on Linux, tray brings it back |
| display.rs | monitors via xrandr | ✓ EnumDisplayMonitors (per-monitor DPI), names as winit's (`\\.\DISPLAY1`), shown without the prefix |
| remote.rs | Sunshine (flatpak/AppImage, systemctl) | W: Sunshine Windows install/service, `GetComputerNameW` |
| remote_wake.rs | Wake-on-LAN via nmcli | L for v1 (hide) |
| tailnet.rs | Tailscale tgz + systemd | W: detect `tailscale.exe` (installed service) |
| os/net.rs, net_ui.rs, wifi_join.rs | Settings → Network → Internet, on any Linux with NetworkManager (`nmcli`): status, Wi-Fi, passwords, hidden networks, details, test; Downloads asks it for a faster network of the same home when they're slow on 2.4 GHz (`faster_band`) | L (keep wifi_join's text `field` component) |
| os/bluetooth.rs, bt_ui.rs | Settings → Controllers → Bluetooth, on any Linux with BlueZ (`bluetoothctl`): switch, paired devices, search, pair | L |
| os/system_ui.rs | what those two pages share: reading the system while they're open, one task at a time, the menu of a row, the questions before a loss | L |
| os/ (mod, install, system) | SwarmPlayOS only, but for running a tool with a time limit (system.rs) | L |
| os/power_ui.rs | Settings → System → Power saving on any PC: screen on while playing, awake while downloading, the sleep timer (also in the Power menu), the performance profile (`powerprofilesctl`), the charge limit (UPower) and the brightness (/sys + logind), both through `busctl` | ✓ the first three; the rows of the tools are L (never read) |
| os/inhibit.rs | holds the screen and the PC awake while something wants it (`want`): ScreenSaver / session manager / PowerManagement over D-Bus and logind inhibitors, gone with the process | ✓ SetThreadExecutionState |
| about.rs | Settings → System: the clock's format, About's lines, Reset settings (a copy of the file first; `as_it_came` says what stays) | ✓ system name and build from the registry |
| os/power.rs | Power menu (also on desktops) | ✓ rest = SetSuspendState (os/system.rs `power`), off/restart = `shutdown /s|/r /t 0` without a console window; `on_os()` is always false on Windows |

## Packaging (outside src/)
| File | What | Win |
|---|---|---|
| packaging/windows/swarmplay.iss | Inno Setup 6 script for `SwarmPlay-Setup-x86_64.exe` (per user, no UAC, folder page, en + pt_BR; uninstall removes self-update leftovers and this install's autostart value, never settings or games); built by release.yml from the zip's folder | ✓ Windows only |

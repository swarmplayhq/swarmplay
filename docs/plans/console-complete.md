# A complete console: what a PS5 and SteamOS have, next to SwarmPlay

Goal: everything a console's settings, menus and way of moving have that makes sense on a PC, in the
launcher already, so it's all there when it is the whole interface (SwarmPlayOS). It matches layout,
behaviour and motion; drawings, icons, fonts and sounds stay SwarmPlay's own. A row that does nothing
is worse than none: a row whose tool or hardware is missing isn't shown.

Follows [console-ui.md](console-ui.md) (the look) and [console-sound.md](console-sound.md).

## How it was mapped

Settings: PlayStation support pages and a walkthrough of the PS5's menus; a walkthrough of the Steam
Deck's gaming mode; SwarmPlay's own code. Experience: support pages for the buttons, the control
center and captures, and screenshots of every SwarmPlay screen. Sony's full user guide couldn't be
read, and no source gives animation times or curves: those are judged by eye.

## In 1.58.0

| # | Package | What | Files |
|---|---|---|---|
| 0 | Groundwork | the new rows' ids, pages and settings; `GlideRing`; Home's change of game; the Store's grid | `settings.rs`, `config.rs`, `widgets.slint`, `home.slint`, `library.slint` |
| A | Network and Bluetooth | on any Linux with NetworkManager and BlueZ, not only SwarmPlayOS: Wi-Fi on/off, join, hidden network, forget; connection details and test; Bluetooth on/off, pair, connect, disconnect, forget | `os/system.rs`, `os/system_ui.rs`, `os/wifi_join.rs`, `onboard.rs` |
| B | Power, clock, About, contrast | screen on while playing, awake while downloading, sleep timer, performance profile, charge limit, brightness; 12/24 h; About; settings as they came; high contrast, bold text | `os/power_ui.rs`, `about.rs`, `theme.rs`, `theme.slint` |
| C | Controllers and microphone | each battery, trying the buttons, vibration (moving through menus too), PS button hold, held directions speeding up; microphone choice, level, mute; test sound | `gamepad.rs`, `pad_ui.rs`, `audio.rs`, `mic_ui.rs`, `sound.rs` |
| D | Game picture, a game's own settings | VRR, frame limit, scaling filter, sharpness, HDR through Gamescope; the same per game; hide a game | `picture.rs`, `gamescope.rs`, `game_settings.rs` |
| E | Leaving and returning | every layer leaves as it came; back from a game to its tile; closing a game asks first everywhere; keys pressed while a page closes aren't lost; microphone and output in the Control Center | `app.rs`, `control_center.rs`, `launch.slint`, `menus.slint` |
| F | In a game, captures | the panel's order, highlight and stagger as the Control Center's; recent captures in Create; double tap of Create; the gallery's options, delete card, crossfade | `overlay.slint`, `overlay_ui.rs`, `media.slint`, `media.rs` |
| G | Store, downloads, top bar | Discover, search and Downloads laid out again where they differ from a console's; the highlight travels in the top bar, installed games and filters; empty and loading states; L2/R2 through long lists | `library.slint`, `downloads.slint`, `topbar.slint`, `games.slint`, `store.rs`, `game_library.rs` |
| H | Game Hub, profile, trophies | laid out again as a console's: the Hub's cards with trophies among them, the profile in sections (L1/R1), the trophy list; one highlight | `hub.slint`, `profile.slint`, `profile_page.rs`, `present.rs` (Hub) |
| I | Xbox controllers | the controller in hand decides the buttons shown: A B X Y, LB RB, Menu, View and the Xbox button with an Xbox one, PlayStation's with a DualSense, switching live; the words that name buttons follow; pick by hand in Settings | `pad_kind.rs`, `KeyCap`/`HintBar` in `widgets.slint`, `launch.slint` (the buttons' picture), `boot.slint` |

A screen whose layout is the problem is laid out again, not patched: each package owns its screens
and may change them whole, keeping every feature they have.

## Later, and why not now

- **Resolution, refresh rate and HDR of the desktop**: three desktops, three tools, and a wrong mode
  leaves a black screen; needs the "keep these settings? 15 s" card and trying on real monitors.
- **Saved data: back up and restore**: restoring writes over a player's progress. It needs each
  emulator's real folders confirmed with real saves first.
- **Time zone, PC name, rest after a while, manual IP**: SwarmPlayOS only, with a rule in its image.
- **Profile passcode, switching between recent games in the panel, choosing several captures.**
- **Colour filters, a screen reader, mono audio, night mode.**

## Left out

What needs Sony's services (accounts, family, broadcasts, cloud saves, voice command) or has nothing
behind it on a PC (3D audio, ALLM, trigger strength, HDMI link on most graphics cards, USB power at rest).

## Checks before the release

1. Every package: tests for its parsing and decisions, screenshots of its pages in English and Portuguese.
2. Together: all tests, every screen at 1280x720, 1920x1080 and in pt_BR, frame times next to 1.57.0's.
3. Read-only against a real PC: networks listed, battery, profile, brightness. Nothing on the developer's
   PC is changed by a test: no Wi-Fi turned off, no suspend, no brightness left changed.

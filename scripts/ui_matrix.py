#!/usr/bin/env python3
"""Screenshot every screen of the launcher at several screen sizes, for visual review.

Runs the real launcher fullscreen under a real window manager (xfwm4) on hidden X displays,
with a throwaway home folder seeded from your cache (no network wait, nothing personal).

    scripts/ui_matrix.py                      # all sizes
    scripts/ui_matrix.py 1280x720 3440x1440   # just these
    scripts/ui_matrix.py --lang pt_BR 1920x1080   # in another language (src/i18n.rs)
    scripts/ui_matrix.py --onboard 1920x1080      # the first-run setup, every page
    UI_MATRIX_VIDEO=1 scripts/ui_matrix.py 1920x1080   # also a video of the run (run.mp4) and the
                                                       # launcher's frame times in launcher.log
    UI_MATRIX_STEPS=00-boot,01-home scripts/ui_matrix.py 1920x1080   # just these steps

Writes dist/ui-matrix/<size>/<screen>.png and a contact sheet per size; another language's go to
dist/ui-matrix/<lang>/.
Needs: Xvfb, xfwm4, xdotool, ImageMagick.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from ui_fixture import NO_UPDATES, STAND_IN_ID, install_game, seed_cache, seed_downloads

ROOT = Path(__file__).resolve().parent.parent
SIZES = ["1280x720", "1366x768", "1920x1080", "1920x1200", "2560x1440", "3440x1440", "3840x2160", "1280x800"]

# (screen name, keys to press before the shot)
STEPS = [
    ("00a-intro", []),                                     # the start-up animation: the dot logo
    ("00-boot", ["sleep:3.5"]),                            # the start screen: "Press the button"
    ("00b-profiles", ["Return", "sleep:1.5"]),             # who's playing (held: SWARMPLAY_BOOT_HOLD_MS)
    ("01-home", ["Return", "sleep:4"]),                   # the one highlighted chosen: Home
    ("01b-welcome", ["Left", "Down", "sleep:0.8"]),         # the Welcome tile's widgets
    # The run pretends to be an old version: the update island comes first in the top bar, open
    # while chosen. Then Search, round, focused.
    ("01c0-update-island", ["Up", "Up", "Right", "Right", "sleep:1"]),
    ("01c-top-buttons", ["Right", "sleep:0.8"]),
    ("01d-avatar", ["Right", "Right", "sleep:0.5"]),        # past Settings: you (the avatar)
    ("01e-profile-card", ["Return", "sleep:0.6"]),
    ("01f-profile-page", ["Return", "sleep:1.2"]),           # the card's Profile: your page, your games
    ("01f2-profile-games", ["Down", "sleep:0.8"]),             # a game you've played, focused
    ("01f3-profile-trophies", ["Down", "Down", "sleep:1"]),    # down past the captures: your trophies
    ("01f4-trophy-list", ["Return", "sleep:1.2", "Down", "sleep:0.5"]),  # a game's trophy list
    ("01g-profile-edit", ["Escape", "sleep:0.8", "Up", "Up", "Up", "sleep:0.6", "Return", "sleep:1", "Down", "Down", "sleep:0.5"]),   # Edit profile: its rows
    # The installed game: the last before the Game Library tile (never pressed), however many
    # downloads come before it on the row.
    ("02-home-new-game", ["Escape", "sleep:0.4", "Escape", "sleep:0.8", "Up", "Up", "Up", "Up", "Down", "End", "Left", "sleep:0.4"]),
    ("02b-home-peek", ["Down", "Down", "sleep:0.8"]),  # Home scrolled to the Hub's cards
    ("03-hub", ["Return", "sleep:1.5"]),   # the Compatibility card opens the Hub (never Play)
    ("03a-hub-activity", ["Down", "sleep:0.8"]),            # under the buttons: Activity (play time, captures, files)
    ("03b-hub-up-to-home", ["Up", "sleep:0.5", "Up", "sleep:1"]),   # Up from the Hub's top: back to the cards
    ("04-hub-scrolled", ["Down", "sleep:1.2", "Down", "Down", "sleep:0.8"]),
    ("04a-gallery", ["Return", "sleep:1.2", "Right", "sleep:1"]),                 # a screenshot, full screen
    ("04a2-back-in-hub", ["Escape", "sleep:0.6"]),
    ("04b-hub-details", ["Down", "Return", "sleep:0.8"]),
    # The Game Library (Home's last tile): its covers, Sort and filter from the right, the other tab.
    ("04c-game-library", ["Escape", "sleep:0.6", "Escape", "sleep:0.8", "Up", "Up", "Up", "Up", "Down", "End", "sleep:0.6", "Return", "sleep:1.5"]),
    ("04d-game-library-filters", ["slash", "sleep:1"]),
    ("04e-game-library-collection", ["Escape", "sleep:0.6", "e", "sleep:1.2"]),
    # The Store: the row's first tile, as on a console.
    # (Waits after each Escape: the Hub ignores keys while it goes, and a key then could press Play.)
    ("05-library", ["Escape", "sleep:0.6", "Escape", "sleep:0.8", "Up", "Up", "Up", "Up", "Down", "Home", "sleep:0.8", "Return", "sleep:1.5"]),
    ("05b-discover-carousel", ["Right", "sleep:1.5"]),   # ▸ on the featured game's button: the next one
    ("06-library-down", ["Down", "Down", "Down", "sleep:1"]),
    ("07-search", ["slash", "r", "e", "s", "i", "sleep:1"]),
    ("08-menu", ["Escape", "Escape", "sleep:0.5", "Escape", "sleep:0.8", "o", "sleep:0.6"]),
    ("08b-menu-beside", ["Escape", "Down", "Right", "Return", "sleep:0.6"]),           # from the ··· button: beside it
    ("09-settings", ["Escape", "Escape", "Escape", "sleep:0.5", "s", "sleep:0.8"]),   # the first page: sections
    ("09b-settings-games", ["Return", "sleep:0.6"]),                                 # a section's page
    ("09b2-notification", ["Down", "Down", "Down", "Return", "sleep:0.4", "Return", "sleep:0.9"]),  # Rescan twice: the second takes the first one's place
    # The first page is a grid of tiles, 5 a row: Games, Storage, Downloads, Screen and video, Sound /
    # Controllers, Overlay and captures, Remote play, Notifications, Theme / Accessibility, Users,
    # System, Advanced; Quit under.
    ("09c-settings-theme", ["Escape", "Down", "Right", "Right", "Right", "Right", "Return", "Right", "sleep:0.8"]),  # Wallpaper: Deep blue
    ("09d-settings-themed", ["Escape", "sleep:0.6"]),                                # back on the first page, themed
    ("09e-settings-sound", ["Up", "Return", "sleep:0.8"]),                          # Sound: volume, mute, output
    ("09f-settings-storage", ["Escape", "sleep:0.5", "Left", "Left", "Left", "Return", "sleep:0.8"]),  # Storage: the places and their room
    ("09f2-storage-drives", ["Down"] * 5 + ["Return", "sleep:0.9"]),                   # Add a place: the drives
    ("09f3-storage-folders", ["Return", "sleep:0.8", "Down", "sleep:0.4"]),            # Home folder: its folders
    ("09f4-storage-back", ["Escape", "sleep:0.4", "Escape", "sleep:0.8"]),              # Up, closed: Storage again
    ("09g-settings-notifications", ["Escape", "sleep:0.5", "Down", "Right", "Right", "Return", "sleep:0.8"]),
    ("09h-settings-controllers", ["Escape", "sleep:0.5", "Left", "Left", "Left", "Return", "sleep:0.8"]),  # Controllers: in PC and Windows games
    # Remote play (SWARMPLAY_REMOTE_DEMO): on, a device paired; another waiting opens its PIN card.
    ("09i-settings-remote", ["Escape", "sleep:0.5", "Right", "Right", "Return", "sleep:0.4"]),
    ("09j-remote-pin", ["sleep:3.5", "1", "2", "sleep:0.6"]),
    ("09j2-remote-paired", ["3", "4", "sleep:0.5"]),                       # the last digit pairs: a tick
    ("09k-settings-remote-after", ["sleep:1.6"]),                          # the card goes by itself
    ("09k2-remote-outside-home", ["Down"] * 5 + ["sleep:0.8"]),             # Outside home, Power
    ("09k3-remote-advanced", ["Down"] * 3 + ["Return", "sleep:0.4", "Down", "Down", "sleep:0.8"]),  # Advanced, unfolded
    ("09k4-remote-top", ["Up"] * 12 + ["sleep:0.8"]),
    ("10-settings-bottom", ["Escape", "sleep:0.6"] + ["Down"] * 4 + ["sleep:0.8"]), # Quit, under the tiles
    # The language switched live (System → Language, its first row), then back.
    ("10b-language-switched", ["Up", "Right", "Right", "Return", "sleep:0.6", "Right", "sleep:1"]),
    ("10c-language-back", ["Left", "sleep:0.8", "Escape", "sleep:0.6"]),
    # Accessibility: Text size up to Largest, Bigger focus highlight on; then both back.
    ("10d-settings-accessibility", ["Left", "Left", "Return", "sleep:0.8"]),
    ("10e-access-bigger", ["Down", "Return", "Return", "Down", "Return", "sleep:1"]),
    ("10f-access-back", ["Return", "Up", "Return", "sleep:0.6", "Escape", "sleep:0.6"]),
    # Every other section's page, a row selected (its help under it).
    ("10g-settings-users", ["Right", "Return", "sleep:0.8"]),
    ("10h-settings-system", ["Escape", "sleep:0.5", "Right", "Return", "Down", "sleep:0.8"]),
    ("10h2-settings-about", ["Down"] * 12 + ["sleep:0.9"]),                          # System's end: About
    ("10i-settings-advanced", ["Escape", "sleep:0.5", "Right", "Return", "sleep:0.8"]),
    ("10i2-text-card", ["Down", "Return", "sleep:0.9", "minus", "minus", "f", "sleep:0.4"]),  # Extra arguments: typed on the card
    ("10i3-text-card-closed", ["Escape", "sleep:0.6"]),                              # cancelled: the row as it was
    ("10j-settings-screen", ["Escape", "sleep:0.5", "Up", "Up", "Return", "Down", "sleep:0.8"]),
    ("10k-settings-overlay", ["Escape", "sleep:0.5", "Down", "Left", "Left", "Return", "sleep:0.8"]),
    ("10l-settings-downloads", ["Escape", "sleep:0.5", "Up", "Right", "Return", "Down", "sleep:0.8"]),
    ("10m-settings-closing", ["Escape", "sleep:0.6"]),
    ("11-toasts", ["Escape", "sleep:0.5", "Home", "Down", "Right", "Right", "Right", "Return", "sleep:0.4",
                   "Up", "Right", "Right", "Down", "Return", "sleep:0.8"]),
    # The Control Center (F1 tapped): the strip of cards, the round buttons; then its Sound card
    # chosen, and the round buttons' white disc glided to Settings.
    ("11b-control-center", ["Escape", "Escape", "sleep:0.6", "F1", "sleep:1.4"]),
    ("11c-cc-sound", ["Right", "Right", "sleep:0.8"]),
    ("11d-cc-buttons", ["Down", "Right", "Right", "Right", "sleep:0.8"]),
    # A device starts streaming SwarmPlay (what Sunshine runs): a notification, then its card in
    # the Control Center, which ends it.
    ("11e-remote-stream", ["Escape", "sleep:0.6", "run:SUNSHINE_CLIENT_NAME=iPhone {bin} --remote", "sleep:1.2"]),
    ("11f-cc-remote", ["F1", "sleep:1.4"]),
    ("11g-cc-remote-menu", ["Return", "sleep:0.8"]),
    ("11h-remote-ended", ["Return", "sleep:1.2"]),
    ("12-power", ["Escape", "sleep:0.6", "F1", "sleep:0.9", "Down", "End", "Right", "Right", "Right", "Right", "Right", "Return", "sleep:0.6"]),  # Control Center → Power
    # Restart SwarmPlay, asked first: what stops meanwhile.
    ("12a-restart-card", ["Down", "Down", "Down", "Return", "sleep:0.7"]),      # Restart SwarmPlay (after rest mode and the PC's own)
    # Turn off the PC: the card, on Cancel (systemctl is a stand-in here anyway).
    ("12a2-turn-off-card", ["Escape", "sleep:0.5", "F1", "sleep:0.9", "Down", "End", "Right", "Right", "Right", "Right", "Right", "Return", "sleep:0.6",
                            "Down", "Return", "sleep:0.7"]),
    ("12b-notifications", ["Escape", "sleep:0.4", "Escape", "sleep:0.5", "F1", "sleep:0.9", "Return", "sleep:0.9"]),  # Control Center → the list
    ("12b2-notifications-down", ["Down", "Down", "sleep:0.8"]),   # the outline glided two rows down
    # F1 held: Home, from the list.
    ("12b3-f1-held-home", ["hold:F1:1.0", "sleep:1"]),
    # Home's Media tab, as a console's top left: the gallery first, then the latest captures
    # (Up from anywhere on Home reaches the tabs).
    ("12c-media-home", ["Escape", "sleep:0.6", "Escape", "sleep:0.6", "Up", "Up", "Up", "Up", "Right", "Return", "sleep:1.5"]),
    ("12d-media-capture", ["Right", "sleep:1.2"]),
    # Settings → System: Start with the computer, Keep running when closed (from Home, on their own).
    ("14a-system-background", ["Escape", "sleep:0.4", "Escape", "sleep:0.4", "Escape", "sleep:0.6", "s", "sleep:0.8", "Down", "Down", "Right", "Right",
                               "Return", "sleep:0.6"] + ["Down"] * 16 + ["Up"] * 2 + ["sleep:0.8"]),   # up from Set up again, the last row
    ("14b-keep-running", ["Down", "sleep:0.8"]),
    # Ctrl+W with Keep running on: the window goes, SwarmPlay stays; a second start brings it up (Home coming in).
    ("14c-hidden", ["Escape", "sleep:0.5", "Escape", "sleep:0.8", "ctrl+w", "sleep:1.5"]),
    ("14d-shown-again", ["run:timeout 20 {bin}", "sleep:1.2"]),
    # The in-game overlay, over a stand-in game: Play, then the overlay as a keyboard shortcut opens
    # it, then a screenshot (the panel goes, a notification shows over the game).
    ("13-to-play", ["run:touch $HOME/.play", "Escape", "sleep:0.4", "Escape", "sleep:0.4", "Up", "Up", "Left", "Return", "sleep:0.6",
                    "End", "Left", "sleep:0.6", "Down", "sleep:0.4"]),
    ("13-launch", ["Return", "sleep:0.9"]),   # Play: the game's art and logo while it starts
    ("13a-in-game", ["sleep:4"]),
    ("13b-overlay", ["run:{bin} --overlay", "sleep:1.2"]),
    # FPS, pressed twice: Detailed (keys to the panel's own window, then to the launcher's again).
    ("13b2-overlay-fps", ["win:SwarmPlay Overlay", "Down", "Right", "Right", "sleep:0.3", "Return", "Return", "sleep:0.6", "win:"]),
    ("13c-screenshot-notice", ["run:{bin} --screenshot", "sleep:1.6"]),
    # Create (the panel's Create card, as Share opens it): screenshot, recording, Media gallery.
    ("13d-create-menu", ["run:{bin} --overlay", "sleep:1.2", "win:SwarmPlay Overlay", "Right", "Right", "Right", "Return", "sleep:0.9"]),
    # Its Media gallery: SwarmPlay in front, the page open (the seeded captures and the one just taken).
    ("13e-media-gallery", ["Right", "Right", "Return", "sleep:1.6", "win:"]),
    ("13f-media-clip", ["Right", "sleep:0.6"]),                           # a recording: its length
    ("13g-media-viewer", ["Return", "sleep:1.2"]),                         # full screen, ▶ to play
    ("13h-media-delete", ["t", "sleep:0.5"]),                              # □ once: asked first
    ("13i-media-clips", ["Escape", "sleep:0.6", "e", "e", "sleep:0.8"]),  # R1 R1: Video clips only
]

# The first-run setup (--onboard: SWARMPLAY_ONBOARD=all, every page), through to Home.
# Enter answers a page with what's highlighted; "Next" (Page Down) goes on as it is, as R2 does.
ONBOARD_STEPS = [
    ("o00-press", ["sleep:5"]),                            # after the start-up animation
    ("o01-controller", ["Return", "sleep:1.4"]),           # SwarmPlayOS's: pairing
    ("o02-language", ["Next", "sleep:1.4"]),
    ("o03-internet", ["Return", "sleep:1.4"]),             # the language in use, chosen: on
    ("o04-text-size", ["Next", "sleep:1.4"]),
    ("o04b-text-largest", ["Down", "Down", "sleep:0.8"]),  # shown as it's highlighted, not kept
    ("o05-rest", ["Next", "sleep:1.4"]),
    ("o06-storage", ["Return", "sleep:1.4"]),
    ("o06b-place", ["Down", "Down", "Down", "Return", "sleep:1"]),  # Add a place: the drives
    ("o07-name", ["Escape", "sleep:1", "Next", "sleep:1.4"]),  # empty: nobody has said yet
    ("o07b-name-asked", ["Next", "sleep:0.8"]),            # no going on without one
    ("o07c-name-keys", ["J", "o", "a", "n", "a", "sleep:0.8"]),    # typed straight in: the keyboard comes up
    ("o07d-named", ["Return", "sleep:1"]),                 # Next is there now, highlighted
    ("o08-avatar", ["Return", "sleep:1.4"]),
    ("o08b-colour", ["Down", "Right", "Right", "sleep:0.8"]),
    ("o08c-avatars", ["Up", "Return", "sleep:1.5"]),       # Avatar: the grid
    ("o08d-avatar-game", ["Right", "Right", "Right", "sleep:0.4", "Return", "sleep:1.2"]),  # a game's art
    ("o09-arrival", ["Next", "sleep:2.6"]),                # Welcome, Joana
    ("o10-home", ["sleep:6"]),                             # by itself
]


def run(cmd, **kw):
    return subprocess.run(cmd, **kw)


def seed_trophies(home: Path):
    """Trophies as shadPS4 keeps them (src/trophies.rs): the first player's copy of each set's
    TROPCONF.XML, earned ones marked, and the set's icons. One set is the stand-in game's (by its
    title), one a game that isn't installed."""
    shad = home / ".local/share/shadPS4"
    sets = [("NPWR00001_00", "ASTRO BOT", "#2b5fd9-#0a1430",
             [("P", "Bot Master", "Earn every other trophy", False), ("G", "Rescue Ranger", "Rescue every bot", True),
              ("S", "Speed Star", "Finish a speedrun course", True), ("B", "First Steps", "Clear the first planet", True),
              ("B", "Hidden Depths", "Find the secret lake", False, True), ("B", "Dress Up", "Wear five costumes", False)]),
            ("NPWR00002_00", "Bloodborne", "#5a1f1f-#120606",
             [("P", "Bloodborne", "All trophies obtained", False), ("G", "Yharnam Sunrise", "Survive the hunt", False),
              ("B", "Hunter's Dream", "Reach the dream", True)])]
    now = int(time.time())
    for k, (npid, title, grad, trophies) in enumerate(sets):
        xml = [f'<?xml version="1.0" encoding="UTF-8"?>\n<trophyconf version="1.1" policy="large">',
               f"<npcommid>{npid}</npcommid>", f"<title-name>{title}</title-name>"]
        for i, t in enumerate(trophies):
            grade, name, detail, earned = t[:4]
            hidden = "yes" if len(t) > 4 else "no"
            got = f' unlockstate="true" timestamp="{now - 3600 * (i + 1) - 86400 * 3 * k}"' if earned else ""
            xml.append(f'<trophy id="{i:03}" hidden="{hidden}" ttype="{grade}" pid="-1"{got}><name>{name}</name><detail>{detail}</detail></trophy>')
        xml.append("</trophyconf>")
        saves = shad / "home/1000/trophy"
        saves.mkdir(parents=True, exist_ok=True)
        (saves / f"{npid}.xml").write_text("\n".join(xml))
        icons = shad / "trophy" / npid / "Icons"
        icons.mkdir(parents=True, exist_ok=True)
        run(["convert", "-size", "320x320", f"gradient:{grad}", "-gravity", "center", "-pointsize", "40",
             "-fill", "#ffffff60", "-annotate", "0", title.upper(), str(icons / "ICON0.PNG")])
        for i, t in enumerate(trophies):
            run(["convert", "-size", "128x128", f"gradient:{grad}", "-gravity", "center", "-pointsize", "48",
                 "-fill", "#ffffffa0", "-annotate", "0", t[0], str(icons / f"TROP{i:03}.PNG")])


def seed_media(work: Path, home: Path):
    """Captures for the Media gallery: three screenshots of two games, and a recording (a stand-in
    file, its still and length made beforehand as SwarmPlay would: the box has no ffmpeg)."""
    import hashlib
    pics, vids = work / "pictures/SwarmPlay", work / "videos/SwarmPlay"
    shots = [("Astro Bot", "#1d3b8f-#05070f"), ("Astro Bot", "#7a2f6b-#0b0610"), ("Gran Turismo 7", "#2f6b3a-#060b07")]
    for i, (game, grad) in enumerate(shots):
        (pics / game).mkdir(parents=True, exist_ok=True)
        f = pics / game / f"2026-11-2{i} 21.0{i}.00.png"
        run(["convert", "-size", "1280x720", f"gradient:{grad}", "-gravity", "center", "-pointsize", "80",
             "-fill", "#ffffff40", "-annotate", "0", game.upper(), str(f)])
        os.utime(f, (time.time() - 3600 * (i + 2),) * 2)
    (vids / "Astro Bot").mkdir(parents=True)
    clip = vids / "Astro Bot" / "2026-11-28 20.15.00.webm"
    clip.write_bytes(b"\x1aE\xdf\xa3")
    os.utime(clip, (time.time() - 3600,) * 2)
    stamp = int(clip.stat().st_mtime)
    still = home / ".cache/swarmplay/media-stills" / (hashlib.sha1(f"{clip}#{stamp}".encode()).hexdigest() + ".png")
    still.parent.mkdir(parents=True, exist_ok=True)
    run(["convert", "-size", "1280x720", "gradient:#b4521d-#100804", "-gravity", "center", "-pointsize", "80",
         "-fill", "#ffffff40", "-annotate", "0", "RECORDING", str(still)])
    still.with_suffix(".txt").write_text("83.4")


def shoot(size: str, n: int, out: Path, binary: Path, game: Path | None, lang: str = "", onboard: bool = False):
    w, h = size.split("x")
    # Two runs at once (two worktrees): one of them elsewhere, UI_MATRIX_DISPLAY=150.
    disp = f":{int(os.environ.get('UI_MATRIX_DISPLAY', 90)) + n}"
    work = Path(tempfile.mkdtemp(prefix="ps5-ui-"))
    home = work / "home"
    (home / ".config/swarmplay").mkdir(parents=True)
    seed_cache(home)
    install_game(home / "Games", game)
    # Silent, unless what it plays goes to a file (SWARMPLAY_SOUND_FILE, docs/DEVELOPMENT.md → Sound).
    recording = bool(os.environ.get("SWARMPLAY_SOUND_FILE"))
    # A stand-in emulator: screenshots must never start a real game. It exits at once, unless the
    # run asks for a game in front (the in-game overlay's shots): then a full-screen picture.
    picture = work / "game.png"
    run(["convert", "-size", f"{w}x{h}", "gradient:#6c4b2a-#0c0907", "-gravity", "center", "-pointsize", "140",
         "-fill", "#ffffff30", "-annotate", "0", "STAND-IN GAME", str(picture)])
    fake = work / "kyty_emulator"
    fake.write_text(f"#!/bin/sh\n[ -e \"$HOME/.play\" ] && exec display -backdrop -background '#0c0907' -title 'Stand-in game' {picture}\nexit 0\n")
    fake.chmod(0o755)
    # MangoHud "installed" (its Vulkan layer where the loader looks): the performance overlay's levels
    # show. The stand-in game draws with X11, so nothing loads it.
    layers = home / ".local/share/vulkan/implicit_layer.d"
    layers.mkdir(parents=True)
    (layers / "MangoHud.x86_64.json").write_text("{}")
    (home / ".config/swarmplay/config.json").write_text(json.dumps(
        {"game_dirs": ["~/Games"], "sounds": recording, "home_music": recording, "music_apart": True, **NO_UPDATES, "emulator": str(fake), "seed_after_download": False,
         "language": lang or "en"}))
    seed_downloads(home)
    seed_media(work, home)
    seed_trophies(home)
    # The stand-in game played a few times by the one playing (their page's games and hours).
    if not game:
        (home / ".config/swarmplay/playtime-profiles.json").write_text(json.dumps(
            {"p0": {STAND_IN_ID: {"total": 5 * 3600 + 1200, "count": 7, "last": time.time() - 86400}}}))
    # No browsers or players may pop up; pretend to be an old version so the update notification shows.
    stubs = work / "stubs"
    stubs.mkdir()
    # systemctl too: the Power menu's rest mode, turn off and restart must never reach the real PC.
    for tool in ("xdg-open", "mpv", "vlc", "ffplay", "firefox", "systemctl", "notify-send"):
        (stubs / tool).write_text("#!/bin/sh\nexit 0\n")
        (stubs / tool).chmod(0o755)
    # A stand-in sound server for Settings → Sound (the box has none): 62%, not muted, two outputs.
    (stubs / "pactl").write_text("""#!/bin/sh
case "$*" in
  "get-sink-volume @DEFAULT_SINK@") echo "Volume: front-left: 40632 /  62% / -12.4 dB,   front-right: 40632 /  62% / -12.4 dB" ;;
  "get-sink-mute @DEFAULT_SINK@") echo "Mute: no" ;;
  "get-default-sink") echo "alsa_output.speakers" ;;
  "-f json list sinks") echo '[{"name":"alsa_output.speakers","description":"Built-in Audio Analog Stereo","active_port":"analog-output-speaker"},{"name":"alsa_output.hdmi","description":"HDMI","active_port":"hdmi-output-0"}]' ;;
esac
exit 0
""")
    (stubs / "pactl").chmod(0o755)
    # Its own runtime folder (the command socket: never the real SwarmPlay's), pictures folder and
    # desktop (an X11 one: no GNOME helper, no session bus).
    (work / "run").mkdir(mode=0o700)
    env = {**os.environ, "DISPLAY": disp, "HOME": str(home), "PATH": f"{stubs}:{os.environ['PATH']}",
           "SWARMPLAY_PRETEND_VERSION": "1.3.0", "SWARMPLAY_BOOT_HOLD_MS": "6000",
           "XDG_RUNTIME_DIR": str(work / "run"), "XDG_PICTURES_DIR": str(work / "pictures"), "XDG_VIDEOS_DIR": str(work / "videos"), "XDG_CURRENT_DESKTOP": "XFCE",
           "SWARMPLAY_NO_PAD": "1", "SWARMPLAY_REMOTE_DEMO": "1"}
    if onboard:
        env["SWARMPLAY_ONBOARD"] = "all"
        # A settings file with nothing said about the setup counts as someone set up before it, who
        # goes by the system's name (src/config.rs): this one is a new player.
        settings = home / ".config/swarmplay/config.json"
        settings.write_text(json.dumps({**json.loads(settings.read_text()), "setup_done": False}))
    video = bool(os.environ.get("UI_MATRIX_VIDEO"))
    if video:
        env["SWARMPLAY_FRAME_STATS"] = "1"
    # Software rendering (no GPU on the virtual display) takes every core it's given: two
    # threads are plenty for screenshots, and leave the desktop alone.
    env["LP_NUM_THREADS"] = "2"
    for k in ("XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "DBUS_SESSION_BUS_ADDRESS"):
        env.pop(k, None)
    procs = [subprocess.Popen(["Xvfb", disp, "-screen", "0", f"{w}x{h}x24", "+extension", "GLX", "-noreset"],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)]
    time.sleep(1.5)
    # The compositor on: the in-game overlay is a see-through window over the game.
    procs.append(subprocess.Popen(["xfwm4", "--compositor=on"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
    time.sleep(1.5)
    # What it says goes to launcher.log in the run's folder (kept with UI_MATRIX_KEEP=1).
    log = open(work / "launcher.log", "w")
    # A copy of its own: the run pretends to be an old version, and a key that lands on Update must
    # replace this one, never the build under test.
    binary = Path(shutil.copy2(binary, work / "swarmplay"))
    app = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=subprocess.STDOUT)
    procs.append(app)
    d = out / size
    d.mkdir(parents=True, exist_ok=True)
    try:
        # Its window by process, else by class (some X setups leave _NET_WM_PID unset); a start
        # with a big seeded cache can take several seconds.
        ids = []
        for _ in range(30):
            ids = (run(["xdotool", "search", "--pid", str(app.pid)], env=env, capture_output=True, text=True).stdout.split()
                   or run(["xdotool", "search", "--class", "swarmplay"], env=env, capture_output=True, text=True).stdout.split())
            if ids or app.poll() is not None:
                break
            time.sleep(1)
        if not ids:
            raise SystemExit(f"the launcher showed no window (exit code {app.poll()})")
        time.sleep(2)
        win = ids[-1]
        # Stills can't show motion: the whole run as a video (30 fps; frames to look at with
        # `ffmpeg -ss <s> -i run.mp4 -frames 1 x.png`).
        if video:
            rec = subprocess.Popen(["ffmpeg", "-loglevel", "error", "-y", "-f", "x11grab", "-framerate", "30", "-video_size", f"{w}x{h}",
                                    "-i", disp, "-c:v", "libx264", "-preset", "ultrafast", "-crf", "30", "-threads", "2",
                                    "-pix_fmt", "yuv420p", str(d / "run.mp4")], env=env, stdin=subprocess.PIPE)
            procs.append(rec)
        # UI_MATRIX_STEPS=00-boot,01-home,12-power: only these steps (to look at one screen quickly).
        only = set(filter(None, os.environ.get("UI_MATRIX_STEPS", "").split(",")))
        for name, keys in (ONBOARD_STEPS if onboard else STEPS):
            if only and name not in only:
                continue
            for k in keys:
                if k.startswith("sleep:"):
                    time.sleep(float(k[6:]))
                    continue
                # A command, as a desktop shortcut would run it ({bin}: this launcher).
                # Keys to another window, by its title ("win:" alone: the launcher's again).
                if k.startswith("win:"):
                    found = run(["xdotool", "search", "--name", k[4:]], env=env, capture_output=True, text=True).stdout.split() if k[4:] else []
                    win = found[-1] if found else ids[-1]
                    continue
                if k.startswith("run:"):
                    run(["sh", "-c", k[4:].replace("{bin}", str(binary))], env=env, cwd=work)
                    time.sleep(0.25)
                    continue
                run(["xdotool", "windowfocus", win], env=env)
                # A key held ("hold:F1:1.0": down, a second, up).
                if k.startswith("hold:"):
                    _, key, secs = k.split(":")
                    run(["xdotool", "keydown", "--window", win, key], env=env)
                    time.sleep(float(secs))
                    run(["xdotool", "keyup", "--window", win, key], env=env)
                    time.sleep(0.25)
                    continue
                run(["xdotool", "key", "--window", win, k], env=env)
                time.sleep(0.25)
            time.sleep(0.7)
            run(["import", "-window", "root", str(d / f"{name}.png")], env=env)
        pngs = sorted(str(p) for p in d.glob("[0-9]*.png")) or sorted(str(p) for p in d.glob("o[0-9]*.png"))
        run(["montage", *pngs, "-tile", "3x", "-geometry", "960x+6+6", "-background", "#333", str(out / f"sheet-{size}.png")])
        print("done", size, flush=True)
    finally:
        # The video ends cleanly ('q'), or it can't be played.
        for p in procs:
            if p.args[0] == "ffmpeg" and p.poll() is None:
                p.communicate(b"q", timeout=10)
        # The launcher doesn't always leave on SIGTERM once its display is gone; one left behind
        # holds ~1 GB, and runs add up until the desktop freezes. Asked, then made to.
        for p in reversed(procs):
            p.terminate()
        for p in reversed(procs):
            try:
                p.wait(timeout=3)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
        # The launcher's log beside the shots (the run's folder holds a copy of the cache: big).
        shutil.copy(work / "launcher.log", d / "launcher.log")
        if os.environ.get("UI_MATRIX_KEEP"):
            print("kept", work, flush=True)
        else:
            shutil.rmtree(work, ignore_errors=True)


def main():
    args = sys.argv[1:]
    lang = ""
    if "--lang" in args:
        i = args.index("--lang")
        lang = args[i + 1]
        del args[i:i + 2]
    onboard = "--onboard" in args
    if onboard:
        args.remove("--onboard")
    sizes = args or SIZES
    # scripts/check.sh shoots the quick build; by itself, the release one.
    binary = Path(os.environ.get("SWARMPLAY_BIN", ROOT / "target/release/swarmplay")).resolve()
    out = ROOT / "dist/ui-matrix"
    if onboard:
        out = out / "onboard"
    if lang and lang != "en":
        out = out / lang
    out.mkdir(parents=True, exist_ok=True)
    game = Path(os.environ["DEMO_GAME"]) if os.environ.get("DEMO_GAME") else None
    # Another language's run gets displays of its own (check.sh runs both side by side).
    base = (20 if lang and lang != "en" else 0) + (40 if onboard else 0)
    for i, s in enumerate(sizes):
        shoot(s, base + i, out, binary, game, lang, onboard)


if __name__ == "__main__":
    main()

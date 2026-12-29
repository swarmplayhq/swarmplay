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
    UI_MATRIX_GAMES=PPSA01325,PPSA02342 scripts/ui_matrix.py …   # more stand-in games on Home's row
    SWARMPLAY_PAD_KIND=xbox scripts/ui_matrix.py …   # as with a controller in hand: xbox, playstation or other
    UI_MATRIX_TEXT=130 scripts/ui_matrix.py …                        # with the largest text
    UI_MATRIX_STEPS=00-boot,01-home scripts/ui_matrix.py 1920x1080   # just these steps

Writes dist/ui-matrix/<size>/<screen>.png and a contact sheet per size; another language's go to
dist/ui-matrix/<lang>/.
Needs: Xvfb, xfwm4, xdotool, ImageMagick.
"""

import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from ui_fixture import NO_UPDATES, STAND_IN_ID, install_game, seed_cache, seed_downloads, stand_in_game, stand_in_network

ROOT = Path(__file__).resolve().parent.parent
SIZES = ["1280x720", "1366x768", "1920x1080", "1920x1200", "2560x1440", "3440x1440", "3840x2160", "1280x800"]

# Home from anywhere (F1 held), its row in focus on the first tile.
HOME = ["hold:F1:1.0", "sleep:1.2", "Up", "Up", "Up", "Up", "Down", "Home", "sleep:0.5"]


def settings_steps():
    """Settings, page by page. Its sections in order (src/settings.rs SECTIONS; PAGES for the pages
    of those that have more than one). Every page is opened from Home, wherever the step before it
    ended: keys that miss Settings land on the Store, whose first button is Download."""
    order = ["accessibility", "network", "users", "system", "storage", "downloads", "sound", "screen", "controllers", "games", "notifications", "captures", "theme"]
    steps = [("09-settings", HOME + ["s", "sleep:1"]), ("09a-settings-end", ["Down"] * 13 + ["sleep:0.8"])]

    def page(name, section, at=None, keys=()):
        """`at`: which of the section's pages (None: it has only one). `keys` once its rows are in focus."""
        go = HOME + ["s", "sleep:0.8"] + ["Up"] * 13 + ["Down"] * order.index(section) + ["Return", "sleep:0.6"]
        if at is not None:
            go += ["Down"] * at + ["Return", "sleep:0.4"]
        steps.append((name, go + list(keys) + ["sleep:0.8"]))

    page("09b-accessibility", "accessibility")
    # Text size up to Largest, Bigger focus highlight on; then both back.
    steps.append(("09b2-access-bigger", ["Down", "Return", "Return", "Down", "Return", "sleep:1"]))
    steps.append(("09b3-access-back", ["Return", "Up", "Return", "sleep:0.6"]))
    # High contrast and Bold text on, and what they do to Settings, Home, a game, the Control Center,
    # the Store and Downloads; then both back.
    page("09b4-contrast", "accessibility", None, ["Down", "Down", "Down", "Return", "Down", "Return"])
    steps += [("09b5-contrast-settings", HOME + ["s", "sleep:1"]),
              ("09b6-contrast-home", HOME + ["End", "Left", "sleep:1.2"]),
              ("09b6b-contrast-welcome", HOME + ["Right", "sleep:0.4", "Left", "Down", "sleep:1"]),
              ("09b7-contrast-hub", HOME + ["End", "Left", "sleep:0.8", "Down", "Down", "Return", "sleep:1.5"]),
              ("09b8-contrast-control-center", HOME + ["F1", "sleep:1.4"]),
              ("09b8b-contrast-downloads", HOME + ["ctrl+d", "sleep:1.5"]),
              ("09b8c-contrast-store", HOME + ["Return", "sleep:2"]),
              ("09b8d-contrast-menu", HOME + ["End", "Left", "sleep:0.8", "o", "sleep:0.8"])]
    page("09b9-contrast-back", "accessibility", None, ["Down", "Down", "Down", "Return", "Down", "Return"])
    # Internet, as the stand-in nmcli has it (scripts/ui_stubs): what it's connected to, its details
    # unfolded, the test, the menus of the network in use and of a saved one.
    page("09c-net", "network", 0, ["sleep:2"])
    steps += [("09c1-net-details", ["Return", "sleep:1"]),
              ("09c2-net-test", ["Return", "sleep:0.6", "Down", "Return", "sleep:2.5"]),
              ("09c3-net-menu-in-use", ["Down", "Down", "Return", "sleep:0.8"]),
              ("09c4-net-menu-saved", ["Escape", "sleep:0.6", "Down", "Return", "sleep:0.8"]),
              # A company's network can't be joined here; the neighbour's asks for its password.
              ("09c5-net-enterprise", ["Escape", "sleep:0.6", "Down", "Down", "Down", "Return", "sleep:0.8"]),
              ("09c6-net-password", ["Up", "Return", "sleep:1", *"wrong1234", "sleep:0.3"]),
              ("09c7-net-joining", ["Return", "sleep:0.2"]),
              ("09c8-net-wrong", ["sleep:2.5"]),
              ("09c9-net-joined", ["BackSpace"] * 9 + [*"letmein123", "Return", "sleep:4.5"]),
              ("09ca-net-more", ["Down"] * 8 + ["Return", "sleep:0.8"]),
              ("09cb-net-hidden-name", ["Down"] * 12 + ["Return", "sleep:0.8", *"Attic", "sleep:0.3"]),
              ("09cc-net-hidden-password", ["Return", "sleep:0.8"]),
              ("09cd-net-hidden-joined", [*"letmein123", "Return", "sleep:4.5"])]
    # Forgotten; then Wi-Fi off, asked first while a device plays remotely.
    page("09ce-net-forgotten", "network", 0, ["sleep:1", "Down", "Down", "Down", "Return", "sleep:0.6", "Down", "Return", "sleep:3"])
    # A saved one, connected again.
    page("09cf-net-back", "network", 0, ["sleep:1", "Down", "Down", "Down", "Return", "sleep:0.8", "Return", "sleep:3.5"])
    page("09cg-net-off-asked", "network", 0, ["sleep:1", "Down", "Down", "run:SUNSHINE_CLIENT_NAME=iPhone {bin} --remote", "sleep:1.5", "Return", "sleep:0.8"])
    steps.append(("09ch-net-off", ["Left", "Return", "sleep:3", "run:SUNSHINE_CLIENT_NAME=iPhone {bin} --remote-end", "sleep:0.5"]))
    # How it looks elsewhere: nothing around, a cable and Wi-Fi, a cable and no Wi-Fi hardware, no internet.
    def network(name, change, wait=6):
        page(name, "network", 0, [f"run:cd $HOME/.net && {change}", f"sleep:{wait}"])
    network("09ci-net-nothing", "rm -f wifi-off && : > nothing")
    network("09cj-net-cable", "rm -f nothing && : > cable && echo 'Living Room' > joined && echo 'Living Room' >> saved")
    network("09ck-net-no-wifi", ": > no-wifi")
    network("09cl-net-no-internet", "rm -f no-wifi cable && : > no-internet")
    steps.append(("09cm-settings-notes", ["run:rm -f $HOME/.net/no-internet"] + HOME + ["s", "Down", "sleep:1.5"]))   # the network's name on the first page
    page("09c-network-vpn", "network", 1)
    page("09d-users-profile", "users", 0)
    page("09d2-users-players", "users", 1)
    page("09e-system-software", "system", 0, ["Down"])
    steps.append(("09e1-system-pages", ["Left", "sleep:0.8"]))                       # its pages in focus, on the left
    # The language switched live, then back.
    page("09e2-system-language", "system", 1, ["Right", "sleep:1"])
    steps.append(("09e3-language-back", ["Left", "sleep:0.8"]))
    # The clock in 24 hours, on Home's top bar; then Automatic again.
    page("09e3b-system-clock", "system", 1, ["Down", "Right", "Right"])
    steps.append(("09e3c-clock-home", HOME))
    page("09e3d-clock-back", "system", 1, ["Down", "Left", "Left"])
    page("09e4-system-startup", "system", 2)
    page("09e5-system-reset", "system", 2, ["Down", "Down", "Down"])
    steps += [("09e6-system-reset-card", ["Return", "sleep:0.8"]),                     # asked first, on Cancel
              ("09e7-system-reset-left", ["Escape", "sleep:0.8"])]
    # Power saving (powerprofilesctl and busctl are stand-ins: nothing here reaches the real PC).
    page("09f-system-power", "system", 3)
    steps += [("09f2-system-sleep-timer", ["Down", "Down", "Right", "sleep:0.8"]),
              ("09f3-system-power-rest", ["Left", "Down", "Right", "sleep:0.4", "Down", "Return", "sleep:1"])]
    # Remote play (SWARMPLAY_REMOTE_DEMO): on, a device paired; another waiting opens its PIN card.
    page("09i-remote", "system", 4, ["Return", "sleep:0.4"])
    steps += [("09j-remote-pin", ["sleep:3.5", "1", "2", "sleep:0.6"]),
              ("09j2-remote-paired", ["3", "4", "sleep:0.5"]),                       # the last digit pairs: a tick
              ("09k-remote-after", ["sleep:1.6"]),                                   # the card goes by itself
              ("09k2-remote-outside-home", ["Down"] * 5 + ["sleep:0.8"]),             # Outside home, Power
              ("09k3-remote-advanced", ["Down"] * 3 + ["Return", "sleep:0.4", "Down", "Down", "sleep:0.8"])]  # Advanced, unfolded
    page("09l-system-about", "system", 5)
    steps.append(("09l2-system-about-end", ["Down"] * 9 + ["sleep:0.8"]))
    page("09m-storage", "storage")
    steps += [("09m2-storage-drives", ["Down"] * 5 + ["Return", "sleep:0.9"]),       # Add a place: the drives
              ("09m3-storage-folders", ["Return", "sleep:0.8", "Down", "sleep:0.4"]),  # Home folder: its folders
              ("09m4-storage-back", ["Escape", "sleep:0.4", "Escape", "sleep:0.8"])]  # Up, closed: Storage again
    page("09m5-installed-games", "storage", None, ["Down", "Return", "sleep:1"])             # a drive's games: what each takes
    page("09n-downloads", "downloads", None, ["Down"])
    page("09o-sound", "sound", 0)
    page("09o1-sound-test", "sound", 0, ["Down"] * 3 + ["Return", "sleep:0.2"])       # the test sound: left, then right
    page("09o1b-microphone", "sound", 1, ["Down", "sleep:0.4"])
    page("09o2-sound-effects", "sound", 2)
    page("09p-screen-output", "screen", 0, ["Down"])
    steps.append(("09p1-screen-brightness", ["Down", "Right", "sleep:0.8"]))
    # Game picture (a stand-in Gamescope and display that can do it all): a frame limit, then a
    # sharp upscaling, which brings its Sharpness row.
    page("09p1c-screen-picture", "screen", 1, ["Down", "Right", "Down", "Right", "Down", "Right"])
    steps.append(("09p1d-screen-picture-hdr", ["Down", "Return", "Down", "Return", "sleep:0.8"]))
    page("09p2-screen-ps5", "screen", 2)
    page("09p3-screen-frames", "screen", 3)
    page("09q-controllers", "controllers", 0)
    # Whose buttons are shown, and what the buttons are on the keyboard (and on an Xbox controller).
    steps += [("09q1-button-icons", ["Down", "sleep:0.6"]), ("09q1b-game-controls", ["Down", "Return", "sleep:0.8"]),
              ("09q1c-back", ["Escape", "sleep:0.6", "Up", "Up", "sleep:0.3"])]
    # A controller turned on (a stand-in: `pad:` below): its battery, vibration in menus; then the
    # screen that tries it, at rest, with some of it held, and leaving by holding ○.
    steps += [("09q2-controller-on", ["pad:on", "sleep:12"]),
              ("09q3-controller-rumble", ["Up", "Return", "sleep:0.6"]),   # Vibration in menus: on
              ("09q4-pad-test", ["Up", "Return", "sleep:1.2"]),
              ("09q5-pad-test-held", ["pad:down:0x130", "pad:up:0x130", "pad:down:0x136", "pad:down:0x133", "pad:abs:0:255", "pad:abs:1:60", "pad:abs:5:190", "pad:abs:17:-1", "sleep:0.3"]),
              ("09q6-pad-test-vibrating", ["pad:abs:0:128", "pad:abs:1:128", "pad:abs:5:0", "pad:abs:17:0", "pad:up:0x136", "sleep:0.2"]),
              ("09q7-pad-test-left", ["pad:up:0x133", "sleep:0.8", "pad:down:0x131", "sleep:1.4", "pad:up:0x131", "sleep:0.6"]),
              # Along the list with the controller, to its end: felt (the stand-in writes it down).
              ("09q8-pad-list", ["pad:abs:17:1", "sleep:1.8", "pad:abs:17:0", "sleep:0.4"])]
    # Bluetooth, as the stand-in bluetoothctl has it.
    page("09qz1-bluetooth", "controllers", 1, ["sleep:1"])
    steps += [("09qz2-bt-menu", ["Down", "Return", "sleep:0.8"]),
              ("09qz3-bt-menu-off", ["Escape", "sleep:0.6", "Down", "Return", "sleep:0.8"]),
              ("09qz4-bt-no-answer", ["Return", "sleep:3"]),                          # Connect: the headphones are off
              ("09qz5-bt-searching", ["Down", "Return", "sleep:3.2"]),                # the first one found, while it goes on
              ("09qz6-bt-found", ["sleep:7"]),
              ("09qz7-bt-pairing", ["Down", "Return", "sleep:0.5"]),
              ("09qz8-bt-paired", ["sleep:5"]),
              ("09qz9-bt-off-asked", ["Up"] * 5 + ["Return", "sleep:0.8"]),
              ("09qza-bt-off", ["Left", "Return", "sleep:3"])]
    def bluetooth(name, change):
        page(name, "controllers", 1, [f"run:cd $HOME/.bt && {change}", "sleep:6"])
    bluetooth("09qzb-bt-silent", ": > silent")
    bluetooth("09qzc-bt-no-adapter", "rm -f silent adapter")
    page("09r-games", "games", 0)
    # Rescan twice: a notification, and the second takes the first one's place.
    steps.append(("09r2-notification", ["Down", "Down", "Down", "Return", "sleep:0.4", "Return", "sleep:0.9"]))
    page("09r3-games-playing", "games", 1)
    page("09r4-games-emulator", "games", 2, ["Down", "Down"])
    steps += [("09r5-text-card", ["Return", "sleep:0.9", "minus", "minus", "f", "sleep:0.4"]),   # Extra arguments: typed on the card
              ("09r6-text-card-closed", ["Escape", "sleep:0.6"])]                    # cancelled: the row as it was
    page("09s-notifications", "notifications", 0)
    page("09s2-notifications-kinds", "notifications", 1)
    page("09t-captures", "captures", 0)
    page("09u-theme", "theme", None, ["Right", "sleep:0.8"])                         # Wallpaper: Deep blue
    steps.append(("09u2-settings-themed", ["Escape", "sleep:0.8"]))                  # back on the first page, themed
    return steps


# The installed game's Options (Home's last tile but one), on "Game settings".
TO_GAME_SETTINGS = HOME + ["End", "Left", "sleep:0.8", "o", "sleep:0.8"] + ["Down"] * 4

# (screen name, keys to press before the shot)
# SwarmPlay's window over the stand-in game (a backdrop the window manager leaves alone).
RAISE = "run:xdotool search --name '^SwarmPlay$' windowraise windowfocus"
# The stand-in game takes the focus, as a real game's window does: SwarmPlay is behind it.
TO_GAME = "run:for w in $(xdotool search --name 'Stand-in game'); do xdotool windowfocus $w; done"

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
    ("01f-profile-page", ["Return", "sleep:1.2"]),           # the card's Profile: your page, on Overview
    ("01f2-profile-latest", ["Down", "sleep:0.4", "Down", "sleep:0.8"]),  # past your games: the latest trophies
    ("01f3-profile-captures", ["Down", "Right", "sleep:0.8"]),  # the latest captures: the header folds away
    ("01f4-profile-games", ["e", "sleep:1"]),                # R1: every game you've played
    ("01f5-profile-trophies", ["e", "sleep:1", "Down", "sleep:0.5"]),   # R1: a game a row
    ("01f6-trophy-list", ["Up", "Return", "sleep:1.2", "Down", "Down", "Down", "sleep:0.5"]),  # a game's trophy list
    ("01f7-trophy-hidden-shown", ["Down", "Return", "sleep:0.6"]),   # a hidden one, asked for
    ("01f8-trophies-by-grade", ["slash", "sleep:0.8"]),
    ("01f9-profile-captures-tab", ["Escape", "sleep:0.6", "e", "sleep:1"]),
    ("01g-profile-edit", ["Up", "sleep:0.6", "Return", "sleep:1", "Down", "Down", "sleep:0.5"]),   # Edit profile: its rows
    ("01h-avatars", ["Up", "Up", "Return", "sleep:1.5", "Down", "Right", "Right", "sleep:0.8"]),   # the grid of avatars
    ("01h2-back-in-edit", ["Escape", "sleep:0.8"]),
    # The installed game: the last before the Game Library tile (never pressed), however many
    # downloads come before it on the row.
    ("02-home-new-game", ["Escape", "sleep:0.4", "Escape", "sleep:0.8", "Up", "Up", "Up", "Up", "Down", "End", "Left", "sleep:0.4"]),
    ("02b-home-peek", ["Down", "Down", "sleep:0.8"]),  # Home scrolled to the Hub's cards
    ("03-hub", ["Return", "sleep:1.5"]),   # the Compatibility card opens the Hub (never Play)
    ("03a-hub-activity", ["Down", "sleep:0.8"]),            # under the buttons: Activity (trophies, play time, captures, files)
    ("03a2-hub-trophies", ["Return", "sleep:1.2"]),         # the trophies' card: that game's list
    ("03a3-back-in-hub", ["Escape", "sleep:0.8", "Right", "sleep:0.5"]),
    ("03b-hub-up-to-home", ["Up", "sleep:0.5", "Up", "sleep:1"]),   # Up from the Hub's top: back to the cards
    ("04-hub-scrolled", ["Down", "sleep:1.2", "Down", "Down", "sleep:0.8"]),   # Compatibility
    ("04-hub-versions", ["Down", "sleep:0.8"]),
    ("04a-gallery", ["Down", "Down", "sleep:0.8", "Right", "sleep:0.5", "Return", "sleep:1.2", "Right", "sleep:1"]),   # past the releases: a screenshot, full screen
    ("04a2-back-in-hub", ["Escape", "sleep:0.6"]),
    ("04b-hub-details", ["Down", "Return", "sleep:0.8"]),
    ("04b2-hub-about", ["Down", "sleep:0.4", "Down", "sleep:0.8"]),
    # The Game Library (Home's last tile): its covers, Sort and filter from the right, the other tab.
    ("04c-game-library", ["Escape", "sleep:0.6", "Escape", "sleep:0.8", "Up", "Up", "Up", "Up", "Down", "End", "sleep:0.6", "Return", "sleep:1.5"]),
    ("04d-game-library-filters", ["slash", "sleep:1"]),
    ("04e-game-library-collection", ["Escape", "sleep:0.6", "e", "sleep:1.2"]),
    # From one game to the next on Home (UI_MATRIX_GAMES=PPSA01234,…: more games on the row): one
    # step, then three quick ones, each caught on its way and once settled.
    ("04f-switch-start", HOME + ["Right", "Right", "sleep:1.5"]),
    ("04g-switch-next", ["Right", "sleep:1.5"]),
    ("04h-switch-quick", ["Right", "Right", "Left", "sleep:1.5"]),
    # The Store: the row's first tile, as on a console.
    # (Waits after each Escape: the Hub ignores keys while it goes, and a key then could press Play.)
    ("05-library", ["Escape", "sleep:0.6", "Escape", "sleep:0.8", "Up", "Up", "Up", "Up", "Down", "Home", "sleep:0.8", "Return", "sleep:1.5"]),
    ("05b-discover-carousel", ["Right", "sleep:1.5"]),   # ▸ on the featured game's button: the next one
    ("05c-discover-shelf", ["Down", "sleep:1"]),          # the first shelf, the featured game still over it
    ("05d-discover-along", ["Right"] * 7 + ["sleep:1"]),  # along it: the strip scrolls as far as needed
    ("06-library-down", ["Down", "Down", "Down", "sleep:1"]),
    ("06a-discover-page", ["Next", "Next", "sleep:1"]),    # R2 twice: two shelves at a time
    # Browse: every game, a grid of square tiles; the outline a row down and across, then further on.
    ("06b-browse", ["Tab", "sleep:2.5"]),
    ("06c-browse-chosen", ["Down", "Down", "Right", "Right", "sleep:1.2"]),
    ("06d-browse-down", ["Down", "Down", "Down", "Left", "sleep:1.5"]),
    ("06e-browse-top", ["Escape", "sleep:1"]),
    ("07-search", ["slash", "r", "e", "s", "i", "sleep:1"]),
    ("07b-search-keys", ["Escape", "Escape", "sleep:0.5"]),
    # The empty field: the recent searches under it; one chosen, then used. Then a search that finds
    # nothing, and the button it offers.
    ("07c-recent-searches", ["slash", "sleep:0.8"]),
    ("07d-recent-chosen", ["Down", "Down", "sleep:0.6"]),
    ("07e-recent-used", ["Return", "sleep:1"]),
    ("07f-search-nothing", ["slash", "x", "q", "z", "sleep:1"]),
    ("07g-search-nothing-button", ["Down", "sleep:0.6"]),
    # The Options menu of the installed game: in the middle, then from the ··· button, beside it.
    ("08-menu", HOME + ["End", "Left", "sleep:0.8", "o", "sleep:0.8"]),
    ("08b-menu-beside", ["Escape", "sleep:0.5", "Down", "Right", "Return", "sleep:0.8"]),
    # That game's own settings, from its Options: as in Settings, then a few of its own.
    ("08p-game-settings", ["Escape", "sleep:0.5"] + TO_GAME_SETTINGS + ["Return", "sleep:1.2"]),
    ("08p2-game-settings-own", ["Down", "Right", "Down", "Right", "Right", "Down", "Down", "Down", "Right", "sleep:0.8"]),
    ("08p3-game-settings-end", ["End", "sleep:0.8"]),
    ("08p4-menu-own", ["Escape", "sleep:0.6"] + TO_GAME_SETTINGS + ["sleep:0.6"]),
    # Hidden from Home: gone from its row and the Library; Settings → Games lists it, and ✕ there brings it back.
    ("08q-hidden", ["Down", "Return", "sleep:1.2"]),
    ("08q2-hidden-library", HOME + ["End", "Return", "sleep:1.2"]),
    ("08q2b-hidden-search", ["Escape", "sleep:0.6"] + HOME + ["Home", "sleep:0.8", "Return", "sleep:1.5", "Tab", "sleep:2", "slash", "a", "s", "t", "r", "o", "sleep:1.5"]),
    ("08q3-hidden-row", ["Escape", "Escape", "sleep:0.5", "Escape", "sleep:0.6", "Escape", "sleep:0.6"] + HOME + ["s", "sleep:0.8"] + ["Up"] * 13 + ["Down"] * 9 + ["Return", "sleep:0.6", "Return", "sleep:0.4"] + ["Down"] * 4 + ["sleep:0.8"]),
    ("08q4-hidden-list", ["Return", "sleep:1.2"]),
    ("08q5-shown-again", ["Return", "sleep:1.2"]),
    # Downloads (SWARMPLAY_DL_DEMO: one coming down, one ready to install): the card, a row, its options.
    ("08c-downloads", HOME + ["ctrl+d", "sleep:1.5"]),
    ("08d-downloads-row", ["Down", "sleep:0.8"]),
    ("08e-downloads-more", ["Right", "sleep:0.6"]),
    ("08f-downloads-options", ["Return", "sleep:0.8"]),
    ("08g-downloads-empty-tab", ["Escape", "sleep:0.6", "q", "sleep:0.8"]),
    *settings_steps(),
    # The Control Center (F1 tapped): its row of icons; Sound pressed (its volume over it); then
    # the white disc glided to Settings.
    ("11b-control-center", HOME + ["F1", "sleep:1.4"]),
    ("11c-cc-sound", ["Right"] * 5 + ["Return", "sleep:0.8"]),
    ("11d-cc-icons", ["Escape", "Right", "Right", "Right", "sleep:0.8"]),
    # Over another screen: it stays behind, the clock is the panel's, and Back returns to it.
    ("11d2-cc-over-library", ["Escape", "sleep:0.5"] + HOME + ["End", "sleep:0.8", "Return", "sleep:1.5", "F1", "sleep:1.4"]),
    ("11d3-back-in-library", ["Escape", "sleep:1"]),
    ("11d4-cc-over-settings", HOME + ["s", "sleep:0.8"] + ["Down"] * 6 + ["Return", "sleep:0.6", "Return", "sleep:0.4", "F1", "sleep:1.4"]),
    ("11d5-back-in-settings", ["Escape", "sleep:1"]),
    # A device starts streaming SwarmPlay (what Sunshine runs): a notification, then its card in
    # the Control Center, which ends it.
    ("11e-remote-stream", HOME + [ "run:SUNSHINE_CLIENT_NAME=iPhone {bin} --remote", "sleep:1.2"]),
    ("11f-cc-remote", ["F1", "sleep:1.4"]),
    ("11g-cc-remote-menu", ["Return", "sleep:0.8"]),
    ("11h-remote-ended", ["Return", "sleep:1.2"]),
    ("12-power", ["Escape", "sleep:0.6", "F1", "sleep:0.9", "Down"] + ["Right"] * 11 + ["Return", "sleep:0.6"]),  # Control Center → Power
    # Restart SwarmPlay, asked first: what stops meanwhile.
    ("12a-restart-card", ["Down", "Down", "Down", "Down", "Return", "sleep:0.7"]),      # Restart SwarmPlay (after rest mode and the PC's own)
    # Turn off the PC: the card, on Cancel (systemctl is a stand-in here anyway).
    ("12a2-turn-off-card", ["Escape", "sleep:0.5", "F1", "sleep:0.9", "Down"] + ["Right"] * 11 + ["Return", "sleep:0.6", "Down", "Down", "Return", "sleep:0.7"]),
    # The sleep timer, from the Power menu: its choices, then 30 minutes chosen.
    ("12a3-sleep-timer-menu", ["Escape", "sleep:0.5", "F1", "sleep:0.9", "Down"] + ["Right"] * 11 + ["Return", "sleep:0.6", "Down", "Return", "sleep:0.8"]),
    ("12a4-sleep-timer-set", ["Down", "Return", "sleep:0.8"]),
    ("12b-notifications", ["Escape", "sleep:0.4", "Escape", "sleep:0.5", "F1", "sleep:0.9", "Right", "Right", "Return", "sleep:0.9"]),  # Control Center → the list
    ("12b2-notifications-down", ["Down", "Down", "sleep:0.8"]),   # the outline glided two rows down
    # F1 held: Home, from the list.
    ("12b3-f1-held-home", ["hold:F1:1.0", "sleep:1"]),
    # Home's Media tab, as a console's top left: the gallery first, then the latest captures
    # (Up from anywhere on Home reaches the tabs).
    ("12c-media-home", HOME + ["Up", "Right", "Return", "sleep:1.5"]),
    ("12d-media-capture", ["Right", "sleep:1.2"]),
    # The gallery itself, from the tile before it: its dates and grid (the newest is a recording),
    # Options for a screenshot, two chosen to delete (asked on Cancel), then full screen: the next
    # one, its Options, one deleted (the next takes its place), and Video clips only.
    ("12e-media-gallery", ["Left", "sleep:0.8", "Return", "sleep:1.6"]),
    ("12f-media-next", ["Right", "sleep:0.6"]),
    ("12f2-media-options", ["o", "sleep:0.8"]),
    ("12f3-media-several", ["Down", "Return", "sleep:0.6", "Right", "Return", "sleep:0.6"]),
    ("12f4-media-delete-several", ["t", "sleep:0.8"]),
    ("12g-media-viewer", ["Escape", "sleep:0.5", "Escape", "sleep:0.5", "Return", "sleep:1.2"]),
    ("12g2-viewer-next", ["Right", "sleep:1"]),
    ("12g3-viewer-options", ["o", "sleep:0.8"]),
    ("12h-media-delete", ["Escape", "sleep:0.5", "t", "sleep:0.8"]),
    ("12h2-media-deleted", ["Left", "Return", "sleep:1.2"]),
    ("12h3-media-back", ["Escape", "sleep:0.8"]),
    ("12i-media-clips", ["e", "e", "sleep:0.8"]),
    # Games again: the steps after this look for a game on Home's row.
    ("12j-games-again", HOME + ["Up", "Left", "Return", "sleep:1"]),
    # Settings → System → Start-up: Keep running when closed (on unless turned off).
    ("14b-keep-running", ["Escape"] + HOME + ["s", "sleep:0.8"] + ["Down"] * 3 + ["Return", "sleep:0.6", "Down", "Down", "Return", "sleep:0.4", "Down", "sleep:0.8"]),
    # Ctrl+W with Keep running on: the window goes, SwarmPlay stays; a second start brings it up (Home coming in).
    ("14c-hidden", HOME + ["ctrl+w", "sleep:1.5"]),
    ("14d-shown-again", ["run:timeout 20 {bin}", "sleep:1.2"]),
    # The in-game overlay, over a stand-in game: Play, then the overlay as a keyboard shortcut opens
    # it, then a screenshot (the panel goes, a notification shows over the game).
    ("13-to-play", ["run:touch $HOME/.play"] + HOME + ["End", "Left", "sleep:0.8", "Down", "sleep:0.4"]),
    ("13-launch", ["Return", "sleep:0.9"]),   # Play: the game's art and logo while it starts
    ("13a-in-game", ["sleep:4"]),
    ("13b-overlay", ["run:{bin} --overlay", "sleep:1.6"]),
    # Its icons, as the Control Center's: Notifications opens over the row (a row down, one deleted),
    # Sound with its level and output, Power, turning off asked on Cancel.
    ("13b1-overlay-notes", ["win:SwarmPlay Overlay", "Down", "Right", "sleep:0.3", "Return", "sleep:0.4", "Down", "sleep:0.8"]),
    ("13b2-overlay-sound", ["Escape", "Right", "Right", "sleep:0.3", "Return", "sleep:0.8"]),
    ("13b3-overlay-downloads", ["Escape", "Left", "sleep:0.3", "Return", "sleep:0.8"]),
    ("13b4-overlay-power", ["Escape"] + ["Right"] * 11 + ["Return", "sleep:0.8"]),
    ("13b5-overlay-turn-off", ["Down", "Return", "sleep:0.8"]),
    # FPS, pressed twice: Detailed (keys to the panel's own window, then to the launcher's again).
    ("13b6-overlay-fps", ["Escape", "Escape", "Left", "Left", "Left", "sleep:0.3", "Return", "Return", "sleep:0.8"]),
    # Close game asks first, on Cancel.
    ("13b7-overlay-close", ["Up", "Right", "Return", "sleep:0.8"]),
    ("13b8-overlay-cards", ["Escape", "Right", "sleep:0.8", "win:"]),
    ("13c-screenshot-notice", ["run:{bin} --screenshot", "sleep:1.6"]),
    # Create (the panel's icon, as Share opens it): the captures, screenshot, recording, Media gallery.
    ("13d-create-menu", ["run:{bin} --overlay", "sleep:1.2", "win:SwarmPlay Overlay", "Down"] + ["Right"] * 11 + ["Left"] * 4 + ["Return", "sleep:1.2"]),
    ("13d2-create-captures", ["Up", "Right", "Right", "sleep:0.8"]),
    ("13d3-create-back", ["Escape", "sleep:0.8"]),          # opened from the panel: back to it, on Create
    # Its Media gallery: SwarmPlay in front, the page open (the seeded captures and the one just taken).
    ("13e-media-gallery", ["Return", "sleep:0.6", "Right", "Right", "Right", "Return", "sleep:1.6", "win:", "raise:", "sleep:0.8"]),
    # The moves between screens, one after another: for a video (UI_MATRIX_VIDEO=1) more than for stills.
    ("20a-to-store", HOME + ["Return", "sleep:1.2"]),
    ("20b-store-back", ["Escape", "sleep:1"]),
    ("20c-to-library", ["End", "sleep:0.8", "Return", "sleep:1.2"]),
    ("20d-library-back", ["Escape", "sleep:1"]),
    ("20e-to-settings", ["s", "sleep:1.2"]),
    ("20f-settings-back", ["Escape", "sleep:1"]),
    ("20g-to-hub", HOME + ["End", "Left", "sleep:0.8", "o", "sleep:0.6", "Down", "Return", "sleep:1.5"]),
    ("20h-hub-back", ["Escape", "sleep:1"]),
    ("20i-to-downloads", ["ctrl+d", "sleep:1.2"]),
    ("20j-cc-over-downloads", ["F1", "sleep:1.2"]),        # Downloads stays behind it
    ("20k-back-in-downloads", ["Escape", "sleep:1"]),
    # Back pressed twice at once: the Control Center and the Game Library under it both close.
    ("20l-double-back", HOME + ["End", "sleep:0.8", "Return", "sleep:1.2", "F1", "sleep:1.2", "keys:Escape Escape", "sleep:1"]),
    ("20m-options-nothing", HOME + ["o", "sleep:0.6"]),     # Options on the Store's tile: nothing opens
    # The Control Center's Sound card, its Accessories card, an icon's Options, moving it.
    ("21a-cc-sound-card", HOME + ["F1", "sleep:1.4", "Down"] + ["Right"] * 5 + ["sleep:0.5", "Return", "sleep:0.8"]),
    ("21b-cc-sound-output", ["Down", "sleep:0.6"]),
    ("21c-cc-mic-muted", ["Escape", "sleep:0.4", "Right", "Return", "sleep:0.8"]),
    ("21d-cc-accessories", ["Right", "Return", "sleep:0.8"]),
    ("21e-cc-icon-options", ["Escape", "sleep:0.4", "Left", "Left", "o", "sleep:0.8"]),
    ("21f-cc-moving", ["Return", "Left", "Left", "sleep:0.8"]),
    ("21g-cc-moved", ["Return", "sleep:0.8"]),
    ("21h-cc-hidden", ["Right", "o", "sleep:0.4", "Down", "Return", "sleep:0.8"]),
    ("21i-cc-show-again", ["o", "sleep:0.8"]),
    ("21j-cc-closed", ["Escape", "sleep:0.4", "Escape", "sleep:1"]),
    # The trailer, and a menu's choice: in and out. The power card in and out.
    ("21k-power-menu", ["F1", "sleep:1.2", "Down"] + ["Right"] * 11 + ["Return", "sleep:1"]),
    ("21l-power-card", ["Down", "Return", "sleep:1"]),
    ("21m-power-card-gone", ["Escape", "sleep:1"]),
    # A game started, and its end: back at its tile.
    ("22a-to-play", ["run:touch $HOME/.play"] + HOME + ["End", "Left", "sleep:0.8"]),
    ("22b-launch", ["Return", "sleep:1"]),
    ("22c-in-game", ["sleep:4", TO_GAME, "sleep:1.5"]),
    # (Its Gamescope gone too soon, it's started again without; ended then, it has ended.)
    ("22d-game-ended", ['run:pkill -f "$PWD/game.png"', "sleep:5", TO_GAME, "sleep:2", 'run:pkill -f "$PWD/game.png"', "sleep:2.5"]),
    # Started again: Back while it starts, then (SwarmPlay in front of it) the Control Center's
    # Close game, asked first; confirmed, it closes.
    ("22e-back-from-splash", ["Escape", "sleep:1.2", "Return", "sleep:0.3", "Escape", "sleep:0.9"]),
    ("22f-close-card", ["sleep:4", TO_GAME, "sleep:1.5", RAISE, "sleep:2", "F1", "sleep:1.2", "Right", "Return", "sleep:1.2"]),
    ("22g-close-cancelled", ["Return", "sleep:1"]),
    ("22h-game-closed", ["F1", "sleep:1.2", "Right", "Return", "sleep:1", "Left", "Return", "sleep:3"]),
]

# The first-run setup (--onboard: SWARMPLAY_ONBOARD=all, every page), through to Home.
# Enter answers a page with what's highlighted; "Next" (Page Down) goes on as it is, as R2 does.
ONBOARD_STEPS = [
    ("o00-press", ["sleep:5"]),                            # after the start-up animation
    ("o01-controller", ["Return", "sleep:1.4"]),           # pairing over Bluetooth
    ("o01b-found", ["Return", "sleep:22"]),                 # searched: what's near
    ("o01c-paired", ["Down", "Return", "sleep:4"]),
    ("o02-language", ["Next", "sleep:1.4"]),
    ("o03-internet", ["Return", "sleep:1.4"]),             # the language in use, chosen: on
    ("o03b-wifi-password", ["Return", "sleep:1.5", *"letmein123", "sleep:0.3"]),
    ("o03c-wifi-joined", ["Return", "sleep:4.5"]),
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


def pad_step(pads: Path, step):
    """One thing the stand-in controller does: struct input_event, then the report's end."""
    if step == ["on"]:
        (pads / "devices").write_text('I: Bus=0005 Vendor=054c Product=0ce6 Version=8100\nN: Name="DualSense Wireless Controller"\n'
                                      "U: Uniq=aa:bb:cc:dd:ee:01\nH: Handlers=event0 js0\nB: KEY=7fdb000000000000 0 0 0 0\n")
        return
    what, code, value = step[0], int(step[1], 0), int(step[2]) if len(step) > 2 else int(step[0] == "down")
    fd = os.open(pads / "event0", os.O_RDWR | os.O_NONBLOCK)
    os.write(fd, struct.pack("qqHHi", 0, 0, 3 if what == "abs" else 1, code, value) + struct.pack("qqHHi", 0, 0, 0, 0, 0))
    os.close(fd)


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
    for more in filter(None, os.environ.get("UI_MATRIX_GAMES", "").split(",")):
        stand_in_game(home / "Games", more, more)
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
         # Downloads only through a VPN that isn't there: a key that goes astray onto Download must
         # never reach other players from the real PC (src/downloads.rs: no session without it).
         "vpn_only": True, "vpn_interface": "no-such-vpn",
         "recent_searches": ["god of war", "racing", "tlou"],
         # UI_MATRIX_TEXT=130: Settings → Accessibility → Text size (100, 115, 130).
         "text_size": int(os.environ.get("UI_MATRIX_TEXT", 100)),
         "language": lang or "en"}))
    seed_downloads(home)
    seed_media(work, home)
    seed_trophies(home)
    # The stand-in game played a few times by the one playing (their page's games and hours).
    if not game:
        (home / ".config/swarmplay/playtime-profiles.json").write_text(json.dumps(
            {"p0": {STAND_IN_ID: {"total": 5 * 3600 + 1200, "count": 7, "last": time.time() - 86400},
                    **{more: {"total": 3600 * 3.4 * (i + 1), "count": 3 + i, "last": time.time() - 86400 * (i + 2)}
                       for i, more in enumerate(filter(None, os.environ.get("UI_MATRIX_GAMES", "").split(",")))}}}))
    # No browsers or players may pop up; pretend to be an old version so the update notification shows.
    stubs = work / "stubs"
    stubs.mkdir()
    # systemctl too: the Power menu's rest mode, turn off and restart must never reach the real PC.
    for tool in ("xdg-open", "mpv", "vlc", "ffplay", "firefox", "systemctl", "notify-send"):
        (stubs / tool).write_text("#!/bin/sh\nexit 0\n")
        (stubs / tool).chmod(0o755)
    bluetooth = stand_in_network(ROOT / "scripts/ui_stubs", stubs, home, new=onboard)
    # A stand-in sound server for Settings → Sound (the box has none): 62%, not muted, two outputs.
    (stubs / "pactl").write_text("""#!/bin/sh
case "$*" in
  "get-sink-volume @DEFAULT_SINK@") echo "Volume: front-left: 40632 /  62% / -12.4 dB,   front-right: 40632 /  62% / -12.4 dB" ;;
  "get-sink-mute @DEFAULT_SINK@") echo "Mute: no" ;;
  "get-default-sink") echo "alsa_output.speakers" ;;
  "get-default-source") echo "alsa_input.array" ;;
  "get-source-volume @DEFAULT_SOURCE@") echo "Volume: front-left: 52429 /  80% / -5.8 dB" ;;
  "get-source-mute @DEFAULT_SOURCE@") echo "Mute: no" ;;
  "-f json list sources") echo '[{"name":"alsa_output.speakers.monitor","description":"Monitor of Built-in Audio","monitor_source":"alsa_output.speakers"},{"name":"alsa_input.array","description":"Built-in Audio Digital Microphone"},{"name":"alsa_input.usb","description":"Shure MV7 Mono"}]' ;;
  "-f json list sinks") echo '[{"name":"alsa_output.speakers","description":"Built-in Audio Analog Stereo","active_port":"analog-output-speaker"},{"name":"alsa_output.hdmi","description":"HDMI","active_port":"hdmi-output-0"}]' ;;
esac
exit 0
""")
    (stubs / "pactl").chmod(0o755)
    # A stand-in controller (src/gamepad.rs `stand_in`): nothing's connected until a step's "pad:on"
    # writes its list. Never the PC's own.
    pads = work / "pads"
    (pads / "power/event0").mkdir(parents=True)
    os.mkfifo(pads / "event0")
    (pads / "rumble").touch()
    (pads / "power/event0/capacity").write_text("80\n")
    (pads / "power/event0/status").write_text("Discharging\n")
    # A stand-in laptop for Settings → Power saving: three profiles, a battery that can stop charging at
    # 80%. Only stand-ins may be asked to change anything (a key gone astray must not dim the real screen).
    (stubs / "powerprofilesctl").write_text("""#!/bin/sh
[ "$1" = list ] && printf '  performance:\\n    CpuDriver:\\tamd_pstate\\n\\n* balanced:\\n    CpuDriver:\\tamd_pstate\\n\\n  power-saver:\\n    CpuDriver:\\tamd_pstate\\n'
exit 0
""")
    (stubs / "busctl").write_text("""#!/bin/sh
case "$*" in
  *EnumerateDevices*) echo 'ao 1 "/org/freedesktop/UPower/devices/battery_BAT0"' ;;
  *get-property*ChargeThreshold*) printf 'b true\\nb true\\nb false\\nu 80\\n' ;;
esac
exit 0
""")
    for tool in ("powerprofilesctl", "busctl"):
        (stubs / tool).chmod(0o755)
    # A stand-in Gamescope that takes everything, and a display that says it can (VRR, HDR): the Game
    # picture rows. It starts nothing: a game asked of it plays without it, as when the real one fails.
    (stubs / "gamescope").write_text("""#!/bin/sh
[ "$1" = --help ] || { echo "$@" >> "$HOME/gamescope.args"; exit 1; }
cat >&2 <<'HELP'
  -S, --scaler                   upscaler type (auto, integer, fit, fill, stretch)
  -F, --filter                   upscaler filter (linear, nearest, fsr, nis, pixel, sgsr)
  --sharpness, --fsr-sharpness   upscaler sharpness from 0 (max) to 20 (min)
  --hdr-enabled                  enable HDR output
  --framerate-limit              Set a simple framerate limit
  --adaptive-sync                Enable adaptive sync if available (variable rate refresh)
HELP
""")
    (stubs / "gamescope").chmod(0o755)
    edid = bytearray(256)
    edid[:8] = b"\x00\xff\xff\xff\xff\xff\xff\x00"
    edid[24] = 1
    edid[72:83] = bytes([0, 0, 0, 0xfd, 0, 48, 144, 30, 222, 60, 1])
    edid[128:136] = bytes([2, 3, 8, 0, 0xe3, 6, 5, 1])
    (work / "drm/card1-DP-1").mkdir(parents=True)
    (work / "drm/card1-DP-1/edid").write_bytes(edid)
    # Its own runtime folder (the command socket: never the real SwarmPlay's), pictures folder and
    # desktop (an X11 one: no GNOME helper, no session bus).
    (work / "run").mkdir(mode=0o700)
    env = {**os.environ, "DISPLAY": disp, "HOME": str(home), "PATH": f"{stubs}:{os.environ['PATH']}",
           "SWARMPLAY_PRETEND_VERSION": "1.3.0", "SWARMPLAY_BOOT_HOLD_MS": "6000",
           "XDG_RUNTIME_DIR": str(work / "run"), "XDG_PICTURES_DIR": str(work / "pictures"), "XDG_VIDEOS_DIR": str(work / "videos"), "XDG_CURRENT_DESKTOP": "XFCE",
           "SWARMPLAY_BLUETOOTH": str(bluetooth),
           "SWARMPLAY_DRM": str(work / "drm"), "SWARMPLAY_NO_PAD": "1", "SWARMPLAY_PADS": str(pads), "SWARMPLAY_REMOTE_DEMO": "1", "SWARMPLAY_DL_DEMO": "1"}
    # UI_MATRIX_PADS=1: controllers are read after all (stand-ins made with /dev/uinput, none of the PC's own in use).
    if os.environ.get("UI_MATRIX_PADS"):
        del env["SWARMPLAY_NO_PAD"], env["SWARMPLAY_PADS"]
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
    d = out / size
    d.mkdir(parents=True, exist_ok=True)
    # Stills can't show motion: the whole run as a video, from before the start-up animation (30 fps; frames to look at with
    # `ffmpeg -ss <s> -i run.mp4 -frames 1 x.png`).
    if video:
        rec = subprocess.Popen(["ffmpeg", "-loglevel", "error", "-y", "-f", "x11grab", "-framerate", "30", "-video_size", f"{w}x{h}",
                                "-i", disp, "-c:v", "libx264", "-preset", "ultrafast", "-crf", "30", "-threads", "2",
                                "-pix_fmt", "yuv420p", str(d / "run.mp4")], env=env, stdin=subprocess.PIPE)
        procs.append(rec)
    app = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=subprocess.STDOUT)
    procs.append(app)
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
        # UI_MATRIX_STEPS=00-boot,01-home,12-power: only these steps (to look at one screen quickly).
        only = set(filter(None, os.environ.get("UI_MATRIX_STEPS", "").split(",")))
        for name, keys in (ONBOARD_STEPS if onboard else STEPS):
            if only and name not in only:
                continue
            # Where each step starts in the video, in seconds.
            if video:
                with open(d / "steps.txt", "a") as f:
                    f.write(f"{time.time() - rec_from:.2f} {name}\n")
            for k in keys:
                if k.startswith("sleep:"):
                    time.sleep(float(k[6:]))
                    continue
                # The stand-in controller: on, a button (evdev code) down or up, an axis (code, value).
                if k.startswith("pad:"):
                    pad_step(pads, k[4:].split(":"))
                    time.sleep(0.1)
                    continue
                # A command, as a desktop shortcut would run it ({bin}: this launcher).
                # Keys to another window, by its title ("win:" alone: the launcher's again).
                if k.startswith("win:"):
                    # (A busy PC takes seconds to show it: keys sent before that would go to the launcher.)
                    found, until = [], time.time() + 20
                    while k[4:] and not found and time.time() < until:
                        found = run(["xdotool", "search", "--onlyvisible", "--name", k[4:]], env=env, capture_output=True, text=True).stdout.split()
                        if not found:
                            time.sleep(0.5)
                    win = found[-1] if found else ids[-1]
                    continue
                # Several keys at once, faster than a layer closes ("keys:Escape Escape").
                if k.startswith("keys:"):
                    run(["xdotool", "windowfocus", win], env=env)
                    run(["xdotool", "key", "--delay", "40", "--window", win, *k[5:].split()], env=env)
                    continue
                if k == "raise:":   # over the stand-in game: there's no window manager here to do it
                    run(["xdotool", "windowraise", win], env=env)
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
        # What the stand-in controller felt, a line each.
        shutil.copy(pads / "rumble", d / "rumble.txt")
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

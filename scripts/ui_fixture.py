"""Shared set-up for the scripts that drive the launcher on hidden displays
(record_demo.py, ui_matrix.py, ui_audit.py).

They run the real launcher with a throwaway home folder. These helpers keep that home in step
with the launcher: which cached files to seed, which background downloads to keep off, and an
installed game to show, since an empty Library opens on "No games installed yet".
"""

import json
import shutil
from pathlib import Path

# The collector's browser profiles hold live sockets and aren't the launcher's.
CACHE_SKIP = ("logs", "browser-profile", "rutracker-list-browser")

# Nothing may download or update in the background during a run.
NO_UPDATES = {"kyty_auto_update": False, "app_auto_update": False, "shad_auto_update": False}

# A real title (artwork comes from the seeded cache when it has it).
STAND_IN_ID = "PPSA21564"  # ASTRO BOT: in-game on Linux, so Home shows a green result


def seed_cache(home: Path) -> None:
    """Copy your launcher cache (catalogs, compatibility, thumbnails) into the throwaway home. The
    downloaded artwork (img/, gigabytes) is linked instead: two runs side by side (check.sh's
    English and Portuguese) would fill /tmp. Its files are named by their URL's hash, so a run can
    only add the same file the launcher itself would."""
    real = Path.home() / ".cache/swarmplay"
    # A machine still on a release from before the rename keeps it under the old name.
    if not real.exists():
        real = Path.home() / ".cache/azrak"
    if real.exists():
        shutil.copytree(real, home / ".cache/swarmplay", ignore=shutil.ignore_patterns(*CACHE_SKIP, "img"), dirs_exist_ok=True)
        if (real / "img").is_dir():
            (home / ".cache/swarmplay/img").symlink_to(real / "img")


def stand_in_game(games: Path, title_id: str = STAND_IN_ID, name: str = "ASTRO BOT") -> Path:
    """An inert installed game: real metadata and an eboot.bin that is not a program. Pair it
    with a stand-in emulator; nothing real is ever started."""
    game = games / f"{title_id}-app0"
    (game / "sce_sys").mkdir(parents=True, exist_ok=True)
    (game / "sce_sys/param.json").write_text(json.dumps(
        {"titleId": title_id, "localizedParameters": {"en-US": {"titleName": name}}}))
    (game / "eboot.bin").write_bytes(b"stand-in for UI scripts; not a program\n")
    return game


def install_game(games: Path, game: Path | None) -> None:
    """Show `game` (a real folder, linked read-only) or else a stand-in as installed."""
    games.mkdir(parents=True, exist_ok=True)
    if game:
        (games / game.name).symlink_to(game.resolve())
    else:
        stand_in_game(games)


def stand_in_network(tools: Path, stubs: Path, home: Path, new: bool = False) -> Path:
    """nmcli, bluetoothctl and rfkill (`tools`: scripts/ui_stubs) for a run, first in its PATH: they answer
    as the real ones do and remember what they're told in the throwaway home. A key that goes astray
    onto the Wi-Fi or Bluetooth switch must never reach the PC's own. `new`: nothing joined or paired yet.
    Returns the file that stands for the Bluetooth adapter (SWARMPLAY_BLUETOOTH)."""
    for tool in ("nmcli", "bluetoothctl"):
        shutil.copy2(tools / tool, stubs / tool)
    (stubs / "rfkill").write_text("#!/bin/sh\nexit 0\n")
    (stubs / "rfkill").chmod(0o755)
    bt = home / ".bt"
    bt.mkdir(parents=True)
    (bt / "adapter").touch()
    # A DualSense, connected, and headphones that are off.
    (bt / "paired").write_text("" if new else "A0:5A:5C:00:00:01\n70:5A:6F:00:00:02\n")
    (bt / "connected").write_text("" if new else "A0:5A:5C:00:00:01\n")
    if new:  # (Else the stand-in nmcli starts with one joined and one more saved.)
        (home / ".net").mkdir()
        for f in ("joined", "saved"):
            (home / ".net" / f).touch()
    return bt / "adapter"


def seed_downloads(home: Path, count: int = 3) -> None:
    """Paused downloads of real catalog games (from the seeded cache), so the Downloads page, the
    top bar's ring and Welcome's widget have something to show. Nothing starts: reopening never
    resumes a transfer, and sharing is off in the run's settings."""
    catalog = home / ".cache/swarmplay/catalog-rutracker.json"
    if not catalog.exists():
        return
    games = [g for g in json.loads(catalog.read_text()).get("games", [])
             if g.get("cover") and g.get("magnet", "").startswith("magnet:?xt=urn:btih:")][:count]
    jobs = []
    for i, game in enumerate(games):
        key = game["magnet"].split("btih:")[1].split("&")[0].lower()
        total = int(float(game.get("size_gb") or 10) * (1 << 30))
        jobs.append({
            "key": key, "topic": game["id"], "name": game["name"], "magnet": f"magnet:?xt=urn:btih:{key}",
            "folder": str(home / "Downloads/SwarmPlay" / key), "state": "Paused",
            "done": int(total * (0.72, 0.35, 0.08)[i % 3]), "total": total, "file_count": 1,
            "files": [], "error": "", "added": 1_700_000_000 + i,
        })
    store = home / ".config/swarmplay/transfers"
    store.mkdir(parents=True, exist_ok=True)
    (store / "jobs.json").write_text(json.dumps({"schema": 1, "jobs": jobs}))


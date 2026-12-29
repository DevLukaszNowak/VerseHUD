"""The helper that works together with a game. It is a separate program: the game keeps its overlay
when this window is closed. It lives in a folder which programs outside the sandbox can read, and
Steam from Flathub gets its own copy, because it cannot see ours."""
import json
import os
import shutil
import time
from pathlib import Path

from .paths import DATA, PROJECTS, RUNS, SHARE, write_text
from .steam import BOX

SOURCE = SHARE.parent / "helper"
CHOICE = DATA / "overlay"
PROFILES = DATA / "profiles.json"  # {place:app: project} for games with an overlay of their own
RUNNER = """#!/bin/sh
# Starts a game with the overlay chosen in VerseHUD: versehud-run COMMAND...
# While the game runs: versehud-run record 300 10 | hud | reset | stop
here=$(dirname "$(readlink -f "$0")")
data=$(dirname "$here")
case "$1" in
  record|hud|hud-on|hud-off|reset|stop|layout|animations) exec "$here/gop-capture" ctl "$@" ;;
  "") sed -n '2,3p' "$0"; exit 1 ;;
esac
# a game must start even when the overlay cannot
shown="$data/games/$SteamAppId"
[ -n "$SteamAppId" ] && [ -f "$shown/composition.json" ] || shown="$data/shown"
[ -f "$shown/composition.json" ] && "$here/gop-capture" list >/dev/null 2>&1 || exec "$@"
mkdir -p "$data/runs" "$data/play"
name=$(cat "$data/names/$SteamAppId" 2>/dev/null)
exec "$here/gop-capture" run --manual ${name:+--name "$name"} --hud "$shown" --state "$data/play" --dir "$data/runs" -- "$@"
"""


class Place:
    """A folder with the helper, the overlay to show, recorded runs and the state of running games."""

    def __init__(self, root):
        self.root, self.helper = root, root / "helper"

    def ready(self):
        return (self.helper / "versehud-run").exists() and (self.helper / "gop-capture").exists()

    def command(self):
        path = str(self.helper / "versehud-run")
        return f'"{path}"' if " " in path else path

    def prepare(self):
        """Unpacks the helper, or replaces the old one after an update of the application."""
        files = {p.relative_to(SOURCE): p for p in SOURCE.rglob("*") if p.is_file()}
        # one by one: a game that starts right now must always find the program
        for name, source in [*files.items(), (Path("versehud-run"), None)]:
            target = self.helper / name
            target.parent.mkdir(parents=True, exist_ok=True)
            fresh = target.with_name(f".{target.name}.new")
            if source:
                shutil.copyfile(source, fresh)
            else:
                fresh.write_text(RUNNER)
            os.chmod(fresh, 0o755)
            os.replace(fresh, target)
        for old in [p for p in self.helper.rglob("*") if p.is_file()]:
            if (name := old.relative_to(self.helper)) not in files and name.name != "versehud-run":
                old.unlink()

    def refresh(self):
        def same(file):
            copy = self.helper / file.relative_to(SOURCE)
            return copy.exists() and copy.read_bytes() == file.read_bytes()

        if self.helper.is_dir() and (not self.ready() or not all(same(f) for f in SOURCE.rglob("*") if f.is_file()) or (self.helper / "versehud-run").read_bytes() != RUNNER.encode()):
            self.prepare()

    def show(self, project, shown="shown"):
        """A running game takes the new overlay when composition.json changes, so that file goes last."""
        shown = self.root / shown
        shown.mkdir(parents=True, exist_ok=True)
        files = {p.relative_to(project) for p in project.rglob("*") if p.is_file()}
        for file in sorted(files, key=lambda p: p.name == "composition.json"):
            target = shown / file
            target.parent.mkdir(parents=True, exist_ok=True)
            fresh = target.with_name(f".{target.name}.new")
            shutil.copyfile(project / file, fresh)
            os.replace(fresh, target)
        for old in [p for p in shown.rglob("*") if p.is_file()]:
            if old.relative_to(shown) not in files:
                old.unlink()

    def name(self, games):
        """Names of {app: name}, under which runs are saved. Without them a game from Windows is only a file name."""
        folder = self.root / "names"
        folder.mkdir(parents=True, exist_ok=True)
        for app, name in games.items():
            file = folder / app
            if not file.exists() or file.read_text(encoding="utf-8") != name:
                write_text(file, name)

    def sessions(self):
        """[(age in seconds, state)] of games started with the helper, the newest first. Old ones are removed."""
        out = []
        for file in (self.root / "play").glob("*.json"):
            try:
                age, state = time.time() - file.stat().st_mtime, json.loads(file.read_text(encoding="utf-8"))
            except (OSError, ValueError):
                continue
            if age > 24 * 3600:
                file.unlink(missing_ok=True)
            else:
                out.append((age, {**state, "key": file.stem, "live": age < 5 and not state.get("ended")}))
        return sorted(out, key=lambda s: s[0])

    def order(self, session, command):
        write_text(self.root / "play" / f"{session}.cmd", command + "\n")

    def collect(self):
        """Runs recorded by the copy in another folder join the rest."""
        if self.root != DATA and not any(s["live"] and s.get("recording") is not None for _, s in self.sessions()):
            for file in (self.root / "runs").glob("*.gobench"):
                shutil.move(file, RUNS / file.name)


OWN = Place(DATA)
BOXED = Place(BOX / "data/versehud")


def available():
    return (SOURCE / "gop-capture").exists()


def places():
    return [p for p in (OWN, BOXED) if p.ready()]


def refresh():
    if available():
        # a helper that lost a file would stop games from starting
        for place in (OWN, BOXED):
            place.refresh()


def chosen():
    """The project games show, or None."""
    try:
        key = CHOICE.read_text(encoding="utf-8").strip()
    except OSError:
        return None
    return key if key and (PROJECTS / key / "composition.json").exists() else None


def use(project):
    write_text(CHOICE, project + "\n")
    publish()


def publish():
    """Hands the last saved state of the chosen projects over to games."""
    usual, own = chosen(), profiles()
    for place in places():
        if usual:
            place.show(PROJECTS / usual)
        mine = {k.split(":")[1]: v for k, v in own.items() if k.startswith("flatpak:" if place is BOXED else "native:")}
        for app, key in mine.items():
            place.show(PROJECTS / key, f"games/{app}")
        for old in (place.root / "games").glob("*"):
            if old.name not in mine:
                shutil.rmtree(old, ignore_errors=True)


def profiles():
    try:
        saved = json.loads(PROFILES.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    known = {p.parent.name for p in PROJECTS.glob("*/composition.json")}
    return {k: v for k, v in saved.items() if k.partition(":")[2].isdigit() and isinstance(v, str) and v in known} if isinstance(saved, dict) else {}


def set_profile(game, project):
    """`project` None: the game shows the usual overlay again."""
    own = profiles()
    try:
        json.loads(PROFILES.read_text(encoding="utf-8"))
    except FileNotFoundError:
        pass
    except ValueError:
        shutil.copyfile(PROFILES, PROFILES.with_suffix(".damaged"))
    own.pop(game, None)
    if project:
        own[game] = project
    write_text(PROFILES, json.dumps(own) + "\n")
    publish()

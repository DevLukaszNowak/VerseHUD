"""Where things are. The program itself is read only, everything of the user is in the data folder."""
import os
from pathlib import Path

APP_ID = "io.github.DevLukaszNowak.VerseHUD"
VERSION = "1.0.0"
HOME = Path.home()
SHARE = Path(os.environ.get("VERSEHUD_SHARE") or Path(__file__).resolve().parents[2] / "data")
SANDBOX = Path("/.flatpak-info").exists()


def _xdg(name, default):
    value = os.environ.get(name, "")
    return Path(value) if value.startswith("/") else HOME / default


CONFIG = _xdg("XDG_CONFIG_HOME", ".config") / "versehud"
DATA = _xdg("XDG_DATA_HOME", ".local/share") / "versehud"
PROJECTS, RUNS, COMPONENTS, TEMPLATES, PICTURES, TRASH, HELPER = (DATA / n for n in ("projects", "runs", "components", "templates", "pictures", "trash", "helper"))


def host_path(path):
    """The same file as programs outside the sandbox see it."""
    return Path(path)


def prepare():
    for folder in (CONFIG, PROJECTS, RUNS, COMPONENTS, TEMPLATES, PICTURES, TRASH):
        folder.mkdir(parents=True, exist_ok=True)


def short(path):
    text = str(path)
    return "~" + text[len(str(HOME)):] if text.startswith(str(HOME) + "/") else text


def write_text(path, text):
    """The old file stays whole until the new one is on disk."""
    fresh = path.with_name(f".{path.name}.new")
    fresh.write_text(text, encoding="utf-8")
    os.replace(fresh, path)

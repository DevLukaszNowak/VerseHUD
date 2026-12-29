"""Settings of the user, one small JSON file."""
import json

from . import lang
from .paths import CONFIG, write_text

FILE = CONFIG / "settings.json"
DEFAULTS = {
    "ready": False, "language": None, "theme": 0, "tint": 0, "text_size": 0, "studio": True, "examples": True, "hints": True,
    "hidden_hints": [], "space": {}, "size": [1440, 900], "project": "", "page": 1, "grid_size": 20, "snap": True, "background": "", "names": {}, "steam_wanted": {}, "record": [5.0, 15.0], "trims": {}, "shortcuts": False,
}


class Settings(dict):
    def __init__(self):
        super().__init__({k: (v.copy() if isinstance(v, (dict, list)) else v) for k, v in DEFAULTS.items()})
        try:
            saved = json.loads(FILE.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            saved = {}
        for key, value in saved.items() if isinstance(saved, dict) else []:
            if key in DEFAULTS and (DEFAULTS[key] is None or type(value) is type(DEFAULTS[key])):
                self[key] = value
        for key in ("size", "record"):
            if len(self[key]) != 2 or not all(type(v) in (int, float) and v >= 0 for v in self[key]):
                self[key] = DEFAULTS[key].copy()
        if self["page"] not in range(4):
            self["page"] = DEFAULTS["page"]
        if self["language"] not in lang.CODES:
            self["language"] = lang.of_system()

    def save(self):
        write_text(FILE, json.dumps(self, ensure_ascii=False, indent=1) + "\n")

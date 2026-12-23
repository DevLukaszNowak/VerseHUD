"""Projects of the user: folders with composition.json, pictures, and project.json with the name."""
import datetime
import json
import shutil
import unicodedata

from . import lang
from .paths import COMPONENTS, PROJECTS, SHARE, TRASH, write_text

EMPTY = {"format": "gop-composition", "version": [1, 0], "use": "hud", "canvas": {"size": [1920, 1080], "scaling": "height"},
         "tokens": {"accent": "#F2A541", "ink": "#10141CF2", "text": "#F9FAFC", "soft": "#C2CBD8", "ok": "#A5D479", "warn": "#FFB744", "bad": "#FF7264"}, "nodes": []}
SPOKEN = ("text", "name", "label", "title", "suffix", "prefix", "missing")


def slug(text):
    plain = unicodedata.normalize("NFKD", text.replace("ł", "l").replace("Ł", "L")).encode("ascii", "ignore").decode().lower()
    return "-".join("".join(c if c.isalnum() else " " for c in plain).split())[:48] or "project"


def words():
    if lang.code == "en":
        return {}
    return json.loads((SHARE / "templates/strings.json").read_text(encoding="utf-8")).get(lang.code, {})


def translate(document):
    """Texts of a ready made composition in the language of the program."""
    known = words()

    def walk(v, key=None):
        if isinstance(v, dict):
            return {k: walk(x, k) for k, x in v.items()}
        if isinstance(v, list):
            return [walk(x, key) for x in v]
        return known.get(v, v) if isinstance(v, str) and key in (*SPOKEN, "default", "group") else v

    return walk(document) if known else document


def template(id):
    if not id:
        return json.loads(json.dumps(EMPTY))
    folder = SHARE / "templates" / id
    document = translate(json.loads((folder / "composition.json").read_text(encoding="utf-8")))
    about = json.loads((folder / "template.json").read_text(encoding="utf-8"))
    document.setdefault("extensions", {})["versehud"] = {"template": id, "metrics": about["metrics"]}
    return document


def templates():
    """(id, name, description), the empty project first."""
    order = ["minimal-fps", "compact", "hardware-monitor", "advanced", "benchmark", "creator", "separate", "corners", "temperatures", "gauges"]
    out = [("", "Custom", lang.tr("An empty canvas."))]
    for id in order:
        about = json.loads((SHARE / "templates" / id / "template.json").read_text(encoding="utf-8"))
        out.append((id, about["name"][lang.code], about["about"][lang.code]))
    return out


class Projects:
    def path(self, key):
        return PROJECTS / key

    def info(self, key):
        try:
            return json.loads((self.path(key) / "project.json").read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return {}

    def name(self, key):
        return self.info(key).get("name") or key

    def note(self, key, **changes):
        write_text(self.path(key) / "project.json", json.dumps({**self.info(key), **changes}, ensure_ascii=False, indent=1) + "\n")

    def list(self):
        """Keys, the most recently saved first."""
        found = [p.parent for p in PROJECTS.glob("*/composition.json")]
        return [p.name for p in sorted(found, key=lambda p: -(p / "composition.json").stat().st_mtime)]

    def changed(self, key):
        d = datetime.datetime.fromtimestamp((self.path(key) / "composition.json").stat().st_mtime)
        return f"{d:%d.%m.%Y, %H:%M}" if lang.code == "pl" else f"{d:%Y-%m-%d, %H:%M}"

    def free(self, name):
        base, n = slug(name), 1
        key = base
        while self.path(key).exists():
            n += 1
            key = f"{base}-{n}"
        return key

    def free_name(self, name):
        taken, n, out = {self.name(k) for k in self.list()}, 1, name
        while out in taken:
            n += 1
            out = f"{name} {n}"
        return out

    def create(self, name, document, files=()):
        key = self.free(name)
        folder = self.path(key)
        folder.mkdir(parents=True)
        for id, source in dict(files).items():
            target = folder / document["assets"][id]["file"]
            target.parent.mkdir(exist_ok=True)
            shutil.copyfile(source, target)
        write_text(folder / "composition.json", json.dumps(document, ensure_ascii=False, indent=1) + "\n")
        self.note(key, name=name)
        return key

    def duplicate(self, key):
        name = self.free_name(self.name(key))
        fresh = self.free(name)
        shutil.copytree(self.path(key), self.path(fresh))
        self.note(fresh, name=name)
        return fresh

    def delete(self, key):
        """Moves the project to the trash folder."""
        target, n = TRASH / key, 1
        while target.exists():
            n += 1
            target = TRASH / f"{key}-{n}"
        shutil.move(self.path(key), target)


# --- own components: one file each, usable in every project

def components():
    out = []
    for file in sorted(COMPONENTS.glob("*.json")):
        try:
            data = json.loads(file.read_text(encoding="utf-8"))
            out.append((file.stem, data["name"], data["fragment"]))
        except (OSError, ValueError, KeyError):
            continue
    return out


def save_component(name, fragment):
    base, n = slug(name), 1
    while (file := COMPONENTS / (base + (f"-{n}" if n > 1 else "") + ".json")).exists():
        n += 1
    write_text(file, json.dumps({"name": name, "fragment": fragment}, ensure_ascii=False) + "\n")
    return file.stem

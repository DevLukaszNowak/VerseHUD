"""VerseHUD: starts the window and joins the screens with the engine."""
import argparse
import datetime
import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import slint

from . import capture, lang, portal, projects
from .analysis import Analysis
from .engine import EngineError, Studio
from .games import Games
from .graphic import GraphicStudio
from .guide import Guide
from .hud import HudEditor
from .lang import tr
from .paths import APP_ID, DATA, PROJECTS, SANDBOX, SHARE, VERSION, prepare, short, write_text
from .settings import Settings

HINTS = {
    ("basic", 0): "Click a run to make it A. “Compare with A” adds a second one. The button below opens the benchmark.",
    ("basic", 1): "Tick the readings you want to see. Drag the overlay on the picture or choose its place under “Look”.",
    ("basic", 2): "Drag across the chart to measure only a part of the run, for example without the menu. “Keep only this part” makes it permanent.",
    ("basic", 3): "Click a part of the picture to move or resize it. The numbers follow the range chosen in the benchmark.",
    ("studio", 0): "The square next to a run adds it to the comparison. Right click shows more actions.",
    ("studio", 1): "Drag a block from the library. Shift adds to the selection, Alt turns off snapping, Ctrl and the wheel zoom.",
    ("studio", 2): "Drag across the chart to choose a range. Results, stutters and the graphic are then counted for it. “Keep only this part” cuts off the menu for good.",
    ("studio", 3): "“Edit freely in the constructor” turns the graphic into a project where every line and number is an object.",
}
STRUCTS = ("Layer", "Block", "Mark", "Line", "Field", "Rule", "Param", "Template", "Option", "Selected", "Project", "Run", "Series", "Part", "Tick", "Spike", "Metric", "Sensor", "Format", "Game", "GuideBlock")
RECOVERY = DATA / "recovery.json"


class Program:
    def __init__(self, width=None, height=None, page=None):
        prepare()
        self.settings = Settings()
        lang.use(self.settings["language"])
        self.module = slint.load_file(SHARE / "ui")
        w, h = self.settings["size"]
        self.ui = self.module.Main(start_width=width or w, start_height=height or h)
        # structs live next to the component classes
        for name in STRUCTS:
            setattr(self.ui.__class__, name, getattr(self.module, name))
        self.app = app = self.ui.App
        app.version, app.folder, app.sandbox = VERSION, short(DATA), SANDBOX
        s = self.settings
        app.language, app.theme, app.tint, app.text_size = lang.CODES.index(s["language"]), s["theme"], s["tint"], s["text_size"]
        app.studio, app.examples, app.hints = s["studio"], s["examples"], s["hints"]
        self.default_space = {k: getattr(self.ui.Space, k) for k in self.space_names()}
        for k, v in s["space"].items():
            if k in self.default_space and type(v) is type(self.default_space[k]):
                setattr(self.ui.Space, k, v)
        self.show_look()
        self.fade, self.tidy, self.watch, self.keep = slint.Timer(), slint.Timer(), slint.Timer(), slint.Timer()
        self.after = None  # what to do when the question about unsaved changes is answered
        self.target = None
        self.quitting = False
        self.before = None  # the overlay that was open before a graphic
        self.library = projects.Projects()
        self.analysis = Analysis(self.ui, self.notify, s)
        self.hud = HudEditor(self.ui, self.notify, s)
        self.graphic = GraphicStudio(self.ui, self.notify, self.analysis, s)
        self.analysis.ask, self.analysis.changed = self.ask, self.graphic.sync
        self.analysis.listeners.append(lambda: self.hud.set_runs(self.analysis.runs))
        self.analysis.listeners.append(self.graphic.sync)
        self.hud.saved = self.hud_saved
        self.graphic.as_project = self.graphic_project
        for name in ("open_project", "project", "import_project", "create", "renamed", "answer", "changed_settings", "mode", "finish_welcome", "hide_hint", "reset_workspace", "copy_launch", "open_link", "back_to_hud", "quit", "page_opened"):
            setattr(app, name, getattr(self, "on_" + name))
        self.guide = Guide(self.ui)
        self.games = Games(self.ui, self.notify, s, self.library)
        self.games.results = self.analysis
        self.analysis.load()
        self.analysis.mark_changed = self.graphic.sync
        if len(self.analysis.runs) > 1 and self.analysis.main["example"]:
            self.compare_examples()
        self.hud.speak()
        self.graphic.speak()
        self.show_templates()
        self.show_projects()
        try:
            capture.refresh()
        except OSError:
            pass  # the old one keeps working
        app.page = page if page is not None else s["page"]
        self.start()
        self.watch.start(slint.TimerMode.Repeated, datetime.timedelta(seconds=4), self.look_around)

    # --- start

    def start(self):
        """The last project, or the welcome screen."""
        keys = self.library.list()
        key = self.settings["project"] if self.settings["project"] in keys else keys[0] if keys else None
        if not self.settings["ready"]:
            self.app.dialog = "welcome"
            self.app.template = 3
        rest = self.recovered(keys)
        if rest:
            self.target = rest
            self.app.target_name = self.library.name(rest["project"])
            self.app.dialog = "recover"
        if key:
            self.open(key)
        self.on_page_opened(self.app.page)

    @staticmethod
    def recovered(keys):
        try:
            rest = json.loads(RECOVERY.read_text(encoding="utf-8"))
            return rest if rest["project"] in keys else None
        except (OSError, ValueError, KeyError, TypeError):
            return None

    def compare_examples(self):
        a = self.analysis
        pair = [next((r for r in a.runs if r["path"].stem == name), None) for name in ("960x540-1", "960x540-disturbed")]
        if all(pair):
            a.main, a.other = pair
            a.show()

    def show_templates(self):
        self.app.templates = slint.ListModel([self.ui.Template(id=id, name=name, about=about, picture=picture) for (id, name, about), picture in zip(projects.templates(), self.pictures())])

    def pictures(self):
        """Every ready made layout over a game picture, drawn by the engine."""
        painter, out = Studio(), []
        for i, (id, _, _) in enumerate(projects.templates()):
            if not id:
                out.append(slint.Image())
                continue
            out.append(self.paint(painter, projects.template(id), {}, i, close=True))
        painter.close()
        return out

    def paint(self, painter, document, files, scene=0, size=(480, 270), close=False):
        document = json.loads(json.dumps(document))
        if close:
            # a smaller screen, so the overlay is large enough to be recognised
            document["canvas"]["size"] = [853, 480]
        if document.get("use") != "graphic":
            document["assets"] = {**document.get("assets", {}), "scene": {"file": "assets/scene.jpg"}}
            document["nodes"].insert(0, {"id": "scene", "type": "image", "asset": "scene", "size": document["canvas"]["size"], "fit": "cover", "z": -1000})
            files = {**files, "scene": str(SHARE / f"samples/small-{scene % 4 + 1}.jpg")}
        painter("compose", document=document, files=files)
        painter("script", path=str(SHARE / "samples/sensors.json"))
        painter("seek", ms=6200)
        w, h = document["canvas"]["size"]
        k = min(size[0] / w, size[1] / h)
        return painter.draw(max(1, round(w * k)), max(1, round(h * k)), whole=True)[2]

    def show_projects(self, only=None):
        """`only` redraws one picture, the rest is remembered."""
        painter, rows = None, []
        self.thumbs = getattr(self, "thumbs", {})
        for i, key in enumerate(self.library.list()):
            path = self.library.path(key)
            try:
                raw = json.loads((path / "composition.json").read_text(encoding="utf-8"))
                if key not in self.thumbs or key == only:
                    painter = painter or Studio()
                    files = {id: str(path / a["file"]) for id, a in raw.get("assets", {}).items()}
                    self.thumbs[key] = self.paint(painter, raw, files, sum(map(ord, key)))
                picture, use = self.thumbs[key], raw.get("use", "hud")
            except (OSError, ValueError, KeyError, EngineError):
                picture, use = slint.Image(), "damaged"
            rows.append(self.ui.Project(name=self.library.name(key), path=key, detail="", changed=self.library.changed(key), use=use, picture=picture))
        if painter:
            painter.close()
        self.app.projects = slint.ListModel(rows)

    # --- messages, look, language

    def notify(self, text, trouble=False):
        self.app.notice, self.app.trouble = text, trouble
        self.fade.start(slint.TimerMode.SingleShot, datetime.timedelta(seconds=8 if trouble else 4), lambda: setattr(self.app, "notice", ""))

    def show_look(self):
        app, theme = self.app, self.ui.Theme
        theme.scheme = {1: 0, 2: 1, 3: 2}.get(app.theme, 1 if app.system_dark else 0)
        theme.tint, theme.studio, theme.extra = app.tint, app.studio, app.text_size
        self.show_hint()

    def show_hint(self):
        key = ("studio" if self.app.studio else "basic", self.app.page)
        self.app.hint = "" if "/".join(map(str, key)) in self.settings["hidden_hints"] else tr(HINTS[key])

    def on_hide_hint(self):
        self.settings["hidden_hints"].append(f"{'studio' if self.app.studio else 'basic'}/{self.app.page}")
        self.show_hint()

    def on_changed_settings(self):
        app, s = self.app, self.settings
        language = lang.CODES[app.language]
        if app.hints and not s["hints"]:
            s["hidden_hints"] = []
        s.update(theme=app.theme, tint=app.tint, text_size=app.text_size, examples=app.examples, hints=app.hints)
        if language != s["language"]:
            s["language"] = language
            lang.use(language)
            self.analysis.speak()
            self.hud.speak()
            self.graphic.speak()
            self.show_templates()
            self.show_projects()
        self.analysis.load()
        self.show_look()
        self.save_settings()

    def on_mode(self, studio):
        self.app.studio = self.settings["studio"] = studio
        self.show_look()
        self.on_page_opened(self.app.page)
        self.save_settings()

    def space_names(self):
        return ["left", "right", "library", "inspector", "layers", "projects", "details", "queue", "runs", "results", "tracks", "spread", "parts", "output", "strip"]

    def on_reset_workspace(self):
        for k, v in self.default_space.items():
            setattr(self.ui.Space, k, v)
        self.notify(tr("The panels are back in their places"))

    def save_settings(self):
        self.settings["space"] = {k: getattr(self.ui.Space, k) for k in self.space_names()}
        self.settings["page"], self.settings["project"] = self.app.page, self.hud.key or ""
        if self.ui.w > 200:
            self.settings["size"] = [round(self.ui.w), round(self.ui.h)]
        try:
            self.settings.save()
        except OSError as e:
            self.notify(tr("The settings were not saved: {}", str(e)), True)

    def on_page_opened(self, page):
        if place := os.environ.get("VERSEHUD_PLACE"):
            Path(place).write_text(str(page))
        if self.graphic.visible != (page == 3):
            self.graphic.visible = page == 3
            if page == 3:
                self.graphic.sync()
        if page != 1 and self.app.page != 1 and self.ui.Hud.playing:
            self.hud.on_play()
        self.show_hint()

    # --- projects

    def open(self, key, document=None):
        try:
            self.hud.open(key, self.library.path(key), self.library.name(key), document)
        except (EngineError, OSError) as e:
            self.notify(tr("The project cannot be opened: {}", str(e)), True)
            return False
        self.app.current = key
        return True

    def leave(self, then):
        """Runs `then` now, or after the question about unsaved changes."""
        if self.hud.key and self.hud.g.dirty:
            self.after = then
            self.app.dialog = "leave"
        else:
            then()

    def on_open_project(self, key):
        def go():
            if self.open(key):
                self.app.page = 1
                self.on_page_opened(1)
                self.save_settings()

        if key == self.hud.key:
            self.app.page = 1
            self.on_page_opened(1)
        else:
            self.leave(go)

    def on_project(self, what, key):
        app = self.app
        if what in ("guide", "keys"):
            self.games.refresh_shortcuts()
            if what == "guide":
                self.guide.open(key)
            else:
                app.dialog = "keys"
        elif what == "welcome-guide":
            self.on_finish_welcome(guide=True)
        elif what in ("settings", "about"):
            app.dialog = what
        elif what == "capture":
            self.show_in_game()
        elif what == "new":
            app.new_name, app.template = self.library.free_name(tr("My overlay")), 0
            app.dialog = "new"
        elif what in ("rename", "delete"):
            self.ask(what, key, self.library.name(key))
        elif what == "duplicate":
            if key == self.hud.key and self.hud.g.dirty:
                self.hud.on_save()
            fresh = self.library.duplicate(key)
            self.show_projects()
            self.notify(tr("Created “{}”", self.library.name(fresh)))
        elif what == "export":
            self.export_project(key)

    def ask(self, what, key, name):
        self.target = (what, key)
        self.app.target, self.app.target_name = key, name
        self.app.dialog = "delete" if what.startswith("delete") else "rename"

    def on_renamed(self, name):
        name = name.strip()
        what, key = self.target
        self.app.dialog = ""
        if not name:
            return
        if what == "rename-run":
            self.analysis.rename(key, name)
            self.save_settings()
        else:
            self.library.note(key, name=name)
            if key == self.hud.key:
                self.hud.g.name = name
            self.show_projects()

    def on_answer(self, answer):
        dialog, self.app.dialog = self.app.dialog, ""
        if dialog == "leave":
            then, self.after = self.after, None
            if answer == "cancel":
                self.quitting = False
                return
            if answer == "save" and not self.hud.on_save():
                self.quitting = False
                return
            if answer == "discard":
                self.forget()
                # opening another project replaces the changes, quitting leaves them
                self.discarded = self.quitting
            if then:
                then()
        elif dialog == "delete" and answer == "delete":
            what, key = self.target
            if what == "delete-run":
                self.analysis.delete(key)
                return
            self.library.delete(key)
            if key == self.hud.key:
                keys = self.library.list()
                self.forget()
                if not keys:
                    keys = [self.library.create(tr("My overlay"), projects.template(""))]
                self.open(keys[0])
            self.show_projects()
        elif dialog == "recover":
            rest = self.target
            if answer == "restore":
                self.open(rest["project"], rest["document"])
                self.app.page = 1
                self.on_page_opened(1)
            self.forget()

    def on_create(self):
        name = self.app.new_name.strip() or tr("My overlay")
        id = projects.templates()[self.app.template][0]

        def go():
            self.make(name, id)

        self.app.dialog = ""
        self.leave(go)

    def make(self, name, template):
        key = self.library.create(self.library.free_name(name), projects.template(template))
        self.show_projects()
        if self.open(key):
            self.app.page = 1
            self.on_page_opened(1)
        self.save_settings()

    def on_finish_welcome(self, guide=False):
        again = self.settings["ready"]
        self.settings["ready"] = True
        self.app.dialog = ""
        id, name, _ = projects.templates()[self.app.template]

        def go():
            self.make(tr("My overlay") if not id else name, id)
            if guide:
                self.on_project("guide", "")

        self.leave(go) if again else go()

    def hud_saved(self):
        self.forget()
        if self.hud.g.dirty:
            return
        if self.hud.key in (capture.chosen(), *capture.profiles().values()):
            try:
                capture.publish()
            except OSError as e:
                self.notify(str(e), True)
        self.show_projects(self.hud.key)

    def graphic_project(self, name, save):
        def go():
            name_ = self.library.free_name(name)
            key = self.library.free(name_)
            path = PROJECTS / key
            try:
                save(path)
            except (EngineError, OSError) as e:
                self.notify(tr("The project was not saved: {}", str(e)), True)
                return
            self.library.note(key, name=name_)
            self.show_projects()
            before = self.hud.key
            if self.open(key):
                self.before = before
                self.app.page = 1
                self.on_page_opened(1)
                self.notify(tr("The graphic is a separate project now. “Back to the HUD” returns."))

        self.leave(go)

    def on_back_to_hud(self):
        """From a graphic opened in the constructor to the overlay that was there before."""
        keys = self.library.list()
        key = next((k for k in (self.before, capture.chosen(), *keys) if k in keys and self.games.hud(k)), None)
        self.on_open_project(key) if key else self.on_project("new", "")

    def on_import_project(self):
        def take(paths):
            key = None
            for p in paths:
                try:
                    made = self.hud.engine("unpack", **{"from": str(p), "to": str(PROJECTS)})
                    key = Path(made["path"]).name
                    self.library.note(key, name=self.library.free_name(made["title"] or p.stem))
                except EngineError as e:
                    self.notify(tr("{} is not a valid project: {}", p.name, str(e)), True)
            self.show_projects()
            if key:
                self.notify(tr("Added “{}”", self.library.name(key)))
                self.on_open_project(key)

        portal.choose(take, self.hud.no_dialog, title=tr("Open a project"), patterns=("*.gopkg",), label=tr("VerseHUD projects"), many=True)

    def export_project(self, key):
        if key == self.hud.key and self.hud.g.dirty and not self.hud.on_save():
            return
        name = self.library.name(key)

        def take(paths):
            target = DATA / ".export.gopkg"
            target.unlink(missing_ok=True)
            try:
                self.hud.engine("package", **{"from": str(self.library.path(key)), "to": str(target), "title": name, "author": "", "license": "", "description": ""})
                paths[0].write_bytes(target.read_bytes())
                self.notify(tr("Saved {}", paths[0].name))
            except (EngineError, OSError) as e:
                self.notify(tr("The file was not saved: {}", str(e)), True)
            target.unlink(missing_ok=True)

        portal.choose(take, self.hud.no_dialog, title=tr("Share the project"), name=f"{projects.slug(name)}.gopkg", patterns=("*.gopkg",), label=tr("VerseHUD projects"), save=True)

    # --- the helper for games

    def show_in_game(self):
        """From the constructor it is about the overlay on the canvas, so its last changes go too."""
        here = self.app.page == 1 and self.hud.key and not self.hud.g.graphic
        if here and self.hud.g.dirty and not self.hud.on_save():
            return
        self.app.dialog = "capture"
        self.games.open(self.hud.key if here else None)

    def on_open_link(self, url):
        try:
            subprocess.Popen(["xdg-open", url])
        except OSError:
            self.notify(url, True)

    def on_copy_launch(self):
        self.notify(tr("Copied"))

    # --- while it runs

    def look_around(self):
        """New runs written by the helper, and a copy of unsaved work."""
        self.games.refresh_shortcuts()
        if self.hud.gesture is None:
            self.games.look_around()
            self.analysis.load()
            if self.hud.key and self.hud.g.dirty:
                write_text(RECOVERY, json.dumps({"project": self.hud.key, "document": self.hud.engine("document")}))
            elif RECOVERY.exists() and self.app.dialog != "recover":
                self.forget()

    @staticmethod
    def forget():
        RECOVERY.unlink(missing_ok=True)

    def on_quit(self):
        self.quitting = True
        self.leave(self.ui.hide)

    def run(self):
        self.discarded = False
        while True:
            self.ui.show()
            slint.run_event_loop()
            # closed by the window manager: the question still has to be asked
            if self.hud.key and self.hud.g.dirty and not self.discarded and self.app.dialog != "recover":
                self.quitting = True
                self.after = self.ui.hide
                self.app.dialog = "leave"
                continue
            break
        self.games.close()
        self.save_settings()
        if self.app.dialog != "recover":
            self.forget()


def options():
    p = argparse.ArgumentParser(prog="versehud", description="Overlay constructor and benchmark analysis for games on Linux")
    p.add_argument("--size", metavar="WxH", help="size of the window")
    p.add_argument("--page", type=int, choices=range(4), help="0 overview, 1 HUD, 2 analysis, 3 graphics")
    p.add_argument("--gpu", action="store_true", help="draw the window with the graphics card")
    p.add_argument("--live", action="store_true", help="reopen the window after every saved .slint file, for work on the look")
    p.add_argument("--version", action="version", version=f"VerseHUD {VERSION}")
    return p.parse_args()


def follow(arguments):
    """Reopens the program after every saved change of the look. A file with an error only prints it."""
    arguments.remove("--live")
    place = Path(tempfile.mkdtemp()) / "page"
    env = {**os.environ, "VERSEHUD_PLACE": str(place)}
    child, seen = None, 0
    while True:
        now = max(p.stat().st_mtime_ns for p in (SHARE / "ui").rglob("*") if p.is_file())
        if now != seen:
            seen = now
            try:
                slint.load_file(SHARE / "ui", quiet=True)
            except slint.CompileError as e:
                print("The file has an error, the window stays as it was:", *map(str, e.diagnostics[:5]), sep="\n  ", flush=True)
                continue
            again = ["--page", place.read_text()] if place.exists() else []
            old, child = child, subprocess.Popen([sys.executable, "-m", "versehud", *arguments, *again], env=env)
            if old:
                old.terminate()
                old.wait()
        if child and child.poll() is not None:
            return child.returncode
        time.sleep(0.3)


def main():
    o = options()
    os.environ.setdefault("SLINT_BACKEND", "winit-femtovg" if o.gpu else "winit-software")
    slint.set_xdg_app_id(APP_ID)
    if o.live:
        return follow(sys.argv[1:])
    w, h = map(int, o.size.split("x")) if o.size else (None, None)
    Program(w, h, o.page).run()
    return 0

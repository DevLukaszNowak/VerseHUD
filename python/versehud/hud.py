"""HUD editor: turns gestures and field edits into engine commands and shows the result."""
import datetime
import json
import os
import shutil
from pathlib import Path

import slint

from . import inspector, portal, projects, sources
from .engine import EngineError, Studio
from .inspector import ANCHORS, KINDS, Form
from .lang import tr
from .paths import DATA, PICTURES, SHARE
from .text import color, number, value

# names of steps given by the engine
STEPS = {
    "property": "a property", "set property": "a property", "clear property": "a property", "add": "adding", "paste": "pasting", "remove": "deleting", "duplicate": "duplicating", "move": "moving", "resize": "resizing",
    "align": "aligning", "reorder": "order of layers", "group": "grouping", "split": "taking apart", "restyle": "the look", "lock": "locking", "hide": "visibility", "grid": "the grid", "guides": "guides", "layout": "the layout",
    "paste style": "the look", "create component": "a component", "detach": "detaching", "set token": "colours", "import component": "a component", "main": "the look", "readings": "readings", "canvas": "canvas size",
}
SCENES = [("scene-1.jpg", "SuperTuxKart, desert"), ("scene-2.jpg", "SuperTuxKart, beach"), ("scene-3.jpg", "SuperTuxKart, jungle"), ("scene-4.jpg", "SuperTuxKart, pyramids"), ("", "Plain grey")]

SCALED = ("instance", "group", "repeat", "container")  # resizing them resizes what is inside


def update(model, rows):
    """Changes only the rows that differ, so a control being dragged or typed in stays alive."""
    for i, row in enumerate(rows):
        if i >= len(model):
            model.append(row)
        elif model[i] != row:
            model[i] = row
    while len(model) > len(rows):
        del model[len(model) - 1]


class HudEditor:
    def __init__(self, ui, notify, settings):
        self.ui, self.g, self.notify, self.settings = ui, ui.Hud, notify, settings
        self.engine = Studio()
        self.key, self.selected, self.closed, self.nodes, self.state = None, [], set(), [], {"guides": None, "tokens": None}
        self.gesture, self.serial = None, 0
        self.scale = 0.5
        self.waiting = None
        self.lift = None
        self.later, self.settled, self.player, self.sensor = slint.Timer(), slint.Timer(), slint.Timer(), slint.Timer()
        self.setters, self.rules = {}, []
        self.icons = self.engine("icons")
        g = self.g
        self.models = {name: slint.ListModel([]) for name in ("layers", "data_fields", "look_fields", "motion_fields", "rules", "params")}
        for name, model in self.models.items():
            setattr(g, name, model)
        for name in ("view", "press", "point", "drag", "stretch", "marquee", "release", "select", "select_all", "clear_selection", "nudge", "insert", "command", "toggle", "number", "words",
                     "pick_anchor", "edit", "edit_color", "rule", "rule_color", "rule_code", "searched", "insert_own", "remove_own", "insert_image", "show_param", "main", "main_color", "main_words",
                     "use_template", "add_background", "set_background", "set_data", "seek", "play", "guide", "save"):
            setattr(g, name, getattr(self, "on_" + name))
        g.grid_size, g.snap = settings["grid_size"], settings["snap"]
        self.runs = []

    # --- loading

    def speak(self):
        """Everything that depends on the language."""
        g = self.g
        g.sources = slint.ListModel(sources.names())
        g.rule_ops = slint.ListModel([tr(n) for n in inspector.OP_NAMES])
        g.rule_effects = slint.ListModel([tr(n) for n in inspector.EFFECTS])
        self.library()
        self.list_backgrounds()
        self.list_data()
        if self.key:
            self.refresh()

    def set_runs(self, runs):
        self.runs = runs
        self.list_data()

    def list_data(self):
        """Samples, this computer now, then recorded runs."""
        now = self.data[self.g.data_index][1] if getattr(self, "data", None) else "sample"
        self.data = [(tr("Sample data"), "sample", None), (tr("This computer, live"), "live", None), *[(r["name"], r["key"], r["path"]) for r in self.runs]]
        self.g.data_names = slint.ListModel([d[0] for d in self.data])
        self.g.data_index = next((i for i, d in enumerate(self.data) if d[1] == now), 0)

    def list_backgrounds(self):
        own = sorted(p for p in PICTURES.glob("*") if p.suffix.lower() in (".png", ".jpg", ".jpeg"))
        self.backgrounds = [(p.stem, p) for p in own] + [(tr(name), SHARE / "samples" / file if file else None) for file, name in SCENES]
        self.g.backgrounds = slint.ListModel([name for name, _ in self.backgrounds])
        at = next((i for i, b in enumerate(self.backgrounds) if b[1] and b[1].name == self.settings["background"]), len(own))
        self.on_set_background(at)

    def open(self, key, path, name, document=None):
        """`document` is a newer state than the saved one, kept after a crash."""
        if self.g.playing:
            self.on_play()
        self.engine("open", path=str(path))
        if document:
            self.engine("replace", document=document)
        self.key, self.path = key, Path(path)
        self.g.name = name
        self.selected, self.closed = [], set()
        raw = self.engine("document")
        self.g.graphic = raw.get("use") == "graphic"
        self.g.grid = bool(((raw.get("editor") or {}).get("grid") or {}).get("enabled"))
        self.on_set_data(self.g.data_index if self.data[self.g.data_index][1] != "sample" else 0)
        self.closed = {n["id"] for n in self.engine("state")["nodes"] if n["children"] and n["depth"] > 0}
        self.refresh()

    def library(self):
        """Thumbnails are drawn by the engine from the same data the canvas uses."""
        whole = json.loads((SHARE / "library/composition.json").read_text(encoding="utf-8"))
        whole = projects.translate(whole)
        words = projects.words()
        single = [sources.block(key, words.get(caption, caption)) for key, caption in sources.SINGLE.items()]
        whole["nodes"] = [*single, sources.cores(min(os.cpu_count() or 8, 64)), *whole["nodes"]]
        folder = DATA / ".library"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "composition.json").write_text(json.dumps(whole), encoding="utf-8")
        listed = self.engine("library", path=str(folder))
        shelf, self.blocks = Studio(), []
        shelf("script", path=str(SHARE / "samples/sensors.json"))
        shelf("seek", ms=6200)
        for e, node in zip(listed, whole["nodes"]):
            shelf("compose", document={**whole, "nodes": [node]}, files={})
            self.blocks.append(self.ui.Block(id=e["id"], name=e["name"], group=e["group"] or "", picture=shelf.draw(1440, 810)[2]))
        self.own = []
        for id, name, fragment in projects.components():
            try:
                shelf("compose", document=projects.template(""), files={})
                made = shelf("component-import", fragment=fragment)
                shelf("instance", component=made, name=name, at=[100, 100])
                self.own.append(self.ui.Block(id=id, name=name, group="", picture=shelf.draw(1440, 810)[2]))
            except EngineError:
                continue
        shelf.close()
        self.g.own = slint.ListModel(self.own)
        self.on_searched()

    def on_searched(self):
        wanted = self.g.search.strip().lower()
        shelves = list(dict.fromkeys(b.group for b in self.blocks))
        names = [tr("Everything"), *shelves]
        if list(self.g.shelves) != names:
            self.g.shelves = slint.ListModel(names)
        only = shelves[self.g.shelf - 1] if 0 < self.g.shelf <= len(shelves) else None
        self.g.blocks = slint.ListModel([b for b in self.blocks if (only is None or b.group == only) and (wanted in b.name.lower() or wanted in b.group.lower())])

    def on_set_background(self, i):
        path = self.backgrounds[i][1]
        self.game = str(path) if path else None
        try:
            self.original = slint.Image.load_from_path(self.game) if self.game else slint.Image()
        except Exception:
            self.notify(tr("This picture cannot be opened"), True)
            self.game, self.original = None, slint.Image()
        self.g.background = self.original
        self.g.background_index = i
        if path:
            self.settings["background"] = path.name
        self.sharpen()

    def on_add_background(self):
        def take(paths):
            for p in paths:
                target = PICTURES / p.name
                shutil.copyfile(p, target)
            self.settings["background"] = target.name
            self.list_backgrounds()

        portal.choose(take, self.no_dialog, title=tr("Picture under the overlay"), patterns=("*.png", "*.jpg", "*.jpeg"), label=tr("Pictures"), many=True)

    def no_dialog(self, reason):
        self.notify(tr("The system has no file dialog ({})", reason), True)

    def sharpen(self):
        """The game picture in the exact size of the canvas: drawn once, copied on every move."""
        if self.game is None:
            return
        page = [self.g.width, self.g.height]
        w, h = (round(v * self.scale) for v in page)
        if w * h > 9_000_000:
            self.g.background = self.original
            return
        painter = Studio()
        painter("compose", files={"obraz": self.game}, document={
            "format": "gop-composition", "version": [1, 0], "use": "graphic", "canvas": {"size": page, "scaling": "fit"}, "assets": {"obraz": {"file": "assets/obraz"}},
            "nodes": [{"id": "obraz", "type": "image", "asset": "obraz", "size": page, "fit": "cover"}]})
        self.g.background = painter.draw(w, h, whole=True)[2]
        painter.close()

    def on_set_data(self, i):
        name, key, path = self.data[i]
        self.sensor.stop()
        self.g.data_index, self.g.demo = i, key == "sample"
        if key == "live":
            self.engine("live")
            self.g.length = 1
            self.measure()
            self.sensor.start(slint.TimerMode.Repeated, datetime.timedelta(seconds=1), self.measure)
            return
        if key == "sample":
            info = self.engine("script", path=str(SHARE / "samples/sensors.json"))
        else:
            self.engine("session", key=key, path=str(path), reload=True)
            info = self.engine("feed", ids=[key])
        self.g.length = max(1, info["length_ms"])
        self.on_seek(min(6200, info["length_ms"] * 0.4))

    def measure(self):
        """One reading of the sensors of this computer."""
        if self.gesture is not None:
            return
        self.g.length = max(1, self.engine("sample")["length_ms"])
        self.show_time(self.g.length)
        self.redraw()
        if len(self.selected) == 1:
            self.show_live(self.selected[0])

    # --- picture

    def on_view(self, scale):
        if scale != self.scale:
            self.scale = scale
            self.settled.start(slint.TimerMode.SingleShot, datetime.timedelta(milliseconds=90), self.sharpen)
        self.redraw()

    def redraw(self):
        w, h = round(self.g.width * self.scale), round(self.g.height * self.scale)
        try:
            image = self.engine.draw(max(1, w), max(1, h))
        except EngineError as e:
            self.notify(self.explain(str(e)), True)
            return
        if image:
            x, y, picture = image
            s = self.scale
            self.g.picture = picture
            self.g.picture_at = self.ui.Mark(x=x / s, y=y / s, w=picture.width / s, h=picture.height / s)

    # --- state after every change

    def refresh(self, tree=True):
        state = self.engine("state")
        self.state = state
        self.nodes = state["nodes"]
        self.by_id = {n["id"]: n for n in self.nodes}
        self.selected = [s for s in self.selected if s in self.by_id]
        g = self.g
        g.width, g.height = state["canvas"]
        g.dirty = state["dirty"]
        g.undo = self.step_name(state["undo"])
        g.redo = self.step_name(state["redo"])
        if tree:
            self.fill_layers()
        lines = state["guides"] or {}
        g.guides = slint.ListModel([self.ui.Line(vertical=v, at=at) for v, k in ((True, "x"), (False, "y")) for at in lines.get(k, [])])
        self.show_selection()
        self.show_main()
        self.redraw()
        self.settled.start(slint.TimerMode.SingleShot, datetime.timedelta(milliseconds=350), self.count_cost)

    def count_cost(self):
        """A game takes one picture of limited size: warn before it refuses the overlay."""
        self.g.cost = ""
        if self.g.graphic or not self.nodes:
            return
        try:
            cost = self.engine("check")
            if not cost["fits"]:
                self.g.cost = tr("Too spread out for a game: {} × {} px, the limit is {} million pixels.", *cost["size"], number(cost["limit"] / 1e6, 1))
        except EngineError as e:
            self.g.cost = self.explain(str(e))

    @staticmethod
    def step_name(name):
        return tr(STEPS.get(name, name)) if name else ""

    def fill_layers(self):
        rows, hidden_below = [], None
        for n in self.nodes:
            if hidden_below is not None and n["depth"] > hidden_below:
                continue
            hidden_below = None
            is_open = n["id"] not in self.closed
            if n["children"] and not is_open:
                hidden_below = n["depth"]
            rows.append(self.ui.Layer(id=n["id"], name=n["name"], kind=n["type"], depth=n["depth"], children=n["children"],
                                      open=is_open, locked=n["locked"], hidden=n["hidden"], selected=n["id"] in self.selected))
        update(self.models["layers"], rows)

    def rect(self, id):
        return self.by_id[id]["rect"]

    def show_selection(self):
        g, mark = self.g, self.ui.Mark
        rects = [r for r in map(self.rect, self.selected) if r]
        g.count = len(rects)
        g.marks = slint.ListModel([mark(x=r[0], y=r[1], w=r[2], h=r[3]) for r in rects])
        if rects:
            x, y = min(r[0] for r in rects), min(r[1] for r in rects)
            g.frame = mark(x=x, y=y, w=max(r[0] + r[2] for r in rects) - x, h=max(r[1] + r[3] for r in rects) - y)
        if len(self.selected) == 1:
            self.show_item(self.selected[0])
        else:
            g.resizable = False
            g.item = self.ui.Selected(name=tr("Selected: {}", len(self.selected)) if self.selected else "")
            for name in ("data_fields", "look_fields", "motion_fields", "rules"):
                update(self.models[name], [])

    def show_item(self, id):
        n = self.engine("node", id=id)
        r = self.rect(id) or [0, 0, 0, 0]
        kind, size = n["type"], n.get("size", [0, 0])
        locked = (n.get("editor") or {}).get("locked", False)
        self.g.resizable = not locked
        self.g.item = self.ui.Selected(
            id=id, name=n.get("name", id), kind=tr(KINDS.get(kind, kind)), x=round(r[0]), y=round(r[1]), w=round(r[2]), h=round(r[3]),
            auto_w=size[0] == "auto" and kind not in SCALED, auto_h=len(size) > 1 and size[1] == "auto" and kind not in SCALED, opacity=round((n.get("opacity", 1) if isinstance(n.get("opacity", 1), (int, float)) else 1) * 100),
            anchor=ANCHORS.index(n.get("anchor", "top-left")), locked=locked, component=self.component_name(n["component"]) if kind == "instance" else "", changed=bool(n.get("overrides")), live="",
        )
        self.setters = {}
        forms = [Form(self.ui, n, self.state, self.icons) for _ in range(3)]
        for name, form in (("data_fields", forms[0].data()), ("look_fields", forms[1].look()), ("motion_fields", forms[2].motion())):
            update(self.models[name], form.rows)
            self.setters.update(form.setters)
        self.fields = {f.key: f for form in forms for f in form.rows}
        self.rules = self.engine("rules-of", id=id)
        update(self.models["rules"], [inspector.read_rule(self.ui, r, forms[0]) for r in self.rules])

    def show_live(self, id):
        pass

    # --- selection

    def hit(self, x, y):
        """Topmost top level object, or a deeper one when its parent is already selected."""
        best = None
        for n in self.nodes:
            r = n["rect"]
            if not r or n["hidden"] or n["locked"] or not (r[0] <= x <= r[0] + r[2] and r[1] <= y <= r[1] + r[3]):
                continue
            if n["depth"] == 0:
                if best is not None:
                    break
                best = n
            elif n["id"] in self.selected:
                return n
        return best

    def on_point(self, x, y):
        n = self.hit(x, y)
        r = n["rect"] if n else [0, 0, 0, 0]
        now = self.g.hover
        if (now.x, now.y, now.w, now.h) != tuple(r):
            self.g.hover = self.ui.Mark(x=r[0], y=r[1], w=r[2], h=r[3])

    def on_press(self, x, y, add):
        self.on_point(x, y)
        n = self.hit(x, y)
        if n is None:
            if not add:
                self.on_clear_selection()
            return
        if n["id"] not in self.selected:
            self.on_select(n["id"], add)
        elif add:
            self.on_select(n["id"], True)

    def on_select(self, id, add):
        if add:
            self.selected = [s for s in self.selected if s != id] if id in self.selected else [*self.selected, id]
        else:
            self.selected = [id]
        self.fill_layers()
        self.show_selection()

    def on_select_all(self):
        self.selected = [n["id"] for n in self.nodes if n["depth"] == 0 and n["rect"] and not n["locked"]]
        self.fill_layers()
        self.show_selection()

    def on_clear_selection(self):
        if self.selected:
            self.selected = []
            self.fill_layers()
            self.show_selection()

    def on_marquee(self, x, y, w, h, add):
        found = [n["id"] for n in self.nodes if n["depth"] == 0 and n["rect"] and not n["locked"] and not n["hidden"]
                 and n["rect"][0] < x + w and n["rect"][0] + n["rect"][2] > x and n["rect"][1] < y + h and n["rect"][1] + n["rect"][3] > y]
        self.selected = list(dict.fromkeys([*(self.selected if add else []), *found]))
        self.fill_layers()
        self.show_selection()

    # --- gestures: only the newest pointer position is worth drawing

    def begin(self):
        if self.gesture is None:
            self.serial += 1
            self.gesture = self.serial
        return self.gesture

    def soon(self, work):
        fresh = self.waiting is None
        self.waiting = work
        if fresh:
            self.later.start(slint.TimerMode.SingleShot, datetime.timedelta(milliseconds=0), self.flush)

    def flush(self):
        work, self.waiting = self.waiting, None
        if work:
            self.do(work)

    def do(self, work):
        try:
            return work()
        except EngineError as e:
            self.notify(self.explain(str(e)), True)

    @staticmethod
    def explain(message):
        known = {"object is not visible": "The object is not visible now", "nothing selected": "Nothing selected", "clipboard is empty": "The clipboard is empty", "node is locked": "The object is locked",
                 "only PNG and JPEG pictures are supported": "Only PNG and JPEG pictures can be used", "expected an instance": "Select a component first"}
        if "rule sets a property" in message:
            return tr("This object has no colour of its own. Choose another effect.")
        return tr(known[message]) if message in known else tr("Not possible: {}", message)

    def on_drag(self, dx, dy, free):
        ids, gesture = list(self.selected), self.begin()
        if not ids:
            return
        if self.lift is None and not self.pick_up(ids, gesture):
            return

        def work():
            reply = self.engine("move", ids=ids, by=[dx, dy], gesture=gesture, snap=self.g.snap and not free, tolerance=6 / max(self.g.zoom, 0.05), **{"try": True})
            self.g.lines = slint.ListModel([self.ui.Line(vertical=a == 0, at=at) for a, at in reply["lines"]])
            self.glide(*reply.get("by", (0, 0)))

        self.soon(work)

    def pick_up(self, ids, gesture):
        """Splits the picture in two, so that a drag moves an image instead of drawing the HUD again."""
        if all(self.by_id[i]["locked"] or not self.rect(i) for i in ids):
            return False
        page = round(self.g.width * self.scale), round(self.g.height * self.scale)
        # from here every step counts from the positions the gesture started at
        self.engine("move", ids=ids, by=[0, 0], gesture=gesture, **{"try": True})
        ids = [i for i in ids if not self.by_id[i]["locked"] and self.rect(i)]
        self.lift = {"ids": ids, "gesture": gesture, "by": (0, 0), "picture": None, "frame": self.g.frame, "marks": list(self.g.marks), "item": self.g.item}
        if all(self.by_id[i]["depth"] == 0 for i in ids):
            self.engine("part", ids=ids, only=True)
            self.lift["picture"] = self.engine.draw(*page)
            self.engine("part", ids=ids, only=False)
            self.redraw()
            self.engine("part")
        self.glide(0, 0)
        return True

    def glide(self, dx, dy):
        lift, mark, g = self.lift, self.ui.Mark, self.g
        lift["by"] = dx, dy
        move = lambda m: mark(x=m.x + dx, y=m.y + dy, w=m.w, h=m.h)
        if lift["picture"]:
            x, y, picture = lift["picture"]
            s = self.scale
            g.lifted = picture
            g.lifted_at = mark(x=x / s + dx, y=y / s + dy, w=picture.width / s, h=picture.height / s)
        else:
            # an object inside a panel: its surroundings change with it
            self.engine("move", ids=lift["ids"], by=[dx, dy], gesture=lift["gesture"])
            self.redraw()
        g.frame = move(lift["frame"])
        g.marks = slint.ListModel([move(m) for m in lift["marks"]])
        item = lift["item"]
        old = item.x, item.y
        item.x, item.y = round(old[0] + dx), round(old[1] + dy)
        g.item = item
        item.x, item.y = old

    def put_down(self):
        lift, self.lift = self.lift, None
        if any(lift["by"]):
            self.do(lambda: self.engine("move", ids=lift["ids"], by=list(lift["by"]), gesture=lift["gesture"]))
        self.engine("part")
        self.refresh(tree=False)
        self.g.lifted_at = self.ui.Mark()

    def on_stretch(self, hx, hy, dx, dy, ratio):
        id, gesture = self.selected[0], self.begin()

        def work():
            self.engine("resize", id=id, handle=[hx, hy], by=[dx, dy], gesture=gesture, ratio=ratio)
            self.refresh(tree=False)

        self.soon(work)

    def on_release(self):
        self.flush()
        if self.lift is not None:
            self.put_down()
        if self.gesture is not None:
            self.gesture = None
            self.g.lines = slint.ListModel([])
            self.fill_layers()

    def on_nudge(self, dx, dy):
        if self.selected:
            self.serial += 1
            self.do(lambda: self.engine("move", ids=self.selected, by=[dx, dy], gesture=self.serial))
            self.refresh(tree=False)

    # --- commands

    def run(self, do, **arguments):
        reply = self.do(lambda: self.engine(do, **arguments))
        self.refresh()
        return reply

    def spot(self, x, y):
        return [x, y] if x >= 0 else [self.g.width * 0.4, self.g.height * 0.3]

    def chosen(self, made):
        if made:
            self.selected = made if isinstance(made, list) else [made]
            self.refresh()

    def on_insert(self, id, x, y):
        self.chosen(self.run("insert", id=id, at=self.spot(x, y)))

    def on_insert_own(self, id, x, y):
        _, name, fragment = next(c for c in projects.components() if c[0] == id)
        made = self.do(lambda: self.engine("component-import", fragment=fragment))
        if made:
            self.chosen(self.run("instance", component=made, name=name, at=self.spot(x, y)))

    def on_remove_own(self, id):
        shutil.move(projects.COMPONENTS / f"{id}.json", projects.TRASH / f"{id}.json")
        self.own = [b for b in self.own if b.id != id]
        self.g.own = slint.ListModel(self.own)
        self.notify(tr("Moved to the trash folder. Projects that use it keep their copy."))

    def on_insert_image(self):
        def take(paths):
            try:
                picture = slint.Image.load_from_path(paths[0])
                k = min(1, 400 / max(picture.width, picture.height, 1))
                size = [max(1, round(picture.width * k)), max(1, round(picture.height * k))]
            except Exception:
                size = [200, 200]
            self.chosen(self.run("image", path=str(paths[0]), name=paths[0].stem, size=size, at=self.spot(-1, -1)))

        portal.choose(take, self.no_dialog, title=tr("Picture for the overlay"), patterns=("*.png", "*.jpg", "*.jpeg"), label=tr("Pictures"))

    def export_png(self):
        """The overlay alone, on a transparent background."""
        def take(paths):
            target = DATA / ".export.png"
            try:
                self.engine("export", path=str(target), width=round(self.g.width), height=round(self.g.height))
                shutil.copyfile(target, paths[0])
                self.notify(tr("Saved {}", paths[0].name))
            except (EngineError, OSError) as e:
                self.notify(self.explain(str(e)), True)
            target.unlink(missing_ok=True)
            self.redraw()

        portal.choose(take, self.no_dialog, title=tr("Export PNG"), name=f"{projects.slug(self.g.name)}.png", patterns=("*.png",), label="PNG", save=True)

    def own_component(self, ids):
        """Turns the selection into a component and puts it on the shelf of the user."""
        if len(ids) > 1:
            made = self.do(lambda: self.engine("group", ids=ids))
            if not made:
                return
            ids = made
        id = ids[0]
        node = self.engine("node", id=id)
        name = node.get("name", id)
        if node["type"] == "instance":
            component = node["component"]
        else:
            component = self.do(lambda: self.engine("component", id=id, base=projects.slug(name)))
        if component:
            try:
                fragment = self.engine("component-file", id=component)
                if (fragment.get("document") or {}).get("assets"):
                    self.notify(tr("The component works in this project. With pictures or fonts inside it cannot go to the shelf yet."))
                else:
                    projects.save_component(name, fragment)
                    self.library()
                    self.notify(tr("Saved “{}” in the library, tab Mine", name))
            except EngineError as e:
                self.notify(self.explain(str(e)), True)
        self.selected = [id]
        self.refresh()

    def on_command(self, what):
        ids = list(self.selected)
        if what in ("undo", "redo"):
            if getattr(self.g, what):
                self.run(what)
            return
        if what in ("grid", "grid-size"):
            if what == "grid":
                self.g.grid = not self.g.grid
            self.settings["grid_size"] = round(self.g.grid_size)
            self.run("grid", size=round(self.g.grid_size), on=self.g.grid)
            return
        if what == "snap":
            self.g.snap = self.settings["snap"] = not self.g.snap
            return
        if what == "export-png":
            self.export_png()
            return
        if what == "paste":
            if self.g.can_paste:
                self.chosen(self.run("paste"))
            return
        if what == "clear-guides":
            self.run("guides", x=[], y=[])
            return
        if not ids:
            self.notify(tr("Select an object first"))
            return
        if what in ("copy", "cut"):
            self.do(lambda: self.engine("copy", ids=ids))
            self.g.can_paste = True
            if what == "cut":
                self.selected = []
                self.run("remove", ids=ids)
        elif what == "style-copy":
            self.do(lambda: self.engine("style-copy", id=ids[0]))
            self.g.can_paste_style = True
            self.notify(tr("The look is copied. Select other objects and paste it."))
        elif what == "style-paste":
            if self.g.can_paste_style:
                self.run("style-paste", ids=ids)
        elif what == "component":
            self.own_component(ids)
        elif what == "detach":
            self.run("detach", id=ids[0])
        elif what == "remove":
            self.selected = []
            self.run("remove", ids=ids)
        elif what == "duplicate":
            self.selected = self.run("duplicate", ids=ids) or ids
            self.refresh()
        elif what == "group":
            self.selected = self.run("group", ids=ids) or ids
            self.refresh()
        elif what == "ungroup":
            self.chosen(self.run("split", id=ids[0]))
        elif what in ("front", "back", "up", "down"):
            self.run("reorder", id=ids[0], to=what)
        elif what.startswith("align-"):
            side = what[6:]
            axis = 0 if side in ("left", "center", "right") else 1
            edge = "start" if side in ("left", "top") else "end" if side in ("right", "bottom") else "middle"
            if len(ids) > 1:
                self.run("align", ids=ids, axis=axis, edge=edge)
            else:
                r, page = self.rect(ids[0]), (self.g.width, self.g.height)[axis]
                to = {"start": 0, "end": page - r[2 + axis], "middle": (page - r[2 + axis]) / 2}[edge]
                self.serial += 1
                self.run("move", ids=ids, by=[to - r[0], 0] if axis == 0 else [0, to - r[1]], gesture=self.serial)
        elif what.startswith("spread-"):
            self.run("distribute", ids=ids, axis=0 if what.endswith("x") else 1)

    def on_toggle(self, id, what):
        n = self.by_id[id]
        if what == "open":
            self.closed ^= {id}
            self.fill_layers()
        elif what == "lock":
            self.run("lock", id=id, on=not n["locked"])
        else:
            self.run("hide", id=id, on=not n["hidden"])

    def on_number(self, field, v, busy):
        """Position and size typed in or dragged."""
        if len(self.selected) != 1:
            return
        id, now = self.selected[0], self.g.item
        if self.gesture is None:
            self.start = now.x, now.y, now.w, now.h
        gesture = self.begin()
        if v != getattr(now, field):
            x, y, w, h = self.start  # the engine counts a gesture from its beginning
            if field in ("x", "y"):
                self.do(lambda: self.engine("move", ids=[id], by=[v - x, 0] if field == "x" else [0, v - y], gesture=gesture))
            elif self.by_id[id]["type"] in SCALED:
                k = max(1, v) / max(1, w if field == "w" else h)
                self.do(lambda: self.engine("resize", id=id, handle=[1, 1], by=[w * (k - 1), h * (k - 1)], gesture=gesture))
            else:
                size = list(self.engine("node", id=id).get("size", ["auto", "auto"]))
                size[field == "h"] = max(1, v)
                self.do(lambda: self.engine("set", id=id, path="size", value=size, gesture=gesture))
        if not busy:
            self.gesture = None
        self.refresh(tree=False)

    def on_words(self, field, text):
        if len(self.selected) == 1 and text.strip():
            self.run("name", id=self.selected[0], name=text.strip())

    def on_edit(self, key, text, v, busy):
        """One field of the form. Dragging a value is one step back."""
        if len(self.selected) != 1 or key not in self.setters:
            return
        field, id = self.fields[key], self.selected[0]
        same = {"text": text == field.text, "number": abs(v - field.number) < 1e-6, "slider": abs(v - field.number) < 1e-6, "color": text.upper() == field.text.upper(), "choice": v == field.choice, "source": v == field.choice}.get(field.kind, False)
        if same:
            if not busy:
                self.gesture = None
            return
        if field.kind == "color":
            text = self.code(text)
            if text is None:
                self.show_selection()
                return
        gesture = self.begin()

        def work():
            changes = []
            for path, new in self.setters[key](text, v):
                if path == "component":
                    self.engine("restyle", id=id, component=new)
                    continue
                if path == "font" and new:
                    self.engine("font", id=new, path=str(SHARE / f"fonts/{new}.ttf"), gesture=gesture)
                if new is None and self.lookup(id, path) is None:
                    continue
                changes.append((path, int(new) if isinstance(new, float) and new == int(new) else new))
            if changes:
                self.engine("set", id=id, values=changes, gesture=gesture)

        self.do(work)
        if not busy:
            self.gesture = None
        self.refresh(tree=False)

    def component_name(self, id):
        return next((c["name"] for c in self.engine("components") if c["id"] == id), id)

    def lookup(self, id, path):
        v = self.engine("node", id=id)
        for part in path.split("."):
            v = v.get(part) if isinstance(v, dict) else None
        return v

    def code(self, text):
        """'#rrggbb[aa]' or None with a message."""
        digits = text.strip().lstrip("#")
        if len(digits) not in (6, 8) or any(c not in "0123456789abcdefABCDEF" for c in digits):
            self.notify(tr("A colour looks like #RRGGBB or #RRGGBBAA"), True)
            return None
        full = color(digits)
        return full[:7] if full.endswith("FF") else full

    @staticmethod
    def hex(c):
        return f"#{c.red:02X}{c.green:02X}{c.blue:02X}" + (f"{c.alpha:02X}" if c.alpha < 255 else "")

    def on_edit_color(self, key, c):
        self.on_edit(key, self.hex(c), 0, False)

    def on_pick_anchor(self, i):
        """Another corner to count from, the object stays where it is."""
        for id in list(self.selected):
            r = self.rect(id)
            self.serial += 1
            gesture = self.serial

            def work():
                self.engine("set", id=id, path="anchor", value=ANCHORS[i], gesture=gesture)
                self.refresh()
                after = self.rect(id)
                if r and after:
                    self.engine("move", ids=[id], by=[r[0] - after[0], r[1] - after[1]], gesture=gesture)

            self.do(work)
        self.refresh()

    def on_rule(self, i, what, v):
        if len(self.selected) == 1:
            new = inspector.change_rule(self.rules, i, what, v)
            if what == "add" and self.by_id[self.selected[0]]["type"] in ("group", "repeat", "image"):
                new[-1]["set"] = {"pulse": {"period_ms": 900, "opacity": 0.45}}  # these have no colour
                new[-1].pop("transition_ms", None)
            if new != self.rules:
                self.run("rules", id=self.selected[0], rules=new)

    def on_rule_code(self, i, text):
        if (code := self.code(text)) is not None:
            self.on_rule(i, "color", code)

    def on_rule_color(self, i, c):
        self.on_rule(i, "color", self.hex(c))

    # --- Basic mode: readings and look of the whole overlay

    def main_id(self):
        top = [n["id"] for n in self.nodes if n["depth"] == 0]
        return "main" if "main" in top else top[-1] if len(top) == 1 else None

    def show_main(self):
        g, id = self.g, self.main_id()
        g.has_main = id is not None and not g.graphic
        if g.has_main:
            n = self.engine("node", id=id)
            g.main_anchor = ANCHORS.index(n.get("anchor", "top-left"))
            g.main_scale = round((n.get("scale", 1) if isinstance(n.get("scale", 1), (int, float)) else 1) * 100)
            tokens = self.state["tokens"] or {}
            accent, ink = tokens.get("accent", "#FFFFFF"), tokens.get("ink", "#000000D9")
            g.main_accent, g.main_code = slint.Color(accent), accent
            g.main_paper = round(int(ink[7:9] or "FF", 16) / 255 * 100) if isinstance(ink, str) else 100
        self.readings = self.find_readings()
        rows = []
        for id, key, nodes, on in self.readings:
            rows.append(self.ui.Param(id=id, name=sources.name(key), on=on, group=sources.group(key)))
        update(self.models["params"], rows)

    def find_readings(self):
        """What the overlay can show. Ready made layouts describe it, for others every bound object counts."""
        raw = self.engine("document")
        listed = ((raw.get("extensions") or {}).get("versehud") or {}).get("metrics")
        found, where = [], {}

        def walk(nodes):
            for n in nodes or []:
                where[n["id"]] = n
                walk(n.get("nodes"))

        walk(raw["nodes"])
        shown = lambda id: where[id].get("visible") is not False and not (where[id].get("editor") or {}).get("hidden")
        if listed:
            for m in listed:
                nodes = [n for n in m["nodes"] if n in where]
                if nodes:
                    found.append((nodes[0], m["key"], nodes, all(shown(n) for n in nodes)))
        else:
            for id, n in where.items():
                key = (n.get("params") or {}).get("source") or ((n.get("bind") or {}).get("text") or {}).get("key") or n.get("source") or (n["value"].get("key") if isinstance(n.get("value"), dict) else n.get("value") if isinstance(n.get("value"), str) else None)
                if key in sources.KEYS:
                    found.append((id, key, [id], shown(id)))
        return sorted(found, key=lambda f: sources.KEYS.index(f[1]) if f[1] in sources.KEYS else 99)

    def on_show_param(self, id, on):
        _, _, nodes, _ = next(r for r in self.readings if r[0] == id)
        self.serial += 1

        def work():
            for n in nodes:
                self.engine("set", id=n, path="visible", value=on, gesture=self.serial)

        self.do(work)
        self.refresh()

    def on_main(self, what, v, busy):
        id = self.main_id()
        if id is None:
            return
        gesture = self.begin()

        def work():
            if what == "anchor":
                name = ANCHORS[int(v)]
                x = 24 if "left" in name else -24 if "right" in name else 0
                y = 24 if "top" in name else -24 if "bottom" in name else 0
                self.engine("set", id=id, path="anchor", value=name, gesture=gesture)
                self.engine("set", id=id, path="offset", value=[x, y], gesture=gesture)
            elif what == "scale":
                self.engine("set", id=id, path="scale", value=v / 100, gesture=gesture)
            else:
                ink = (self.state["tokens"] or {}).get("ink", "#10141C")
                self.engine("token", name="ink", value=ink[:7] + f"{round(v * 2.55):02X}", gesture=gesture)

        self.do(work)
        if not busy:
            self.gesture = None
        self.refresh(tree=False)

    def on_main_words(self, text):
        if (code := self.code(text)) is not None:
            self.run("token", name="accent", value=code)

    def on_main_color(self, c):
        self.run("token", name="accent", value=self.hex(c))

    def on_use_template(self, id):
        self.selected = []
        self.run("replace", document=projects.template(id))
        self.closed = {n["id"] for n in self.nodes if n["children"] and n["depth"] > 0}
        self.fill_layers()

    def on_guide(self, vertical, at):
        now = self.state["guides"] or {}
        lines = {"x": list(now.get("x", [])), "y": list(now.get("y", []))}
        lines["x" if vertical else "y"].append(round(at))
        lines["x" if vertical else "y"] = sorted(set(lines["x" if vertical else "y"]))
        self.run("guides", **lines)

    # --- time

    def on_seek(self, ms):
        if self.data[self.g.data_index][1] == "live":
            return
        self.engine("seek", ms=ms)
        self.show_time(ms)
        self.refresh(tree=False)

    def show_time(self, ms):
        self.g.time = ms
        self.g.time_text = number(ms / 1000, 1) + " s"

    def on_play(self):
        if self.data[self.g.data_index][1] == "live":
            self.notify(tr("Live data moves by itself"))
            return
        self.g.playing = not self.g.playing
        self.engine("animate", on=self.g.playing)
        if self.g.playing:
            step = datetime.timedelta(milliseconds=33)
            self.player.start(slint.TimerMode.Repeated, step, self.tick)
        else:
            self.player.stop()
            self.on_seek(self.g.time)

    def tick(self):
        t = self.g.time + 33.3
        if t > self.g.length:
            t = 0
        self.engine("seek", ms=t)
        self.show_time(t)
        self.redraw()

    def on_save(self):
        if not self.key:
            return False
        try:
            self.engine("save")
            self.notify(tr("Project saved"))
            done = True
        except (EngineError, OSError) as e:
            self.notify(tr("The project was not saved: {}", str(e)), True)
            done = False
        self.refresh()
        self.saved()
        return done

    def saved(self):
        """Filled in by the program: new thumbnail on the list."""

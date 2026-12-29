"""Graphics studio: builds a composition from the chosen options, the engine draws and exports it.
Numbers and the chart always come from the range chosen in the analysis."""
import datetime
import json
import shutil

import slint

from . import portal, projects, svg
from .engine import EngineError, Studio
from .lang import tr
from .paths import DATA, SHARE, TEMPLATES, write_text
from .text import clock, local, number

SHAPES = [(1920, 1080), (1080, 1920), (1080, 1080), (2520, 1080)]
SIZES = [[1280, 1920, 2560, 3840], [720, 1080, 1440, 2160], [720, 1080, 1440, 2160], [1680, 2520, 3440, 5040]]
# paper, text, run A, run B
SCHEMES = [("#14171C", "#F3F5F8", "#7FB6E6", "#F2A541"), ("#F6F7F9", "#171B21", "#2467A8", "#C2570C"), ("#0E2A47", "#F4F8FC", "#FFFFFF", "#F6B73C"), ("#5B1230", "#FFF3F6", "#FFD9A0", "#FF8FA8"), ("#FFFFFF", "#101317", "#101317", "#C22F2F")]
FONTS = [("Barlow", None), ("IBM Plex Sans", "plex"), ("Hanken Grotesk", "hanken"), ("Open Sans", "opensans")]
PARTS = [("title", "Title and description"), ("logo", "Logo"), ("bars", "Bars, average and 1% low"), ("chart", "Chart"), ("table", "Result table"), ("hardware", "Hardware"), ("author", "Author")]
STATS = [
    ("avg_fps", "Average", 1, "FPS"), ("median_fps", "Median", 1, "FPS"), ("max_fps", "Maximum", 0, "FPS"), ("min_fps", "Minimum", 1, "FPS"), ("low1_avg_fps", "1% low", 1, "FPS"), ("low01_avg_fps", "0.1% low", 1, "FPS"),
    ("frametime_p50_ms", "P50", 2, "ms"), ("frametime_p95_ms", "P95", 2, "ms"), ("frametime_p99_ms", "P99", 2, "ms"), ("frametime_p999_ms", "P99.9", 2, "ms"),
    ("stutter_count", "Stutters", 0, ""), ("stutter_time_pct", "Stutter time", 2, "%"), ("frametime_stddev_ms", "Deviation", 2, "ms"),
]
SHOWN = ["avg_fps", "low1_avg_fps", "low01_avg_fps", "frametime_p95_ms", "frametime_p99_ms", "frametime_p999_ms", "stutter_count"]


def blend(a, b, k):
    """Colour between two '#RRGGBB', opaque so that it also works on a transparent background."""
    x, y = (tuple(int(c[i:i + 2], 16) for i in (1, 3, 5)) for c in (a, b))
    return "#" + "".join(f"{round(p + (q - p) * k):02X}" for p, q in zip(x, y))


class GraphicStudio:
    def __init__(self, ui, notify, analysis, settings):
        self.loaded = {}
        self.ui, self.g, self.notify, self.analysis, self.settings = ui, ui.Graphic, notify, analysis, settings
        self.engine, self.small = Studio(), Studio()
        self.scale = 0.5
        self.logo = SHARE / "samples/logo.png"
        self.off, self.stats, self.moved, self.own = set(), list(SHOWN), {}, {}
        self.boxes, self.drag, self.auto = {}, None, {"title": "", "subtitle": ""}
        self.visible, self.runs = False, []
        self.later = slint.Timer()
        g = self.g
        g.papers = slint.ListModel([slint.Color(s[0]) for s in SCHEMES])
        g.inks = slint.ListModel([slint.Color(s[2]) for s in SCHEMES])
        g.fonts = slint.ListModel([f[0] for f in FONTS])
        g.author = ""
        self.part_rows = slint.ListModel([])
        g.parts = self.part_rows
        self.show_logo()
        for name in ("changed", "view", "export", "choose_logo", "toggle", "stat", "arrange", "reset_layout", "color", "pick_color", "template", "edit_freely"):
            setattr(g, name, getattr(self, "on_" + name))

    def speak(self):
        self.g.stats = slint.ListModel([self.ui.Option(key=k, text=local(tr(n)), on=k in self.stats) for k, n, _, _ in STATS])
        self.list_templates()
        self.sync()

    def show_logo(self):
        try:
            self.g.logo_image = slint.Image.load_from_path(self.logo)
        except Exception:
            self.logo = SHARE / "samples/logo.png"

    # --- data

    def sync(self):
        """The graphic follows the runs and the range chosen in the analysis."""
        a = self.analysis
        self.runs = [r for r in (a.main, a.other) if r]
        if not self.runs or not self.visible:
            return
        for studio in (self.engine, self.small):
            for r in self.runs:
                studio("session", key=r["key"], path=str(r["path"]), trim=r["trim"], reload=self.loaded.get(r["key"]) != (r["trim"], r["stamp"]))
        self.loaded.update({r["key"]: (r["trim"], r["stamp"]) for r in self.runs})
        self.range = a.span(a.mark) if a.mark else None
        whole = (0, int(a.length * 1e6))
        self.start, self.end = self.range or whole
        rows = a.shown[2]
        self.metrics = [rows[i]["metrics"] if i in rows else {} for i in range(len(self.runs))]
        self.g.range = f"{clock(self.start / 1e6)} – {clock(self.end / 1e6)}" if self.range else ""
        # the first run may have ended before the chosen range
        first = self.lead = next((r for r, m in zip(self.runs, self.metrics) if m.get("avg_fps")), self.runs[0])
        title = first["name"].split(",")[0]
        parts = [f"{first['size'][0]} × {first['size'][1]}" if first["size"] else "", first["api"], tr("range {}", self.g.range) if self.range else clock(first["ms"], 0)]
        self.fill("title", title)
        self.fill("subtitle", ", ".join(p for p in parts if p))
        self.on_changed()

    def fill(self, field, text):
        """Own words of the user are never replaced."""
        if getattr(self.g, field) in ("", self.auto[field]):
            setattr(self.g, field, text)
        self.auto[field] = text

    # --- composition

    def palette(self):
        paper, ink, a, b = (self.own.get(i, c) for i, c in enumerate(SCHEMES[self.g.scheme]))
        light = sum(int(ink[i:i + 2], 16) for i in (1, 3, 5)) > 384
        return paper, ink, blend(ink, paper, 0.36), a, b, blend(ink, paper, 0.88), light

    def compose(self, shape):
        g, (w, h) = self.g, SHAPES[shape]
        paper, ink, soft, first, second, faint, _ = self.palette()
        tall, wide = h > w * 1.2, w > h * 2
        k = 1.12 if tall else 1.0
        m = 72 if w > 1200 else 64
        nodes, files, plots, boxes = [], {}, {}, {}
        face = FONTS[g.font][1]
        moved = self.moved.get(shape, {})
        on = lambda part: part not in self.off

        def text(id, s, size, x, y, width, color=ink, weight=500, align="left"):
            font = {"font": f"font-{'bold' if weight >= 600 else 'medium'}"} if face else {}
            nodes.append({"id": id, "name": s[:60] or id, "type": "text", "text": s, "size": [max(1, width), size], "color": color, "weight": weight, "align": align, "offset": [x, y], **font})

        def rect(id, x, y, rw, rh, color, radius=0):
            nodes.append({"id": id, "type": "rect", "size": [max(1, rw), rh], "offset": [x, y], "color": color, "radius": radius})

        def place(part, x, y, bw, bh):
            """Where the part goes: the automatic place and what the user changed."""
            dx, dy, dw, dh = moved.get(part, (0, 0, 0, 0))
            box = x + dx, y + dy, max(40, bw + dw), max(12, bh + dh)
            boxes[part] = box
            return box

        if not g.clear:
            # wider than the page: a rounded export size must not leave a see-through edge
            nodes.append({"id": "background", "name": tr("Background"), "type": "rect", "size": [w + 16, h + 16], "offset": [-8, -8], "color": paper})
        y, x, inner, head = m, m, w - 2 * m, 0
        if on("logo"):
            lx, ly, lw, lh = place("logo", m, y, 92, 92)
            nodes.append({"id": "logo", "name": "Logo", "type": "image", "asset": "logo", "size": [lw, lh], "offset": [lx, ly], "fit": "contain"})
            files["logo"] = str(self.logo)
            x, head = m + 92 + 28, 92
        if on("title") and (g.title or g.subtitle):
            size, small = 44 if not tall else 40, 22 * k
            high = (size if g.title else 0) + (small + 20 if g.subtitle else 0)
            tx, ty, tw, th = place("title", x, y + max(0, (head - high) / 2), w - x - m, high)
            z = th / high
            if g.title:
                text("title", g.title, size * z, tx, ty, tw, weight=700)
            if g.subtitle:
                text("subtitle", g.subtitle, small * z, tx, ty + ((size + 20) * z if g.title else 0), tw, color=soft)
            head = max(head, high)
        y += head + (56 if head else 0)
        foot = h - m
        low = 16 * k
        if on("hardware") and (line := self.hardware()):
            stacked = tall or not wide and w < 1200
            hy = h - m - low - (34 if stacked and on("author") and g.author else 0)
            hx, hy, hw, hh = place("hardware", m if stacked else w - m - inner * 0.62, hy, inner if stacked else inner * 0.62, low)
            text("hardware", line, hh, hx, hy, hw, color=soft, align="left" if stacked else "right")
            foot -= 52 + (34 if stacked and on("author") and g.author else 0)
        elif on("author") and g.author:
            foot -= 52
        if on("author") and g.author:
            ax, ay, aw, ah = place("author", m, h - m - low, inner * (0.36 if not (tall or w < 1200) else 1), low)
            text("author", g.author, ah, ax, ay, aw, color=soft)
        # the parts share the space below the header
        parts = [p for p in ("bars", "chart", "table") if on(p) and (p != "table" or self.stats)]
        for part, box in self.arrange(parts, (m, y, inner, foot - y), tall, w, wide):
            getattr(self, "put_" + part)(nodes, text, rect, place(part, *box), k, (ink, soft, first, second, faint, paper), plots)
        assets = {id: {"file": f"assets/{id}.{'png' if id != 'logo' else 'png' if self.logo.suffix.lower() == '.png' else 'jpg'}"} for id in (*files, *plots)}
        if face:
            for weight in ("medium", "bold"):
                files[f"font-{weight}"] = str(SHARE / f"fonts/{face}-{weight}.ttf")
                assets[f"font-{weight}"] = {"file": f"assets/font-{weight}.ttf"}
        doc = {"format": "gop-composition", "version": [1, 0], "use": "graphic", "canvas": {"size": [w, h], "scaling": "fit"}, "assets": assets, "nodes": nodes}
        return {"document": doc, "files": files, "plots": plots}, boxes

    def hardware(self):
        system = self.lead["meta"].get("system") or {}
        cpu = (system.get("cpu") or "").replace("(R)", "").replace("(TM)", "").split(" @")[0].removesuffix(" CPU")
        return ", ".join(v for v in (cpu, (system.get("gpu") or "").split(" (")[0], system.get("os")) if v)

    @staticmethod
    def arrange(parts, area, tall, w, wide):
        x, y, aw, ah = area
        gap = 64
        if not parts:
            return []
        if len(parts) == 3 and w < 1200 and not tall:
            # square: bars on top, chart and table side by side
            gap, top = 44, ah * 0.33
            half = (aw - gap) / 2
            low = (y + top + gap, ah - top - gap)
            return [("bars", (x, y, aw, top)), ("chart", (x, low[0], half, low[1])), ("table", (x + half + gap, low[0], half, low[1]))]
        if tall or (w < 1200 and len(parts) > 1):
            weight = {"bars": 1.0, "chart": 1.0, "table": 1.15}
            total = sum(weight[p] for p in parts)
            out, room = [], ah - gap * (len(parts) - 1)
            for p in parts:
                part = room * weight[p] / total
                out.append((p, (x, y, aw, part)))
                y += part + gap
            return out
        if wide:
            part = (aw - gap * (len(parts) - 1)) / len(parts)
            return [(p, (x + i * (part + gap), y, part, ah)) for i, p in enumerate(parts)]
        if len(parts) == 1:
            return [(parts[0], area)]
        if len(parts) == 2:
            part = (aw - gap) / 2
            return [(p, (x + i * (part + gap), y, part, ah)) for i, p in enumerate(parts)]
        half, left = (ah - gap) * 0.46, aw * 0.56
        return [("bars", (x, y, left, half)), ("chart", (x, y + half + gap, left, ah - half - gap)), ("table", (x + left + gap, y, aw - left - gap, ah))]

    def put_bars(self, nodes, text, rect, box, k, colors, plots):
        x, y, w, h = box
        ink, soft, first, second, faint, paper = colors
        runs = self.runs
        k = min(k, h / 200, w / 420)
        y, h = y + 8 * k, h - 8 * k
        top = max((m.get("avg_fps") or 0) for m in self.metrics) or 1
        text("bars-title", tr("Frames per second (higher is better)"), 17 * k, x, y, w, color=soft)
        y += 48 * k
        each = min((h - 48 * k) / len(runs), 190 * k)
        bar = each * 0.24
        for i, (r, m) in enumerate(zip(runs, self.metrics)):
            tag = 30 * k if len(runs) > 1 else 0
            own = (first, second)[i]
            if tag:
                text(f"bars-{'ab'[i]}", "AB"[i], 19 * k, x, y, tag, color=own, weight=700)
            text(f"bars-name-{i}", r["name"], 19 * k, x + tag, y, w * 0.78, weight=600)
            for j, (v, color, size) in enumerate(((m.get("avg_fps"), own, bar), (m.get("low1_avg_fps"), blend(own, paper, 0.38), bar * 0.62))):
                if v is None:
                    continue
                by = y + 34 * k + j * (bar + 6 * k)
                room = w - 160 * k
                rect(f"bar-{i}-{j}", x, by, max(2, room * v / top), size, color, 2)
                label = number(v, 0) + " " + (tr("average") if j == 0 else "(1% low)")
                text(f"bar-value-{i}-{j}", label, (18 if j == 0 else 16) * k, x + room * v / top + 14 * k, by + size / 2 - 9 * k, 200 * k, color=ink if j == 0 else soft, weight=700 if j == 0 else 500)
            y += each

    def put_chart(self, nodes, text, rect, box, k, colors, plots):
        x, y, w, h = box
        ink, soft, first, second, faint, paper = colors
        k = min(k, h / 185, w / 300)
        y, h = y + 8 * k, h - 8 * k
        g, a = self.g, self.analysis
        fps = g.chart_fps
        both = g.chart_both and len(self.runs) > 1
        shown = [(1, self.runs[1])] if both else []
        shown.append((0, self.runs[0]))
        full = [(i, run) for i, run in enumerate(self.runs) if self.metrics[i].get("avg_fps")]
        shown = [s for s in shown if s in full] or full[:1]
        name = tr("Frames per second") if fps else tr("Frame time")
        caption = name if len(shown) > 1 else f"{name}, {(shown[0][1] if shown else self.lead)['name']}"
        text("chart-title", caption + (f", {g.range}" if self.range else ""), 17 * k, x, y, w, color=soft)
        if not shown:
            return
        y, h = y + 54 * k, h - 54 * k - 34 * k
        pair = [self.metrics[i] for i, _ in shown]
        from .text import nice_top

        reach = max(m["avg_fps"] * 2 for m in pair) if fps else max((m.get("frametime_p999_ms") or m.get("frametime_p99_ms") or 10) for m in pair) * 1.5
        top, steps = nice_top(reach)
        left = 76 * k
        for i in range(steps + 1):
            ly = y + h * (1 - i / steps)
            rect(f"axis-{i}", x + left, ly, w - left, 1, faint)
            text(f"axis-value-{i}", a.level(top * i / steps, top / steps) + ((" FPS" if fps else " ms") if i == steps and k > 0.7 else ""), 14 * k, x, ly - 7 * k, left - 10 * k, color=soft, align="right")
        for i, run in shown:
            plots[f"line-{'ab'[i]}"] = {"key": run["key"], "start": self.start, "end": self.end, "width": min(4000, round((w - left) * 2)), "height": min(2400, round(h * 2)), "top": top, "stroke": 2.6, "fps": fps, "color": (first, second)[i]}
            nodes.append({"id": f"line-{'ab'[i]}", "name": f"{name} {'AB'[i]}", "type": "image", "asset": f"line-{'ab'[i]}", "size": [w - left, h], "offset": [x + left, y], "fit": "fill"})
        text("time-start", clock(self.start / 1e6, 2 if self.range else 0), 14 * k, x + left, y + h + 16 * k, 160 * k, color=soft)
        text("time-end", clock(self.end / 1e6, 2 if self.range else 0), 14 * k, x + w - 160 * k, y + h + 16 * k, 160 * k, color=soft, align="right")

    def put_table(self, nodes, text, rect, box, k, colors, plots):
        x, y, w, h = box
        ink, soft, first, second, faint, paper = colors
        runs = self.runs
        rows = [s for s in STATS if s[0] in self.stats]
        k = min(k, w / 330, max(0.4, h / (48 + 34 * len(rows))))
        y, h = y + 8 * k, h - 8 * k
        unit = 60 * k
        name = w * (0.36 if len(runs) == 1 else 0.34)
        col = (w - name - unit) / len(runs)
        text("table-title", tr("Results") + (f", {self.g.range}" if self.range else ""), 17 * k, x, y, name + (col * 0.6 if self.range else 0), color=soft)
        for i in range(len(runs) if len(runs) > 1 else 0):
            text(f"table-{'ab'[i]}", "AB"[i], 17 * k, x + name + col * i, y, col, color=(first, second)[i], weight=700, align="right")
        y += 40 * k
        step = min((h - 40 * k) / len(rows), 74 * k)
        for j, (key, label, digits, u) in enumerate(rows):
            rect(f"row-{j}", x, y, w, 1, faint)
            mid = y + step / 2 - 9 * k
            text(f"row-name-{j}", local(tr(label)), 18 * k, x, mid, name)
            for i, m in enumerate(self.metrics):
                text(f"row-value-{j}-{i}", number(m.get(key), digits), 20 * k, x + name + col * i, mid - k, col, weight=600, align="right")
            if u:
                text(f"row-unit-{j}", u, 15 * k, x + w - unit + 10 * k, mid + 3 * k, unit, color=soft)
            y += step

    # --- preview

    def on_changed(self):
        g = self.g
        g.width, g.height = SHAPES[g.shape]
        paper, ink, soft, first, second, faint, light = self.palette()
        g.light_ink = light
        g.colors = slint.ListModel([slint.Color(c) for c in (paper, ink, first, second)])
        g.color_codes = slint.ListModel([paper, ink, first, second])
        g.own_colors = bool(self.own)
        g.pair_inks = slint.ListModel([slint.Color(first), slint.Color(second)])
        g.sizes = slint.ListModel([f"{w} × {round(w * SHAPES[g.shape][1] / SHAPES[g.shape][0])}" for w in SIZES[g.shape]])
        g.arranged = bool(self.moved.get(g.shape))
        g.result = g.weight = ""
        if not self.runs or not self.visible:
            return
        try:
            job, self.boxes = self.compose(g.shape)
            self.engine("compose", **job)
        except EngineError as e:
            self.notify(tr("Not possible: {}", str(e)), True)
            return
        self.show()
        self.show_parts()
        if self.drag is None:
            self.later.start(slint.TimerMode.SingleShot, datetime.timedelta(milliseconds=200), self.show_strip)

    def show_parts(self):
        from .hud import update

        rows = []
        for id, name in PARTS:
            x, y, w, h = self.boxes.get(id, (0, 0, 0, 0))
            rows.append(self.ui.Part(id=id, name=tr(name), x=x, y=y, w=w, h=h, on=id not in self.off))
        update(self.part_rows, rows)

    def on_view(self, scale):
        self.scale = scale
        if self.runs and self.visible:
            self.show()

    def show(self):
        w, h = SHAPES[self.g.shape]
        w, h = max(1, round(w * self.scale)), max(1, round(h * self.scale))
        self.g.preview = self.engine.draw(w, h, whole=True)[2]

    def show_strip(self):
        if not self.ui.App.studio or not self.runs:
            return
        out = []
        for i, name in enumerate(self.g.shapes):
            job, _ = self.compose(i)
            self.small("compose", **job)
            w, h = SHAPES[i]
            s = 220 / max(w, h)
            image = self.small.draw(round(w * s), round(h * s), whole=True)[2]
            size = SIZES[i][self.g.size]
            out.append(self.ui.Format(name=name, detail=f"{size} × {round(size * h / w)}", picture=image, ratio=w / h))
        self.g.formats = slint.ListModel(out)

    # --- changes

    def on_toggle(self, part):
        self.off ^= {part}
        self.on_changed()

    def on_stat(self, key):
        self.stats = [s[0] for s in STATS if (s[0] in self.stats) != (s[0] == key)]
        self.g.stats = slint.ListModel([self.ui.Option(key=k, text=local(tr(n)), on=k in self.stats) for k, n, _, _ in STATS])
        self.on_changed()

    def on_arrange(self, part, dx, dy, dw, dh, busy):
        """Offsets from the automatic place, so the layout still adapts to other runs and texts."""
        moved = self.moved.setdefault(self.g.shape, {})
        if self.drag is None:
            self.drag = moved.get(part, (0, 0, 0, 0))
        if busy:
            a = self.drag
            moved[part] = tuple(round(p + q) for p, q in zip(a, (dx, dy, dw, dh)))
        else:
            self.drag = None
            if moved.get(part) == (0, 0, 0, 0) or part not in moved:
                moved.pop(part, None)
        self.on_changed()

    def on_reset_layout(self):
        self.moved.pop(self.g.shape, None)
        self.on_changed()

    def on_color(self, i, text):
        """-1 goes back to the palette."""
        if i < 0:
            self.own = {}
        else:
            digits = text.strip().lstrip("#")[:6]
            if len(digits) != 6 or any(c not in "0123456789abcdefABCDEF" for c in digits):
                self.notify(tr("A colour looks like #RRGGBB or #RRGGBBAA"), True)
            else:
                self.own[i] = "#" + digits.upper()
        self.on_changed()

    def on_pick_color(self, i, c):
        self.on_color(i, f"#{c.red:02X}{c.green:02X}{c.blue:02X}")

    def on_choose_logo(self):
        def take(paths):
            kept = DATA / ("logo" + paths[0].suffix.lower())
            shutil.copyfile(paths[0], kept)
            self.logo = kept
            self.off.discard("logo")
            self.show_logo()
            self.on_changed()

        portal.choose(take, self.no_dialog, title=tr("Logo"), patterns=("*.png", "*.jpg", "*.jpeg"), label=tr("Pictures"))

    def no_dialog(self, reason):
        self.notify(tr("The system has no file dialog ({})", reason), True)

    # --- templates of the user

    def list_templates(self):
        self.saved = sorted(TEMPLATES.glob("*.json"))
        names = []
        for p in list(self.saved):
            try:
                names.append(json.loads(p.read_text(encoding="utf-8"))["name"])
            except (OSError, ValueError, KeyError):
                self.saved.remove(p)
        self.g.saved = slint.ListModel(names)

    def on_template(self, what, i):
        g = self.g
        if i < 0:
            base, n = projects.slug(what), 1
            while (file := TEMPLATES / (base + (f"-{n}" if n > 1 else "") + ".json")).exists():
                n += 1
            logo = ""
            if SHARE not in self.logo.parents:
                shutil.copyfile(self.logo, file.with_suffix(self.logo.suffix))
                logo = file.with_suffix(self.logo.suffix).name
            words = {k: getattr(g, k) for k in ("title", "subtitle") if getattr(g, k) != self.auto[k]}
            data = {"name": what, "shape": g.shape, "size": g.size, "scheme": g.scheme, "colors": self.own, "clear": g.clear, "font": g.font, "off": sorted(self.off), "stats": self.stats, "moved": self.moved,
                    "chart_fps": g.chart_fps, "chart_both": g.chart_both, "author": g.author, "words": words, "logo": logo}
            write_text(file, json.dumps(data, ensure_ascii=False, indent=1) + "\n")
            self.notify(tr("Saved the template “{}”", what))
        elif what == "delete":
            for p in TEMPLATES.glob(self.saved[i].stem + ".*"):
                p.unlink()
        else:
            data = json.loads(self.saved[i].read_text(encoding="utf-8"))
            for k in ("shape", "size", "scheme", "clear", "font", "chart_fps", "chart_both", "author"):
                setattr(g, k, data[k])
            self.own = {int(k): v for k, v in data["colors"].items()}
            self.off, self.stats = set(data["off"]), data["stats"]
            self.moved = {int(k): {p: tuple(v) for p, v in parts.items()} for k, parts in data["moved"].items()}
            g.title, g.subtitle = (data["words"].get(k, self.auto[k]) for k in ("title", "subtitle"))
            if data["logo"]:
                self.logo = TEMPLATES / data["logo"]
                self.show_logo()
            self.speak()
            return
        self.list_templates()

    # --- export

    def on_edit_freely(self):
        """The graphic becomes a project, every number and line is a separate object there."""
        name = self.g.title or tr("Graphic")

        def save(path):
            job, _ = self.compose(self.g.shape)
            self.engine("compose", **job)
            self.engine("save", path=str(path))

        self.as_project(name, save)

    def as_project(self, name, save):
        """Filled in by the program."""

    def svg(self):
        """The chart as lines and texts, for changes in a drawing program."""
        g, a = self.g, self.analysis
        paper, ink, soft, first, second, faint, _ = self.palette()
        names = {"avg_fps": tr("Average FPS"), "low1_avg_fps": "1% low", "low01_avg_fps": tr("0.1% low"), "frametime_p99_ms": "P99, ms"}
        runs = [{"name": r["name"], **self.engine("frames", key=r["key"], start=self.start, end=self.end), "stats": [(name, number(m.get(k), 2 if k.endswith("ms") else 1)) for k, name in names.items()]}
                for r, m in zip(self.runs, self.metrics) if m.get("avg_fps")]
        if not runs:
            raise EngineError(tr("There are no frames in this range."))
        return svg.chart(runs, title=g.title, subtitle=g.subtitle, unit="FPS" if g.chart_fps else "ms", size=(SIZES[g.shape][g.size], round(SIZES[g.shape][g.size] * SHAPES[g.shape][1] / SHAPES[g.shape][0])),
                         colors={"text": ink, "soft": soft, "grid": faint, "a": first, "b": second}, paper=None if g.clear else paper, words={"Frame time": tr("Frame time"), "time": tr("Time"), "Results": tr("Results"), "Run": tr("Run")})

    def on_export(self, _kind):
        g = self.g
        if not self.runs:
            self.notify(tr("No runs yet"), True)
            return
        self.visible = True
        kind = ("png", "jpg", "webp", "svg")[g.file]
        size = SIZES[g.shape][g.size]
        w, h = SHAPES[g.shape]
        height = round(size * h / w)

        def take(paths):
            target = DATA / f".export.{kind}"
            try:
                if kind == "svg":
                    target.write_text(self.svg(), encoding="utf-8")
                    info = {"bytes": target.stat().st_size}
                else:
                    info = self.engine("export", path=str(target), width=size, height=height, paper=int(self.palette()[0][1:7], 16))
                shutil.copyfile(target, paths[0])
                g.weight = number(info["bytes"] / 1024, 0) + " KiB"
                g.result = paths[0].name
                self.notify(tr("Saved {}, {} × {}", paths[0].name, size, height))
            except (EngineError, OSError) as e:
                self.notify(tr("The file was not saved: {}", str(e)), True)
            target.unlink(missing_ok=True)
            self.show()

        name = f"{projects.slug(g.title or 'versehud')}-{g.shapes[g.shape].replace(':', 'x')}-{size}.{kind}"
        portal.choose(take, self.no_dialog, title=tr("Save the picture"), name=name, patterns=(f"*.{kind}",), label=g.files[g.file], save=True)


__all__ = ["GraphicStudio"]

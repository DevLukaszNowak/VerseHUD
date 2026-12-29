"""Benchmark analysis: real sessions, measured by the engine, prepared for the charts."""
import datetime
import shutil
from pathlib import Path

import slint

from . import lang, portal, projects
from .engine import EngineError, Studio
from .lang import tr
from .paths import DATA, RUNS, SHARE, TRASH
from .text import clock, local, nice_top, number, ticks

# key, name, unit, digits, better direction (1 more, -1 less), group
METRICS = [
    ("avg_fps", "Average", "FPS", 1, 1, "Frames per second"),
    ("median_fps", "Median", "FPS", 1, 1, "Frames per second"),
    ("min_fps", "Minimum", "FPS", 1, 1, "Frames per second"),
    ("max_fps", "Maximum", "FPS", 1, 0, "Frames per second"),
    ("low1_avg_fps", "1% low", "FPS", 1, 1, "Lowest"),
    ("low01_avg_fps", "0.1% low", "FPS", 1, 1, "Lowest"),
    ("p1_fps", "Percentile 1", "FPS", 1, 1, "Lowest"),
    ("p5_fps", "Percentile 5", "FPS", 1, 1, "Lowest"),
    ("frametime_p50_ms", "P50", "ms", 2, -1, "Frame time"),
    ("frametime_p95_ms", "P95", "ms", 2, -1, "Frame time"),
    ("frametime_p99_ms", "P99", "ms", 2, -1, "Frame time"),
    ("frametime_p999_ms", "P99.9", "ms", 2, -1, "Frame time"),
    ("stutter_count", "Stutters", "", 0, -1, "Smoothness"),
    ("stutter_time_pct", "Stutter time", "%", 2, -1, "Smoothness"),
    ("frametime_stddev_ms", "Deviation", "ms", 2, -1, "Smoothness"),
    ("pacing_ms", "Unevenness", "ms", 2, -1, "Smoothness"),
]
KEY = ["avg_fps", "low1_avg_fps", "low01_avg_fps", "frametime_p99_ms", "stutter_count"]
SENSORS = [
    ("cpu.power_w", "CPU, power", "W", 1, None), ("gpu.fan_percent", "GPU, fan speed", "%", 1, 100),
    ("cpu.load", "CPU, load", "%", 1, 100), ("cpu.temperature_c", "CPU, temperature", "°C", 1, 100), ("cpu.mhz", "CPU, clock", "MHz", 1, None),
    ("gpu.load", "GPU, load", "%", 1, 100), ("gpu.temperature_c", "GPU, temperature", "°C", 1, 110), ("gpu.power_w", "GPU, power", "W", 1, None),
    ("gpu.mhz", "GPU, clock", "MHz", 1, None), ("ram.used_bytes", "RAM, in use", "GiB", 2**30, None), ("process.rss_bytes", "RAM, the game", "MiB", 2**20, None),
    ("cpu.busiest_core_load", "CPU, busiest core", "%", 1, 100), ("gpu.vram_used_bytes", "GPU, memory in use", "GiB", 2**30, None), ("process.vram_bytes", "GPU, memory of the game", "GiB", 2**30, None),
    ("process.read_bytes_s", "Disk, game reads", "MB/s", 1e6, None), ("network.down_bytes_s", "Network, download", "MB/s", 1e6, None),
]
MONTHS = {"pl": "sty lut mar kwi maj cze lip sie wrz paź lis gru".split(), "en": "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec".split()}
# where the percentile chart samples, denser towards the slow end
QUANTILES = [0.5 + 0.45 * i / 60 for i in range(60)] + [0.95 + 0.04 * i / 30 for i in range(30)] + [0.99 + 0.009 * i / 30 for i in range(31)]


class Analysis:
    def __init__(self, ui, notify, settings):
        self.ui, self.g, self.notify, self.settings = ui, ui.Analysis, notify, settings
        self.engine = Studio()
        self.runs, self.main, self.other = [], None, None
        self.columns, self.rows, self.view, self.mark = 1000, 400, [0.0, 1.0], None
        self.top = 10
        self.known, self.listeners, self.strays = {}, [], []
        for name in ("open", "compare", "resized", "zoom", "pan", "look", "mark", "clear_mark", "zoom_mark", "whole_range", "hover", "go", "export", "import", "manage", "kind", "trim", "untrim"):
            setattr(self.g, name, getattr(self, "on_" + name))

    def files(self):
        own = [p for p in RUNS.rglob("*") if p.suffix.lower() in (".gobench", ".csv") and p.is_file()]
        return own + (sorted((SHARE / "samples/runs").glob("*.gobench")) if self.settings["examples"] else [])

    def load(self):
        """Reads new files only. Returns whether the list has changed."""
        files = [(str(p), p.stat().st_mtime_ns) for p in self.files()]
        if set(files) == set(self.known):
            return False
        fresh = {}
        for name, stamp in files:
            old = self.known.get((name, stamp))
            fresh[name, stamp] = old if old else self.read(Path(name))
        self.known = fresh
        self.runs = sorted((r for r in fresh.values() if r), key=lambda r: r["at"], reverse=True)
        now = {r["key"]: r for r in self.runs}
        main = now.get(self.main["key"]) if self.main else None
        if main is None or main["ms"] != self.main["ms"]:
            self.view, self.mark = [0.0, 1.0], None
        self.main = main or (self.runs[0] if self.runs else None)
        self.other = now.get(self.other["key"]) if self.other else None
        if self.other is self.main:
            self.other = None
        self.show()
        for tell in self.listeners:
            tell()
        return True

    def read(self, path):
        """One run, or an empty record when the file is damaged or still being written."""
        key = str(path)
        try:
            stamp = path.stat().st_mtime_ns
            try:
                saved = self.settings["trims"].get(key)
                if saved and len(saved) == 2:
                    # 1.0.0 counted from the first frame, not from the start of the recording
                    self.engine("session", key=key, path=key, reload=True, trim=None)
                    first = self.engine("stats", key=key)["start_ms"]
                    saved = self.settings["trims"][key] = [saved[0] + first, saved[1] + first, 1]
                trim = [int(v * 1e6) for v in saved[:2]] if saved else None
            except (TypeError, ValueError, OverflowError):
                trim = None
            self.engine("session", key=key, path=key, reload=True, trim=trim)
            stats = self.engine("stats", key=key)
            if trim and not stats["metrics"].get("avg_fps"):
                trim = None
                self.engine("session", key=key, path=key, reload=True, trim=None)
                stats = self.engine("stats", key=key)
            meta, m = stats["meta"] or {}, stats["metrics"]
            if not m.get("avg_fps"):
                return {}
            graphics, app = meta.get("graphics") or {}, meta.get("app") or {}
            size = graphics.get("resolution")
            at = meta.get("created_at")
            try:
                at = datetime.datetime.strptime(at, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc).timestamp()
            except (TypeError, ValueError):
                at = path.stat().st_mtime
            return {
                "key": key, "path": path, "trim": trim, "stamp": stamp, "stats": stats, "meta": meta, "ms": max(stats["duration_ms"], stats["span_ms"]), "metrics": m, "at": at, "example": SHARE in path.parents, "size": size if isinstance(size, list) else None,
                "title": meta.get("name") or path.stem, "api": app.get("engine") or app.get("api") or ("MangoHud" if path.suffix == ".csv" else ""), "software": (meta.get("system") or {}).get("software_rendering"),
                "spark": self.engine("outline", key=key, columns=200, top=nice_top((m.get("frametime_p999_ms") or 10) * 1.4)[0]),
            } | {"name": self.title(key, meta.get("name") or path.stem, path)}
        except (EngineError, OSError, KeyError, TypeError, ValueError, OverflowError):
            return {}

    def title(self, key, name, path):
        if own := self.settings["names"].get(key):
            return own
        if SHARE in path.parents:
            name = name.replace(", run ", ", " + tr("run") + " ")
            return name + (f" ({tr('disturbed')})" if "disturbed" in path.stem else "")
        return name

    def speak(self):
        """The language or the settings have changed."""
        for r in self.known.values():
            if r:
                r["name"] = self.title(r["key"], r["title"], r["path"])
        self.show()

    @staticmethod
    def day(at):
        d = datetime.datetime.fromtimestamp(at)
        month = MONTHS[lang.code][d.month - 1]
        return (f"{d.day} {month}" if lang.code == "pl" else f"{month} {d.day}") + (f" {d.year}" if d.year != datetime.date.today().year else ""), f"{d:%H:%M}"

    def card(self, r, role=0):
        m = r["metrics"]
        short, _, tag = r["name"].partition(" (")
        day, hour = self.day(r["at"])
        detail = ", ".join(v for v in (f"{r['size'][0]} × {r['size'][1]}" if r["size"] else "", r["api"]) if v) or "–"
        return self.ui.Run(key=r["key"], name=r["name"], short=short, tag=tag.rstrip(")"), detail=detail, date=f"{day}, {hour}", duration=clock(r["ms"], 0), frames=number(r["stats"]["frame_count"]),
                           average=number(m["avg_fps"], 0), low=number(m.get("low1_avg_fps"), 0), low01=number(m.get("low01_avg_fps"), 0), p99=number(m.get("frametime_p99_ms"), 2), spikes=number(m.get("stutter_count")),
                           day=day, hour=hour, spark=r["spark"], role=role, example=r["example"], trimmed=bool(r["trim"]))

    def list_runs(self):
        self.g.runs = slint.ListModel([self.card(r, 1 if r is self.main else 2 if r is self.other else 0) for r in self.runs])

    # --- files

    def on_import(self):
        def take(paths):
            done = 0
            for p in paths:
                target, n = RUNS / p.name, 1
                while target.exists():
                    n += 1
                    target = RUNS / f"{p.stem}-{n}{p.suffix}"
                shutil.copyfile(p, target)
                if self.read(target):
                    done += 1
                    last = str(target)
                else:
                    target.unlink()
            self.load()
            if done:
                self.on_open(last)
            self.notify(tr("Added runs: {}", done) if done == len(paths) else tr("Added runs: {}. The other files are not .gobench or MangoHud logs.", done), done < len(paths))

        portal.choose(take, self.no_dialog, title=tr("Add runs"), patterns=("*.gobench", "*.csv"), label=tr("Benchmark runs"), many=True)

    def no_dialog(self, reason):
        self.notify(tr("The system has no file dialog ({})", reason), True)

    def on_manage(self, what, key):
        run = self.find(key)
        if what == "main":
            self.on_open(key)
        elif what == "compare":
            if run is not self.main and run is not self.other:
                self.on_compare(key)
        elif what == "rename":
            self.ask("rename-run", key, run["name"])
        elif what == "delete":
            if run["example"]:
                self.settings["examples"] = self.ui.App.examples = False
                self.load()
            else:
                self.ask("delete-run", key, run["name"])
        else:
            self.save_file(run, what, None)

    def ask(self, what, key, name):
        """Filled in by the program: opens a dialog."""

    def rename(self, key, name):
        self.settings["names"][key] = name
        self.find(key)["name"] = name
        self.show()
        for tell in self.listeners:
            tell()

    def delete(self, key):
        run = self.find(key)
        shutil.move(run["path"], TRASH / f"{int(run['at'])}-{run['path'].name}")
        self.settings["names"].pop(key, None)
        self.settings["trims"].pop(key, None)
        self.load()

    def on_trim(self, slot):
        """Only the marked part of a run counts from now on. The file stays whole."""
        run = self.other if slot else self.main
        if self.mark is None or run is None:
            return
        a, b = (min(v * self.length, run["ms"]) for v in self.mark)
        if b - a < 1000:
            self.notify(tr("The run is shorter than a second here. Choose a longer range."), True)
            return
        if not self.engine("stats", key=run["key"], start=int(a * 1e6), end=int(b * 1e6))["metrics"].get("avg_fps"):
            self.notify(tr("There are no frames in this range."), True)
            return
        old = run["trim"][0] / 1e6 if run["trim"] else 0
        self.settings["trims"][run["key"]] = [old + a, old + b, 1]
        self.again(run["key"])
        self.notify(tr("Only this part counts now. “{}” is {} long.", run["name"], clock(b - a, 0)))

    def on_untrim(self, slot):
        run = self.other if slot else self.main
        if run and self.settings["trims"].pop(run["key"], None):
            self.again(run["key"])

    def again(self, key):
        """Reads one run once more and keeps the chosen pair."""
        pair = [r and r["key"] for r in (self.main, self.other)]
        self.known = {k: v for k, v in self.known.items() if k[0] != key}
        self.main = self.other = None
        self.load()
        self.main, self.other = (next((r for r in self.runs if r["key"] == k), None) if k else None for k in pair)
        self.view, self.mark = [0.0, 1.0], None
        self.show()
        for tell in self.listeners:
            tell()
        try:
            self.settings.save()
        except OSError as e:
            self.notify(tr("The settings were not saved: {}", str(e)), True)

    def on_export(self, format):
        if self.main:
            self.save_file(self.main, format, self.span(self.mark) if self.mark else None)

    def save_file(self, run, format, part):
        kind = "csv" if format.endswith("csv") else "json"
        name = projects.slug(run["name"]) + {"frames-csv": "-frames", "summary-csv": "-results", "json": "-results", "json-frames": ""}[format] + ("-range" if part else "") + "." + kind

        def take(paths):
            target = DATA / f".export.{kind}"
            try:
                a, b = part or (0, 2**63)
                made = self.engine("write", key=run["key"], path=str(target), format=format, start=a, end=b)
                shutil.copyfile(target, paths[0])
                self.notify(tr("Saved {}, frames: {}", paths[0].name, number(made["frames"])))
            except (EngineError, OSError) as e:
                self.notify(tr("The file was not saved: {}", str(e)), True)
            target.unlink(missing_ok=True)

        portal.choose(take, self.no_dialog, title=tr("Save the selected range") if part else tr("Save the whole run"), name=name, patterns=(f"*.{kind}",), label=kind.upper(), save=True)

    def find(self, key):
        return next(r for r in self.runs if r["key"] == key)

    # --- choosing

    def newest(self):
        """The last run of the user, read right now."""
        self.load()
        return next((r for r in self.runs if not r["example"]), None)

    def on_open(self, key):
        run = self.find(key)
        if run is self.other:
            self.other = None
        self.main = run
        self.view, self.mark = [0.0, 1.0], None
        self.show()

    def on_compare(self, key):
        run = self.find(key)
        self.other = None if run is self.other or run is self.main else run
        self.show()

    # --- range: 0-1 of the longer session

    @property
    def length(self):
        return max(self.main["ms"], self.other["ms"] if self.other else 0)

    def span(self, part=None):
        a, b = part or self.view
        return int(a * self.length * 1e6), int(b * self.length * 1e6)

    def limit(self, a, b):
        size = min(1.0, max(b - a, 30 / self.length))
        a = min(max(0.0, a), 1 - size)
        self.view = [a, a + size]

    tracks = {}

    def on_zoom(self, at, factor):
        if self.main is None:
            return
        a, b = self.view
        size = (b - a) * factor
        self.limit(a + (b - a) * at - size * at, a + (b - a) * at + size * (1 - at))
        self.show_view()

    def on_pan(self, by):
        if self.main is None:
            return
        a, b = self.view
        self.limit(a + by * (b - a), b + by * (b - a))
        self.show_view()

    def on_look(self, a, b):
        if self.main is None:
            return
        self.limit(a, b)
        self.show_view()

    def on_mark(self, a, b):
        if self.main is None:
            return
        x, y = self.view
        self.mark = [x + (y - x) * a, x + (y - x) * b]
        self.show_mark()
        self.show_numbers()
        self.changed()

    def changed(self):
        """Filled in by the program: the graphic follows the range."""

    def on_clear_mark(self):
        if self.mark:
            self.mark = None
            self.show_mark()
            self.show_numbers()

    def on_zoom_mark(self):
        if self.mark:
            self.limit(*self.mark)
            self.mark = None
            self.show_view()
            self.show_numbers()

    def on_whole_range(self):
        if self.main is None:
            return
        self.view, self.mark = [0.0, 1.0], None
        self.show_view()
        self.show_numbers()

    def on_resized(self, w, h):
        size = int(max(100, min(4000, w))), int(max(60, min(3000, h)))
        if self.main and size != (self.columns, self.rows):
            self.columns, self.rows = size
            self.show_view()

    def line(self, run, slot, a, b, w, h, **more):
        picture = self.engine.plot(key=run["key"], start=a, end=b, width=w, height=h, top=self.top, stroke=1.3 if slot == 0 else 1.0, fps=self.g.fps)
        return self.ui.Series(name=run["name"], picture=picture, slot=slot, **more)

    def on_go(self, i):
        s = (self.main["stats"]["stutters"] + self.strays)[i]
        at = s["time_ns"] / 1e6 / self.length
        half = max(250 / self.length, 0.01)
        self.limit(at - half, at + half)
        self.show_view()

    def on_kind(self, fps):
        self.g.fps = fps
        self.show()

    # --- showing

    def show(self):
        g = self.g
        self.list_runs()
        g.empty = self.main is None
        g.comparing = self.other is not None
        if self.main is None:
            for name in ("series", "whole", "pair", "legend", "metrics", "key_metrics", "sensors", "spikes", "spike_list", "spread", "details", "times", "levels"):
                setattr(g, name, slint.ListModel([]))
            g.spike_count, g.marked, g.note, g.hover_value = 0, False, "", ""
            g.main = self.ui.Run(name=tr("No runs yet"))
            return
        g.main = self.card(self.main, 1)
        if self.other:
            g.other = self.card(self.other, 2)
        pair = [r["metrics"] for r in (self.main, self.other) if r]
        g.chart_unit = "FPS" if g.fps else "ms"
        # rare extremes would flatten the rest of the line
        reach = max(m["avg_fps"] * 2 for m in pair) if g.fps else max((m.get("frametime_p999_ms") or m.get("frametime_p99_ms") or 10) for m in pair) * 1.5
        self.top, self.steps = nice_top(reach)
        g.levels = slint.ListModel([self.ui.Tick(at=i / self.steps, label=self.level(self.top * i / self.steps, self.top / self.steps)) for i in range(self.steps + 1)])
        g.note = tr("Recorded with software rendering. The results say nothing about a graphics card.") if self.main["software"] else ""
        self.show_details()
        self.tracks = {}
        a, b = 0, int(self.length * 1e6)
        g.whole = slint.ListModel([self.line(self.main, 0, a, b, 1600, 36, dim=True)])
        g.pair = slint.ListModel([self.line(run, slot, a, b, 1100, 50) for run, slot in reversed(self.pair())])
        marks, _ = ticks(0, self.length / 1000, 4)
        g.pair_times = slint.ListModel([self.ui.Tick(at=t * 1000 / self.length, label="") for t in marks])
        g.pair_scale = f"0–{number(self.top)} {g.chart_unit}, {clock(self.length, 0)}"
        self.show_view()
        self.show_numbers()

    def show_details(self):
        run, system, meta = self.main, self.main["meta"].get("system") or {}, self.main["meta"]
        clean = lambda v: str(v).replace("(R)", "").replace("(TM)", "").replace(" CPU @", ",") if v else ""
        ram = system.get("ram_bytes")
        rows = [
            (tr("Game"), (meta.get("app") or {}).get("executable") or meta.get("name") or ""), (tr("Graphics card"), clean(system.get("gpu"))), (tr("Driver"), system.get("driver") or ""), (tr("Processor"), clean(system.get("cpu"))),
            (tr("Memory"), f"{number(ram / 2**30, 1)} GiB" if ram else ""), (tr("System"), system.get("os") or ""), (tr("Frames"), number(run["stats"]["frame_count"])), (tr("File"), run["path"].name),
        ]
        self.g.details = slint.ListModel([self.ui.Option(key=k, text=str(v)) for k, v in rows if v])

    @staticmethod
    def level(v, step):
        return number(v, 0 if step >= 1 and step == int(step) else 1)

    def pair(self):
        # the compared session goes below the main one
        return [(self.other, 1), (self.main, 0)] if self.other else [(self.main, 0)]

    def show_view(self):
        g, (a, b) = self.g, self.span()
        g.start, g.end = self.view
        g.series = slint.ListModel([self.line(run, slot, a, b, self.columns, self.rows) for run, slot in self.pair()])
        g.legend = slint.ListModel([self.ui.Series(name=("AB"[slot] + "  " if self.other else "") + run["name"], slot=slot) for run, slot in reversed(self.pair())])
        marks, digits = ticks(a / 1e9, b / 1e9)
        g.times = slint.ListModel([self.ui.Tick(at=(t * 1e9 - a) / (b - a), label=number(t, digits) + " s") for t in marks])
        shown = [(i, s) for i, s in enumerate(self.main["stats"]["stutters"]) if a <= s["time_ns"] <= b]
        # hundreds of dots merge into a line, keep the longest per pixel group
        best = {}
        for i, s in shown:
            slot = int((s["time_ns"] - a) / (b - a) * self.columns / 6)
            if slot not in best or best[slot][1]["frametime_ms"] < s["frametime_ms"]:
                best[slot] = (i, s)
        g.spikes = slint.ListModel([self.spike(i, s, a, b) for i, s in best.values()])
        self.show_tracks()
        g.range_text = f"{clock(a / 1e6)} – {clock(b / 1e6)}"
        self.show_mark()

    def spike(self, i, s, a, b):
        return self.ui.Spike(at=(s["time_ns"] - a) / (b - a), time=clock(s["time_ns"] / 1e6), ms=number(s["frametime_ms"], 1), index=i)

    def show_mark(self):
        g, (x, y) = self.g, self.view
        g.marked = self.mark is not None
        if self.mark:
            a, b = self.mark
            g.mark_start = min(1, max(0, (a - x) / (y - x)))
            g.mark_end = min(1, max(0, (b - x) / (y - x)))
            g.mark_text = f"{clock(a * self.length)} – {clock(b * self.length)}, {clock((b - a) * self.length)}"

    def show_numbers(self):
        g = self.g
        a, b = self.span(self.mark or [0.0, 1.0])
        rows = {}
        for run, slot in self.pair():
            try:
                rows[slot] = self.engine("stats", key=run["key"], start=a, end=b) if self.mark else run["stats"]
            except EngineError:
                rows[slot] = {"metrics": {}, "stutters": []}
        mine, theirs = rows[0]["metrics"], rows.get(1, {}).get("metrics", {})
        metrics = [self.metric(row, mine, theirs) for row in METRICS]
        g.metrics = slint.ListModel(metrics)
        g.key_metrics = slint.ListModel([metrics[[m[0] for m in METRICS].index(k)] for k in KEY])
        stutters = rows[0].get("stutters", [])
        g.spike_count = len(stutters)
        self.strays = []
        order = sorted(range(len(stutters)), key=lambda i: -stutters[i]["frametime_ms"])[:12]
        g.spike_list = slint.ListModel([self.spike(self.index(stutters[i]), stutters[i], 0, 1) for i in order])
        self.shown = (a, b, rows)
        self.show_spread(a, b)
        self.show_sensors(a, b)

    def index(self, s):
        """Position on the list for `on_go`. A part of a run has stutters the whole run does not count."""
        whole = self.main["stats"]["stutters"] + self.strays
        for i, o in enumerate(whole):
            if o["frame"] == s["frame"]:
                return i
        self.strays.append(s)
        return len(whole)

    def metric(self, row, mine, theirs):
        key, name, unit, digits, better, group = row
        v, o = mine.get(key), theirs.get(key)
        change, verdict = "", 0
        if v is not None and o:
            by = (v - o) / o * 100
            change = ("+" if by > 0 else "") + number(by, 1) + "%"
            verdict = 0 if abs(by) < 2 or not better else 1 if (by > 0) == (better > 0) else -1
        high = max(v or 0, o or 0) or 1
        return self.ui.Metric(group=tr(group), label=local(tr(name)), value=number(v, digits), unit=unit, other=number(o, digits) if theirs else "", change=change, verdict=verdict,
                              share=(v or 0) / high, other_share=(o or 0) / high)

    def show_spread(self, a, b):
        g, lines, tops = self.g, [], []
        for run, slot in self.pair():
            values = self.engine("distribution", key=run["key"], start=a, end=b, at=QUANTILES)
            if values and values[-1] is not None:
                lines.append((values, slot, run))
                tops.append(values[-1])
        top, steps = nice_top(max(tops, default=1) * 1.05)
        x = [i / 60 * 500 for i in range(60)] + [500 + i / 30 * 250 for i in range(30)] + [750 + i / 30 * 250 for i in range(31)]
        g.spread = slint.ListModel([
            self.ui.Series(name=run["name"], slot=slot, dim=False, path="M" + "L".join(f"{px:.1f} {1000 - v / top * 1000:.1f}" for px, v in zip(x, values)))
            for values, slot, run in lines])
        g.spread_levels = slint.ListModel([self.ui.Tick(at=i / steps, label=self.level(top * i / steps, top / steps)) for i in range(steps + 1)])

    def show_sensors(self, a, b):
        series = self.series = self.engine("sensors", key=self.main["key"])
        rows, self.tracks = [], {}
        for key, name, unit, scale, top in SENSORS:
            points = [(t, v / scale) for t, v in series.get(key, []) if a <= t * 1e6 <= b]
            if len(points) < 2:
                continue
            values = [v for _, v in points]
            low, high = min(values), max(values)
            floor = 0 if top else low - max((high - low) * 0.3, high * 0.02)
            ceil = max(top or high + max((high - low) * 0.3, high * 0.02), floor + 1e-9)
            t0, t1 = points[0][0], max(points[-1][0], points[0][0] + 1)
            path = "M" + "L".join(f"{(t - t0) / (t1 - t0) * 1000:.0f} {1000 - (v - floor) / (ceil - floor) * 1000:.0f}" for t, v in points)
            digits = 1 if unit in ("GiB",) else 0
            scales = (scale, floor, ceil)
            rows.append(self.ui.Sensor(name=tr(name), unit=unit, path=path, track=self.track(series[key], scales), now=number(values[-1], digits), low=number(low, digits), mean=number(sum(values) / len(values), digits), high=number(high, digits)))
            self.tracks[len(rows) - 1] = (key, scales)
        self.g.sensors = slint.ListModel(rows)

    def track(self, points, scales):
        """The sensor on the time axis of the main chart."""
        (a, b), (scale, floor, ceil) = self.span(), scales
        xy = [((t * 1e6 - a) / (b - a) * 1000, 1000 - (v / scale - floor) / (ceil - floor) * 1000) for t, v in points]
        near = [p for i, p in enumerate(xy) if xy[min(i + 1, len(xy) - 1)][0] >= 0 and xy[max(i - 1, 0)][0] <= 1000]
        return "M" + "L".join(f"{x:.0f} {y:.0f}" for x, y in near) if len(near) > 1 else ""

    def show_tracks(self):
        rows = self.g.sensors
        for i, (key, scales) in self.tracks.items():
            row = rows[i]
            row.track = self.track(self.series[key], scales)
            rows[i] = row

    def on_hover(self, at):
        if self.main is None:
            return
        a, b = self.span()
        if not 0 <= at <= 1:
            self.g.hover_value = ""
            return
        t = a + (b - a) * at
        half = (b - a) / self.columns / 2 + 1
        # the longest frame under one pixel, for every shown session
        found = {slot: self.engine("extreme", key=run["key"], start=int(max(0, t - half)), end=int(t + half)) for run, slot in self.pair()}
        g, read = self.g, lambda ms: f"{number(ms, 2)} ms, {number(1000 / ms, 0)} FPS"
        mine, theirs = found[0], found.get(1)
        g.hover_value = read(mine["ms"]) if mine else ""
        level = lambda ms: min(1.0, (1000 / ms if g.fps else ms) / self.top)
        g.hover_level = level(mine["ms"]) if mine else 0
        g.hover_other = read(theirs["ms"]) if theirs else ""
        g.hover_other_level = level(theirs["ms"]) if theirs else 0
        g.hover_time = clock(t / 1e6, 3)

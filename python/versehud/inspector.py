"""Which properties of an object can be edited, and how a change goes back to the composition.

Every row is (field, setter). A setter gets the typed text and number and returns a list of
(path, value) pairs, where None clears the property."""
import slint

from . import sources
from .lang import tr
from .text import color, number, value

ANCHORS = ["top-left", "top", "top-right", "left", "center", "right", "bottom-left", "bottom", "bottom-right"]
KINDS = {
    "text": "Text", "icon": "Icon", "image": "Picture", "rect": "Rectangle", "ellipse": "Ellipse", "line": "Line", "bar": "Bar", "gauge": "Gauge",
    "graph": "Graph", "group": "Group", "container": "Panel", "instance": "Component", "repeat": "List",
}
OPS = ["<", "<=", ">", ">=", "missing", "present"]
OP_NAMES = ["below", "at most", "above", "at least", "has no data", "has data"]
EFFECTS = ["Change the colour", "Show", "Hide", "Change the opacity", "Change the size", "Pulse"]
PARAMS = {"label": "Caption", "source": "Source", "unit": "Unit", "top": "Maximum", "tint": "Colour", "scale": "Multiplier", "digits": "Decimals", "icon": "Icon", "title": "Title"}
FONTS = [("", "Barlow"), ("plex-medium", "IBM Plex Sans"), ("plex-bold", "IBM Plex Sans Bold"), ("hanken-medium", "Hanken Grotesk"), ("hanken-bold", "Hanken Grotesk Bold"), ("opensans-medium", "Open Sans"), ("opensans-bold", "Open Sans Bold")]


class Form:
    def __init__(self, ui, node, state, icons):
        self.ui, self.n, self.icons = ui, node, icons
        self.tokens = state["tokens"] or {}
        self.rows, self.setters = [], {}

    # --- kinds of rows

    def add(self, key, label, kind, setter, **more):
        self.rows.append(self.ui.Field(**{"key": key, "label": tr(label) if label else "", "kind": kind, "text": "", "number": 0, "digits": 0, "unit": "", "minimum": -100000, "maximum": 100000,
                                          "tint": slint.Color("#00000000"), "choice": -1, "options": slint.ListModel([]), "on": False, "off": False, **more}))
        self.setters[key] = setter

    def text(self, key, label, now, setter=None, hint=""):
        self.add(key, label, "text", setter or (lambda t, _: [(key, t)]), text=str(now), unit=hint)

    def number(self, key, label, now, unit="", low=-100000, high=100000, digits=0, setter=None, off=False):
        self.add(key, label, "number", setter or (lambda _, v: [(key, v)]), number=float(now or 0), unit=unit, minimum=low, maximum=high, digits=digits, off=off)

    def slider(self, key, label, now, unit, low, high, setter):
        self.add(key, label, "slider", setter, number=float(now), unit=unit, minimum=low, maximum=high)

    def color(self, key, label, now, setter=None):
        solid = self.solid(now)
        self.add(key, label, "color", setter or (lambda t, _: [(key, t)]), tint=slint.Color(solid or "#00000000"), text=solid or "–")

    def choice(self, key, label, names, values, now, setter=None):
        self.add(key, label, "choice", setter or (lambda _, i: [(key, values[int(i)])]), options=slint.ListModel([tr(n) for n in names]), choice=values.index(now) if now in values else -1)

    def toggle(self, key, label, now, setter):
        self.add(key, label, "toggle", setter, on=bool(now))

    def source(self, key, label, now, setter):
        self.add(key, label, "source", setter, choice=sources.index(now))

    def solid(self, v):
        """Colour behind a token or the last stop of a gradient."""
        for _ in range(9):
            if not (isinstance(v, str) and v.startswith("$")):
                break
            v = self.tokens.get(v[1:])
        if isinstance(v, dict):
            v = (v.get("stops") or [[0, None]])[-1][1]
        return v if isinstance(v, str) and v.startswith("#") else None

    def plain(self, v, default=0):
        if isinstance(v, str) and v.startswith("$"):
            v = self.tokens.get(v[1:])
        return v if isinstance(v, (int, float)) else default

    # --- forms

    def data(self):
        n, kind = self.n, self.n["type"]
        if kind == "instance":
            self.instance()
        elif kind == "text":
            self.words()
        elif kind in ("bar", "gauge"):
            self.meter()
        elif kind == "graph":
            self.graph()
        elif kind == "icon":
            names = [i for i in self.icons]
            self.choice("icon", "Icon", names, names, n.get("icon"))
        elif kind == "image":
            self.choice("fit", "Fit", ["Whole", "Fill and crop", "Stretch"], ["contain", "cover", "fill"], n.get("fit", "contain"))
        elif kind == "container":
            self.choice("direction", "Direction", ["In a row", "In a column"], ["row", "column"], n.get("direction", "column"))
            self.number("gap", "Gap", self.plain(n.get("gap")), "px", 0)
            pad = n.get("padding", 0)
            self.number("padding", "Padding", self.plain(pad if not isinstance(pad, list) else pad[0]), "px", 0)
            for i, (key, label) in enumerate((("frame-w", "Frame width"), ("frame-h", "Frame height"))):
                size = n.get("size", ["auto", "auto"])
                fixed = isinstance(size[i], (int, float))

                def frame(_, v, i=i, size=size):
                    return [("size", [round(v) or "auto" if j == i else s for j, s in enumerate(size)])]

                self.number(key, label, size[i] if fixed else 0, "px", 0, setter=frame, off=not fixed)
            self.choice("align", "Across", ["Start", "Centre", "End", "Stretch"], ["start", "center", "end", "stretch"], n.get("align", "start"))
            self.choice("justify", "Along", ["Start", "Centre", "End", "Spread out"], ["start", "center", "end", "between"], n.get("justify", "start"))
        return self

    def words(self):
        n = self.n
        bind = (n.get("bind") or {}).get("text")
        bound = isinstance(bind, dict)

        def switch(_, i):
            # the new content first: a text without any content is not valid
            if i:
                return [("bind.text", {"key": "fps"}), ("text", None)]
            return [("text", n.get("text") or tr("Text")), ("bind.text", None)]

        self.choice("mode", "Shows", ["Own text", "A measured value"], [False, True], bound, switch)
        if not bound:
            self.text("text", "Text", n.get("text", ""))
            return
        key = bind.get("key", "")

        def pick(_, i):
            key = sources.KEYS[int(i)]
            unit, factor, digits, _top = sources.shape(key)
            fresh = {"key": key, **({"suffix": unit} if unit else {}), **({"scale": factor} if factor != 1 else {}), **({"decimals": digits} if digits else {})}
            return [("bind.text", {**fresh, **{k: bind[k] for k in ("prefix", "missing") if k in bind}})]

        self.source("source", "Source", key, pick)
        if not str(key).startswith("@") and sources.index(key) >= 0 and key.split(".")[-1] not in ("name", "driver", "app", "engine", "proton", "resolution", "clock"):
            self.number("decimals", "Decimals", bind.get("decimals", 0) if isinstance(bind.get("decimals", 0), (int, float)) else 0, "", 0, 4, setter=lambda _, v: [("bind.text.decimals", int(v))])
        self.text("prefix", "Before", bind.get("prefix", ""), lambda t, _: [("bind.text.prefix", t or None)])
        self.text("suffix", "After", bind.get("suffix", ""), lambda t, _: [("bind.text.suffix", t or None)])

    def meter(self):
        n = self.n
        v = n.get("value")
        key = v.get("key") if isinstance(v, dict) else v

        def pick(_, i):
            key = sources.KEYS[int(i)]
            _unit, factor, _digits, top = sources.shape(key)
            return [("value", {"key": key, "scale": factor} if factor != 1 else key), ("max", top)]

        self.source("source", "Source", key, pick)
        self.number("min", "Minimum", self.plain(n.get("min", 0)))
        self.number("max", "Maximum", self.plain(n.get("max", 100), 100))

    def graph(self):
        n = self.n

        def pick(_, i):
            key = sources.KEYS[int(i)]
            return [("source", key), ("max", None if key == "frames" else sources.shape(key)[3])]

        self.source("source", "Source", n.get("source", "frames"), pick)
        self.choice("kind", "Style", ["Line", "Area", "Bars"], ["line", "area", "bars"], n.get("kind", "line"))
        self.number("seconds", "Shows the last", self.plain(n.get("seconds", 10), 10), "s", 1, 60)
        self.number("min", "Minimum", self.plain(n.get("min", 0)))
        self.number("max", "Maximum", self.plain(n.get("max"), 0), "", 0, setter=lambda _, v: [("max", v or None)], off=n.get("max") is None)
        self.number("target", "Target line", self.plain(n.get("target"), 0), "", 0, digits=1, setter=lambda _, v: [("target", v or None)], off=n.get("target") is None)

    def instance(self):
        looks = sources.LOOKS
        if self.n["component"] in [k for k, _ in looks]:
            self.choice("component", "Shown as", [name for _, name in looks], [k for k, _ in looks], self.n["component"])
        for key, v in (self.n.get("params") or {}).items():
            label, path = PARAMS.get(key, key.capitalize()), f"params.{key}"
            if key == "icon":
                self.choice(path, label, self.icons, self.icons, v)
            elif key == "source":
                def pick(_, i):
                    key = sources.KEYS[int(i)]
                    unit, factor, digits, top = sources.shape(key)
                    fresh = {"source": key, "unit": unit, "top": top, "scale": factor, "digits": digits}
                    return [(f"params.{k}", x) for k, x in fresh.items() if k in self.n["params"]]
                self.source(path, label, v, pick)
            elif isinstance(v, str) and (key == "tint" or v.startswith(("#", "$"))):
                self.color(path, label, v)
            elif isinstance(v, bool):
                self.toggle(path, label, v, lambda _, x, path=path: [(path, bool(x))])
            elif isinstance(v, (int, float)):
                if key == "scale":
                    continue
                self.number(path, label, v, digits=0 if v == int(v) else 2, setter=lambda _, x, path=path: [(path, int(x) if x == int(x) else x)])
            else:
                self.text(path, label, v)

    def look(self):
        n, kind = self.n, self.n["type"]
        if kind not in ("image", "group", "instance", "repeat"):
            self.color("color", "Colour", n.get("color"))
        if kind in ("bar", "gauge"):
            self.color("track", "Track", n.get("track"))
        if kind == "graph" and n.get("kind") == "area":
            self.color("fill", "Fill", n.get("fill"))
        if kind == "text":
            self.choice("weight", "Weight", ["Regular", "Medium", "Bold"], [500, 600, 700], n.get("weight", 500))
            self.choice("align", "Alignment", ["Left", "Centre", "Right"], ["left", "center", "right"], n.get("align", "left"))
            self.choice("font", "Font", [f[1] for f in FONTS], [f[0] for f in FONTS], n.get("font", ""), lambda _, i: [("font", FONTS[int(i)][0] or None)])
        if kind == "bar":
            self.choice("direction", "Direction", ["To the right", "To the left", "Up", "Down"], ["right", "left", "up", "down"], n.get("direction", "right"))
        if kind in ("bar", "gauge"):
            self.number("segments", "Segments", self.plain(n.get("segments", 0)), "", 0, 60, setter=lambda _, v: [("segments", int(v) or None)])
        if kind == "gauge":
            self.number("thickness", "Thickness", self.plain(n.get("thickness", 8), 8), "px", 1, 200)
            self.number("start", "Start angle", self.plain(n.get("start", 135), 135), "°", -360, 360)
            self.number("sweep", "Arc", self.plain(n.get("sweep", 270), 270), "°", 1, 360)
        if kind == "graph":
            self.number("stroke", "Thickness", self.plain(n.get("stroke", 1.5), 1.5), "px", 0.5, 12, 1)
        if kind == "line":
            self.number("width", "Thickness", self.plain(n.get("width", 2), 2), "px", 0.5, 100, 1)
        if kind in ("rect", "container", "bar"):
            self.number("radius", "Rounding", self.plain(n.get("radius", 0)), "px", 0, 400)
        if kind in ("rect", "container", "ellipse"):
            line = n.get("stroke") or {}
            width = line.get("width", 0) if isinstance(line, dict) else 0
            tint = line.get("color", "#FFFFFF") if isinstance(line, dict) else "#FFFFFF"
            self.number("outline", "Outline", width, "px", 0, 40, setter=lambda _, v: [("stroke", {"color": tint, "width": v} if v else None)])
            if width:
                self.color("outline-color", "Outline colour", tint, lambda t, _: [("stroke", {"color": t, "width": width})])
            self.toggle("shadow", "Shadow", n.get("shadow"), lambda _, v: [("shadow", {"color": "#00000090", "offset": [0, 4], "blur": 12} if v else None)])
        self.slider("opacity", "Opacity", round(self.plain(n.get("opacity", 1), 1) * 100), "%", 0, 100, lambda _, v: [("opacity", v / 100)])
        if kind != "repeat":
            self.number("scale", "Scale", round(self.plain(n.get("scale", 1), 1) * 100), "%", 10, 500, setter=lambda _, v: [("scale", v / 100 if v != 100 else None)])
        return self

    def motion(self):
        n = self.n
        motion = n.get("motion") or {}
        styles = [None, ["fade"], ["slide"], ["fade", "slide"], ["scale"], ["fade", "scale"]]
        names = ["None", "Fade", "Slide", "Fade and slide", "Grow", "Fade and grow"]
        for key, label in (("appear", "Appears"), ("disappear", "Disappears")):
            now = motion.get(key) or {}
            effect = next((s for s in styles[1:] if sorted(s) == sorted(now.get("effect", []))), None)

            def style(_, i, key=key, now=now):
                effect = styles[int(i)]
                slide = {"offset": now.get("offset", [0, -16])} if effect and "slide" in effect else {}
                return [(f"motion.{key}", {"effect": effect, "ms": now.get("ms", 220), **slide} if effect else None)]

            self.choice(key, label, names, styles, effect, style)
            if effect:
                self.number(f"{key}-ms", "Time", now.get("ms", 220), "ms", 0, 5000, setter=lambda _, v, key=key, now=now: [(f"motion.{key}", {**now, "ms": int(v)})])
        if n["type"] in ("bar", "gauge"):
            self.number("smooth", "Smooth movement", motion.get("smooth_ms", 0), "ms", 0, 5000, setter=lambda _, v: [("motion.smooth_ms", int(v) or None)])
        return self


# --- rules

def read_rule(ui, r, form):
    blank = {"source": -1, "op": -1, "value": 0, "hysteresis": 0, "wait": 0, "effect": -1, "tint": slint.Color("#00000000"), "code": "", "amount": 0, "fade": 0, "complex": ""}
    when, effect = r.get("when") or {}, r.get("set") or {}
    known = {"visible", "color", "opacity", "scale", "pulse"}
    if any(k in when for k in ("all", "any", "not")) or len(effect) != 1 or not set(effect) <= known or when.get("op") not in OPS:
        parts = when.get("all") or when.get("any") or [when.get("not") or when]
        seen = ", ".join(sources.name(p.get("key", "?")) for p in parts if isinstance(p, dict))
        return ui.Rule(**{**blank, "complex": tr("Several conditions or effects ({}). The rule works, but can only be removed here.", seen)})
    (what, v), = effect.items()
    kind = {"color": 0, "visible": 1 if v else 2, "opacity": 3, "scale": 4, "pulse": 5}[what]
    code = form.solid(v) if kind == 0 else None
    limit = when.get("value", 0)
    return ui.Rule(**{**blank, "source": sources.index(when.get("key")), "op": OPS.index(when["op"]), "value": float(limit) if isinstance(limit, (int, float)) else 0, "hysteresis": float(when.get("hysteresis", 0)),
                      "wait": float(when.get("for_ms", 0)), "effect": kind, "tint": slint.Color(code or "#00000000"), "code": code or "", "amount": float(v) * 100 if kind in (3, 4) else 0, "fade": float(r.get("transition_ms", 0))})


def change_rule(rules, i, what, v):
    """Returns the new list of rules."""
    rules = [{**r, "when": dict(r.get("when") or {}), "set": dict(r.get("set") or {})} for r in rules]
    if what == "add":
        return [*rules, {"when": {"key": "gpu.temperature_c", "op": ">", "value": 85, "hysteresis": 3, "for_ms": 500}, "set": {"color": "#FF7264"}, "transition_ms": 200}]
    if what == "remove":
        return rules[:i] + rules[i + 1:]
    r = rules[i]
    when = r["when"]
    if what == "source":
        when["key"] = sources.KEYS[int(v)]
    elif what == "op":
        op = OPS[int(v)]
        when["op"] = op
        if op in ("missing", "present"):
            for k in ("value", "hysteresis"):
                when.pop(k, None)
        else:
            when.setdefault("value", 0)
    elif what in ("value", "hysteresis"):
        when[what] = v
        if what == "hysteresis" and not v:
            when.pop(what)
    elif what == "wait":
        when["for_ms"] = int(v)
        if not v:
            when.pop("for_ms")
    elif what == "effect":
        r["set"] = [{"color": "#FF7264"}, {"visible": True}, {"visible": False}, {"opacity": 0.5}, {"scale": 1.2}, {"pulse": {"period_ms": 900, "opacity": 0.45}}][int(v)]
        if int(v) == 5:
            r.pop("transition_ms", None)
    elif what == "amount":
        r["set"] = {next(iter(r["set"])): v / 100}
    elif what == "color":
        r["set"] = {"color": v}
    elif what == "fade":
        r["transition_ms"] = int(v)
        if not v:
            r.pop("transition_ms")
    return rules


__all__ = ["ANCHORS", "Form", "KINDS", "OP_NAMES", "EFFECTS", "read_rule", "change_rule", "color", "number", "value"]

from __future__ import annotations

import html
import math
import re
from typing import Any

__all__ = ["chart"]

_FONT = "Barlow, 'IBM Plex Sans', sans-serif"
_WORDS = {
    "Frame time": "Frame time",
    "FPS": "FPS",
    "time": "time",
    "Results": "Results",
    "Run": "Run",
}
_DARK = {
    "text": "#F1F3F5", "soft": "#A8B0BA", "grid": "#3A414B",
    "a": "#72C7DE", "b": "#F09A84",
}
_LIGHT = {
    "text": "#20252B", "soft": "#66717D", "grid": "#D8DDE3",
    "a": "#176D88", "b": "#B64F4A",
}


def _clamp(value: float, low: float, high: float) -> float:
    return max(low, min(high, value))


def _num(value: float) -> str:
    text = f"{value:.2f}"
    return text.rstrip("0").rstrip(".") or "0"


def _xml(value: Any) -> str:
    text = str(value)
    text = "".join(c for c in text if c in "\t\n\r" or ord(c) >= 0x20)
    return html.escape(text, quote=True)


def _fit(value: Any, width: float, font_size: float) -> str:
    text = str(value)
    limit = max(1, int(width / max(font_size * 0.56, 1)))
    if len(text) <= limit:
        return text
    if limit == 1:
        return "…"
    return text[: limit - 1].rstrip() + "…"


def _safe_color(value: Any) -> str:
    text = str(value).strip()
    if not text or not re.fullmatch(r"[A-Za-z0-9#(),.%+\-\s]+", text):
        raise ValueError(f"invalid CSS colour: {value!r}")
    return text


def _is_dark(paper: str | None) -> bool:
    if paper is None:
        return False
    text = paper.strip().lstrip("#")
    if len(text) == 3 and all(c in "0123456789abcdefABCDEF" for c in text):
        text = "".join(c * 2 for c in text)
    if len(text) not in (6, 8) or not all(c in "0123456789abcdefABCDEF" for c in text):
        return True
    r, g, b = (int(text[i:i + 2], 16) / 255 for i in (0, 2, 4))
    def linear(c: float) -> float:
        return c / 12.92 if c <= .04045 else ((c + .055) / 1.055) ** 2.4
    return .2126 * linear(r) + .7152 * linear(g) + .0722 * linear(b) < .36


def _nice_top(value: float, target_ticks: int) -> tuple[float, float]:
    if not math.isfinite(value) or value <= 0:
        return 1.0, .2
    raw = value / max(target_ticks, 2)
    power = 10 ** math.floor(math.log10(raw))
    fraction = raw / power
    step = next((n * power for n in (1, 2, 2.5, 5, 10) if n >= fraction), 10 * power)
    top = math.ceil(value / step - 1e-12) * step
    return max(top, step), step


def _time_axis(seconds: float, target_ticks: int) -> tuple[float, float]:
    candidates = (5, 10, 15, 20, 30, 60, 120, 300, 600, 900, 1200,
                  1800, 3600, 7200)
    raw = max(seconds, 0) / max(target_ticks, 2)
    step = next((v for v in candidates if v >= raw), candidates[-1])
    if raw > candidates[-1]:
        step = math.ceil(raw / 3600) * 3600
    top = max(step, math.ceil(seconds / step - 1e-12) * step)
    return top, step


def _clock(seconds: float) -> str:
    whole = max(0, int(round(seconds)))
    minutes, secs = divmod(whole, 60)
    return f"{minutes}:{secs:02d}"


def _word(words: dict[str, Any], key: str) -> str:
    aliases = {"Frame time": "frame_time", "FPS": "fps", "Results": "results", "Run": "run"}
    if key in words:
        return str(words[key])
    alias = aliases.get(key)
    return str(words[alias]) if alias and alias in words else _WORDS[key]


def _series_path(ms_values: list[float], times: list[float], unit: str, total_axis_ms: float,
                 left: float, top: float, width: float, height: float,
                 y_top: float) -> tuple[str, str, int]:
    count = len(ms_values)
    max_bins = max(1, min(2000, int(width)))
    keep_all = count <= max_bins * 2
    points: list[tuple[float, float]] = []
    marks: list[float] = []

    def shown(ms: float) -> float:
        return ms if unit == "ms" else 1000.0 / ms

    if keep_all:
        marked = -1
        for ms, elapsed in zip(ms_values, times):
            value = shown(ms)
            x = left + width * elapsed / total_axis_ms
            points.append((x, value))
            column = int((x - left) * max_bins / max(width, 1))
            if value > y_top and column != marked:
                marks.append(x)
                marked = column
    else:
        current = -1
        lo: tuple[int, float, float] | None = None
        hi: tuple[int, float, float] | None = None

        def flush() -> None:
            nonlocal lo, hi
            if lo is None or hi is None:
                return
            if hi[2] > y_top:
                marks.append(hi[1])
            chosen = [lo] if lo[0] == hi[0] else sorted((lo, hi), key=lambda item: item[0])
            points.extend((item[1], item[2]) for item in chosen)

        for index, (ms, elapsed) in enumerate(zip(ms_values, times)):
            value = shown(ms)
            x = left + width * elapsed / total_axis_ms
            column = min(max_bins - 1, int((elapsed / total_axis_ms) * max_bins))
            if column != current:
                flush()
                current, lo, hi = column, (index, x, value), (index, x, value)
            else:
                if value < lo[2]:
                    lo = (index, x, value)
                if value > hi[2]:
                    hi = (index, x, value)
        flush()

    def xy(point: tuple[float, float]) -> str:
        x, value = point
        y = top + height * (1 - value / y_top)
        return f"{_num(x)} {_num(y)}"

    path = "" if not points else "M " + " L ".join(xy(point) for point in points)
    mark_path = " ".join(
        f"M {_num(x - 3)} {_num(top + 5)} L {_num(x)} {_num(top)} L {_num(x + 3)} {_num(top + 5)}"
        for x in marks
    )
    return path, mark_path, len(points)


def chart(runs, *, title, subtitle="", unit="ms", size=(1920, 1080),
          colors=None, paper="#14171C", words=None) -> str:
    """Return an editable SVG benchmark chart."""
    if not isinstance(runs, list) or len(runs) not in (1, 2):
        raise ValueError("runs must be a list containing one or two runs")
    if unit not in ("ms", "FPS"):
        raise ValueError("unit must be 'ms' or 'FPS'")
    try:
        width, height = (float(size[0]), float(size[1]))
    except (TypeError, ValueError, IndexError) as exc:
        raise ValueError("size must contain two numbers") from exc
    if not all(math.isfinite(v) and v >= 320 for v in (width, height)):
        raise ValueError("each canvas dimension must be at least 320")
    words = {} if words is None else dict(words)

    clean_runs = []
    shown_values: list[float] = []
    max_duration = 0.0
    for run in runs:
        if not isinstance(run, dict):
            raise ValueError("each run must be a dictionary")
        raw_ms = run.get("ms")
        if not isinstance(raw_ms, list) or not raw_ms:
            raise ValueError("each run needs a non-empty ms list")
        values, times = [], []
        duration = 0.0
        for raw in raw_ms:
            value = float(raw)
            if not math.isfinite(value) or value < 0 or (unit == "FPS" and value == 0):
                raise ValueError("frame times must be finite and positive for FPS")
            values.append(value)
            duration += value
            times.append(duration)
            shown_values.append(value if unit == "ms" else 1000.0 / value)
        # sampled runs have pauses between frames, so the sum of frame times is not their length
        if "at" in run:
            times = [float(t) for t in run["at"]]
            if len(times) != len(values) or not all(map(math.isfinite, times)) or times != sorted(times):
                raise ValueError("at needs a rising time for every frame")
            duration = max(duration, times[-1])
        stats = run.get("stats", [])
        if not isinstance(stats, list) or any(not isinstance(item, (tuple, list)) or len(item) != 2 for item in stats):
            raise ValueError("stats must be a list of (label, value) pairs")
        clean_runs.append({"name": str(run.get("name", "")), "ms": values, "at": times, "stats": stats})
        max_duration = max(max_duration, duration)

    ordered = sorted(shown_values)
    percentile = ordered[int((len(ordered) - 1) * .999)]
    target_y_ticks = max(4, min(9, int(height / 135)))
    y_top, y_step = _nice_top(percentile * 1.15, target_y_ticks)

    base = min(width, height)
    margin_x = _clamp(width * .055, 44, 112)
    margin_y = _clamp(height * .045, 32, 64)
    title_size = _clamp(base * .034, 27, 46)
    body_size = _clamp(base * .016, 14, 20)
    small_size = _clamp(base * .013, 12, 17)
    row_h = _clamp(base * .029, 27, 36)
    left = margin_x + _clamp(base * .062, 54, 82)
    right = width - margin_x
    title_y = margin_y + title_size * .72
    subtitle_y = title_y + title_size * .85
    plot_top = max(subtitle_y + body_size * 2.2, height * .145)

    labels: list[str] = []
    for run in clean_runs:
        for label, _ in run["stats"]:
            label = str(label)
            if label not in labels:
                labels.append(label)
    name_col = max(150.0, (right - left) * .27)
    stat_space = max(0.0, right - left - name_col)
    max_stats = max(1, int(stat_space / max(105, small_size * 6.2))) if labels else 0
    shown_labels = labels[:max_stats]
    omitted_stats = len(labels) > len(shown_labels)
    result_cols = len(shown_labels) + int(omitted_stats)
    results_rows = len(clean_runs) + 2
    results_h = results_rows * row_h + body_size * 1.35
    legend_h = row_h + body_size * 1.5
    x_axis_h = small_size * 4.8
    plot_bottom = height - margin_y - results_h - legend_h - x_axis_h
    if plot_bottom - plot_top < 180:
        plot_bottom = plot_top + 180
    plot_width = max(100.0, right - left)
    plot_height = max(180.0, plot_bottom - plot_top)

    x_top_s, x_step_s = _time_axis(max_duration / 1000, max(3, min(10, int(plot_width / 145))))
    total_axis_ms = x_top_s * 1000

    palette = dict(_DARK if _is_dark(paper) else _LIGHT)
    if colors is not None:
        unknown = set(colors) - set(palette)
        if unknown:
            raise ValueError(f"unknown colour keys: {', '.join(sorted(unknown))}")
        palette.update(colors)
    palette = {key: _safe_color(value) for key, value in palette.items()}
    paper_color = None if paper is None else _safe_color(paper)

    style = [
        f"text{{font-family:{_FONT};}}",
        f".paper{{fill:{paper_color or 'none'};}}",
        f".ink{{fill:{palette['text']};}}",
        f".soft{{fill:{palette['soft']};}}",
        f".grid-line{{fill:none;stroke:{palette['grid']};stroke-width:1;vector-effect:non-scaling-stroke;}}",
        f".axis-line{{fill:none;stroke:{palette['soft']};stroke-width:1;vector-effect:non-scaling-stroke;}}",
        f".series-a{{fill:none;stroke:{palette['a']};stroke-width:2;stroke-linejoin:round;stroke-linecap:round;vector-effect:non-scaling-stroke;}}",
        f".series-b{{fill:none;stroke:{palette['b']};stroke-width:2;stroke-linejoin:round;stroke-linecap:round;vector-effect:non-scaling-stroke;}}",
        f".key-a{{fill:{palette['a']};}}.key-b{{fill:{palette['b']};}}",
        f".title-text{{font-size:{_num(title_size)}px;font-weight:600;letter-spacing:.01em;}}",
        f".body-text{{font-size:{_num(body_size)}px;}}",
        f".small-text{{font-size:{_num(small_size)}px;}}",
        ".label-text{font-weight:600;letter-spacing:.035em;}",
    ]

    out = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{_num(width)}" height="{_num(height)}" viewBox="0 0 {_num(width)} {_num(height)}" role="img" aria-labelledby="svg-title svg-description">',
        f'<title id="svg-title">{_xml(title)}</title>',
        f'<desc id="svg-description">{_xml(subtitle or title)}</desc>',
        '<style>' + "".join(style) + '</style>',
        f'<defs><clipPath id="plot-clip"><rect x="{_num(left)}" y="{_num(plot_top)}" width="{_num(plot_width)}" height="{_num(plot_height)}"/></clipPath></defs>',
        '<g id="background">',
    ]
    if paper_color is not None:
        out.append(f'<rect class="paper" x="0" y="0" width="{_num(width)}" height="{_num(height)}"/>')
    out.extend(['</g>', '<g id="title">'])
    title_text = _fit(title, right - margin_x, title_size)
    out.append(f'<text class="ink title-text" x="{_num(margin_x)}" y="{_num(title_y)}">{_xml(title_text)}</text>')
    if subtitle:
        subtitle_text = _fit(subtitle, right - margin_x, body_size)
        out.append(f'<text class="soft body-text" x="{_num(margin_x)}" y="{_num(subtitle_y)}">{_xml(subtitle_text)}</text>')
    out.append('</g>')

    grid_d = []
    y_ticks = int(round(y_top / y_step))
    out.append('<g id="grid">')
    for i in range(y_ticks + 1):
        y = plot_bottom - plot_height * (i * y_step / y_top)
        grid_d.append(f'M {_num(left)} {_num(y)} H {_num(right)}')
    x_count = int(round(x_top_s / x_step_s))
    for i in range(x_count + 1):
        x = left + plot_width * i / max(x_count, 1)
        grid_d.append(f'M {_num(x)} {_num(plot_top)} V {_num(plot_bottom)}')
    out.append(f'<path class="grid-line" d="{" ".join(grid_d)}"/>')
    out.append('</g>')

    out.append('<g id="axis-x">')
    out.append(f'<path class="axis-line" d="M {_num(left)} {_num(plot_bottom)} H {_num(right)}"/>')
    for i in range(x_count + 1):
        x = left + plot_width * i / max(x_count, 1)
        anchor = "start" if i == 0 else "end" if i == x_count else "middle"
        out.append(f'<text class="soft small-text" text-anchor="{anchor}" x="{_num(x)}" y="{_num(plot_bottom + small_size * 1.55)}">{_clock(i * x_step_s)}</text>')
    out.append(f'<text class="soft small-text label-text" text-anchor="middle" x="{_num((left + right) / 2)}" y="{_num(plot_bottom + small_size * 3)}">{_xml(_word(words, "time"))}</text>')
    out.append('</g>')

    out.append('<g id="axis-y">')
    out.append(f'<path class="axis-line" d="M {_num(left)} {_num(plot_top)} V {_num(plot_bottom)}"/>')
    decimals = 0 if y_step >= 1 else max(1, -int(math.floor(math.log10(y_step))))
    for i in range(y_ticks + 1):
        value = min(y_top, i * y_step)
        y = plot_bottom - plot_height * value / y_top
        label = f"{value:.{decimals}f}"
        if decimals:
            label = label.rstrip("0").rstrip(".")
        out.append(f'<text class="soft small-text" text-anchor="end" x="{_num(left - 12)}" y="{_num(y + small_size * .35)}">{label}</text>')
    y_label = f'{_word(words, "Frame time" if unit == "ms" else "FPS")} ({unit})' if unit == "ms" else _word(words, "FPS")
    y_x = margin_x + body_size * .25
    y_mid = (plot_top + plot_bottom) / 2
    out.append(f'<text class="soft small-text label-text" text-anchor="middle" transform="translate({_num(y_x)} {_num(y_mid)}) rotate(-90)">{_xml(y_label)}</text>')
    out.append('</g>')

    for index, run in enumerate(clean_runs):
        group_id = "run-a" if index == 0 else "run-b"
        cls = "series-a" if index == 0 else "series-b"
        path, marks, point_count = _series_path(run["ms"], run["at"], unit, total_axis_ms, left, plot_top, plot_width, plot_height, y_top)
        out.append(f'<g id="{group_id}" data-points="{point_count}">')
        out.append(f'<path class="{cls}" clip-path="url(#plot-clip)" d="{path}"/>')
        if marks:
            out.append(f'<path class="{cls}" data-clipped="true" d="{marks}"/>')
        out.append('</g>')
    if len(clean_runs) == 1:
        out.append('<g id="run-b"></g>')

    legend_y = plot_bottom + x_axis_h + body_size * .6
    out.append('<g id="legend">')
    slot = plot_width / len(clean_runs)
    for index, run in enumerate(clean_runs):
        x = left + index * slot
        cls = "series-a" if index == 0 else "series-b"
        name = _fit(run["name"], slot - 48, body_size)
        out.append(f'<path class="{cls}" d="M {_num(x)} {_num(legend_y - body_size * .28)} H {_num(x + 26)}"/>')
        out.append(f'<text class="ink body-text" x="{_num(x + 38)}" y="{_num(legend_y)}">{_xml(name)}</text>')
    out.append('</g>')

    results_top = legend_y + legend_h
    out.append('<g id="results">')
    out.append(f'<text class="ink body-text label-text" x="{_num(left)}" y="{_num(results_top)}">{_xml(_word(words, "Results"))}</text>')
    header_y = results_top + row_h
    out.append(f'<text class="soft small-text label-text" x="{_num(left)}" y="{_num(header_y)}">{_xml(_word(words, "Run"))}</text>')
    col_width = stat_space / max(result_cols, 1) if result_cols else stat_space
    for i, label in enumerate(shown_labels):
        x = left + name_col + i * col_width
        out.append(f'<text class="soft small-text label-text" x="{_num(x)}" y="{_num(header_y)}">{_xml(_fit(label, col_width - 10, small_size))}</text>')
    if omitted_stats:
        x = left + name_col + len(shown_labels) * col_width
        out.append(f'<text class="soft small-text label-text" x="{_num(x)}" y="{_num(header_y)}">…</text>')
    lookup_labels = shown_labels
    for row, run in enumerate(clean_runs):
        y = header_y + (row + 1) * row_h
        out.append(f'<text class="ink body-text" x="{_num(left)}" y="{_num(y)}">{_xml(_fit(run["name"], name_col - 18, body_size))}</text>')
        values = {str(label): value for label, value in run["stats"]}
        for i, label in enumerate(lookup_labels):
            x = left + name_col + i * col_width
            value = values.get(label, "—")
            out.append(f'<text class="ink body-text" x="{_num(x)}" y="{_num(y)}">{_xml(_fit(value, col_width - 10, body_size))}</text>')
        if omitted_stats:
            x = left + name_col + len(shown_labels) * col_width
            out.append(f'<text class="soft body-text" x="{_num(x)}" y="{_num(y)}">…</text>')
    out.append('</g>')
    out.append('</svg>')
    return "\n".join(out)

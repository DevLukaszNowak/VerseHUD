"""Number formatting shared by every screen."""
from . import lang

THIN = "\u202f"


def number(v, digits=0):
    if v is None:
        return "–"
    s = f"{v:,.{digits}f}".replace(",", THIN)
    return local(s).replace("-", "−")


def local(s):
    """Decimal mark of the language."""
    return s.replace(".", ",") if lang.code == "pl" else s


def value(text):
    """A number typed by hand, with either decimal mark, or None."""
    try:
        return float(text.strip().replace(",", ".").replace("−", "-").replace(THIN, "").replace(" ", ""))
    except ValueError:
        return None


def clock(ms, digits=2):
    s = max(0.0, ms) / 1000
    m, s = divmod(s, 60)
    if m:
        text = f"{int(m)}:{s:0{3 + digits if digits else 2}.{digits}f}"
        return local(text)
    return local(f"{s:.{digits}f}") + " s"


def nice_top(v, steps=4):
    """Round axis end and its number of equal steps."""
    import math

    if not v or v <= 0:
        return 1.0, steps
    raw = v / steps
    base = 10 ** math.floor(math.log10(raw))
    for m in (1, 2, 2.5, 5, 10):
        if raw <= m * base * 1.0001:
            step = m * base
            break
    n = math.ceil(v / step - 1e-9)
    return step * n, n


def ticks(start, end, most=8):
    """Round moments between start and end, in the unit given."""
    import math

    span = max(end - start, 1e-9)
    base = 10 ** math.floor(math.log10(span / most))
    for m in (1, 2, 5, 10):
        if span / (m * base) <= most:
            step = m * base
            break
    first = math.ceil(start / step - 1e-9)
    out = []
    while first * step <= end + 1e-9:
        out.append(first * step)
        first += 1
    digits = max(0, -math.floor(math.log10(step) + 1e-9))
    return out, digits


def color(code):
    """'#RRGGBB[AA]' of a composition as '#RRGGBBAA'."""
    code = code.lstrip("#").upper()
    return "#" + (code if len(code) == 8 else code + "FF")

"""Values an overlay can show, in the order of the list."""
from .lang import tr

GIB = 1 / 2**30
# key, name, group, unit, factor, digits, usual maximum
ALL = [
    ("fps", "Frames per second", "Performance", "", 1, 0, 240), ("frametime_ms", "Frame time", "Performance", " ms", 1, 1, 33),
    ("frames", "Frame times (graph)", "Performance", "", 1, 0, 33), ("avg_fps", "Average FPS", "Performance", "", 1, 0, 240),
    ("low1_avg_fps", "1% low", "Performance", "", 1, 0, 240), ("low01_avg_fps", "0.1% low", "Performance", "", 1, 0, 240), ("spikes_10s", "Spikes in 10 s", "Performance", "", 1, 0, 20),
    ("gpu.load", "GPU load", "Graphics card", "%", 1, 0, 100), ("gpu.temperature_c", "GPU temperature", "Graphics card", "°C", 1, 0, 110), ("gpu.hotspot_c", "GPU hot spot", "Graphics card", "°C", 1, 0, 110),
    ("gpu.memory_temperature_c", "GPU memory temperature", "Graphics card", "°C", 1, 0, 110), ("gpu.power_w", "GPU power", "Graphics card", " W", 1, 0, 300), ("gpu.mhz", "GPU clock", "Graphics card", " MHz", 1, 0, 3000),
    ("gpu.memory_mhz", "GPU memory clock", "Graphics card", " MHz", 1, 0, 3000), ("gpu.fan_rpm", "GPU fan", "Graphics card", " RPM", 1, 0, 3500),
    ("gpu.vram_used_bytes", "GPU memory in use", "Graphics card", " GiB", GIB, 1, 8), ("gpu.vram_total_bytes", "GPU memory in total", "Graphics card", " GiB", GIB, 0, 24),
    ("gpu.name", "GPU name", "Graphics card", None, 1, 0, 0), ("gpu.driver", "GPU driver", "Graphics card", None, 1, 0, 0),
    ("cpu.load", "CPU load", "Processor and memory", "%", 1, 0, 100), ("cpu.temperature_c", "CPU temperature", "Processor and memory", "°C", 1, 0, 100), ("cpu.mhz", "CPU clock", "Processor and memory", " MHz", 1, 0, 5500),
    ("cpu.name", "CPU name", "Processor and memory", None, 1, 0, 0), ("ram.used_bytes", "RAM in use", "Processor and memory", " GiB", GIB, 1, 32), ("ram.total_bytes", "RAM in total", "Processor and memory", " GiB", GIB, 0, 64),
    ("swap.used_bytes", "Swap in use", "Processor and memory", " GiB", GIB, 1, 16),
    ("recording", "Recording", "Other", None, 1, 0, 1), ("recording_s", "Recording time", "Other", " s", 1, 0, 60), ("session_s", "Time in the game", "Other", " s", 1, 0, 3600), ("clock", "Clock", "Other", None, 1, 0, 0),
    ("controller.battery_percent", "Controller battery", "Other", "%", 1, 0, 100), ("battery.percent", "Battery", "Other", "%", 1, 0, 100),
    ("app", "Game", "Other", None, 1, 0, 0), ("engine", "Engine (DXVK, VKD3D)", "Other", None, 1, 0, 0), ("proton", "Proton version", "Other", None, 1, 0, 0), ("resolution", "Resolution", "Other", None, 1, 0, 0),
]
# readings offered as separate blocks, with the caption on the overlay
SINGLE = {
    "fps": "FPS", "frametime_ms": "FRAME TIME", "avg_fps": "AVG", "low1_avg_fps": "1% LOW", "low01_avg_fps": "0.1% LOW", "spikes_10s": "SPIKES / 10 s",
    "gpu.load": "GPU", "gpu.temperature_c": "GPU TEMP", "gpu.hotspot_c": "HOTSPOT", "gpu.memory_temperature_c": "VRAM TEMP", "gpu.power_w": "GPU POWER", "gpu.mhz": "GPU CLOCK",
    "gpu.memory_mhz": "VRAM CLOCK", "gpu.fan_rpm": "GPU FAN", "gpu.vram_used_bytes": "VRAM", "gpu.vram_total_bytes": "VRAM TOTAL", "gpu.driver": "DRIVER",
    "cpu.load": "CPU", "cpu.temperature_c": "CPU TEMP", "cpu.mhz": "CPU CLOCK", "ram.used_bytes": "RAM", "ram.total_bytes": "RAM TOTAL", "swap.used_bytes": "SWAP",
    "controller.battery_percent": "PAD", "battery.percent": "BATTERY", "app": "GAME", "engine": "ENGINE", "proton": "PROTON", "resolution": "RESOLUTION",
}
SHELVES = {"Performance": "Readings: performance", "Graphics card": "Readings: graphics card", "Processor and memory": "Readings: processor and memory", "Other": "Readings: game and other"}
LOOKS = [("reading", "Number"), ("measurement-row", "Bar"), ("gauge", "Circular gauge"), ("temperature", "Graph")]
KEYS = [s[0] for s in ALL]
_by_key = {s[0]: s for s in ALL}


def block(key, caption):
    """An object that shows one reading and nothing else."""
    _, title, kind, unit, factor, digits, top = _by_key[key]
    node = {"id": key.replace(".", "-").replace("_", "-"), "name": tr(title), "type": "instance", "component": "reading", "offset": [100, 100], "extensions": {"group": tr(SHELVES[kind])}}
    if unit is None:
        node["component"], node["params"] = "information", {"label": caption, "source": key, "tint": "$text"}
    else:
        node["params"] = {"label": caption, "source": key, "unit": unit, "top": top, "tint": "$text", "scale": factor, "digits": digits}
    return node


def names():
    return [tr(s[1]) for s in ALL]


def index(key):
    return KEYS.index(key) if key in _by_key else -1


def name(key):
    return tr(_by_key[key][1]) if key in _by_key else key


def group(key):
    return tr(_by_key[key][2]) if key in _by_key else tr("Other")


def shape(key):
    """(unit, factor, digits, maximum) for a fresh binding."""
    s = _by_key.get(key)
    return (s[3] or "", s[4], s[5], s[6]) if s else ("", 1, 0, 100)

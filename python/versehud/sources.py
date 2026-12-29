"""Values an overlay can show, in the order of the list."""
from .lang import tr

GIB = 1 / 2**30
MB = 1e-6
# key, name, group, unit, factor, digits, usual maximum
ALL = [
    ("fps", "Frames per second", "Performance", "", 1, 0, 240), ("frametime_ms", "Frame time", "Performance", " ms", 1, 1, 33),
    ("frames", "Frame times (graph)", "Performance", "", 1, 0, 33), ("avg_fps", "Average FPS", "Performance", "", 1, 0, 240),
    ("low1_avg_fps", "1% low", "Performance", "", 1, 0, 240), ("low01_avg_fps", "0.1% low", "Performance", "", 1, 0, 240), ("spikes_10s", "Spikes in 10 s", "Performance", "", 1, 0, 20),
    ("gpu.load", "GPU load", "Graphics card", "%", 1, 0, 100), ("gpu.temperature_c", "GPU temperature", "Graphics card", "°C", 1, 0, 110), ("gpu.hotspot_c", "GPU hot spot", "Graphics card", "°C", 1, 0, 110),
    ("gpu.memory_temperature_c", "GPU memory temperature", "Graphics card", "°C", 1, 0, 110), ("gpu.power_w", "GPU power", "Graphics card", " W", 1, 0, 300), ("gpu.mhz", "GPU clock", "Graphics card", " MHz", 1, 0, 3000),
    ("gpu.memory_mhz", "GPU memory clock", "Graphics card", " MHz", 1, 0, 3000), ("gpu.fan_rpm", "GPU fan", "Graphics card", " RPM", 1, 0, 3500),
    ("gpu.fan_percent", "GPU fan speed", "Graphics card", "%", 1, 0, 100),
    ("gpu.vram_used_bytes", "GPU memory in use", "Graphics card", " GiB", GIB, 1, 8), ("gpu.vram_total_bytes", "GPU memory in total", "Graphics card", " GiB", GIB, 0, 24),
    ("process.vram_bytes", "GPU memory of the game", "Graphics card", " GiB", GIB, 1, 8), ("gpu.power_limit_w", "GPU power limit", "Graphics card", " W", 1, 0, 300),
    ("gpu.voltage_mv", "GPU voltage", "Graphics card", " mV", 1, 0, 1200), ("gpu.limit", "What holds the GPU back", "Graphics card", None, 1, 0, 0),
    ("gpu.name", "GPU name", "Graphics card", None, 1, 0, 0), ("gpu.driver", "GPU driver", "Graphics card", None, 1, 0, 0),
    ("cpu.load", "CPU load", "Processor and memory", "%", 1, 0, 100), ("cpu.temperature_c", "CPU temperature", "Processor and memory", "°C", 1, 0, 100), ("cpu.mhz", "CPU clock", "Processor and memory", " MHz", 1, 0, 5500),
    ("cpu.busiest_core_load", "Busiest CPU core", "Processor and memory", "%", 1, 0, 100),
    ("cpu.power_w", "CPU power", "Processor and memory", " W", 1, 0, 200),
    ("cpu.name", "CPU name", "Processor and memory", None, 1, 0, 0), ("ram.used_bytes", "RAM in use", "Processor and memory", " GiB", GIB, 1, 32), ("ram.total_bytes", "RAM in total", "Processor and memory", " GiB", GIB, 0, 64),
    ("process.rss_bytes", "RAM used by the game", "Processor and memory", " GiB", GIB, 1, 16), ("ram.temperature_c", "RAM temperature", "Processor and memory", "°C", 1, 0, 85),
    ("swap.used_bytes", "Swap in use", "Processor and memory", " GiB", GIB, 1, 16),
    ("recording", "Recording", "Other", None, 1, 0, 1), ("recording_s", "Recording time", "Other", " s", 1, 0, 60), ("session_s", "Time in the game", "Other", " s", 1, 0, 3600), ("clock", "Clock", "Other", None, 1, 0, 0),
    ("controller.battery_percent", "Controller battery", "Other", "%", 1, 0, 100), ("battery.percent", "Battery", "Other", "%", 1, 0, 100),
    ("battery.power_w", "Battery power", "Other", " W", 1, 1, 60), ("battery.minutes", "Battery time left", "Other", " min", 1, 0, 300),
    ("process.read_bytes_s", "Game reads from disk", "Other", " MB/s", MB, 0, 500), ("process.write_bytes_s", "Game writes to disk", "Other", " MB/s", MB, 0, 100),
    ("network.down_bytes_s", "Network, download", "Other", " MB/s", MB, 1, 50), ("network.up_bytes_s", "Network, upload", "Other", " MB/s", MB, 1, 20),
    ("app", "Game", "Other", None, 1, 0, 0), ("engine", "Engine (DXVK, VKD3D)", "Other", None, 1, 0, 0), ("proton", "Proton version", "Other", None, 1, 0, 0), ("resolution", "Resolution", "Other", None, 1, 0, 0),
    ("tools", "Active add-ons", "Other", None, 1, 0, 0), ("arch", "32-bit or 64-bit game", "Other", None, 1, 0, 0),
]
WORDS = {s[0] for s in ALL if s[3] is None}
# readings offered as separate blocks, with the caption on the overlay
SINGLE = {
    "fps": "FPS", "frametime_ms": "FRAME TIME", "avg_fps": "AVG", "low1_avg_fps": "1% LOW", "low01_avg_fps": "0.1% LOW", "spikes_10s": "SPIKES / 10 s",
    "gpu.load": "GPU", "gpu.temperature_c": "GPU TEMP", "gpu.hotspot_c": "HOTSPOT", "gpu.memory_temperature_c": "VRAM TEMP", "gpu.power_w": "GPU POWER", "gpu.mhz": "GPU CLOCK",
    "gpu.memory_mhz": "VRAM CLOCK", "gpu.fan_rpm": "GPU FAN", "gpu.fan_percent": "GPU FAN", "gpu.vram_used_bytes": "VRAM", "gpu.vram_total_bytes": "VRAM TOTAL", "gpu.driver": "DRIVER",
    "cpu.load": "CPU", "cpu.temperature_c": "CPU TEMP", "cpu.mhz": "CPU CLOCK", "cpu.power_w": "CPU POWER", "ram.used_bytes": "RAM", "ram.total_bytes": "RAM TOTAL", "swap.used_bytes": "SWAP",
    "controller.battery_percent": "PAD", "battery.percent": "BATTERY", "app": "GAME", "engine": "ENGINE", "proton": "PROTON", "resolution": "RESOLUTION",
    "process.vram_bytes": "GAME VRAM", "gpu.power_limit_w": "GPU LIMIT", "gpu.voltage_mv": "GPU VOLTAGE", "gpu.limit": "GPU STATE", "cpu.busiest_core_load": "TOP CORE", "process.rss_bytes": "GAME RAM",
    "ram.temperature_c": "RAM TEMP", "battery.power_w": "BATTERY W", "battery.minutes": "TIME LEFT", "process.read_bytes_s": "DISK READ", "process.write_bytes_s": "DISK WRITE",
    "network.down_bytes_s": "DOWNLOAD", "network.up_bytes_s": "UPLOAD", "tools": "ADD-ONS", "arch": "GAME TYPE",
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


def cores(count):
    """One small vertical bar for every thread of the processor, sixteen in a row."""
    def bar(i):
        alarm = {"when": {"key": f"cpu.{i}.load", "op": ">", "value": 90, "hysteresis": 5}, "set": {"color": "$bad"}}
        return {"id": f"core-{i}", "name": f"{i + 1}", "type": "bar", "size": [12, 40], "direction": "up", "value": f"cpu.{i}.load", "max": 100, "color": "$accent", "track": "#C2CBD833", "motion": {"smooth_ms": 180}, "rules": [alarm]}
    rows = [{"id": f"cores-row-{r}", "name": tr("Row") + f" {r + 1}", "type": "container", "direction": "row", "gap": 4, "nodes": [bar(i) for i in range(r * 16, min(count, r * 16 + 16))]} for r in range((count + 15) // 16)]
    title = {"id": "cores-label", "name": tr("Label"), "type": "text", "size": [60, 13], "text": "CPU", "color": "$text", "weight": 600, "align": "left", "fit": "shrink"}
    return {"id": "cpu-cores", "name": tr("CPU cores"), "type": "container", "direction": "column", "gap": 6, "padding": [14, 10], "color": "$ink", "offset": [100, 100], "nodes": [title, *rows], "extensions": {"group": tr(SHELVES["Processor and memory"])}}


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

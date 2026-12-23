"""The Rust engine as seen by the interface."""
import ctypes as c
import json
import os
from pathlib import Path

import slint

from .paths import SHARE



class EngineError(RuntimeError):
    pass


class Picture(c.Structure):
    _fields_ = [("data", c.c_void_p), ("x", c.c_int32), ("y", c.c_int32), ("w", c.c_uint32), ("h", c.c_uint32)]


def _library():
    places = [os.environ.get("VERSEHUD_ENGINE"), SHARE.parent / "lib/libgop_gui.so", "/app/lib/libgop_gui.so"]
    for place in filter(None, places):
        if Path(place).exists():
            return c.CDLL(str(place))
    raise EngineError("libgop_gui.so not found")


_lib = _library()
_lib.gui_new.restype = c.c_void_p
_lib.gui_drop.argtypes = [c.c_void_p]
_lib.gui_call.argtypes = [c.c_void_p, c.c_char_p]
_lib.gui_call.restype = c.c_void_p
_lib.gui_free.argtypes = [c.c_void_p]
_lib.gui_draw.argtypes = [c.c_void_p, c.c_uint32, c.c_uint32, c.c_bool, c.POINTER(Picture)]


_lib.gui_plot.argtypes = [c.c_void_p, c.c_char_p, c.POINTER(Picture)]


def _image(out):
    raw = (c.c_uint8 * (out.w * out.h * 4)).from_address(out.data)
    return slint.Image.load_from_array(memoryview(raw).cast("B").cast("B", (out.h, out.w, 4)))


class Studio:
    """One composition with its undo history, data and picture."""

    def __init__(self):
        self._ptr = _lib.gui_new()
        if not self._ptr:
            raise EngineError("engine did not start")

    def close(self):
        if self._ptr:
            _lib.gui_drop(self._ptr)
            self._ptr = None

    def __call__(self, do, **arguments):
        raw = _lib.gui_call(self._ptr, json.dumps({"do": do, **arguments}).encode())
        try:
            reply = json.loads(c.string_at(raw))
        finally:
            _lib.gui_free(raw)
        if "error" in reply:
            raise EngineError(reply["error"])
        return reply["ok"]

    def draw(self, width, height, whole=False):
        """(x, y, image) in pixels of that surface, or None when nothing changed."""
        out = Picture()
        state = _lib.gui_draw(self._ptr, width, height, whole, c.byref(out))
        if state < 0:
            raise EngineError("cannot draw the composition")
        if state == 0:
            return None
        return out.x, out.y, _image(out)

    def plot(self, **arguments):
        """A chart line as a white mask; the theme colours it."""
        out = Picture()
        if _lib.gui_plot(self._ptr, json.dumps(arguments).encode(), c.byref(out)) < 0:
            raise EngineError("cannot draw the chart")
        return _image(out)

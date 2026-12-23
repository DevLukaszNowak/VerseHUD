import ctypes as c
import json
import os
from weakref import finalize


class PerfError(RuntimeError):
    pass


_lib = c.CDLL(os.environ.get("GAMEOPT_PERF_LIB", "libgameopt_perf.so"))
_ptr, _text, _ns, _size = c.c_void_p, c.c_char_p, c.c_uint64, c.c_size_t
_MAX = 2**64 - 1


def _bind(name, result, *args):
    fn = getattr(_lib, "gop_" + name)
    fn.argtypes = args
    fn.restype = result
    return fn


if _bind("abi_version", c.c_uint32)() != 1:
    raise ImportError("unsupported gameopt_perf ABI")

_error = _bind("last_error", _text)
_open = _bind("open", _ptr, _text)
_close = _bind("close", None, _ptr)
_free = _bind("free", None, _ptr)
_metrics = _bind("metrics", _ptr, _ptr, _ns, _ns, c.c_double, c.c_double)
_chart = _bind("chart", _ptr, _ptr, _ns, _ns, _size)
_export = _bind("export", c.c_int, _ptr, _text, _text)
_render = _bind("render", c.c_int, _ptr, _text, _text, c.c_uint32, _text, _text, _text)
_compare = _bind("compare", _ptr, c.POINTER(_ptr), _size, c.POINTER(_ptr), _size)


def _checked(result):
    if not result:
        raise PerfError((_error() or b"operation failed").decode(errors="replace"))
    return result


def _json(ptr):
    _checked(ptr)
    try:
        return json.loads(c.string_at(ptr))
    finally:
        _free(ptr)


def _path(path):
    raw = os.fsencode(path)
    if b"\0" in raw:
        raise ValueError("embedded null byte")
    return raw


def _range(start, end):
    end = _MAX if end is None else end
    if not 0 <= start <= end <= _MAX:
        raise ValueError("invalid range")
    return start, end


class _Handle:
    def __init__(self, path):
        self.ptr = _checked(_open(_path(path)))
        finalize(self, _close, self.ptr).atexit = False


class Session:
    def __init__(self, path):
        self._handle = _Handle(path)

    def _acquire(self):
        handle = self._handle
        if handle is None:
            raise PerfError("session closed")
        return handle

    def close(self):
        self._handle = None

    def __enter__(self):
        self._acquire()
        return self

    def __exit__(self, *exc):
        self.close()

    def metrics(self, start_ns=0, end_ns=None, *, factor=2.5, excess_ms=4.0):
        handle = self._acquire()
        return _json(_metrics(handle.ptr, *_range(start_ns, end_ns), factor, excess_ms))

    def chart(self, columns, start_ns=0, end_ns=None):
        if not 1 <= columns <= 65536:
            raise ValueError("invalid column count")
        handle = self._acquire()
        return _json(_chart(handle.ptr, *_range(start_ns, end_ns), columns))

    def render(self, scene, path, width, title=None, subtitle=None, author=None):
        if not 1 <= width <= 7680:
            raise ValueError("invalid width")
        handle = self._acquire()
        labels = [None if s is None else _path(s) for s in (title, subtitle, author)]
        _checked(_render(handle.ptr, _path(scene), _path(path), width, *labels))

    def export(self, path, format="json", *, frames=False):
        if (frames and format != "json") or "\0" in format:
            raise ValueError("invalid export options")
        handle = self._acquire()
        name = b"json-frames" if frames else format.encode()
        _checked(_export(handle.ptr, name, _path(path)))


def compare(a, b):
    left = [s._acquire() for s in a]
    right = [s._acquire() for s in b]

    def array(handles):
        return (_ptr * len(handles))(*(h.ptr for h in handles))

    return _json(_compare(array(left), len(left), array(right), len(right)))

"""File dialogs of the desktop. The portal works inside and outside the sandbox and gives access
to the chosen file only. Without a portal kdialog or zenity are used."""
import ctypes as c
import itertools
import os
import subprocess
import threading
from pathlib import Path
from urllib.parse import unquote, urlparse

import slint

_count = itertools.count(1)


class NoDialog(RuntimeError):
    pass


def _quote(text):
    return "'" + text.replace("\\", "\\\\").replace("'", "\\'").replace("\n", " ") + "'"


class _Error(c.Structure):
    _fields_ = [("domain", c.c_uint32), ("code", c.c_int), ("message", c.c_char_p)]


def _portal(method, title, options):
    try:
        gio, glib = c.CDLL("libgio-2.0.so.0"), c.CDLL("libglib-2.0.so.0")
    except OSError as e:
        raise NoDialog(str(e)) from None
    ptr, text = c.c_void_p, c.c_char_p
    for lib, name, result, *arguments in (
        (gio, "g_bus_get_sync", ptr, c.c_int, ptr, ptr), (gio, "g_dbus_connection_get_unique_name", text, ptr),
        (gio, "g_dbus_connection_call_sync", ptr, ptr, text, text, text, text, ptr, ptr, c.c_int, c.c_int, ptr, ptr),
        (gio, "g_dbus_connection_signal_unsubscribe", None, ptr, c.c_uint), (glib, "g_variant_parse", ptr, ptr, text, ptr, ptr, ptr),
        (glib, "g_main_context_new", ptr), (glib, "g_main_context_push_thread_default", None, ptr), (glib, "g_main_context_pop_thread_default", None, ptr),
        (glib, "g_main_context_iteration", c.c_int, ptr, c.c_int), (glib, "g_variant_get_child_value", ptr, ptr, c.c_size_t),
        (glib, "g_variant_lookup_value", ptr, ptr, text, ptr), (glib, "g_variant_n_children", c.c_size_t, ptr),
        (glib, "g_variant_get_string", text, ptr, ptr), (glib, "g_variant_get_uint32", c.c_uint32, ptr),
    ):
        f = getattr(lib, name)
        f.restype, f.argtypes = result, arguments
    error = c.POINTER(_Error)()
    bus = gio.g_bus_get_sync(2, None, c.byref(error))
    if not bus:
        raise NoDialog("no session bus")
    token = f"versehud{os.getpid()}_{next(_count)}"
    sender = gio.g_dbus_connection_get_unique_name(bus).decode()[1:].replace(".", "_")
    path = f"/org/freedesktop/portal/desktop/request/{sender}/{token}"
    answer = {}

    def arrived(_bus, _sender, _path, _interface, _signal, parameters, _data):
        answer["code"] = glib.g_variant_get_uint32(glib.g_variant_get_child_value(parameters, 0))
        found = glib.g_variant_lookup_value(glib.g_variant_get_child_value(parameters, 1), b"uris", None)
        count = glib.g_variant_n_children(found) if found else 0
        answer["uris"] = [glib.g_variant_get_string(glib.g_variant_get_child_value(found, i), None).decode() for i in range(count)]

    kind = c.CFUNCTYPE(None, ptr, text, text, text, text, ptr, ptr)
    callback = kind(arrived)
    gio.g_dbus_connection_signal_subscribe.restype = c.c_uint
    gio.g_dbus_connection_signal_subscribe.argtypes = [ptr, text, text, text, text, text, c.c_int, kind, ptr, ptr]
    context = glib.g_main_context_new()
    glib.g_main_context_push_thread_default(context)
    try:
        watch = gio.g_dbus_connection_signal_subscribe(bus, b"org.freedesktop.portal.Desktop", b"org.freedesktop.portal.Request", b"Response", path.encode(), None, 0, callback, None, None)
        listed = ", ".join(f"{_quote(k)}: <{v}>" for k, v in {"handle_token": _quote(token), **options}.items())
        body = glib.g_variant_parse(None, f"('', {_quote(title)}, {{{listed}}})".encode(), None, None, c.byref(error))
        if not body:
            raise NoDialog(error.contents.message.decode() if error else "wrong request")
        sent = gio.g_dbus_connection_call_sync(bus, b"org.freedesktop.portal.Desktop", b"/org/freedesktop/portal/desktop", b"org.freedesktop.portal.FileChooser", method.encode(), body, None, 0, 10000, None, c.byref(error))
        if not sent:
            raise NoDialog(error.contents.message.decode() if error else "no portal")
        while not answer:
            glib.g_main_context_iteration(context, 1)
        gio.g_dbus_connection_signal_unsubscribe(bus, watch)
    finally:
        glib.g_main_context_pop_thread_default(context)
    return [Path(unquote(urlparse(u).path)) for u in answer["uris"]] if answer["code"] == 0 else []


def _tools(title, name, patterns, many, save):
    start = str(Path.home() / name) if name else str(Path.home())
    kde = ["kdialog", "--title", title, "--getsavefilename" if save else "--getopenfilename", start, " ".join(patterns) or "*"]
    gtk = ["zenity", "--file-selection", f"--title={title}", *(["--save", f"--filename={start}"] if save else []), *(["--file-filter=" + " ".join(patterns)] if patterns else [])]
    if many:
        kde += ["--multiple", "--separate-output"]
        gtk += ["--multiple", "--separator=\n"]
    for tool in (kde, gtk):
        try:
            done = subprocess.run(tool, capture_output=True, text=True)
        except FileNotFoundError:
            continue
        return [Path(p) for p in done.stdout.splitlines() if p.strip()]
    raise NoDialog("no file dialog on this system")


def ask(title, patterns=(), label="", name="", many=False, save=False):
    """Blocks, returns the chosen paths. Runs outside the thread of the window."""
    options = {}
    if patterns:
        options["filters"] = f"[({_quote(label)}, [{', '.join(f'(uint32 0, {_quote(p)})' for p in patterns)}])]"
    if save:
        options["current_name"] = _quote(name)
    elif many:
        options["multiple"] = "true"
    try:
        return _portal("SaveFile" if save else "OpenFile", title, options)
    except NoDialog:
        return _tools(title, name, patterns, many, save)


def choose(then, failed, **question):
    """Asks in the background and calls `then(paths)` in the thread of the window. Nothing happens after a cancel."""

    def work():
        try:
            paths = ask(**question)
        except NoDialog as e:
            message = str(e)
            slint.native.invoke_from_event_loop(lambda: failed(message))
            return
        if paths:
            slint.native.invoke_from_event_loop(lambda: then(paths))

    threading.Thread(target=work, daemon=True).start()

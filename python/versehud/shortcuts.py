"""Global shortcuts through the portal of the desktop. They work while the program is running, also over a game."""
import ctypes as c
import secrets
import threading


_BUS_SESSION = 2
_DEST = b"org.freedesktop.portal.Desktop"
_DESKTOP = b"/org/freedesktop/portal/desktop"
_GLOBAL = b"org.freedesktop.portal.GlobalShortcuts"
_REQUEST = b"org.freedesktop.portal.Request"
_SESSION = b"org.freedesktop.portal.Session"


class _GError(c.Structure):
    _fields_ = [("domain", c.c_uint32), ("code", c.c_int), ("message", c.c_char_p)]


_P = c.c_void_p
_S = c.c_char_p
_SIGNAL = c.CFUNCTYPE(None, _P, _S, _S, _S, _S, _P, _P)


class _PortalError(RuntimeError):
    pass


def _quote(value):
    if not isinstance(value, str):
        raise TypeError("D-Bus strings must be str")
    if "\0" in value:
        raise ValueError("D-Bus strings cannot contain NUL")
    escaped = (value.replace("\\", "\\\\").replace("'", "\\'")
               .replace("\n", "\\n").replace("\r", "\\r").replace("\t", "\\t"))
    return "'" + escaped + "'"


class _Bindings:
    def __init__(self):
        self.gio = c.CDLL("libgio-2.0.so.0")
        self.glib = c.CDLL("libglib-2.0.so.0")
        self.gobject = c.CDLL("libgobject-2.0.so.0")
        self._set(self.gio, "g_bus_get_sync", _P, c.c_int, _P, _P)
        self._set(self.gio, "g_dbus_connection_get_unique_name", _S, _P)
        self._set(self.gio, "g_dbus_connection_call_sync", _P, _P, _S, _S, _S,
                  _S, _P, _P, c.c_int, c.c_int, _P, _P)
        self._set(self.gio, "g_dbus_connection_signal_subscribe", c.c_uint, _P,
                  _S, _S, _S, _S, _S, c.c_int, _SIGNAL, _P, _P)
        self._set(self.gio, "g_dbus_connection_signal_unsubscribe", None, _P, c.c_uint)
        self._set(self.gio, "g_cancellable_new", _P)
        self._set(self.gio, "g_cancellable_cancel", None, _P)
        self._set(self.glib, "g_main_context_new", _P)
        self._set(self.glib, "g_main_context_push_thread_default", None, _P)
        self._set(self.glib, "g_main_context_pop_thread_default", None, _P)
        self._set(self.glib, "g_main_context_iteration", c.c_int, _P, c.c_int)
        self._set(self.glib, "g_main_context_wakeup", None, _P)
        self._set(self.glib, "g_main_context_unref", None, _P)
        self._set(self.glib, "g_variant_type_new", _P, _S)
        self._set(self.glib, "g_variant_type_free", None, _P)
        self._set(self.glib, "g_variant_parse", _P, _P, _S, _S, _P, _P)
        self._set(self.glib, "g_variant_get_child_value", _P, _P, c.c_size_t)
        self._set(self.glib, "g_variant_lookup_value", _P, _P, _S, _P)
        self._set(self.glib, "g_variant_n_children", c.c_size_t, _P)
        self._set(self.glib, "g_variant_get_string", _S, _P, _P)
        self._set(self.glib, "g_variant_get_uint32", c.c_uint32, _P)
        self._set(self.glib, "g_variant_unref", None, _P)
        self._set(self.glib, "g_error_free", None, _P)
        self._set(self.gobject, "g_object_unref", None, _P)

    @staticmethod
    def _set(lib, name, result, *arguments):
        function = getattr(lib, name)
        function.restype = result
        function.argtypes = list(arguments)

    def error(self, pointer, fallback):
        if not pointer:
            return fallback
        try:
            return pointer.contents.message.decode("utf-8", "replace")
        finally:
            self.glib.g_error_free(pointer)

    def parse(self, signature, text):
        variant_type = self.glib.g_variant_type_new(signature.encode())
        if not variant_type:
            raise _PortalError("invalid internal D-Bus signature")
        error = c.POINTER(_GError)()
        try:
            value = self.glib.g_variant_parse(
                variant_type, text.encode("utf-8"), None, None, c.byref(error))
        finally:
            self.glib.g_variant_type_free(variant_type)
        if not value:
            raise _PortalError("cannot build portal request: " + self.error(error, "invalid data"))
        return value

    def string(self, variant):
        raw = self.glib.g_variant_get_string(variant, None)
        return raw.decode("utf-8", "replace") if raw else ""


class Shortcuts:
    def __init__(self, app_id, shortcuts, pressed, failed):
        self.app_id = str(app_id)
        self._shortcuts = list(shortcuts)
        self._pressed = pressed
        self._failed = failed
        self._lock = threading.Lock()
        self._stop_event = threading.Event()
        self._thread = None
        self._triggers = {}
        self._failed_called = False
        self._api = None
        self._context = None
        self._cancellable = None

    def start(self):
        """Start portal setup in a daemon worker; this method does not block."""
        with self._lock:
            if self._thread is not None and self._thread.is_alive():
                return
            self._stop_event = threading.Event()
            self._triggers = {}
            self._thread = threading.Thread(
                target=self._work, name="VerseHUD global shortcuts", daemon=True)
            self._thread.start()

    def triggers(self):
        """Return a snapshot of shortcut IDs and desktop-provided descriptions."""
        with self._lock:
            return dict(self._triggers)

    def stop(self):
        """Close the portal session and wait at most two seconds for the worker."""
        with self._lock:
            self._stop_event.set()
            api = self._api
            context = self._context
            cancellable = self._cancellable
            thread = self._thread
            if api is not None and cancellable:
                api.gio.g_cancellable_cancel(cancellable)
            if api is not None and context:
                api.glib.g_main_context_wakeup(context)
        if thread is not None and thread is not threading.current_thread():
            thread.join(2.0)

    def _fail_once(self, text):
        with self._lock:
            if self._failed_called:
                return
            self._failed_called = True
        try:
            self._failed(text)
        except Exception:
            pass

    def _work(self):
        api = context = cancellable = bus = None
        session = None
        pushed = False
        subscriptions = []
        callbacks = []
        try:
            try:
                api = _Bindings()
            except OSError as error:
                raise _PortalError("required GIO libraries could not be loaded: " + str(error))
            context = api.glib.g_main_context_new()
            cancellable = api.gio.g_cancellable_new()
            if not context or not cancellable:
                raise _PortalError("GIO could not create the worker context")
            with self._lock:
                self._api = api
                self._context = context
                self._cancellable = cancellable
                stopped = self._stop_event.is_set()
            if stopped:
                api.gio.g_cancellable_cancel(cancellable)
                return

            api.glib.g_main_context_push_thread_default(context)
            pushed = True
            error = c.POINTER(_GError)()
            bus = api.gio.g_bus_get_sync(_BUS_SESSION, cancellable, c.byref(error))
            if not bus:
                raise _PortalError("no session D-Bus: " + api.error(error, "connection failed"))
            unique = api.gio.g_dbus_connection_get_unique_name(bus)
            if not unique:
                raise _PortalError("the session D-Bus did not assign a unique name")
            sender = unique.decode("ascii", "replace")[1:].replace(".", "_")

            create_token = self._token("create")
            session_token = self._token("session")
            create_text = "({%s},)" % ", ".join((
                "%s: <%s>" % (_quote("handle_token"), _quote(create_token)),
                "%s: <%s>" % (_quote("session_handle_token"), _quote(session_token)),
            ))
            result = self._request(api, context, bus, cancellable, sender,
                                   create_token, "CreateSession", "(a{sv})", create_text,
                                   lambda values: self._session_result(api, values),
                                   callbacks)
            session = result

            def activated(_bus, _sender, _path, _interface, _signal, parameters, _data):
                try:
                    path_value = api.glib.g_variant_get_child_value(parameters, 0)
                    id_value = api.glib.g_variant_get_child_value(parameters, 1)
                    try:
                        if api.string(path_value) != session:
                            return
                        shortcut_id = api.string(id_value)
                    finally:
                        api.glib.g_variant_unref(id_value)
                        api.glib.g_variant_unref(path_value)
                    try:
                        self._pressed(shortcut_id)
                    except Exception:
                        pass
                except Exception:
                    pass

            def changed(_bus, _sender, _path, _interface, _signal, parameters, _data):
                try:
                    path_value = api.glib.g_variant_get_child_value(parameters, 0)
                    array = api.glib.g_variant_get_child_value(parameters, 1)
                    try:
                        if api.string(path_value) != session:
                            return
                        latest = self._shortcut_array(api, array)
                    finally:
                        api.glib.g_variant_unref(array)
                        api.glib.g_variant_unref(path_value)
                    with self._lock:
                        self._triggers = latest
                except Exception:
                    pass

            def closed(_bus, _sender, _path, _interface, _signal, _parameters, _data):
                if not self._stop_event.is_set():
                    self._fail_once("Global shortcuts session was closed by the desktop.")
                self._stop_event.set()
                api.glib.g_main_context_wakeup(context)

            for interface, signal, path, function in (
                (_GLOBAL, b"Activated", _DESKTOP, activated),
                (_GLOBAL, b"ShortcutsChanged", _DESKTOP, changed),
                (_SESSION, b"Closed", session.encode(), closed),
            ):
                callback = _SIGNAL(function)
                callbacks.append(callback)
                subscriptions.append(api.gio.g_dbus_connection_signal_subscribe(
                    bus, _DEST, interface, signal, path, None, 0, callback, None, None))

            bind_token = self._token("bind")
            entries = []
            for item in self._shortcuts:
                if len(item) != 3:
                    raise _PortalError("each shortcut must contain id, description and preferred trigger")
                shortcut_id, description, preferred = item
                properties = ["%s: <%s>" % (_quote("description"), _quote(description))]
                if preferred:
                    properties.append("%s: <%s>" % (
                        _quote("preferred_trigger"), _quote(preferred)))
                entries.append("(%s, {%s})" % (_quote(shortcut_id), ", ".join(properties)))
            bind_text = "(%s, [%s], '', {%s: <%s>})" % (
                _quote(session), ", ".join(entries), _quote("handle_token"), _quote(bind_token))
            bound = self._request(api, context, bus, cancellable, sender,
                                  bind_token, "BindShortcuts", "(oa(sa{sv})sa{sv})", bind_text,
                                  lambda values: self._shortcuts_result(api, values),
                                  callbacks)
            with self._lock:
                self._triggers = bound
            while not self._stop_event.is_set():
                api.glib.g_main_context_iteration(context, 1)
        except _PortalError as error:
            if not self._stop_event.is_set():
                self._fail_once("Global shortcuts are unavailable: " + str(error))
        except Exception as error:
            if not self._stop_event.is_set():
                self._fail_once("Global shortcuts are unavailable: " + str(error))
        finally:
            if api is not None and bus:
                for subscription in subscriptions:
                    if subscription:
                        api.gio.g_dbus_connection_signal_unsubscribe(bus, subscription)
                if session:
                    self._close(api, bus, session, _SESSION)
            if api is not None and bus:
                api.gobject.g_object_unref(bus)
            if api is not None and context and pushed:
                api.glib.g_main_context_pop_thread_default(context)
            with self._lock:
                self._context = None
                self._cancellable = None
                self._api = None
            if api is not None and cancellable:
                api.gobject.g_object_unref(cancellable)
            if api is not None and context:
                api.glib.g_main_context_unref(context)

    @staticmethod
    def _token(kind):
        return "versehud_%s_%s" % (kind, secrets.token_hex(12))

    def _request(self, api, context, bus, cancellable, sender, token, method,
                 signature, text, reader, callbacks):
        expected = "/org/freedesktop/portal/desktop/request/%s/%s" % (sender, token)
        paths = {expected}
        answer = {}

        def response(_bus, _sender, path, _interface, _signal, parameters, _data):
            try:
                actual_path = path.decode("utf-8", "replace") if path else ""
                if actual_path not in paths:
                    return
                code_value = api.glib.g_variant_get_child_value(parameters, 0)
                values = api.glib.g_variant_get_child_value(parameters, 1)
                try:
                    answer["code"] = api.glib.g_variant_get_uint32(code_value)
                    answer["value"] = reader(values) if answer["code"] == 0 else None
                finally:
                    api.glib.g_variant_unref(values)
                    api.glib.g_variant_unref(code_value)
            except Exception as error:
                answer["error"] = str(error)
            api.glib.g_main_context_wakeup(context)

        callback = _SIGNAL(response)
        callbacks.append(callback)
        watch = api.gio.g_dbus_connection_signal_subscribe(
            bus, _DEST, _REQUEST, b"Response", None, None, 0, callback, None, None)
        request_path = None
        try:
            body = api.parse(signature, text)
            error = c.POINTER(_GError)()
            try:
                reply = api.gio.g_dbus_connection_call_sync(
                    bus, _DEST, _DESKTOP, _GLOBAL, method.encode(), body, None,
                    0, 5000, cancellable, c.byref(error))
            finally:
                api.glib.g_variant_unref(body)
            if not reply:
                raise _PortalError(method + " failed: " + api.error(error, "no portal reply"))
            try:
                value = api.glib.g_variant_get_child_value(reply, 0)
                try:
                    request_path = api.string(value)
                finally:
                    api.glib.g_variant_unref(value)
            finally:
                api.glib.g_variant_unref(reply)
            if not request_path:
                raise _PortalError(method + " returned no request handle")
            paths.add(request_path)
            while not answer and not self._stop_event.is_set():
                api.glib.g_main_context_iteration(context, 1)
            if self._stop_event.is_set() and not answer:
                self._close(api, bus, request_path, _REQUEST)
                raise _PortalError(method + " was stopped")
            if "error" in answer:
                raise _PortalError(method + " returned invalid data: " + answer["error"])
            code = answer.get("code", 2)
            if code == 1:
                raise _PortalError(method + " was cancelled by the user")
            if code != 0:
                raise _PortalError(method + " was refused by the desktop (response %d)" % code)
            return answer["value"]
        finally:
            if watch:
                api.gio.g_dbus_connection_signal_unsubscribe(bus, watch)
            callbacks.remove(callback)

    @staticmethod
    def _session_result(api, values):
        value = api.glib.g_variant_lookup_value(values, b"session_handle", None)
        if not value:
            raise _PortalError("CreateSession response omitted session_handle")
        try:
            session = api.string(value)
        finally:
            api.glib.g_variant_unref(value)
        if not session.startswith("/org/freedesktop/portal/desktop/session/"):
            raise _PortalError("CreateSession returned an invalid session handle")
        return session

    def _shortcuts_result(self, api, values):
        array = api.glib.g_variant_lookup_value(values, b"shortcuts", None)
        if not array:
            return {}
        try:
            return self._shortcut_array(api, array)
        finally:
            api.glib.g_variant_unref(array)

    @staticmethod
    def _shortcut_array(api, array):
        result = {}
        for index in range(api.glib.g_variant_n_children(array)):
            item = api.glib.g_variant_get_child_value(array, index)
            shortcut_id = api.glib.g_variant_get_child_value(item, 0)
            properties = api.glib.g_variant_get_child_value(item, 1)
            trigger = api.glib.g_variant_lookup_value(
                properties, b"trigger_description", None)
            try:
                result[api.string(shortcut_id)] = api.string(trigger) if trigger else ""
            finally:
                if trigger:
                    api.glib.g_variant_unref(trigger)
                api.glib.g_variant_unref(properties)
                api.glib.g_variant_unref(shortcut_id)
                api.glib.g_variant_unref(item)
        return result

    @staticmethod
    def _close(api, bus, path, interface):
        error = c.POINTER(_GError)()
        reply = api.gio.g_dbus_connection_call_sync(
            bus, _DEST, path.encode(), interface, b"Close", None, None,
            0, 500, None, c.byref(error))
        if reply:
            api.glib.g_variant_unref(reply)
        elif error:
            api.glib.g_error_free(error)

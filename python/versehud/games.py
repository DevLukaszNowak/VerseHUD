"""The screen “Show in a game”: which overlay, in which games, and what the running game says."""
import datetime
import os
import subprocess
import threading
import time

import slint

from . import capture, steam
from .lang import tr
from .paths import APP_ID, short
from .shortcuts import Shortcuts
from .text import number

OVERLAY = {
    "waiting": "The game is starting. The overlay appears with the first picture.",
    "drawing": "The overlay is on the screen.",
    "queue": "This game shows its picture in a way the overlay does not support yet.",
    "format": "The picture format of this game is not supported yet.",
    "failed": "Drawing failed, so the overlay was turned off. The game keeps running.",
    "off": "The overlay could not be opened. Save the project again and restart the game.",
}


class Games:
    def __init__(self, ui, notify, settings, library):
        self.ui, self.app, self.notify, self.settings, self.library = ui, ui.App, notify, settings, library
        self.found, self.on, self.blocked, self.wanted = [], set(), set(), {k: v for k, v in settings["steam_wanted"].items() if isinstance(v, list)}
        self.search, self.steams = "", {}
        self.keys = []
        self.timer = slint.Timer()
        app = self.app
        app.game_switch, app.game_play, app.game_search = self.switch, self.play, self.on_search
        app.game_order, app.pick_overlay, app.game_profile, app.show_result = self.order, self.pick, self.set_profile, self.show_result
        self.recording, self.result, self.results = {}, None, None
        app.record_minutes, app.record_delay = settings["record"]
        app.shortcuts, app.switch_shortcuts, app.all_games_off = settings["shortcuts"], self.switch_shortcuts, self.all_off
        self.keys_of_desktop = None
        if settings["shortcuts"]:
            self.switch_shortcuts(True)
        self.model = slint.ListModel([])
        app.games = self.model

    # --- opening

    def open(self, current=None):
        """`current` is the project on the canvas: whoever asks from there wants to see that one."""
        try:
            if capture.available() and not capture.OWN.ready():
                capture.OWN.prepare()
            self.steams = {("flatpak" if s.box else "native"): s for s in steam.installed()} if capture.available() else {}
            if "flatpak" in self.steams and not capture.BOXED.ready():
                capture.BOXED.prepare()
            if current or not capture.chosen():
                keys = self.library.list()
                if key := current or next(iter(keys), None):
                    capture.use(key)
            else:
                capture.publish()
        except OSError as e:
            self.notify(str(e), True)
        self.app.helper_note = "" if capture.available() else tr("This package does not contain the helper.")
        self.app.launch = capture.OWN.command()
        self.scan()
        self.show()
        self.tick()
        self.timer.start(slint.TimerMode.Repeated, datetime.timedelta(seconds=1), self.tick)

    def scan(self):
        self.found = []
        for place, s in self.steams.items():
            self.found += [(f"{place}:{app}", app, name, folder, s) for app, name, folder in s.games()]
        self.found.sort(key=lambda g: g[2].casefold())
        # a quick look now, the whole folder when the switch is turned on
        self.blocked = {key for key, app, _, folder, _ in self.found if steam.guarded(app, folder, depth=1)}
        for place, box in (("native", capture.OWN), ("flatpak", capture.BOXED)):
            if box.ready():
                box.name({app: name for key, app, name, _, _ in self.found if key.startswith(place)})
        self.read()

    def read(self):
        self.on = set()
        for place, s in self.steams.items():
            try:
                self.on |= {f"{place}:{app}" for app, o in s.options().items() if steam.OURS.search(o)}
            except (OSError, UnicodeError, steam.SteamError) as e:
                self.notify(tr("The settings of Steam cannot be read: {}", str(e)), True)

    # --- the list

    def show(self):
        app = self.app
        keys = self.library.list()
        self.keys = [k for k in keys if self.hud(k)]
        names = [self.library.name(k) for k in self.keys]
        app.overlays, app.profiles = slint.ListModel(names), slint.ListModel([tr("Usual overlay"), *names])
        own = capture.profiles()
        now = capture.chosen()
        app.overlay = self.keys.index(now) if now in self.keys else -1
        rows = []
        for key, _, name, _, s in self.found:
            if self.search not in name.casefold():
                continue
            on = self.wanted[key][0] if key in self.wanted else key in self.on
            note = tr("Has an anti-cheat, so the overlay stays off") if key in self.blocked else tr("After Steam is closed") if key in self.wanted else ""
            rows.append(self.ui.Game(key=key, name=name, note=note, on=on, blocked=key in self.blocked and key not in self.on, waiting=key in self.wanted, profile=self.keys.index(own[key]) + 1 if own.get(key) in self.keys else 0))
        # the ones already turned on first
        rows.sort(key=lambda r: not r.on)
        self.model = slint.ListModel(rows)
        app.games = self.model
        app.games_found = len(self.found)
        app.games_on = len([k for k in self.on if k not in self.wanted])
        lost = [short(p) for s in self.steams.values() for p in s.missing]
        app.games_note = tr("Not visible for this program: {}", ", ".join(lost)) if lost else ""
        app.steam_found = bool(self.steams)
        app.steam_boxed = "flatpak" in self.steams

    def hud(self, key):
        try:
            return '"use": "graphic"' not in (self.library.path(key) / "composition.json").read_text(encoding="utf-8")
        except OSError:
            return False

    def on_search(self, text):
        self.search = text.strip().casefold()
        self.show()

    def pick(self, i):
        capture.use(self.keys[i])
        self.show()

    def set_profile(self, game, i):
        try:
            capture.set_profile(game, self.keys[i - 1] if i else None)
        except OSError as e:
            self.notify(str(e), True)
        self.show()

    def game(self, key):
        return next((g for g in self.found if g[0] == key), None)

    def switch(self, key, on):
        _, app, name, folder, steam_ = self.game(key)
        if on and steam.guarded(app, folder):
            self.blocked.add(key)
            self.notify(tr("{} has an anti-cheat. The overlay could cost you the account, so it stays off.", name), True)
        elif on == (key in self.on):
            self.wanted.pop(key, None)
        else:
            self.wanted[key] = [on, steam_.account()]
        self.settle()
        self.remember()
        self.show()

    def remember(self, always=False):
        if always or self.settings["steam_wanted"] != self.wanted:
            self.settings["steam_wanted"] = dict(self.wanted)
            try:
                self.settings.save()
            except OSError as e:
                self.notify(tr("The settings were not saved: {}", str(e)), True)

    def settle(self):
        """Writes the waiting switches as soon as Steam is closed."""
        if not self.wanted:
            return
        self.steams = self.steams or {("flatpak" if s.box else "native"): s for s in steam.installed()}
        done = False
        for place, s in self.steams.items():
            mine = {k: v for k, v in self.wanted.items() if k.startswith(place + ":")}
            if not mine or s.running():
                continue
            helper = capture.BOXED if s.box else capture.OWN
            try:
                for account in {v[1] for v in mine.values()}:
                    if not s.change({k.split(":")[1]: v[0] for k, v in mine.items() if v[1] == account}, helper.command(), account):
                        mine = {k: v for k, v in mine.items() if v[1] != account}
            except (OSError, UnicodeError, steam.SteamError) as e:
                self.notify(tr("The options of Steam were not changed: {}", str(e)), True)
            done = True
            # an error is said once, the switch goes back to what Steam has
            self.wanted = {k: v for k, v in self.wanted.items() if k not in mine}
        if done:
            self.read()
            if self.app.dialog == "capture":
                self.show()
        self.remember()

    def play(self, key):
        app = key.split(":")[1]
        tool = ["xdg-open", f"steam://rungameid/{app}"]
        self.notify(tr("Starting {}", self.game(key)[2]))

        def work():
            try:
                failed = subprocess.run(tool, capture_output=True, timeout=30, env={k: v for k, v in os.environ.items() if k != "SLINT_BACKEND"}).returncode
            except (OSError, subprocess.TimeoutExpired):
                failed = True
            if failed:
                slint.native.invoke_from_event_loop(lambda: self.notify(tr("Steam did not answer. Start the game from Steam."), True))

        threading.Thread(target=work, daemon=True).start()

    # --- the running game

    def tick(self):
        if self.app.dialog != "capture":
            self.timer.stop()
            return
        app = self.app
        app.steam_on = any(s.running() for p, s in self.steams.items() if not self.wanted or any(k.startswith(p + ":") for k in self.wanted))
        app.steam_waits = len(self.wanted)
        if self.wanted and not app.steam_on:
            self.settle()
            app.steam_waits = len(self.wanted)
            self.show()
        self.refresh_shortcuts()
        sessions = self.sessions()
        now = {(place.root, s["key"]): place for _, s, place in sessions if s["live"] and s.get("recording") is not None}
        for key in set(self.recording) - set(now):
            state = next((s for _, s, place in sessions if (place.root, s["key"]) == key), {})
            self.recorded(next(p for p in capture.places() if p.root == key[0]), self.recording[key], state)
        self.recording = {key: self.recording.get(key) or time.time() for key in now}
        _, s, place = sessions[0] if sessions else (0, {}, None)
        live = bool(s.get("live"))
        app.game_live = live
        if not s:
            app.game_name = app.game_state = ""
            return
        name = s.get("name") or next((g[2] for g in self.found if g[1] == s.get("app")), None) or (s.get("executable") or "").replace("\\", "/").split("/")[-1] or tr("Game")
        app.game_name = name
        app.game_drawing = live and s.get("overlay") == "drawing"
        app.game_visible = bool(s.get("visible"))
        seconds = s.get("recording")
        app.game_recording = seconds is not None
        if live:
            text = tr(OVERLAY.get(s.get("overlay"), "The overlay is on the screen."))
            if app.game_drawing and not app.game_visible:
                text = tr("The overlay is hidden.")
            if s.get("fps") and app.game_drawing:
                text = f"{s['fps']:.0f} FPS. {text}"
            if app.game_recording:
                clock = lambda v: f"{int(v) // 60}:{int(v) % 60:02}"
                if s.get("starts_in"):
                    text = tr("Recording starts in {} s. Go back to the game.", s["starts_in"])
                else:
                    text = tr("Recording: {} of {}", clock(seconds), clock(s["of"])) if s.get("of") else tr("Recording: {}", clock(seconds))
        elif not s.get("vulkan"):
            text = tr("Last time this game did not use Vulkan, so the overlay could not appear. Games with OpenGL are not supported yet.")
        elif s.get("overlay") == "drawing":
            text = tr("Last time the overlay worked.")
        else:
            text = tr(OVERLAY.get(s.get("overlay"), OVERLAY["waiting"]))
        app.game_state = text

    def recorded(self, place, since, state):
        """The run is on the list and can be opened with one click."""
        place.collect()
        found = self.results.newest() if self.results else None
        if found and "saved" in state:
            found = next((r for r in self.results.runs if r["path"].name == state["saved"]), None)
        # a helper from 1.0.0 does not say what it has saved
        elif found and found["path"].stat().st_mtime < since:
            found = None
        if found:
            self.result, self.app.game_result = found["key"], tr("Recorded: {} FPS on average, 1% low {}", *(number(found["metrics"].get(k)) for k in ("avg_fps", "low1_avg_fps")))

    def show_result(self):
        self.app.game_result, self.app.dialog = "", ""
        self.results.on_open(self.result)
        self.app.page = 2
        self.app.page_opened(2)

    @staticmethod
    def sessions():
        """(age, state, place), the game that runs now first."""
        found = [(age, s, place) for place in capture.places() for age, s in place.sessions()]
        return sorted(found, key=lambda s: (not s[1]["live"], s[0]))

    # --- keys pressed over a game

    def switch_shortcuts(self, on):
        if self.keys_of_desktop:
            self.keys_of_desktop.stop()
            self.keys_of_desktop = None
        if on:
            later = slint.native.invoke_from_event_loop
            self.keys_of_desktop = Shortcuts(APP_ID, [("hud", tr("Show or hide the overlay"), "CTRL+ALT+H"), ("record", tr("Start or stop recording"), "CTRL+ALT+R")],
                                             lambda id: later(lambda: self.pressed(id)), lambda text: later(lambda: self.no_shortcuts(text)))
            self.keys_of_desktop.start()
        self.app.shortcuts = on
        self.refresh_shortcuts()
        if self.settings["shortcuts"] != on:
            self.settings["shortcuts"] = on
            self.remember(True)

    def no_shortcuts(self, text):
        if self.keys_of_desktop:
            self.switch_shortcuts(False)
            self.notify(tr("The desktop did not allow the shortcuts: {}", text), True)

    def refresh_shortcuts(self):
        keys = self.keys_of_desktop.triggers() if self.keys_of_desktop else {}
        app = self.app
        app.hud_key = keys.get("hud") or "Ctrl+Alt+H"
        app.record_key = keys.get("record") or "Ctrl+Alt+R"
        active = [tr("{}: overlay", keys["hud"])] if keys.get("hud") else []
        if keys.get("record"):
            active.append(tr("{}: recording", keys["record"]))
        if list(app.active_shortcuts) != active:
            app.active_shortcuts = slint.ListModel(active)
        app.shortcuts_text = tr("{} shows or hides the overlay. {} starts or stops recording.", app.hud_key, app.record_key)
        if self.keys_of_desktop:
            note = tr("Keep VerseHUD open. You can minimise it.") if keys else tr("Waiting for the consent of the desktop.")
            app.shortcuts_text += " " + note

    def pressed(self, id):
        running = next((s for _, s, _ in self.sessions() if s["live"]), None)
        if running is None:
            return
        if id == "hud":
            self.order("hud")
        elif running.get("recording") is not None:
            self.order("stop")
        else:
            # the player is in the game already, so there is nothing to wait for
            self.order("record", wait=0)

    def close(self):
        if self.keys_of_desktop:
            self.keys_of_desktop.stop()

    def all_off(self):
        """Before the program is removed: a game with our entry would not start without it."""
        for key in self.on:
            self.wanted[key] = [False, self.steams[key.split(":")[0]].account()]
        self.settle()
        self.remember()
        self.show()

    def order(self, command, wait=None):
        if command == "record":
            self.app.game_result = ""
            minutes, usual = self.app.record_minutes, self.app.record_delay
            command = f"record {round(minutes * 60)} {round(usual if wait is None else wait)}"
            wait = usual
            if [minutes, wait] != self.settings["record"]:
                self.settings["record"] = [minutes, wait]
                self.remember(True)
        if running := next(((s, place) for _, s, place in self.sessions() if s["live"]), None):
            try:
                running[1].order(running[0]["key"], command)
            except OSError as e:
                self.notify(str(e), True)

    def look_around(self):
        self.settle()
        if capture.BOXED.ready():
            capture.BOXED.collect()



"""Games of Steam and their launch options. Steam keeps the options in localconfig.vdf, reads it when
it starts and writes it when it quits, so a change is possible only while Steam is closed."""
import errno
import os
import re
from pathlib import Path

from .paths import DATA, HOME

NATIVE = [HOME / p for p in (".local/share/Steam", ".steam/steam", ".steam/debian-installation")]
BOX = HOME / ".var/app/com.valvesoftware.Steam"
BOXED = [BOX / p for p in (".local/share/Steam", "data/Steam")]
TOOLS = re.compile(r"Proton\b|Steam Linux Runtime|Steamworks Common|SteamVR\b")
# protected by VAC, which leaves no trace in the folder of the game
GUARDED = {"10", "240", "300", "320", "440", "500", "550", "570", "730", "4000", "10190", "42690", "202990", "252490", "359550", "578080", "1172470"}
GUARDS = re.compile(r"easyanticheat|battleye|start_protected_game|^equ8|nprotect|gameguard|xigncode|punkbuster|^pbsvc|anticheatexpert", re.I)
TOKEN = re.compile(r'//[^\n]*|"((?:[^"\\]|\\.)*)"|([{}])|([^\s{}"]+)', re.S)
OURS = re.compile(r'(?:"[^"]*/versehud/helper/versehud-run"|(?:[^\s"\\]|\\.)*/versehud/helper/versehud-run)\s*')


class SteamError(RuntimeError):
    pass


def _plain(text):
    return re.sub(r"\\(.)", lambda m: {"n": "\n", "t": "\t"}.get(m[1], m[1]), text, flags=re.S)


def _quoted(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def parse(text):
    """Pairs [key, value, start, end]. The value of a block is the list of its pairs, `start` and `end` are its braces."""
    root = ["", [], 0, len(text)]
    stack, key = [root], None
    for m in TOKEN.finditer(text):
        if m[0].startswith("//"):
            continue
        if m[2] == "{":
            if key is None:
                raise SteamError("unexpected brace")
            block = [key, [], m.start(), None]
            stack[-1][1].append(block)
            stack.append(block)
            key = None
        elif m[2] == "}":
            if key is not None or len(stack) == 1:
                raise SteamError("unexpected brace")
            stack.pop()[3] = m.start()
        else:
            word = m[3] if m[1] is None else _plain(m[1])
            if key is None:
                key = word
            else:
                stack[-1][1].append([key, word, m.start(), m.end()])
                key = None
    if key is not None or len(stack) != 1:
        raise SteamError("the file is cut")
    return root


def find(block, *names):
    for name in names:
        block = next((p for p in block[1] if p[0].casefold() == name.casefold()), None) if block and isinstance(block[1], list) else None
    return block


def _flat(block, path=()):
    out = {}
    for key, v, _, _ in block[1]:
        here = (*path, key.casefold())
        out.update(_flat([key, v, 0, 0], here) if isinstance(v, list) else {here: v})
    return out


APPS = ("UserLocalConfigStore", "Software", "Valve", "Steam", "apps")


def options_of(root, app):
    found = find(root, *APPS, app, "LaunchOptions")
    return found[1] if found and isinstance(found[1], str) else ""


def with_options(text, app, value):
    """The same file with one changed value. Every other byte stays."""
    root = parse(text)
    apps = find(root, *APPS)
    if not apps or not isinstance(apps[1], list):
        raise SteamError("no games in this file")
    entry = find(apps, app)
    old = find(entry, "LaunchOptions") if entry else None
    if old:
        out = text[:old[2]] + _quoted(value) + text[old[3]:]
    else:
        block = entry or apps
        at = text.rfind("\n", 0, block[3]) + 1
        if at <= block[2]:
            raise SteamError("unknown layout of the file")
        tab = text[at:block[3]] + "\t"
        line = f'"LaunchOptions"\t\t{_quoted(value)}\n'
        fresh = tab + line if entry else f'{tab}"{app}"\n{tab}{{\n{tab}\t{line}{tab}}}\n'
        out = text[:at] + fresh + text[at:]
    before, after = _flat(root), _flat(parse(out))
    key = (*(p.casefold() for p in APPS), app, "launchoptions")
    before[key] = value
    if before != after:
        raise SteamError("the change would touch something else")
    return out


def joined(options, command):
    """Launch options with the helper right before the game. What the user had stays."""
    rest = parted(options)
    if "%command%" in rest:
        return rest.replace("%command%", f"{command} %command%", 1)
    return f"{command} %command% {rest}".rstrip()


def parted(options):
    """Launch options without the helper."""
    rest = OURS.sub("", options).strip()
    return "" if rest == "%command%" else rest


class Steam:
    """One installation. `box` is Steam from Flathub, which cannot see the folders of this program."""

    def __init__(self, root, box):
        self.root, self.box, self.missing = root, box, []

    def running(self):
        """Only a running Steam reads its pipe. The file itself stays after it quits."""
        home = BOX if self.box else HOME
        try:
            os.close(os.open(home / ".steam/steam.pipe", os.O_WRONLY | os.O_NONBLOCK))
            return True
        except OSError as e:
            return e.errno not in (errno.ENXIO, errno.ENOENT)

    def config(self):
        """Settings of the account that used Steam last."""
        files = [p for p in self.root.glob("userdata/*/config/localconfig.vdf") if p.parts[-3].isdigit() and p.parts[-3] != "0"]
        return max(files, key=lambda p: p.stat().st_mtime, default=None)

    def libraries(self):
        out, self.missing = [self.root], []
        try:
            root = parse((self.root / "steamapps/libraryfolders.vdf").read_text(encoding="utf-8", errors="replace"))
        except (OSError, SteamError):
            return out
        for _, v, _, _ in (find(root, "libraryfolders") or ["", []])[1]:
            path = find(["", v, 0, 0], "path") if isinstance(v, list) else None
            if not path:
                continue
            path = Path(path[1])
            if not (path / "steamapps").is_dir():
                self.missing.append(path)
            elif all(not path.samefile(p) for p in out):
                out.append(path)
        return out

    def games(self):
        """[(app, name, folder)] by name, without tools of Steam."""
        out = {}
        for library in self.libraries():
            for file in library.glob("steamapps/appmanifest_*.acf"):
                try:
                    state = find(parse(file.read_text(encoding="utf-8", errors="replace")), "AppState")
                    app, name, folder = (find(state, k)[1] for k in ("appid", "name", "installdir"))
                except (OSError, SteamError, TypeError):
                    continue
                if app.isdigit() and not TOOLS.match(name):
                    out[app] = app, name, library / "steamapps/common" / folder
        return sorted(out.values(), key=lambda g: g[1].casefold())

    def options(self):
        """{app: launch options}"""
        file = self.config()
        if not file:
            return {}
        apps = find(parse(file.read_text(encoding="utf-8")), *APPS)
        found = ((p[0], find(p, "LaunchOptions")) for p in (apps[1] if apps else []) if isinstance(p[1], list))
        return {app: o[1] for app, o in found if o and isinstance(o[1], str)}

    def account(self):
        file = self.config()
        return file.parts[-3] if file else ""

    def change(self, wanted, command, account):
        """Turns the helper on or off for {app: on}. The previous file is kept in the folder of this program.
        False when Steam started in the meantime and may write its own copy back."""
        if self.running():
            raise SteamError("Steam is running")
        file = (self.root / "userdata" / account / "config/localconfig.vdf").resolve()
        if not account or not file.is_file():
            raise SteamError("no account")
        with open(file, encoding="utf-8", newline="") as f:
            text = old = f.read()
        root = parse(text)
        for app, on in wanted.items():
            now = options_of(root, app)
            value = joined(now, command) if on else parted(now)
            if value != now:
                text = with_options(text, app, value)
        if text == old:
            return True
        keep = DATA / "steam-backup"
        keep.mkdir(exist_ok=True)
        (keep / f"localconfig-{account}-{file.stat().st_mtime_ns}.vdf").write_bytes(old.encode())
        for extra in sorted(keep.glob("*.vdf"), key=lambda p: p.stat().st_mtime)[:-5]:
            extra.unlink()
        fresh = file.with_name(".localconfig.versehud")
        try:
            with open(fresh, "w", encoding="utf-8", newline="") as f:
                f.write(text)
                f.flush()
                os.fsync(f.fileno())
            os.chmod(fresh, file.stat().st_mode & 0o777)
            if self.running():
                raise SteamError("Steam is running")
            os.replace(fresh, file)
        finally:
            fresh.unlink(missing_ok=True)
        return not self.running()


def installed():
    out = []
    for box, roots in ((False, NATIVE), (True, BOXED)):
        root = next((p for p in roots if (p / "steamapps").is_dir()), None)
        if root:
            out.append(Steam(root, box))
    return out


def guarded(app, folder, depth=4, limit=4000):
    """Whether the game comes with an anti-cheat."""
    if app in GUARDED:
        return True
    level = [folder]
    for _ in range(depth):
        below = []
        for place in level:
            try:
                entries = list(os.scandir(place))
            except OSError:
                continue
            for e in entries:
                if GUARDS.search(e.name):
                    return True
                if e.is_dir(follow_symlinks=False):
                    below.append(e.path)
            limit -= len(entries)
            if limit < 0:
                return False
        level = below
    return False

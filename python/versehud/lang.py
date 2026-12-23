"""Languages. The source text is English, `lang/pl.json` holds the Polish one.
The same catalogue serves Slint files and Python, and can change while the program runs."""
import json
import os
from pathlib import Path

import slint

CODES = ["pl", "en"]
_texts = {}
code = "en"


class _Catalog:
    """The part of gettext.GNUTranslations that Slint uses."""

    def gettext(self, text):
        return _texts.get(text, text)

    def pgettext(self, _context, text):
        return self.gettext(text)

    def ngettext(self, one, many, n):
        return self.gettext(one if n == 1 else many)

    def npgettext(self, _context, one, many, n):
        return self.ngettext(one, many, n)


def tr(text, *values):
    text = _texts.get(text, text)
    return text.format(*values) if values else text


def use(name):
    global code
    code = name if name in CODES else "en"
    _texts.clear()
    file = Path(__file__).parent / "lang" / f"{code}.json"
    if file.exists():
        _texts.update(json.loads(file.read_text(encoding="utf-8")))
    slint.init_translations(_Catalog())


def of_system():
    for name in ("LC_ALL", "LC_MESSAGES", "LANG"):
        if value := os.environ.get(name):
            return "pl" if value.startswith("pl") else "en"
    return "en"

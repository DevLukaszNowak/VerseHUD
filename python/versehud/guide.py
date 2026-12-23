"""The guide uses the same chapter names and destinations in both modes."""
import json

import slint

from . import lang
from .paths import SHARE


class Guide:
    def __init__(self, ui):
        self.ui, self.app = ui, ui.App
        self.app.read_chapter = self.read
        self.language = None

    def open(self, chapter=""):
        if self.language != lang.code:
            path = SHARE / "guide" / f"{lang.code}.json"
            self.chapters = json.loads(path.read_text(encoding="utf-8"))
            self.app.chapters = slint.ListModel([c["title"] for c in self.chapters])
            self.language = lang.code
        self.read(next((i for i, c in enumerate(self.chapters) if c["id"] == chapter), 0))
        self.app.dialog = "guide"

    def read(self, index):
        if not 0 <= index < len(self.chapters):
            return
        rows, step = [], 0
        for block in self.chapters[index]["blocks"]:
            if block["kind"] == "step":
                step += 1
            rows.append(self.ui.GuideBlock(kind=block["kind"], text=block["text"], number=step,
                                           key=block.get("key", ""), target=block.get("target", "")))
        self.app.chapter = index
        self.app.guide_blocks = slint.ListModel(rows)

use crate::{
    data::{mask, outline, row, Feed, Script},
    jpeg, parts,
    sensors::{self, Sensors},
};
use gop_compose::document::{Document, Tables};
use gop_core::{export::Format, metrics::Thresholds, Session};
use gop_edit::{
    layout::{align, distribute, place, resize, snap, Edge, Kind, Rect, Targets},
    Editor, Layer, Scope,
};
use gop_hud::{
    player::{Limits, Player},
    Renderer,
};
use serde_json::{json, Map, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Instant,
};

type Result<T> = std::result::Result<T, String>;
const DOC: Scope = Scope::Page;

/// One open composition, its data and the picture on the canvas.
pub struct Studio {
    editor: Editor,
    folder: Option<PathBuf>,
    assets: BTreeMap<String, Vec<u8>>,
    library: Option<Editor>,
    sessions: BTreeMap<String, Session>,
    feed: Feed,
    tables: Tables,
    renderer: Renderer,
    player: Player,
    surface: [u32; 2],
    now: u64,
    animate: bool,
    gesture: Option<Gesture>,
    part: Option<(Vec<String>, bool)>,
    clip: Option<(Value, BTreeMap<String, Vec<u8>>)>,
    style: Option<Value>,
    live: Option<(Sensors, Instant)>,
    pub pixels: Vec<u8>,
}

/// Positions at the moment the button went down. Every step is counted from here.
struct Gesture {
    id: u64,
    start: Vec<(String, Rect, [f64; 2])>,
    /// scale of the last object before the change
    scale: f64,
}

fn text(e: impl ToString) -> String {
    e.to_string()
}
fn string<'a>(c: &'a Value, key: &str) -> Result<&'a str> {
    c[key].as_str().ok_or_else(|| format!("missing {key}"))
}
/// Pieces of an instance that show the measured value, with the rules they have in the component.
fn reactive(doc: &Value, node: &Value) -> Vec<(String, Vec<Value>)> {
    fn walk(list: &Value, out: &mut Vec<(String, Vec<Value>)>) {
        for n in list.as_array().into_iter().flatten() {
            let tinted = n["color"].as_str().is_some_and(|c| c.starts_with('@'));
            let value = n["type"] == "text" && !n["bind"]["text"].is_null();
            if let (true, Some(id)) = (tinted || value, n["id"].as_str()) {
                let rules = n["rules"].as_array().cloned().unwrap_or_default();
                out.push((id.to_owned(), rules));
            }
            walk(&n["nodes"], out);
        }
    }
    let mut out = vec![];
    if let Some(name) = node["component"].as_str() {
        walk(&doc["components"][name]["nodes"], &mut out);
    }
    out
}
fn number(c: &Value, key: &str, default: f64) -> f64 {
    c[key].as_f64().unwrap_or(default)
}
fn pair(v: &Value) -> [f64; 2] {
    std::array::from_fn(|i| v[i].as_f64().unwrap_or(0.))
}
fn ids(c: &Value) -> Vec<&str> {
    let list = c["ids"].as_array().into_iter().flatten();
    list.filter_map(Value::as_str).collect()
}
fn rect(a: &[f32; 4]) -> Rect {
    Rect::new(a[0].into(), a[1].into(), a[2].into(), a[3].into())
}
fn anchor(name: &str) -> [f64; 2] {
    let x = if name.contains("left") {
        0.
    } else if name.contains("right") {
        1.
    } else {
        0.5
    };
    let y = if name.contains("top") {
        0.
    } else if name.contains("bottom") {
        1.
    } else {
        0.5
    };
    [x, y]
}
fn blank() -> Document {
    Document::from_value(json!({
        "format": "gop-composition", "version": [1, 0], "use": "hud",
        "canvas": {"size": [1920, 1080], "scaling": "height"}, "nodes": []
    }))
    .unwrap()
}
/// `part` keeps only the named top level objects, or everything but them.
fn shown(raw: &Value, part: Option<&(Vec<String>, bool)>) -> Result<Document> {
    let mut raw = raw.clone();
    if let (Some((ids, only)), Some(nodes)) = (part, raw["nodes"].as_array_mut()) {
        nodes.retain(|n| ids.iter().any(|id| n["id"] == **id) == *only);
    }
    Document::from_value(raw)
}

/// The frames, readings and events of a part of a run.
fn cut(s: &Session, range: std::ops::RangeInclusive<u64>) -> Session {
    let mut part = Session {
        meta: s.meta.clone(),
        end: s.end.clone(),
        truncated: s.truncated,
        start_ns: *range.start(),
        ..Session::default()
    };
    for (i, f) in s.frames.iter().enumerate() {
        if range.contains(&f.present_ns) {
            part.frames.push(*f);
            part.logged_ns.extend(s.logged_ns.get(i));
        }
    }
    let time = |v: &&Value| v["t_ns"].as_u64().is_some_and(|t| range.contains(&t));
    part.sensors = s.sensors.iter().filter(time).cloned().collect();
    part.events = s.events.iter().filter(time).cloned().collect();
    part
}

/// A run that begins and ends where the user has set it. The file does not change.
fn trim(s: &Session, from: u64, to: u64) -> Session {
    let mut part = cut(s, from..=to);
    part.start_ns = 0;
    for f in &mut part.frames {
        f.present_ns -= from
    }
    for v in part.sensors.iter_mut().chain(&mut part.events) {
        if let Some(t) = v["t_ns"].as_u64() {
            v["t_ns"] = json!(t.saturating_sub(from))
        }
    }
    part
}

/// A block from the library takes the colours of the project it goes to.
fn adopt(mut part: Value, doc: &Value) -> Value {
    if let Some(tokens) = part["document"]["tokens"].as_object_mut() {
        for (key, v) in tokens {
            if let Some(own) = doc["tokens"].get(key) {
                *v = own.clone()
            }
        }
    }
    part
}

impl Studio {
    pub fn new() -> std::io::Result<Self> {
        let doc = blank();
        let (feed, tables) = Feed::script(Script::default());
        Ok(Self {
            player: Player::new(&doc, &tables, false, Limits::EXPORT)?,
            editor: Editor::new(doc),
            folder: None,
            assets: BTreeMap::new(),
            library: None,
            sessions: BTreeMap::new(),
            feed,
            tables,
            renderer: Renderer::new()?,
            surface: [0; 2],
            now: 0,
            animate: false,
            gesture: None,
            part: None,
            clip: None,
            style: None,
            live: None,
            pixels: vec![],
        })
    }

    fn canvas(&self) -> [f64; 2] {
        pair(&self.editor.raw()["canvas"]["size"])
    }

    /// The document or its data changed: everything visible is derived again.
    fn refresh(&mut self) -> Result<()> {
        let doc = shown(self.editor.raw(), self.part.as_ref())?;
        let limits = Limits::EXPORT;
        let mut player = Player::new(&doc, &self.tables, self.animate, limits).map_err(text)?;
        player
            .assets(&mut self.renderer, &self.assets)
            .map_err(text)?;
        self.feed.rewind();
        self.feed.advance(self.now, |t, v| player.feed(t, v));
        self.player = player;
        self.surface = [0; 2];
        Ok(())
    }

    fn seek(&mut self, now: u64) -> Result<()> {
        if now < self.now {
            self.now = now;
            return self.refresh();
        }
        self.now = now;
        let player = &mut self.player;
        self.feed.advance(now, |t, v| player.feed(t, v));
        Ok(())
    }

    pub fn draw(&mut self, size: [u32; 2], whole: bool) -> Result<Option<([i32; 2], [u32; 2])>> {
        let frames = self.feed.live.history();
        if self.surface != size {
            self.player
                .resize(&self.renderer, size, self.now, frames)
                .map_err(text)?;
            self.surface = size;
        }
        let (at, image) = if whole {
            (
                [0; 2],
                self.player.full(&mut self.renderer, self.now, frames),
            )
        } else {
            match self.player.frame(&mut self.renderer, self.now, frames) {
                Some(found) => found,
                None => return Ok(None),
            }
        };
        self.pixels.resize(image.data().len(), 0);
        let from = image.data().as_chunks::<4>().0;
        for (to, p) in self.pixels.as_chunks_mut::<4>().0.iter_mut().zip(from) {
            *to = match p[3] {
                0 | 255 => *p,
                a => {
                    let up = |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)) as u8;
                    [up(p[0]), up(p[1]), up(p[2]), a]
                }
            };
        }
        Ok(Some((at, [image.width(), image.height()])))
    }

    /// Chart line of a session as a mask, see `mask`.
    pub fn plot(&mut self, c: &Value) -> Result<[u32; 2]> {
        let s = self
            .sessions
            .get(string(c, "key")?)
            .ok_or("unknown session")?;
        let range = c["start"].as_u64().unwrap_or(0)..=c["end"].as_u64().unwrap_or(u64::MAX);
        let size = ["width", "height"].map(|k| number(c, k, 1.).clamp(1., 8192.) as usize);
        let chart = s.chart(range, size[0]).map_err(text)?;
        let (top, stroke) = (number(c, "top", 10.), number(c, "stroke", 1.));
        let fps = c["fps"] == true;
        mask(&chart["bins"], fps, size, top, stroke, &mut self.pixels);
        Ok(size.map(|v| v as u32))
    }

    /// The same line in one colour as a PNG file, for graphics.
    fn drawn(&mut self, c: &Value) -> Result<Vec<u8>> {
        let [w, h] = self.plot(c)?;
        let ink = string(c, "color")?.trim_start_matches('#');
        let ink = u32::from_str_radix(ink.get(..6).unwrap_or(ink), 16).map_err(text)?;
        let mut picture = gop_hud::Pixmap::new(w, h).ok_or("empty chart")?;
        let from = self.pixels.as_chunks::<4>().0;
        for (to, p) in picture
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(from)
        {
            // premultiplied, as the encoder expects
            let part = |shift: u32| ((ink >> shift & 255) * u32::from(p[3]) / 255) as u8;
            *to = [part(16), part(8), part(0), p[3]];
        }
        picture.encode_png().map_err(text)
    }

    fn bounds(&mut self) -> BTreeMap<String, Rect> {
        let size = self.canvas().map(|v| v as u32);
        let frames = self.feed.live.history();
        let found = self.player.bounds(&self.renderer, size, self.now, frames);
        found.iter().map(|(id, a)| (id.clone(), rect(a))).collect()
    }

    fn load(&mut self, path: &Path) -> Result<Document> {
        let raw = std::fs::read_to_string(path.join("composition.json")).map_err(text)?;
        let doc = Document::parse(&raw)?;
        self.assets.clear();
        for (id, file) in doc.assets() {
            let bytes = std::fs::read(path.join(file)).map_err(text)?;
            self.assets.insert(id, bytes);
        }
        Ok(doc)
    }

    pub fn call(&mut self, c: &Value) -> Result<Value> {
        let what = string(c, "do")?;
        match what {
            "open" => {
                let path = PathBuf::from(string(c, "path")?);
                let doc = self.load(&path)?;
                self.editor = Editor::new(doc);
                self.folder = Some(path);
                self.gesture = None;
                self.refresh()?;
            }
            "compose" => {
                // a generated graphic: replaces the document, history included
                let doc = Document::from_value(c["document"].clone())?;
                self.assets.clear();
                for (id, plot) in c["plots"].as_object().into_iter().flatten() {
                    let png = self.drawn(plot)?;
                    self.assets.insert(id.clone(), png);
                }
                for (id, file) in c["files"].as_object().into_iter().flatten() {
                    let bytes = std::fs::read(file.as_str().unwrap_or("")).map_err(text)?;
                    self.assets.insert(id.clone(), bytes);
                }
                self.editor = Editor::new(doc);
                self.refresh()?;
            }
            "save" => {
                let path = match c["path"].as_str() {
                    Some(p) => PathBuf::from(p),
                    None => self.folder.clone().ok_or("no project folder")?,
                };
                std::fs::create_dir_all(&path).map_err(text)?;
                for (id, file) in self.editor.document().assets() {
                    let Some(bytes) = self.assets.get(&id) else {
                        continue;
                    };
                    let to = path.join(file);
                    if std::fs::read(&to).is_ok_and(|old| old == *bytes) {
                        continue;
                    }
                    std::fs::create_dir_all(to.parent().unwrap_or(&path)).map_err(text)?;
                    gop_core::export::write_atomic(&to, |f| std::io::Write::write_all(f, bytes))
                        .map_err(text)?;
                }
                let body = serde_json::to_string_pretty(self.editor.raw()).map_err(text)?;
                // the old file stays whole until the new one is on disk
                let fresh = path.join(".composition.json.new");
                std::fs::File::create(&fresh)
                    .and_then(|mut f| {
                        std::io::Write::write_all(&mut f, body.as_bytes())?;
                        f.sync_all()
                    })
                    .and_then(|()| std::fs::rename(&fresh, path.join("composition.json")))
                    .map_err(text)?;
                self.folder = Some(path);
                self.editor.mark_saved();
            }
            "library" => {
                let path = Path::new(string(c, "path")?).join("composition.json");
                let raw = std::fs::read_to_string(path).map_err(text)?;
                let library = Editor::new(Document::parse(&raw)?);
                let nodes = library.raw()["nodes"].as_array().cloned();
                self.library = Some(library);
                let list = nodes.unwrap_or_default();
                return Ok(list
                    .iter()
                    .map(|n| json!({"id": n["id"], "name": n["name"], "type": n["type"], "group": n["extensions"]["group"]}))
                    .collect());
            }
            "live" => {
                self.live = Some((open_sensors(), Instant::now()));
                (self.feed, self.tables) = (Feed::open(), Tables::default());
                self.now = 0;
                self.sample();
                self.refresh()?;
            }
            "sample" => {
                let now = self.sample();
                self.seek(now)?;
                return Ok(json!({"length_ms": self.feed.length_ms}));
            }
            "package" => {
                let field = |k: &str| c[k].as_str().unwrap_or("").to_owned();
                let info = gop_project::Info {
                    title: field("title"),
                    author: field("author"),
                    license: field("license"),
                    description: field("description"),
                };
                let done = gop_project::export(string(c, "from")?, string(c, "to")?, &info);
                return Ok(json!({"bytes": done.map_err(text)?.archive_size}));
            }
            "unpack" => {
                let title = gop_project::inspect(string(c, "from")?)
                    .map_err(text)?
                    .title;
                let to = gop_project::import_checked(string(c, "from")?, string(c, "to")?, |p| {
                    let doc = Document::parse(&p.json).map_err(std::io::Error::other)?;
                    doc.scene(&Tables::default())
                        .map(drop)
                        .map_err(std::io::Error::other)
                });
                return Ok(json!({"path": to.map_err(text)?, "title": title}));
            }
            "write" => return self.write(c),
            "check" => {
                // the same limits the overlay has inside a game
                let doc = shown(self.editor.raw(), None)?;
                let size = [number(c, "width", 1920.), number(c, "height", 1080.)];
                let mut player =
                    Player::new(&doc, &self.tables, false, Limits::EXPORT).map_err(text)?;
                let frames = self.feed.live.history();
                let cost = player
                    .resize(&self.renderer, size.map(|v| v as u32), self.now, frames)
                    .map_err(text)?;
                let limit = Limits::GAME;
                let area = u64::from(cost.size[0]) * u64::from(cost.size[1]);
                return Ok(
                    json!({"size": cost.size, "pixels": area, "limit": limit.pixels, "objects": cost.objects,
                    "fits": area <= limit.pixels && cost.painted <= limit.painted}),
                );
            }
            "components" => {
                let list = self.editor.raw()["components"].as_object();
                return Ok(list
                    .into_iter()
                    .flatten()
                    .map(|(k, v)| json!({"id": k, "name": v["name"].as_str().unwrap_or(k), "users": self.editor.component_users(k).len()}))
                    .collect());
            }
            "document" => return Ok(self.editor.raw().clone()),
            "rules-of" => {
                let raw = self.editor.raw();
                let node = self.editor.node(DOC, string(c, "id")?)?;
                let mut rules = node["rules"].as_array().cloned().unwrap_or_default();
                if let Some((part, base)) = reactive(raw, node).first() {
                    let all = node["overrides"][part]["rules"].as_array();
                    rules.extend(all.into_iter().flatten().skip(base.len()).cloned());
                }
                return Ok(json!(rules));
            }
            "font" => {
                let bytes = std::fs::read(string(c, "path")?).map_err(text)?;
                let id = string(c, "id")?;
                if self.editor.raw()["assets"].get(id).is_none() {
                    self.editor
                        .transaction("property", c["gesture"].as_u64(), |e| {
                            e.add_asset(id, "ttf")
                        })?;
                }
                self.assets.insert(id.to_owned(), bytes);
            }
            "icons" => return Ok(gop_compose::icons::names().collect()),
            "component-file" => return self.editor.export_component(string(c, "id")?),
            "copy" => {
                let part = self.editor.copy(DOC, &ids(c))?;
                self.clip = Some((part, self.assets.clone()));
            }
            "style-copy" => self.style = Some(self.editor.copy_style(DOC, string(c, "id")?)?),
            "script" => {
                self.live = None;
                let raw = std::fs::read_to_string(string(c, "path")?).map_err(text)?;
                (self.feed, self.tables) = Feed::script(serde_json::from_str(&raw).map_err(text)?);
                self.refresh()?;
                return Ok(json!({"length_ms": self.feed.length_ms}));
            }
            "session" => {
                let key = string(c, "key")?;
                if c["reload"] == true || !self.sessions.contains_key(key) {
                    let mut s = Session::open(string(c, "path")?).map_err(text)?;
                    if let (Some(a), Some(b)) = (c["trim"][0].as_u64(), c["trim"][1].as_u64()) {
                        s = trim(&s, a, b)
                    }
                    self.sessions.insert(key.into(), s);
                }
                let s = &self.sessions[key];
                return Ok(json!({"sensors": s.sensors.len(), "frames": s.frames.len()}));
            }
            "feed" => {
                let keys: Vec<_> = ids(c);
                let first = keys.first().ok_or("no session")?;
                self.live = None;
                let s = self.sessions.get(*first).ok_or("unknown session")?;
                self.feed = Feed::session(s);
                let rows = keys.iter().enumerate();
                let rows = rows
                    .filter_map(|(i, k)| Some(row(i, self.sessions.get(*k)?)))
                    .collect();
                self.tables = [("results".to_owned(), rows)].into();
                self.refresh()?;
                return Ok(json!({"length_ms": self.feed.length_ms}));
            }
            "frames" => {
                let s = self
                    .sessions
                    .get(string(c, "key")?)
                    .ok_or("unknown session")?;
                let range =
                    c["start"].as_u64().unwrap_or(0)..=c["end"].as_u64().unwrap_or(u64::MAX);
                let start = *range.start();
                let ms = |ns: u64| (ns as f64 / 1e4).round() / 100.;
                let (at, long): (Vec<_>, Vec<_>) = s
                    .intervals(range)
                    .map(|d| (ms(d.time_ns - start), ms(d.ns)))
                    .unzip();
                return Ok(json!({"at": at, "ms": long}));
            }
            "outline" => {
                let s = self
                    .sessions
                    .get(string(c, "key")?)
                    .ok_or("unknown session")?;
                let range =
                    c["start"].as_u64().unwrap_or(0)..=c["end"].as_u64().unwrap_or(u64::MAX);
                let columns = c["columns"].as_u64().unwrap_or(1000) as usize;
                let chart = s.chart(range, columns).map_err(text)?;
                return Ok(outline(&chart["bins"], columns, number(c, "top", 10.)).into());
            }
            "distribution" => {
                // frame time at the requested quantiles
                let s = self
                    .sessions
                    .get(string(c, "key")?)
                    .ok_or("unknown session")?;
                let range =
                    c["start"].as_u64().unwrap_or(0)..=c["end"].as_u64().unwrap_or(u64::MAX);
                let mut all: Vec<_> = s.intervals(range).map(|i| i.ns).collect();
                all.sort_unstable();
                let last = all.len().saturating_sub(1) as f64;
                let at = c["at"].as_array().into_iter().flatten();
                let pick = |q: f64| {
                    all.get((q * last).round() as usize)
                        .map(|v| *v as f64 / 1e6)
                };
                return Ok(at.filter_map(Value::as_f64).map(pick).collect());
            }
            "extreme" => {
                // the longest frame under the pointer, or the nearest one when zoomed in
                let s = self
                    .sessions
                    .get(string(c, "key")?)
                    .ok_or("unknown session")?;
                let (a, b) = (number(c, "start", 0.) as u64, number(c, "end", 0.) as u64);
                let near = |wide: u64| {
                    let range = a.saturating_sub(wide)..=b + wide;
                    s.intervals(range).map(|i| i.ns).max()
                };
                let found = near(0)
                    .or_else(|| near(5_000_000))
                    .or_else(|| near(50_000_000));
                return Ok(found.map_or(Value::Null, |ns| json!({"ms": ns as f64 / 1e6})));
            }
            "sensors" => {
                let s = self
                    .sessions
                    .get(string(c, "key")?)
                    .ok_or("unknown session")?;
                let mut series: BTreeMap<&str, Vec<[f64; 2]>> = BTreeMap::new();
                for sample in &s.sensors {
                    let t = sample["t_ns"].as_f64().unwrap_or(0.) / 1e6;
                    for (k, v) in sample["values"].as_object().into_iter().flatten() {
                        if let Some(v) = v.as_f64() {
                            series.entry(k).or_default().push([t, v]);
                        }
                    }
                }
                return Ok(json!(series));
            }
            "stats" => {
                let s = self
                    .sessions
                    .get(string(c, "key")?)
                    .ok_or("unknown session")?;
                let range =
                    c["start"].as_u64().unwrap_or(0)..=c["end"].as_u64().unwrap_or(u64::MAX);
                let mut v = s.stats(range, Thresholds::default());
                v["meta"] = s.meta.clone();
                v["start_ms"] = json!(s.frames.first().map_or(0., |f| f.present_ns as f64 / 1e6));
                return Ok(v);
            }
            "animate" => {
                self.animate = c["on"] == true;
                self.player.animate(self.animate);
            }
            "seek" => self.seek((number(c, "ms", 0.) * 1e6) as u64)?,
            "values" => {
                let v = &self.feed.values;
                return Ok(json!({"numbers": v.numbers, "texts": v.texts}));
            }
            "export" => return self.export(c),
            "state" => return Ok(self.state()),
            "node" => return self.editor.node(DOC, string(c, "id")?).cloned(),
            "undo" => {
                self.editor.undo()?;
                self.refresh()?;
            }
            "redo" => {
                self.editor.redo()?;
                self.refresh()?;
            }
            "part" => {
                let list = c["ids"].as_array().into_iter().flatten();
                let list: Vec<_> = list.filter_map(|v| Some(v.as_str()?.to_owned())).collect();
                self.part = (!list.is_empty()).then_some((list, c["only"] == true));
                self.refresh()?;
            }
            "move" => return self.drag(c),
            "resize" => return self.stretch(c),
            _ => {
                let reply = self.edit(what, c)?;
                self.refresh()?;
                return Ok(reply);
            }
        }
        Ok(Value::Null)
    }

    fn edit(&mut self, what: &str, c: &Value) -> Result<Value> {
        let all = ids(c);
        let one = c["id"].as_str().or(all.first().copied());
        let id = || one.ok_or_else(|| "nothing selected".to_owned());
        let e = &mut self.editor;
        match what {
            "set" => {
                // one slider movement is one step back
                let id = id()?;
                if let Some(list) = c["values"].as_array() {
                    let mut values = vec![];
                    for pair in list {
                        let path = pair[0].as_str().ok_or("missing path")?.to_owned();
                        values.push((path, Some(pair[1].clone()).filter(|v| !v.is_null())));
                    }
                    e.transaction("property", c["gesture"].as_u64(), |e| {
                        e.set_all(DOC, id, values)
                    })?;
                    return Ok(Value::Null);
                }
                let path = string(c, "path")?;
                let value = c["value"].clone();
                e.transaction("property", c["gesture"].as_u64(), |e| match value {
                    Value::Null => e.clear(DOC, id, path),
                    v => e.set(DOC, id, path, v),
                })?;
            }
            "insert" => {
                let library = self.library.as_ref().ok_or("no library")?;
                let part = adopt(library.copy(DOC, &[id()?])?, e.raw());
                let at = e.raw()["nodes"].as_array().map_or(0, Vec::len);
                let spot = c["at"].is_array().then(|| pair(&c["at"]));
                let made = e.transaction("add", None, |e| {
                    let made = e.paste(DOC, None, at, &part)?;
                    if let (Some([x, y]), Some(id)) = (spot, made.first()) {
                        e.set(DOC, id, "anchor", json!("top-left"))?;
                        e.set(DOC, id, "offset", json!([x.round(), y.round()]))?;
                    }
                    Ok(made)
                })?;
                return Ok(json!(made));
            }
            "paste" => {
                let (part, files) = self.clip.clone().ok_or("clipboard is empty")?;
                let at = e.raw()["nodes"].as_array().map_or(0, Vec::len);
                let made = e.transaction("paste", None, |e| {
                    let made = e.paste(DOC, None, at, &part)?;
                    for id in &made {
                        let from = pair(&e.node(DOC, id)?["offset"]);
                        e.set(DOC, id, "offset", json!([from[0] + 24., from[1] + 24.]))?;
                    }
                    Ok(made)
                })?;
                for (id, bytes) in files {
                    self.assets.entry(id).or_insert(bytes);
                }
                return Ok(json!(made));
            }
            "style-paste" => {
                let style = self.style.as_ref().ok_or("clipboard is empty")?;
                e.paste_style(DOC, &all, style, c["rules"] == true)?
            }
            "component" => {
                let rects = self.bounds();
                let id = id()?;
                let measured = rects.get(id).map(|r| r.size);
                let made = self
                    .editor
                    .create_component(DOC, id, string(c, "base")?, measured)?;
                return Ok(json!(made));
            }
            "component-delete" => e.delete_component(id()?)?,
            "component-import" => return Ok(json!(e.import_component(&c["fragment"])?)),
            "instance" => {
                let (component, spot) = (string(c, "component")?, pair(&c["at"]));
                let mut n = 1;
                while e.node(DOC, &format!("{component}-{n}")).is_ok() {
                    n += 1;
                }
                let id = format!("{component}-{n}");
                e.transaction("add", None, |e| {
                    e.create_instance(DOC, None, &id, component, json!({}))?;
                    e.set(DOC, &id, "name", c["name"].clone())?;
                    e.set(DOC, &id, "offset", json!(spot.map(f64::round)))
                })?;
                return Ok(json!([id]));
            }
            "detach" => e.detach(DOC, id()?)?,
            "rules" => {
                let (id, wanted) = (id()?, c["rules"].as_array().cloned().unwrap_or_default());
                let node = e.node(DOC, id)?.clone();
                let parts = reactive(e.raw(), &node);
                let instance = node["type"] == "instance";
                e.transaction("property", c["gesture"].as_u64(), |e| {
                    // a finished part has no colour of its own, its pieces have
                    let (inner, own): (Vec<_>, Vec<_>) = wanted
                        .into_iter()
                        .partition(|r| instance && !r["set"]["color"].is_null());
                    if !inner.is_empty() && parts.is_empty() {
                        return Err("rule sets a property this object does not have".into());
                    }
                    if !own.is_empty() {
                        e.set(DOC, id, "rules", json!(own))?;
                    } else if !node["rules"].is_null() {
                        e.clear(DOC, id, "rules")?;
                    }
                    for (part, base) in &parts {
                        if !inner.is_empty() {
                            let all = [base.clone(), inner.clone()].concat();
                            e.set_override(DOC, id, part, "rules", json!(all))?;
                        } else if !node["overrides"][part]["rules"].is_null() {
                            e.clear_override(DOC, id, part, "rules")?;
                        }
                    }
                    Ok(())
                })?;
            }
            "override" => {
                let (path, field) = (string(c, "path")?, string(c, "field")?);
                match c["value"].clone() {
                    Value::Null => e.clear_override(DOC, id()?, path, field)?,
                    v => e.set_override(DOC, id()?, path, field, v)?,
                }
            }
            "token" => {
                let (name, value) = (string(c, "name")?, c["value"].clone());
                e.transaction("set token", c["gesture"].as_u64(), |e| {
                    e.set_token(name, value)
                })?
            }
            "canvas" => e.set_canvas(pair(&c["size"]))?,
            "replace" => {
                // a new layout in the same project, one step back
                let doc = Document::from_value(c["document"].clone())?;
                for (id, file) in c["files"].as_object().into_iter().flatten() {
                    let bytes = std::fs::read(file.as_str().unwrap_or("")).map_err(text)?;
                    self.assets.insert(id.clone(), bytes);
                }
                e.replace("layout", doc)?
            }
            "image" => {
                let path = Path::new(string(c, "path")?);
                let bytes = std::fs::read(path).map_err(text)?;
                let kind = match bytes.get(..4) {
                    Some([0x89, b'P', b'N', b'G']) => "png",
                    Some([0xff, 0xd8, 0xff, _]) => "jpg",
                    _ => return Err("only PNG and JPEG pictures are supported".into()),
                };
                let spot = pair(&c["at"]);
                let size = pair(&c["size"]);
                let at = e.raw()["nodes"].as_array().map_or(0, Vec::len);
                let name = c["name"].clone();
                let made = e.transaction("add", None, |e| {
                    let asset = e.add_asset("image", kind)?;
                    let mut n = 1;
                    while e.node(DOC, &format!("image-{n}")).is_ok() {
                        n += 1;
                    }
                    let id = format!("image-{n}");
                    e.insert(
                        DOC,
                        None,
                        at,
                        json!({"id": id, "name": name, "type": "image", "asset": asset,
                        "size": size, "offset": spot.map(f64::round), "fit": "contain"}),
                    )?;
                    Ok((id, asset))
                })?;
                self.assets.insert(made.1, bytes);
                return Ok(json!([made.0]));
            }
            "remove" => e.transaction("remove", None, |e| {
                all.iter().try_for_each(|id| e.remove(DOC, id))
            })?,
            "duplicate" => {
                let made = e.transaction("duplicate", None, |e| {
                    let mut made = vec![];
                    for id in &all {
                        let new = e.duplicate(DOC, id)?;
                        let at = pair(&e.node(DOC, &new)?["offset"]);
                        e.set(DOC, &new, "offset", json!([at[0] + 24., at[1] + 24.]))?;
                        made.push(new);
                    }
                    Ok(made)
                })?;
                return Ok(json!(made));
            }
            "reorder" => {
                let layer = match string(c, "to")? {
                    "front" => Layer::Front,
                    "back" => Layer::Back,
                    "up" => Layer::Up,
                    _ => Layer::Down,
                };
                e.reorder(DOC, id()?, layer)?
            }
            "group" => {
                let mut n = 1;
                while e.node(DOC, &format!("group-{n}")).is_ok() {
                    n += 1;
                }
                let name = format!("group-{n}");
                e.group(DOC, &all, &name)?;
                return Ok(json!([name]));
            }
            "split" => {
                let id = id()?;
                let rects = self.bounds();
                let e = &mut self.editor;
                return e.transaction("split", None, |e| {
                    let kind = e.node(DOC, id)?["type"].clone();
                    if kind == "instance" {
                        e.detach(DOC, id)?
                    }
                    if kind != "container" {
                        let n = e.node(DOC, id)?;
                        let inner = n["nodes"].as_array().into_iter().flatten();
                        let made: Vec<_> = inner.map(|n| n["id"].clone()).collect();
                        e.ungroup(DOC, id)?;
                        return Ok(json!(made));
                    }
                    let raw = e.raw();
                    let (_, _, panel) = parts::find(raw, id).ok_or("unknown object")?;
                    let made = parts::split(panel, &rects);
                    if made.is_empty() {
                        return Err("nothing to split".into());
                    }
                    // everything lands on the canvas, above the object the panel was in
                    let nodes = raw["nodes"].as_array().into_iter().flatten();
                    let at = nodes
                        .enumerate()
                        .find(|(_, n)| n["id"] == id || parts::find(n, id).is_some());
                    let (at, top) = at.map_or((0, true), |(i, n)| (i, n["id"] == id));
                    e.remove(DOC, id)?;
                    let ids: Vec<_> = made.iter().map(|n| n["id"].clone()).collect();
                    for (i, n) in made.into_iter().enumerate() {
                        e.insert(DOC, None, at + usize::from(!top) + i, n)?
                    }
                    Ok(json!(ids))
                });
            }
            "restyle" => {
                let (id, to) = (id()?, string(c, "component")?);
                let library = self.library.as_ref().ok_or("no library")?;
                let mut blocks = library.raw()["nodes"].as_array().into_iter().flatten();
                let block = blocks.find(|n| n["component"] == to);
                let block = block.and_then(|n| n["id"].as_str());
                let part = library.copy(DOC, &[block.ok_or("no such look")?])?;
                let part = adopt(part, e.raw());
                e.transaction("restyle", None, |e| {
                    let (parent, at, old) = parts::find(e.raw(), id).ok_or("unknown object")?;
                    let (parent, old) = (parent.map(str::to_owned), old.clone());
                    let made = e.paste(DOC, parent.as_deref(), at + 1, &part)?;
                    let new = made.first().ok_or("nothing was added")?;
                    let known = e.node(DOC, new)?["params"].clone();
                    for (key, v) in old["params"].as_object().into_iter().flatten() {
                        if !known[key].is_null() {
                            e.set_param(DOC, new, key, v.clone())?
                        }
                    }
                    for key in [
                        "name", "anchor", "pivot", "offset", "scale", "opacity", "visible", "z",
                        "motion", "flow",
                    ] {
                        match &old[key] {
                            Value::Null if e.node(DOC, new)?[key].is_null() => {}
                            Value::Null => e.clear(DOC, new, key)?,
                            v => e.set(DOC, new, key, v.clone())?,
                        }
                    }
                    e.remove(DOC, id)?;
                    e.rename(DOC, new, id)
                })?
            }
            "lock" => e.lock(DOC, id()?, c["on"] == true)?,
            "hide" => e.hide(DOC, id()?, c["on"] == true)?,
            "name" => e.set(DOC, id()?, "name", c["name"].clone())?,
            "grid" => e.set_grid(number(c, "size", 8.), c["on"] == true)?,
            "guides" => {
                let list = |k: &str| -> Vec<f64> {
                    let l = c[k].as_array().into_iter().flatten();
                    l.filter_map(Value::as_f64).collect()
                };
                e.set_guides(&list("x"), &list("y"))?
            }
            "align" | "distribute" => {
                let rects = self.bounds();
                let mut list: Vec<Rect> = all
                    .iter()
                    .map(|id| rects.get(*id).copied().ok_or("object is not visible"))
                    .collect::<std::result::Result<_, _>>()?;
                let before = list.clone();
                let axis = c["axis"].as_u64().unwrap_or(0).min(1) as usize;
                if what == "distribute" {
                    distribute(&mut list, axis)
                } else {
                    let edge = match string(c, "edge")? {
                        "start" => Edge::Start,
                        "end" => Edge::End,
                        _ => Edge::Middle,
                    };
                    align(&mut list, axis, edge)
                }
                self.editor.transaction("align", None, |e| {
                    for (id, (a, b)) in all.iter().zip(before.iter().zip(&list)) {
                        let at = pair(&e.node(DOC, id)?["offset"]);
                        let to: [f64; 2] = std::array::from_fn(|i| at[i] + b.at[i] - a.at[i]);
                        e.set(DOC, id, "offset", json!(to))?;
                    }
                    Ok(())
                })?
            }
            _ => return Err(format!("unknown command {what}")),
        }
        Ok(Value::Null)
    }

    fn begin(&mut self, c: &Value, ids: &[&str]) -> Result<u64> {
        let id = c["gesture"].as_u64().ok_or("missing gesture")?;
        if self.gesture.as_ref().is_none_or(|g| g.id != id) {
            let rects = self.bounds();
            let (mut start, mut scale) = (vec![], 1.);
            for name in ids {
                let node = self.editor.node(DOC, name)?;
                if node["editor"]["locked"] == true {
                    continue;
                }
                let r = rects.get(*name).ok_or("object is not visible")?;
                start.push((name.to_string(), *r, pair(&node["offset"])));
                scale = number(node, "scale", 1.);
            }
            self.gesture = Some(Gesture { id, start, scale });
        }
        Ok(id)
    }

    /// Lines the moving object may stick to.
    fn targets(&mut self, moving: &[String]) -> (Vec<Rect>, Option<f64>, [Vec<f64>; 2]) {
        let rects = self.bounds();
        let raw = self.editor.raw();
        let top = raw["nodes"].as_array().into_iter().flatten();
        let others = top
            .filter_map(|n| n["id"].as_str())
            .filter(|id| {
                !moving
                    .iter()
                    .any(|m| m == id || m.starts_with(&format!("{id}/")))
            })
            .filter_map(|id| rects.get(id).copied())
            .collect();
        let grid = &raw["editor"]["grid"];
        let step = (grid["enabled"] == true).then(|| number(grid, "size", 8.));
        let line = |k: &str| {
            let l = raw["editor"]["guides"][k].as_array().into_iter().flatten();
            l.filter_map(Value::as_f64).collect()
        };
        (others, step, [line("x"), line("y")])
    }

    fn drag(&mut self, c: &Value) -> Result<Value> {
        let list = ids(c);
        let id = self.begin(c, &list)?;
        let start = self.gesture.as_ref().unwrap().start.clone();
        if start.is_empty() {
            return Ok(json!({"lines": []}));
        }
        let mut by = pair(&c["by"]);
        let mut lines = vec![];
        if c["snap"] == true {
            let low: [f64; 2] =
                std::array::from_fn(|i| start.iter().map(|s| s.1.at[i]).fold(f64::MAX, f64::min));
            let high: [f64; 2] = std::array::from_fn(|i| {
                let ends = start.iter().map(|s| s.1.at[i] + s.1.size[i]);
                ends.fold(f64::MIN, f64::max)
            });
            let whole = Rect::new(
                low[0] + by[0],
                low[1] + by[1],
                high[0] - low[0],
                high[1] - low[1],
            );
            let names: Vec<_> = start.iter().map(|s| s.0.clone()).collect();
            let (others, grid, guides) = self.targets(&names);
            let targets = Targets {
                canvas: self.canvas(),
                grid,
                guides: [&guides[0], &guides[1]],
                others: &others,
            };
            let (to, found) = snap(whole, &targets, number(c, "tolerance", 6.));
            by = std::array::from_fn(|i| to.at[i] - low[i]);
            lines = found
                .iter()
                .filter(|l| l.kind != Kind::Grid)
                .map(|l| json!([l.axis, l.at]))
                .collect();
        }
        if c["try"] == true {
            return Ok(json!({"lines": lines, "by": by}));
        }
        self.editor.transaction("move", Some(id), |e| {
            for (name, _, from) in &start {
                let to: [f64; 2] = std::array::from_fn(|i| (from[i] + by[i]).round());
                e.set(DOC, name, "offset", json!(to))?;
            }
            Ok(())
        })?;
        self.refresh()?;
        Ok(json!({"lines": lines, "by": by}))
    }

    fn stretch(&mut self, c: &Value) -> Result<Value> {
        let name = string(c, "id")?.to_owned();
        let id = self.begin(c, &[&name])?;
        let Some((_, from, _)) = self.gesture.as_ref().unwrap().start.first().cloned() else {
            return Ok(Value::Null);
        };
        let node = self.editor.node(DOC, &name)?.clone();
        let handle = pair(&c["handle"]).map(|v| v as i8);
        let text = node["type"] == "text";
        // what holds other objects grows with them, Shift changes only the frame of a panel
        let k0 = self.gesture.as_ref().unwrap().scale;
        let kept = c["ratio"] == true;
        let whole = match node["type"].as_str() {
            Some("instance" | "group" | "repeat") => true,
            Some("container") => !kept,
            _ => false,
        };
        let ratio = text || whole || (kept && node["type"] != "container");
        let mut to = resize(from, handle, pair(&c["by"]), ratio, 4.);
        if text {
            // the width of a text follows from its height
            to.size[1] = to.size[1].max(6.);
        }
        let parent = self.editor.raw()["nodes"]
            .as_array()
            .is_some_and(|l| l.iter().any(|n| n["id"] == node["id"]));
        let canvas = self.canvas();
        self.editor.transaction("resize", Some(id), |e| {
            let mut size = to.size.map(|v| v.round().max(1.));
            let old = &node["size"];
            if whole {
                let k = (k0 * to.size[0] / from.size[0]).clamp(0.1, 16.);
                let k = (k * 1000.).round() / 1000.;
                size = from.size.map(|v| v * k / k0);
                e.set(DOC, &name, "scale", json!(k))?;
            }
            let inner = size.map(|v| (v / k0).round().max(1.));
            let new = json!([
                if text || (old[0] == "auto" && handle[0] == 0) {
                    old[0].clone()
                } else {
                    json!(inner[0])
                },
                if old[1] == "auto" && handle[1] == 0 {
                    old[1].clone()
                } else {
                    json!(inner[1])
                }
            ]);
            if !whole {
                e.set(DOC, &name, "size", new)?;
            }
            if parent {
                let a = anchor(node["anchor"].as_str().unwrap_or("top-left"));
                let p = node["pivot"].as_str().map_or(a, anchor);
                let whole = Rect::new(0., 0., canvas[0], canvas[1]);
                let sized = Rect { at: to.at, size };
                let (offset, _) = place(sized, whole, a, p, 1.);
                e.set(DOC, &name, "offset", json!(offset.map(|v| v.round())))?;
            }
            Ok(())
        })?;
        self.refresh()?;
        Ok(Value::Null)
    }

    /// Reads the hardware once and moves the live feed to the present moment.
    fn sample(&mut self) -> u64 {
        let Some((sensors, start)) = &mut self.live else {
            return self.now;
        };
        let now = start.elapsed();
        let mut words = vec![];
        let mut numbers: BTreeMap<_, _> = sensors
            .sample()
            .into_iter()
            .filter_map(|(k, v)| match v.as_str() {
                Some(word) => {
                    words.push((k, word.to_owned()));
                    None
                }
                None => Some((k, v.as_f64())),
            })
            .collect();
        // a sensor that went away must not keep its last value
        numbers.extend(
            self.feed
                .values
                .numbers
                .keys()
                .filter(|k| !numbers.contains_key(*k))
                .map(|k| (k.clone(), None))
                .collect::<Vec<_>>(),
        );
        let texts = sensors::cpu().map(|v| {
            (
                "cpu.name".to_owned(),
                v.split(" @")
                    .next()
                    .unwrap_or("")
                    .replace("(R)", "")
                    .replace("(TM)", "")
                    .replace(" CPU", ""),
            )
        });
        self.feed.push(
            now.as_millis() as u64,
            numbers,
            texts.into_iter().chain(words).collect(),
        );
        now.as_nanos() as u64
    }

    /// Exports a session or a part of it: frames-csv, summary-csv, json, json-frames.
    fn write(&mut self, c: &Value) -> Result<Value> {
        let s = self
            .sessions
            .get(string(c, "key")?)
            .ok_or("unknown session")?;
        let format = match string(c, "format")? {
            "json-frames" => Format::Json { frames: true },
            "json" => Format::Json { frames: false },
            other => Format::parse(other).map_err(text)?,
        };
        let path = string(c, "path")?;
        let range = c["start"].as_u64().unwrap_or(0)..=c["end"].as_u64().unwrap_or(u64::MAX);
        let part = cut(s, range);
        part.export(path, format).map_err(text)?;
        Ok(
            json!({"frames": part.frames.len(), "bytes": std::fs::metadata(path).map_err(text)?.len()}),
        )
    }

    /// Flat layer list: topmost object first, contents of a container in reading order.
    fn state(&mut self) -> Value {
        let rects = self.bounds();
        let mut list = vec![];
        fn walk(
            nodes: &Value,
            stacked: bool,
            depth: u32,
            rects: &BTreeMap<String, Rect>,
            out: &mut Vec<Value>,
        ) {
            let mut nodes: Vec<_> = nodes.as_array().into_iter().flatten().collect();
            nodes.sort_by_key(|n| n["z"].as_i64().unwrap_or(0));
            if !stacked {
                nodes.reverse();
            }
            for n in nodes {
                let id = n["id"].as_str().unwrap_or("");
                let r = rects.get(id);
                let count = n["nodes"].as_array().map_or(0, Vec::len);
                out.push(json!({
                    "id": id, "name": n["name"].as_str().unwrap_or(id), "type": n["type"], "depth": depth,
                    "locked": n["editor"]["locked"] == true, "hidden": n["editor"]["hidden"] == true,
                    "children": count, "rect": r.map(|r| [r.at[0], r.at[1], r.size[0], r.size[1]]),
                }));
                walk(&n["nodes"], n["type"] == "container", depth + 1, rects, out);
            }
        }
        let raw = self.editor.raw();
        walk(&raw["nodes"], false, 0, &rects, &mut list);
        json!({
            "canvas": raw["canvas"]["size"], "nodes": list, "undo": self.editor.undo_name(),
            "redo": self.editor.redo_name(), "dirty": self.editor.dirty(),
            "grid": raw["editor"]["grid"], "guides": raw["editor"]["guides"],
            "tokens": raw["tokens"], "warnings": self.player.warnings(),
        })
    }

    fn export(&mut self, c: &Value) -> Result<Value> {
        let size = [
            number(c, "width", 1920.) as u32,
            number(c, "height", 1080.) as u32,
        ];
        let path = Path::new(string(c, "path")?);
        self.surface = [0; 2];
        let frames = self.feed.live.history();
        self.player
            .resize(&self.renderer, size, self.now, frames)
            .map_err(text)?;
        let image = self.player.full(&mut self.renderer, self.now, frames);
        let bytes = match path.extension().and_then(|e| e.to_str()) {
            Some("jpg") => {
                let paper = c["paper"].as_u64().unwrap_or(0) as u32;
                let [_, r, g, b] = paper.to_be_bytes();
                jpeg::encode(image.data(), size[0], size[1], 93, [r, g, b])?
            }
            Some("webp") => {
                let plain: Vec<u8> = image
                    .pixels()
                    .iter()
                    .flat_map(|p| {
                        let p = p.demultiply();
                        [p.red(), p.green(), p.blue(), p.alpha()]
                    })
                    .collect();
                let mut out = vec![];
                image_webp::WebPEncoder::new(&mut out)
                    .encode(&plain, size[0], size[1], image_webp::ColorType::Rgba8)
                    .map_err(text)?;
                out
            }
            _ => image.encode_png().map_err(text)?,
        };
        gop_core::export::write_atomic(path, |f| std::io::Write::write_all(f, &bytes))
            .map_err(text)?;
        Ok(Map::from_iter([("bytes".to_owned(), json!(bytes.len()))]).into())
    }
}

/// Sensors of the graphics card that drives the screen, or of the first one found.
fn open_sensors() -> Sensors {
    let id = |p: PathBuf| {
        let raw = std::fs::read_to_string(p).unwrap_or_default();
        u32::from_str_radix(raw.trim().trim_start_matches("0x"), 16).ok()
    };
    let mut cards: Vec<_> = std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let dev = e.path().join("device");
            let main = std::fs::read_to_string(dev.join("boot_vga")).is_ok_and(|v| v.trim() == "1");
            let busy = dev.join("gpu_busy_percent").exists();
            Some((
                !busy,
                !main,
                id(dev.join("vendor"))?,
                id(dev.join("device"))?,
            ))
        })
        .collect();
    cards.sort();
    let (vendor, device) = cards.first().map_or((0, 0), |c| (c.2, c.3));
    Sensors::new(std::process::id(), vendor, device)
}

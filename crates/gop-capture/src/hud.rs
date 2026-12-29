use crate::{
    recorder::Stream,
    sensors,
    session::{names, Source, SAMPLE},
    Result, SEC,
};
use gop_compose::{
    document::{Document, Tables, MAX_BYTES},
    plan::Plan,
};
use gop_hud::{
    compat,
    layout::Layout,
    live::Live,
    player::{Limits, Player},
    Renderer, Values,
};
use gop_ring::{
    string,
    surface::{Image, Surface},
    Record,
};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::Ordering::Relaxed,
    time::SystemTime,
};

enum Kind {
    Hud1 {
        layout: Layout,
        plan: Option<(Plan, [i32; 2])>,
        shown: Vec<u8>,
    },
    Composition(Box<Player>),
}

struct Project {
    name: String,
    file: Option<(PathBuf, SystemTime)>,
    kind: Kind,
    renderer: Renderer,
    /// False when the picture does not fit the current surface.
    fits: bool,
}

pub struct Hud {
    project: Project,
    pending: Option<Project>,
    size: [u32; 2],
    place: Option<Image>,
    animate: bool,
    fresh: bool,
    live: Live,
    stream: Stream,
    last: Option<u64>,
    started: Option<u64>,
    values: Values,
    pub visible: bool,
    /// Name of the game when the launcher knows it.
    pub title: Option<String>,
}

fn read(path: &Path) -> Result<(String, SystemTime)> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return Err("expected regular layout file up to 1 MiB".into());
    }
    let mut json = String::new();
    file.take(MAX_BYTES as u64 + 1).read_to_string(&mut json)?;
    if json.len() > MAX_BYTES {
        return Err("layout exceeds 1 MiB".into());
    }
    Ok((json, meta.modified()?))
}

fn load(name: &str, animate: bool) -> Result<Project> {
    let mut renderer = Renderer::new()?;
    let hud1 = |json: &str| -> Result<Kind> {
        Ok(Kind::Hud1 {
            layout: Layout::parse(json)?,
            plan: None,
            shown: vec![],
        })
    };
    if let Some(json) = Layout::builtin(name) {
        return Ok(Project {
            name: name.into(),
            file: None,
            kind: hud1(json)?,
            renderer,
            fits: true,
        });
    }
    let mut path = PathBuf::from(name);
    if path.is_dir() {
        path.push("composition.json");
    }
    let (json, changed) = read(&path)?;
    let header: Value = serde_json::from_str(&json)?;
    let kind = match (header.get("format"), header.get("schema")) {
        (Some(f), None) if f == "gop-composition" => {
            let doc = Document::parse(&json)?;
            let mut files = BTreeMap::new();
            if !doc.assets().is_empty() {
                let dir = path.parent().ok_or("composition without a directory")?;
                for (id, asset) in gop_project::open(dir)?.assets {
                    files.insert(id, asset.bytes.to_vec());
                }
            }
            let player = Player::new(&doc, &Tables::new(), animate, Limits::GAME)?;
            player.assets(&mut renderer, &files)?;
            for w in player.warnings() {
                eprintln!("layout {name}: {w}");
            }
            Kind::Composition(Box::new(player))
        }
        (None, Some(v)) if v == 1 => hud1(&json)?,
        _ => return Err("expected either format gop-composition or schema 1".into()),
    };
    Ok(Project {
        name: name.into(),
        file: Some((path, changed)),
        kind,
        renderer,
        fits: true,
    })
}

impl Project {
    fn window(&self) -> f64 {
        match &self.kind {
            Kind::Hud1 { layout, .. } => layout.window_s,
            Kind::Composition(_) => 60.,
        }
    }
    fn resize(&mut self, size: [u32; 2], t: u64, live: &Live) -> Result<()> {
        match &mut self.kind {
            Kind::Hud1 {
                layout,
                plan,
                shown,
            } => {
                let scale = (size[1] as f32 / 1080.).max(0.75) * layout.scale;
                let made = compat::plan(layout, scale);
                let origin = layout.place(scale, made.size, size);
                *plan = Some((made, origin));
                shown.clear();
            }
            Kind::Composition(player) => {
                player.resize(&self.renderer, size, t, live.history())?;
            }
        }
        Ok(())
    }
}

impl Hud {
    pub fn new(name: &str, animate: bool) -> Result<Self> {
        let project = load(name, animate)?;
        let mut values = Values::default();
        if let Some(cpu) = sensors::cpu() {
            values.texts.insert("cpu.name".into(), names::cpu(&cpu));
        }
        if let Some(version) = names::proton() {
            values.texts.insert("proton".into(), version);
        }
        Ok(Self {
            live: Live::new(project.window()),
            project,
            pending: None,
            size: [0; 2],
            place: None,
            animate,
            fresh: true,
            stream: Stream::default(),
            last: None,
            started: None,
            values,
            visible: true,
            title: None,
        })
    }
    pub fn set_layout(&mut self, name: &str) {
        match load(name, self.animate) {
            Ok(project) => self.pending = Some(project),
            Err(e) => eprintln!("layout {name}: {e}"),
        }
    }
    pub fn reload(&mut self) {
        let Some((path, seen)) = &mut self.project.file else {
            return;
        };
        match fs::metadata(path).and_then(|m| m.modified()) {
            Ok(changed) if changed != *seen => {
                *seen = changed;
                self.set_layout(&self.project.name.clone())
            }
            _ => {}
        }
    }
    pub fn animate(&mut self, on: bool) {
        self.animate = on;
        if let Kind::Composition(player) = &mut self.project.kind {
            player.animate(on)
        }
    }
    pub fn moving(&self, t: u64) -> bool {
        match &self.project.kind {
            Kind::Composition(p) => self.visible && self.project.fits && p.moving(t),
            _ => false,
        }
    }
    fn prepare(&mut self, size: [u32; 2], t: u64) {
        if let Some(mut candidate) = self.pending.take() {
            if let Kind::Composition(p) = &mut candidate.kind {
                p.feed(t, &self.values)
            }
            match candidate.resize(size, t, &self.live) {
                Ok(()) => {
                    if self.project.window() != candidate.window() {
                        self.live = Live::new(candidate.window());
                    }
                    self.project = candidate;
                    self.size = size;
                    self.place = None;
                }
                Err(e) => eprintln!("layout {}: {e}", candidate.name),
            }
        }
        if self.size != size {
            self.size = size;
            self.place = None;
            let result = self.project.resize(size, t, &self.live);
            if let Err(e) = &result {
                eprintln!("layout {}: {e}", self.project.name)
            }
            self.project.fits = result.is_ok();
        }
    }
    pub fn fps(&self) -> Option<f64> {
        self.values.numbers.get("fps").copied()
    }
    pub fn reset(&mut self) {
        self.live.clear();
        self.place = None;
        self.last = None
    }
    pub fn feed(&mut self, rows: &[Record]) {
        for f in self.stream.select(&mut rows.to_vec(), 0) {
            if let Some(last) = self.last.filter(|_| f.flags & 1 == 0) {
                self.live.push(f.present_ns, f.present_ns - last)
            }
            self.last = Some(f.present_ns)
        }
    }
    pub fn update(&mut self, t: u64, sensors: &Map<String, Value>, app: &Source) {
        self.live.expire(t);
        self.fresh = true;
        let n = &mut self.values.numbers;
        n.clear();
        n.extend(
            sensors
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?))),
        );
        // a pad or a battery may disappear, so old words must not stay either
        for key in ["gpu.limit", "tools", "arch"] {
            match sensors.get(key).and_then(Value::as_str) {
                Some(v) => self.values.texts.insert(key.into(), v.into()),
                None => self.values.texts.remove(key),
            };
        }
        let ms = self.live.recent_ms(t, SAMPLE);
        for (key, v) in [
            ("fps", ms.map(|ms| 1e3 / ms)),
            ("frametime_ms", ms),
            ("avg_fps", self.live.average_fps()),
            ("low1_avg_fps", self.live.low_average_fps(100)),
            ("low01_avg_fps", self.live.low_average_fps(1000)),
            ("spikes_10s", self.live.spikes(t, 10 * SEC)),
        ] {
            if let Some(v) = v {
                n.insert(key.into(), v);
            }
        }
        let since = *self.started.get_or_insert(t);
        n.insert("session_s".into(), ((t - since) / SEC) as f64);
        let info = &app.reader.info;
        let [width, height] = app.resolution();
        let engine = string(&info.engine);
        for (key, v) in [
            ("resolution", format!("{width}x{height}")),
            (
                "engine",
                match engine.as_str() {
                    "" => "Vulkan".into(),
                    "vkd3d" => "VKD3D-Proton".into(),
                    _ => engine,
                },
            ),
            ("gpu.name", names::gpu(&string(&info.device)).to_owned()),
            ("gpu.driver", string(&info.driver)),
            (
                "app",
                self.title.clone().unwrap_or_else(|| names::program(info)),
            ),
            ("clock", names::clock()),
        ] {
            self.values.texts.insert(key.into(), v);
        }
    }
    pub fn draw(&mut self, s: &Surface, t: u64, recording: Option<u64>) -> std::io::Result<()> {
        let h = s.header();
        h.heartbeat_ns.store(t, Relaxed);
        h.visible
            .store((self.visible && self.project.fits) as u32, Relaxed);
        let size = [h.width.load(Relaxed), h.height.load(Relaxed)];
        if !self.visible || size[0].min(size[1]) == 0 || size[0].max(size[1]) > 32768 {
            return Ok(());
        }
        let elapsed = recording.map(|start| (t.saturating_sub(start) / SEC) as f64);
        let known = self.values.numbers.get("recording_s").copied();
        if self.values.recording != recording.is_some() || known != elapsed {
            self.values.recording = recording.is_some();
            match elapsed {
                Some(v) => self.values.numbers.insert("recording_s".into(), v),
                None => self.values.numbers.remove("recording_s"),
            };
            self.fresh = true;
        }
        if std::mem::take(&mut self.fresh) {
            if let Kind::Composition(p) = &mut self.project.kind {
                p.feed(t, &self.values)
            }
        }
        self.prepare(size, t);
        h.visible.store(self.project.fits as u32, Relaxed);
        if !self.project.fits {
            return Ok(());
        }
        // a new surface has no picture yet
        let force = self.place.is_none() || s.generation() == 0;
        let Project { kind, renderer, .. } = &mut self.project;
        let (at, image) = match kind {
            Kind::Hud1 { plan, shown, .. } => {
                let Some((plan, origin)) = plan else {
                    return Ok(());
                };
                let image = renderer.plan(plan, &self.values, &self.live, t);
                if !force && shown == image.data() {
                    return Ok(());
                }
                shown.clear();
                shown.extend_from_slice(image.data());
                (*origin, image)
            }
            Kind::Composition(player) => {
                if force {
                    player.repeat()
                }
                match player.frame(renderer, t, self.live.history()) {
                    Some(v) => v,
                    None => return Ok(()),
                }
            }
        };
        let place = Image {
            x: at[0],
            y: at[1],
            width: image.width(),
            height: image.height(),
        };
        s.publish(place, image.data())?;
        self.place = Some(place);
        Ok(())
    }
}

use gop_compose::document::{Document, Row, Tables, MAX_BYTES};
use gop_core::Session;
use gop_hud::{
    live::Live,
    player::{Limits, Player},
    Renderer, Values,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::{self, Error, Read, Result, Write},
    path::{Path, PathBuf},
};

const USAGE: &str = "usage:
  gop compose check PROJECT
  gop compose render PROJECT --size WxH --out FILE.png|-
      [--session FILE.gobench]... [--script FILE.json] [--at MS] [--fps N --for MS] [--no-animations]
  gop compose export PROJECT FILE.gopkg --title T --author A --license L [--description D]
  gop compose inspect FILE.gopkg
  gop compose import FILE.gopkg LIBRARY
With --fps the frames are written to standard output as raw RGBA with straight alpha.";

/// Recorded or invented measurements for a preview without a game.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Script {
    events: Vec<Event>,
    frames: Vec<Pace>,
    tables: BTreeMap<String, Vec<Row>>,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Event {
    t_ms: u64,
    numbers: BTreeMap<String, Option<f64>>,
    texts: BTreeMap<String, String>,
    recording: Option<bool>,
    /// Every sensor there is: what it leaves out has no reading any more.
    #[serde(skip)]
    whole: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pace {
    until_ms: u64,
    ms: f64,
    #[serde(default)]
    spread: f64,
}

struct Source {
    doc: Document,
    assets: BTreeMap<String, Vec<u8>>,
}

fn unpack(p: &gop_project::Project) -> Result<Source> {
    let assets = p.assets.iter();
    Ok(Source {
        doc: Document::parse(&p.json).map_err(Error::other)?,
        assets: assets
            .map(|(id, a)| (id.clone(), a.bytes.to_vec()))
            .collect(),
    })
}
fn open(path: &Path) -> Result<Source> {
    if path.is_dir() {
        return unpack(&gop_project::open(path)?);
    }
    let doc = Document::parse(&text(path)?).map_err(Error::other)?;
    if !doc.assets().is_empty() {
        return Err(Error::other(
            "a composition with assets needs its directory",
        ));
    }
    Ok(Source {
        doc,
        assets: BTreeMap::new(),
    })
}
fn text(path: &Path) -> Result<String> {
    let mut s = String::new();
    let limit = 8 * MAX_BYTES as u64;
    let read = std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_string(&mut s)?;
    if read as u64 > limit {
        return Err(Error::other("file too large"));
    }
    Ok(s)
}

fn row(id: usize, s: &Value) -> Row {
    let system = &s["meta"]["system"];
    let mut row = Row::new();
    row.insert("id".into(), id.to_string().into());
    for (key, v) in [
        ("name", &s["meta"]["name"]),
        ("gpu", &system["gpu"]),
        ("cpu", &system["cpu"]),
        ("driver", &system["driver"]),
    ] {
        row.insert(key.into(), v.clone());
    }
    for (key, v) in s["metrics"].as_object().into_iter().flatten() {
        row.insert(key.clone(), v.clone());
    }
    row
}

fn script(sessions: &[Session], file: Option<Script>) -> (Script, Vec<(u64, u64)>) {
    let mut script = file.unwrap_or_default();
    let mut frames = vec![];
    if let Some(first) = sessions.first() {
        let summary = first.summary();
        let mut opening = Event::default();
        for (key, v) in summary["metrics"].as_object().into_iter().flatten() {
            opening.numbers.insert(key.clone(), v.as_f64());
        }
        let meta = &summary["meta"];
        for (key, v) in [
            ("name", &meta["name"]),
            ("gpu.name", &meta["system"]["gpu"]),
            ("cpu.name", &meta["system"]["cpu"]),
            ("gpu.driver", &meta["system"]["driver"]),
            ("engine", &meta["app"]["engine"]),
        ] {
            if let Some(s) = v.as_str() {
                opening.texts.insert(key.into(), s.into());
            }
        }
        script.events.push(opening);
        for sample in &first.sensors {
            let values = || sample["values"].as_object().into_iter().flatten();
            script.events.push(Event {
                whole: true,
                t_ms: sample["t_ns"].as_u64().unwrap_or(0) / 1_000_000,
                numbers: values()
                    .filter(|(_, v)| !v.is_string())
                    .map(|(k, v)| (k.clone(), v.as_f64()))
                    .collect(),
                texts: values()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect(),
                ..Event::default()
            });
        }
        frames = first
            .intervals(0..=u64::MAX)
            .map(|d| (d.time_ns, d.ns))
            .collect();
        let rows = sessions.iter().enumerate();
        script
            .tables
            .entry("results".into())
            .or_insert_with(|| rows.map(|(i, s)| row(i, &s.summary())).collect());
    }
    let mut t = frames.last().map_or(0, |f| f.0);
    let mut seed = 1u32;
    for pace in &script.frames {
        while t < pace.until_ms * 1_000_000 && frames.len() < 1_000_000 {
            seed = seed.wrapping_mul(48271) % 2147483647;
            let noise = f64::from(seed % 2000) / 1000. - 1.;
            let ns = ((pace.ms + noise * pace.spread).clamp(0.1, 1e4) * 1e6) as u64;
            t += ns;
            frames.push((t, ns));
        }
    }
    script.events.sort_by_key(|e| e.t_ms);
    (script, frames)
}

struct Render {
    size: [u32; 2],
    out: PathBuf,
    at_ms: u64,
    fps: Option<u32>,
    for_ms: u64,
    animate: bool,
}

fn render(source: Source, sessions: &[Session], file: Option<Script>, o: Render) -> Result<()> {
    let (script, frames) = script(sessions, file);
    let tables: Tables = script.tables;
    let mut renderer = Renderer::new()?;
    let mut player = Player::new(&source.doc, &tables, o.animate, Limits::EXPORT)?;
    player.assets(&mut renderer, &source.assets)?;
    for w in player.warnings() {
        eprintln!("{w}");
    }
    let mut live = Live::new(60.);
    let mut values = Values::default();
    let mut sensed: Vec<String> = vec![];
    let mut events = script.events.into_iter().peekable();
    let mut frames = frames.into_iter().peekable();
    let step = 1e9 / f64::from(o.fps.unwrap_or(1));
    let count = match o.fps {
        Some(fps) => (o.for_ms * u64::from(fps)).div_ceil(1000).max(1),
        None => 1,
    };
    let mut sized = false;
    let mut stdout = io::stdout().lock();
    for n in 0..count {
        let t = o.at_ms * 1_000_000 + (n as f64 * step) as u64;
        while let Some(e) = events.next_if(|e| e.t_ms * 1_000_000 <= t) {
            let at = e.t_ms * 1_000_000;
            while let Some((present, ns)) = frames.next_if(|f| f.0 <= at) {
                live.push(present, ns)
            }
            if e.whole {
                for k in sensed.drain(..) {
                    values.numbers.remove(&k);
                    values.texts.remove(&k);
                }
                sensed.extend(e.numbers.keys().chain(e.texts.keys()).cloned());
            }
            for (k, v) in e.numbers {
                match v {
                    Some(v) => values.numbers.insert(k, v),
                    None => values.numbers.remove(&k),
                };
            }
            values.texts.extend(e.texts);
            values.recording = e.recording.unwrap_or(values.recording);
            player.feed(at, &values);
        }
        while let Some((present, ns)) = frames.next_if(|f| f.0 <= t) {
            live.push(present, ns)
        }
        if !sessions.is_empty() {
            let mut now = BTreeMap::new();
            live.fill(t, false, &mut now);
            // the averages stay those of the whole run
            for key in ["fps", "frametime_ms"] {
                match now.remove(key) {
                    Some(v) => values.numbers.insert(key.into(), v),
                    None => values.numbers.remove(key),
                };
            }
            player.feed(t, &values);
        }
        if !std::mem::replace(&mut sized, true) {
            player.resize(&renderer, o.size, t, live.history())?;
        }
        let image = player.full(&mut renderer, t, live.history());
        if o.fps.is_some() {
            let raw: Vec<u8> = image
                .pixels()
                .iter()
                .flat_map(|p| {
                    let c = p.demultiply();
                    [c.red(), c.green(), c.blue(), c.alpha()]
                })
                .collect();
            stdout.write_all(&raw)?;
        } else {
            let png = image.encode_png().map_err(Error::other)?;
            if o.out == Path::new("-") {
                stdout.write_all(&png)?;
            } else {
                gop_core::export::write_atomic(&o.out, |f| f.write_all(&png))?;
            }
        }
    }
    Ok(())
}

pub fn run(args: &[OsString]) -> Result<()> {
    let usage = || Error::other(USAGE);
    let (command, rest) = args.split_first().ok_or_else(usage)?;
    let mut paths = vec![];
    let mut options: Vec<(String, String)> = vec![];
    let mut animate = true;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--no-animations") => animate = false,
            Some(name) if name.starts_with("--") => {
                let value = it.next().and_then(|v| v.to_str()).ok_or_else(usage)?;
                options.push((name.into(), value.into()));
            }
            _ => paths.push(PathBuf::from(a)),
        }
    }
    let option = |name: &str| options.iter().rfind(|o| o.0 == name).map(|o| o.1.as_str());
    let result = match (command.to_str(), paths.as_slice()) {
        (Some("check"), [project]) => {
            let source = open(project)?;
            let mut r = Renderer::new()?;
            let mut p = Player::new(&source.doc, &Tables::new(), true, Limits::GAME)?;
            p.assets(&mut r, &source.assets)?;
            let mut sizes = serde_json::Map::new();
            for (name, size) in [
                ("1920x1080", [1920, 1080]),
                ("2560x1440", [2560, 1440]),
                ("3440x1440", [3440, 1440]),
                ("3840x2160", [3840, 2160]),
            ] {
                let cost = match p.resize(&r, size, 0, &Default::default()) {
                    Ok(c) => {
                        json!({"picture": c.size, "painted": c.painted.round(), "objects": c.objects})
                    }
                    Err(e) => json!({"refused": e.to_string()}),
                };
                sizes.insert(name.into(), cost);
            }
            json!({"warnings": p.warnings(), "game": sizes})
        }
        (Some("render"), [project]) => {
            let size: Vec<u32> = option("--size")
                .ok_or_else(usage)?
                .split('x')
                .map(|v| v.parse().map_err(Error::other))
                .collect::<Result<_>>()?;
            let [w, h] = size[..] else {
                return Err(usage());
            };
            if w.min(h) == 0 || w.max(h) > 7680 {
                return Err(Error::other("size outside 8K limits"));
            }
            let number = |name: &str| -> Result<Option<u64>> {
                option(name)
                    .map(|v| v.parse().map_err(Error::other))
                    .transpose()
            };
            let sessions = options
                .iter()
                .filter(|o| o.0 == "--session")
                .map(|o| Session::open(&o.1))
                .collect::<Result<Vec<_>>>()?;
            let file = match option("--script") {
                Some(p) => Some(serde_json::from_str(&text(Path::new(p))?)?),
                None => None,
            };
            let o = Render {
                size: [w, h],
                out: option("--out").unwrap_or("-").into(),
                at_ms: number("--at")?.unwrap_or(0),
                fps: number("--fps")?.map(|v| v.clamp(1, 240) as u32),
                for_ms: number("--for")?.unwrap_or(1000).min(600_000),
                animate,
            };
            return render(open(project)?, &sessions, file, o);
        }
        (Some("export"), [project, target]) => {
            open(project)?;
            let field = |name: &str| option(name).unwrap_or_default().to_owned();
            let info = gop_project::Info {
                title: field("--title"),
                author: field("--author"),
                license: field("--license"),
                description: field("--description"),
            };
            serde_json::to_value(gop_project::export(project, target, &info)?.manifest)?
        }
        (Some("inspect"), [file]) => serde_json::to_value(gop_project::inspect(file)?)?,
        (Some("import"), [file, library]) => {
            let dir = gop_project::import_checked(file, library, |p| {
                let source = unpack(p)?;
                let r = &mut Renderer::new()?;
                Player::new(&source.doc, &Tables::new(), true, Limits::EXPORT)?
                    .assets(r, &source.assets)
            })?;
            json!({"project": dir})
        }
        _ => return Err(usage()),
    };
    serde_json::to_writer_pretty(io::stdout().lock(), &result)?;
    println!();
    Ok(())
}

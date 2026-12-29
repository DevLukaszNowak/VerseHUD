//! Where the numbers on the canvas come from: a recorded session or a sample script.
use gop_compose::document::{Row, Tables};
use gop_core::{metrics::Thresholds, Session};
use gop_hud::{live::Live, Values};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, fmt::Write};

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Script {
    events: Vec<Event>,
    frames: Vec<Pace>,
    pub tables: Tables,
}
#[derive(Default, Deserialize)]
#[serde(default)]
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
struct Pace {
    until_ms: u64,
    ms: f64,
    #[serde(default)]
    spread: f64,
}

/// Measurements in time order, with a cursor.
pub struct Feed {
    events: Vec<Event>,
    frames: Vec<(u64, u64)>,
    next: [usize; 2],
    measured: bool,
    sampled: bool,
    sensed: Vec<String>,
    pub live: Live,
    pub values: Values,
    pub length_ms: u64,
}

impl Feed {
    pub fn script(s: Script) -> (Self, Tables) {
        let mut frames = vec![];
        let (mut t, mut seed) = (0, 1u32);
        for pace in &s.frames {
            while t < pace.until_ms * 1_000_000 && frames.len() < 1_000_000 {
                seed = (u64::from(seed) * 48271 % 2147483647) as u32;
                let noise = f64::from(seed % 2000) / 1000. - 1.;
                let ns = ((pace.ms + noise * pace.spread).clamp(0.1, 1e4) * 1e6) as u64;
                t += ns;
                frames.push((t, ns));
            }
        }
        (Self::new(s.events, frames, false), s.tables)
    }

    pub fn session(s: &Session) -> Self {
        let mut opening = Event::default();
        let system = &s.meta["system"];
        for (key, v) in [
            ("gpu.name", &system["gpu"]),
            ("cpu.name", &system["cpu"]),
            ("gpu.driver", &system["driver"]),
        ] {
            if let Some(v) = v.as_str() {
                opening.texts.insert(key.into(), v.into());
            }
        }
        let mut events = vec![opening];
        events.extend(s.sensors.iter().map(|sample| {
            Event {
                t_ms: sample["t_ns"].as_u64().unwrap_or(0) / 1_000_000,
                numbers: sample["values"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, v)| !v.is_string())
                    .map(|(k, v)| (k.clone(), v.as_f64()))
                    .collect(),
                texts: sample["values"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect(),
                whole: true,
                ..Event::default()
            }
        }));
        let frames = s.intervals(0..=u64::MAX).map(|d| (d.time_ns, d.ns));
        Self {
            sampled: s.meta["frame_kind"] == "sampled",
            ..Self::new(events, frames.collect(), true)
        }
    }

    fn new(mut events: Vec<Event>, frames: Vec<(u64, u64)>, measured: bool) -> Self {
        events.sort_by_key(|e| e.t_ms);
        let end = frames.last().map_or(0, |f| f.0 / 1_000_000);
        Self {
            length_ms: end.max(events.last().map_or(0, |e| e.t_ms)),
            events,
            frames,
            next: [0; 2],
            measured,
            sampled: false,
            sensed: vec![],
            live: Live::new(60.),
            values: Values::default(),
        }
    }

    /// Starts empty and is filled while time passes, see `push`.
    pub fn open() -> Self {
        Self::new(vec![], vec![], false)
    }

    pub fn push(
        &mut self,
        t_ms: u64,
        numbers: BTreeMap<String, Option<f64>>,
        texts: BTreeMap<String, String>,
    ) {
        // half an hour of samples every second is plenty for a preview
        if self.events.len() > 1800 {
            self.events.drain(..900);
            self.next[0] = self.next[0].saturating_sub(900);
        }
        self.events.push(Event {
            t_ms,
            numbers,
            texts,
            recording: None,
            whole: true,
        });
        self.length_ms = t_ms;
    }

    pub fn rewind(&mut self) {
        self.next = [0; 2];
        self.live.clear();
        self.sensed.clear();
        self.values = Values::default();
    }

    /// Moves to `now`, telling about every change of values on the way.
    pub fn advance(&mut self, now: u64, mut changed: impl FnMut(u64, &Values)) {
        while let Some(e) = self.events.get(self.next[0]) {
            let at = e.t_ms * 1_000_000;
            if at > now {
                break;
            }
            if e.whole {
                for k in self.sensed.drain(..) {
                    self.values.numbers.remove(&k);
                    self.values.texts.remove(&k);
                }
                self.sensed
                    .extend(e.numbers.keys().chain(e.texts.keys()).cloned());
            }
            for (k, v) in &e.numbers {
                match v {
                    Some(v) => self.values.numbers.insert(k.clone(), *v),
                    None => self.values.numbers.remove(k),
                };
            }
            self.values.texts.extend(e.texts.clone());
            self.values.recording = e.recording.unwrap_or(self.values.recording);
            self.next[0] += 1;
            changed(at, &self.values);
        }
        while let Some(&(t, ns)) = self.frames.get(self.next[1]).filter(|f| f.0 <= now) {
            self.live.push(t, ns);
            self.next[1] += 1;
        }
        if self.measured {
            self.live.fill(now, self.sampled, &mut self.values.numbers);
            changed(now, &self.values);
        }
    }
}

pub fn row(id: usize, s: &Session) -> Row {
    let summary = s.stats(0..=u64::MAX, Thresholds::default());
    let system = &s.meta["system"];
    let mut row = Row::new();
    row.insert("id".into(), id.to_string().into());
    row.insert("name".into(), s.meta["name"].clone());
    for key in ["gpu", "cpu", "driver"] {
        row.insert(key.into(), system[key].clone());
    }
    for (key, v) in summary["metrics"].as_object().into_iter().flatten() {
        row.insert(key.clone(), v.clone());
    }
    row
}

/// Extremes of every column, in the order they happened, so a single long frame never disappears.
fn points(bins: &Value, fps: bool) -> impl Iterator<Item = (f64, f64)> + '_ {
    let read = |v: &Value| Some((v["time_ns"].as_u64()?, v["frametime_ms"].as_f64()?));
    let list = bins.as_array().into_iter().flatten();
    list.flat_map(move |bin| {
        let x = bin["column"].as_f64().unwrap_or(0.) + 0.5;
        let (low, high) = (read(&bin["min"]), read(&bin["max"]));
        let pair = match (low, high) {
            (Some(a), Some(b)) if a.0 > b.0 => [Some(b), Some(a)],
            (a, b) if a == b => [a, None],
            both => [both.0, both.1],
        };
        let level = move |ms: f64| if fps { 1000. / ms.max(1e-6) } else { ms };
        pair.into_iter()
            .flatten()
            .map(move |(_, ms)| (x, level(ms)))
    })
}

/// Line of a chart in a viewbox of `columns` x 1000.
pub fn outline(bins: &Value, columns: usize, top: f64) -> String {
    let mut out = String::with_capacity(columns * 20);
    for (x, ms) in points(bins, false) {
        let y = 1000. - (ms / top * 1000.).min(1040.);
        let c = if out.is_empty() { 'M' } else { 'L' };
        let _ = write!(out, "{c}{x:.1} {y:.1}");
    }
    out
}

/// The same line as a white mask with coverage in alpha, one column of the chart per pixel.
/// The interface gives it the colour of the theme.
pub fn mask(bins: &Value, fps: bool, [w, h]: [usize; 2], top: f64, stroke: f64, out: &mut Vec<u8>) {
    let mut spans = vec![(f64::MAX, f64::MIN); w];
    let mut cover = |x: f64, a: f64, b: f64| {
        if let Some(s) = spans.get_mut(x as usize) {
            *s = (s.0.min(a.min(b)), s.1.max(a.max(b)));
        }
    };
    let mut last: Option<(f64, f64)> = None;
    for (x, ms) in points(bins, fps) {
        let y = h as f64 * (1. - ms / top);
        if let Some((x0, y0)) = last.filter(|p| p.0 < x) {
            // the line inside every column it crosses
            let slope = (y - y0) / (x - x0);
            let mut left = x0;
            while left < x {
                let right = (left.floor() + 1.).min(x);
                cover(left, y0 + slope * (left - x0), y0 + slope * (right - x0));
                left = right;
            }
        }
        cover(x, y, last.filter(|p| p.0 == x).map_or(y, |p| p.1));
        last = Some((x, y));
    }
    out.clear();
    out.resize(w * h * 4, 0);
    for (x, (low, high)) in spans.into_iter().enumerate() {
        if low > high {
            continue;
        }
        let (low, high) = (low - stroke / 2., high + stroke / 2.);
        let rows = low.floor().max(0.) as usize..high.ceil().clamp(0., h as f64) as usize;
        for y in rows {
            let part = high.min(y as f64 + 1.) - low.max(y as f64);
            let pixel = &mut out[(y * w + x) * 4..][..4];
            pixel.copy_from_slice(&[255, 255, 255, (part.clamp(0., 1.) * 255.) as u8]);
        }
    }
}

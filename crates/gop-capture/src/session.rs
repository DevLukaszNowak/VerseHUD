mod link;
pub mod names;
mod nvidia;
use crate::{
    children, exited,
    hud::Hud,
    recorder::Recorder,
    rings,
    sensors::{Sensors, Values},
    Options, Result, SEC, SOCKET, STOP,
};
use gop_ring::{
    directory, now,
    surface::{Status, Surface},
    Reader, Record,
};
use serde_json::{json, Value};
use std::{
    fs, os::unix::net::UnixDatagram, path::Path, process::Child, sync::atomic::Ordering::Relaxed,
    time::Duration,
};

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

const TICK: u64 = SEC / 10;
pub const SAMPLE: u64 = SEC / 2;
const SMOOTH: u64 = SEC / 30;
const HANDOVER: u64 = 30 * SEC;

pub struct Source {
    name: String,
    pub reader: Reader,
    pub surface: Option<Surface>,
    rows: Vec<Record>,
    last_present: u64,
    cost: [u64; 4],
}
impl Source {
    fn new(dir: &Path, name: String, reader: Reader) -> Self {
        let mut s = Self {
            name,
            reader,
            surface: None,
            rows: vec![],
            last_present: 0,
            cost: [0; 4],
        };
        s.find_surface(dir);
        s
    }
    fn find_surface(&mut self, dir: &Path) {
        if self.surface.is_none() {
            let hud = self.name.replace(".ring", ".hud");
            self.surface = directory(dir).and_then(|d| Surface::open(&d, &hud)).ok()
        }
    }
    pub fn resolution(&self) -> [u32; 2] {
        let size = self.surface.as_ref().map_or([0; 2], |s| {
            [&s.header().width, &s.header().height].map(|v| v.load(Relaxed))
        });
        if size.contains(&0) {
            [self.reader.info.width, self.reader.info.height]
        } else {
            size
        }
    }
    fn area(&self) -> u64 {
        let [w, h] = self.resolution();
        w as u64 * h as u64
    }
    /// Mean overlay cost per frame since the previous sample.
    fn hud_cost(&mut self, out: &mut serde_json::Map<String, Value>) {
        let Some(s) = &self.surface else { return };
        let h = s.header();
        let now = [&h.cpu_ns, &h.draws, &h.gpu_ns, &h.gpu_samples].map(|v| v.load(Relaxed));
        let d = [0, 1, 2, 3].map(|i| now[i].saturating_sub(self.cost[i]) as f64);
        self.cost = now;
        if d[1] > 0. {
            out.insert("hud.draws".into(), json!(d[1]));
            out.insert("hud.cpu_us".into(), json!(d[0] / d[1] / 1e3));
        }
        if d[3] > 0. {
            out.insert("hud.gpu_us".into(), json!(d[2] / d[3] / 1e3));
        }
    }
}

fn overlays(pid: u32, hud: bool) -> Vec<&'static str> {
    let maps = fs::read_to_string(format!("/proc/{pid}/maps")).unwrap_or_default();
    let mut found = vec![];
    if hud {
        found.push("gameopt-hud")
    }
    if maps.contains("libMangoHud") {
        found.push("mangohud")
    }
    if maps.contains("gameoverlayrenderer") {
        found.push("steam")
    }
    found
}

pub fn attach(o: &Options, dir: &Path, name: String, mut reader: Reader) -> Result<u8> {
    reader.skip()?;
    let sources = vec![Source::new(dir, name, reader)];
    follow(o, dir, &mut None, sources, &mut None)
}
pub fn run(o: &Options, dir: &Path, child: &mut Option<Child>) -> Result<u8> {
    let mut link = o.state.as_deref().and_then(|dir| {
        let made = link::Link::new(dir);
        made.inspect_err(|e| eprintln!("state for the window: {e}"))
            .ok()
    });
    let result = follow(o, dir, child, vec![], &mut link);
    if let Some(link) = &mut link {
        link.end()
    }
    result
}

fn follow(
    o: &Options,
    dir: &Path,
    child: &mut Option<Child>,
    mut sources: Vec<Source>,
    link: &mut Option<link::Link>,
) -> Result<u8> {
    let owns_game = child.is_some();
    let stays = o.manual || o.hud.is_some();
    let bind = || {
        let s = UnixDatagram::bind(dir.join(SOCKET))?;
        s.set_nonblocking(true)?;
        std::io::Result::Ok(s)
    };
    let socket = if owns_game {
        bind()
            .inspect_err(|e| eprintln!("control commands unavailable: {e}"))
            .ok()
    } else {
        None
    };
    let mut hud = match o.hud.as_deref().map(|name| Hud::new(name, !o.still)) {
        Some(Err(e)) => {
            eprintln!("overlay disabled: {e}");
            None
        }
        other => other.transpose()?,
    };
    if let Some(h) = &mut hud {
        h.title = o.name.clone()
    }
    let mut automatic = !o.manual;
    let mut active = 0;
    let mut recorder: Option<Recorder> = None;
    // a run that was asked for: when it starts and how long it takes
    let mut asked: Option<(u64, Option<u32>)> = None;
    let mut passed = false;
    let mut sensors: Option<Sampler> = None;
    let mut fresh = true;
    let (mut next_scan, mut next_sample, mut next_word) = (0, 0, 0);
    let mut told = Status::Waiting as u32;
    let mut tick = now();
    let mut left = None;
    loop {
        let status = exited(child)?;
        let t = now();
        let child_running = status.is_none();
        let playing = sources.iter().any(|s| s.reader.active());
        // a launcher may leave before the game it started shows a window
        let handover = status.is_some()
            && t < *left.get_or_insert(t) + HANDOVER
            && !sources.iter().any(|s| s.last_present > left.unwrap_or(t))
            && children();
        let status = status.filter(|_| !playing && !handover);
        if owns_game && t >= next_scan {
            for (name, reader) in rings(dir) {
                if !sources.iter().any(|s| s.name == name) {
                    sources.push(Source::new(dir, name, reader))
                }
            }
            next_scan = t + if sources.is_empty() { TICK } else { SEC };
            if let Some(h) = &mut hud {
                h.reload();
                for s in &mut sources {
                    s.find_surface(dir)
                }
            }
        }
        let ended = status.is_some() || (!owns_game && !sources[0].reader.active());
        let mut stopped = STOP.swap(false, Relaxed);
        if let Some(c) = child
            .as_ref()
            .filter(|_| child_running && stopped && !passed)
        {
            // whoever ends this program means the game, so it stays until the game is gone
            unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
            passed = true;
            stopped = false;
        }
        for s in &mut sources {
            s.rows.clear();
            s.reader.drain(ended || stopped, &mut s.rows)?;
            if let Some(r) = s.rows.iter().map(|r| r.time).max() {
                s.last_present = r
            }
        }
        // launchers may present first, follow whichever process still draws
        let idle = |s: &Source| t.saturating_sub(s.last_present) > 2 * SEC;
        if recorder.is_none() {
            let best = (0..sources.len())
                .filter(|&i| !idle(&sources[i]))
                .max_by_key(|&i| (sources[i].area(), i == active, i));
            if let Some(i) = best.filter(|&i| i != active) {
                active = i;
                sensors = None;
                fresh = true;
                next_sample = 0;
                if let Some(h) = &mut hud {
                    h.reset()
                }
            }
        }
        let mut finish = None;
        let mut orders = vec![];
        if let Some(s) = &socket {
            let mut buf = [0; 4096];
            while let Ok(n) = s.recv(&mut buf) {
                orders.push(String::from_utf8_lossy(&buf[..n]).into_owned())
            }
        }
        if let Some(l) = link.as_ref().filter(|_| t >= next_word) {
            orders.extend(l.commands())
        }
        for text in orders {
            let (word, arg) = text.split_once(' ').unwrap_or((&text, ""));
            match (word, &mut hud) {
                ("record", _) if recorder.is_none() => {
                    // record [SECONDS [DELAY]], without seconds until stop
                    let mut words = arg.split_whitespace().map(|w| w.parse::<u32>().ok());
                    let seconds = words.next().flatten().filter(|&n| n > 0);
                    let wait = words.next().flatten().unwrap_or(o.countdown);
                    asked = Some((t + u64::from(wait) * SEC, seconds.or(o.duration)));
                    if let Some(l) = link.as_mut() {
                        l.tell(json!({"saved": null}))
                    }
                }
                ("stop", _) => {
                    asked = None;
                    finish = Some("stopped")
                }
                ("hud", Some(h)) => h.visible = !h.visible,
                ("hud-on", Some(h)) => h.visible = true,
                ("hud-off", Some(h)) => h.visible = false,
                ("reset", Some(h)) => h.reset(),
                ("layout", Some(h)) => h.set_layout(arg),
                ("animations", Some(h)) => h.animate(arg != "off"),
                _ => eprintln!("ignored command {word:?}"),
            }
        }
        // the game is chosen when the run starts, a launcher may have been first on the screen
        if let Some((_, seconds)) = asked.filter(|a| t >= a.0) {
            if let Some(s) = sources.get(active).filter(|s| !idle(s)) {
                asked = None;
                recorder = Some(Recorder::new(o, &s.reader.info, t, seconds, s.reader.lost));
                if let Some(h) = &mut hud {
                    h.reset()
                }
            }
        }
        if let Some(s) = sources.get_mut(active) {
            let mut info = s.reader.info;
            [info.width, info.height] = s.resolution();
            if automatic {
                automatic = false;
                let first = s.rows.iter().map(|r| r.time).filter(|&n| n <= t).min();
                let start = first.unwrap_or(t) + u64::from(o.countdown) * SEC;
                recorder = Some(Recorder::new(o, &info, start, o.duration, 0));
            }
            if let Some(h) = &mut hud {
                h.feed(&s.rows)
            }
            if let Some(r) = &mut recorder {
                let shown = hud.as_ref().is_some_and(|h| h.visible);
                let names = || overlays(info.pid, shown);
                if !r.tick(o, &info, t, &s.rows, s.reader.lost, names)? {
                    finish = Some("duration")
                }
            }
            let due = t >= next_sample;
            if due {
                next_sample = t + SAMPLE;
            }
            let source = sensors
                .get_or_insert_with(|| Sampler::new(info.pid, info.vendor_id, info.device_id));
            if let Some(mut values) = source.poll(due) {
                if fresh {
                    fresh = false;
                    values.retain(|k, _| !k.ends_with("load") || k.starts_with("gpu"));
                }
                s.hud_cost(&mut values);
                if let Some(r) = recorder.as_mut().filter(|r| t >= r.start) {
                    r.sensors(t, &values)?
                }
                if let Some(h) = &mut hud {
                    h.update(t, &values, s)
                }
            }
            if ended {
                finish = Some("exit")
            } else if stopped {
                finish = Some("stopped")
            }
            if let Some(reason) = finish {
                if let Some(r) = recorder.take() {
                    let saved = r.finish(reason, t, s.reader.lost)?;
                    if let Some(l) = link.as_mut() {
                        let name = saved.as_ref().and_then(|p| p.file_name()?.to_str());
                        l.tell(json!({"saved": name}))
                    }
                    if reason == "duration" && !stays {
                        return Ok(0);
                    }
                }
            }
            if let (Some(h), Some(surface)) = (&mut hud, &s.surface) {
                let recording = recorder.as_ref().filter(|r| t >= r.start).map(|r| r.start);
                h.draw(surface, t, recording)?;
                let state = surface.header().status.load(Relaxed);
                if state != told {
                    told = state;
                    let text = match state {
                        1 => "drawing",
                        2 => "this game presents from a queue without graphics",
                        3 => "unsupported surface format",
                        4 => "drawing failed and was turned off",
                        _ => "waiting",
                    };
                    eprintln!("overlay: {text}")
                }
            }
        }
        if let Some(l) = link.as_mut().filter(|_| t >= next_word) {
            next_word = t + SEC;
            let source = sources.get(active);
            let overlay = match (&hud, source.and_then(|s| s.surface.as_ref())) {
                (None, _) => "off",
                (_, None) => "waiting",
                (_, Some(s)) => match s.header().status.load(Relaxed) {
                    1 => "drawing",
                    2 => "queue",
                    3 => "format",
                    4 => "failed",
                    _ => "waiting",
                },
            };
            let since = recorder.as_ref().map(|r| t.saturating_sub(r.start) / SEC);
            let since = since.or(asked.map(|_| 0));
            let wait = asked.map(|a| a.0.saturating_sub(t).div_ceil(SEC).max(1));
            let whole = recorder.as_ref().filter(|r| r.end < u64::MAX);
            let whole = whole.map(|r| (r.end - r.start) / SEC);
            let whole = whole.or(asked.and_then(|a| a.1).map(u64::from));
            l.tell(json!({
                "overlay": overlay,
                "vulkan": !sources.is_empty(),
                "executable": source.map(|s| names::program(&s.reader.info)),
                "name": o.name,
                "fps": hud.as_ref().and_then(Hud::fps),
                "visible": hud.as_ref().is_some_and(|h| h.visible),
                "recording": since,
                "starts_in": wait,
                "of": whole,
            }))
        }
        if let Some(code) = status {
            if sources.is_empty() {
                eprintln!("no Vulkan ring")
            }
            return Ok(code);
        }
        if stopped {
            return Ok(130);
        }
        if ended {
            return Ok(0);
        }
        let step = match &hud {
            Some(h) if h.moving(t) => SMOOTH,
            _ => TICK,
        };
        tick = (tick + step).max(now());
        std::thread::sleep(Duration::from_nanos(tick.saturating_sub(now())))
    }
}

enum Sampler {
    Local(Box<Sensors>),
    Worker(SyncSender<()>, Receiver<Values>),
}
impl Sampler {
    fn new(pid: u32, vendor: u32, device: u32) -> Self {
        if !matches!(vendor, 0x10de | 0x8086) {
            return Self::Local(Box::new(Sensors::new(pid, vendor, device)));
        }
        let (request, work) = sync_channel(1);
        let (send, results) = sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("gpu-sensors".into())
            .spawn(move || {
                let mut sensors = Sensors::new(pid, vendor, device);
                let mut nv = None;
                let mut retry_at = 0;
                let mut delay = SEC;
                while work.recv().is_ok() {
                    let mut values = sensors.sample();
                    if let Some(gpu) = sensors
                        .gpu
                        .as_ref()
                        .filter(|g| g.vendor == 0x10de && g.active())
                    {
                        if nv.is_none() && now() >= retry_at {
                            nv = nvidia::Nvidia::for_game(gpu);
                            if nv.is_none() {
                                retry_at = now() + delay;
                                delay = (delay * 2).min(60 * SEC);
                            }
                        }
                        if let Some(card) = &nv {
                            card.sample(gpu, &mut values);
                            if card.lost() {
                                nv = None;
                                retry_at = now() + delay;
                                delay = (delay * 2).min(60 * SEC);
                            } else {
                                delay = SEC;
                            }
                        }
                    }
                    if send.send(values).is_err() {
                        break;
                    }
                }
            });
        if worker.is_err() {
            return Self::Local(Box::new(Sensors::new(pid, 0, 0)));
        }
        Self::Worker(request, results)
    }

    fn poll(&mut self, due: bool) -> Option<Values> {
        match self {
            Self::Local(sensors) => due.then(|| sensors.sample()),
            Self::Worker(request, results) => {
                if due {
                    let _ = request.try_send(());
                }
                results.try_recv().ok()
            }
        }
    }
}

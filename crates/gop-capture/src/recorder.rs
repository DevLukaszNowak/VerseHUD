use crate::{sensors, session::names, Options, Result, SEC};
use gop_core::{Frame, Writer};
use gop_ring::{string, Info, Record};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

fn created() -> String {
    unsafe {
        let ts = libc::time(std::ptr::null_mut());
        let mut t = std::mem::zeroed();
        libc::gmtime_r(&ts, &mut t);
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.tm_year + 1900,
            t.tm_mon + 1,
            t.tm_mday,
            t.tm_hour,
            t.tm_min,
            t.tm_sec
        )
    }
}
fn metadata(o: &Options, i: &Info, overlays: Vec<&str>) -> io::Result<Value> {
    let executable = names::program(i);
    let id = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").ok();
    let os = fs::read_to_string("/etc/os-release").ok().and_then(|s| {
        s.lines()
            .find_map(|l| Some(l.strip_prefix("PRETTY_NAME=")?.trim_matches('"').to_owned()))
    });
    let driver = string(&i.driver);
    let engine = string(&i.engine);
    Ok(json!({
        "schema": 1,
        "id": id.trim(),
        "name": o.name.as_ref().unwrap_or(&executable),
        "created_at": created(),
        "source": "layer",
        "frame_kind": "presented",
        "clock": "CLOCK_MONOTONIC",
        "app": {"executable": executable, "pid": i.pid, "api": "Vulkan", "engine": (!engine.is_empty()).then_some(engine)},
        "game": {"key": o.game, "name": null, "launcher": null},
        "profile": {"id": null, "sha256": null, "summary": null},
        "graphics": {
            "resolution": [i.width, i.height], "upscaler": null,
            "frame_generation": null, "preset": null, "description": null
        },
        "system": {
            "cpu": sensors::cpu(), "gpu": string(&i.device),
            "driver": (!driver.is_empty()).then_some(driver),
            "driver_version": i.driver_version,
            "vendor_id": i.vendor_id, "device_id": i.device_id,
            "ram_bytes": sensors::ram(), "kernel": kernel.as_deref().map(str::trim),
            "os": os, "software_rendering": i.software == 1
        },
        "overlays": overlays,
        "run": {"index": null, "of": null, "group": null},
        "capture": {
            "countdown_s": o.countdown, "duration_s": o.duration,
            "layer_version": env!("CARGO_PKG_VERSION")
        }
    }))
}
#[derive(Default)]
pub struct Stream {
    main: Option<u64>,
    last: u64,
    gap: bool,
    lost: u64,
}
impl Stream {
    pub fn select(&mut self, rows: &mut [Record], start: u64) -> Vec<Frame> {
        let mut counts = BTreeMap::new();
        for r in rows.iter() {
            *counts.entry(r.swap).or_insert(0usize) += 1
        }
        let main = counts
            .into_iter()
            .max_by_key(|(id, n)| (*n, Some(*id) == self.main, std::cmp::Reverse(*id)))
            .map(|x| x.0);
        if main.is_none() {
            return vec![];
        }
        self.gap |= self.main != main;
        self.main = main;
        rows.sort_unstable_by_key(|r| r.time);
        let mut frames = vec![];
        for r in rows.iter() {
            // bit 0 from the reader: records were lost just before this one
            self.gap |= r.flags & 1 != 0;
            if Some(r.swap) != main {
                continue;
            }
            if r.time < self.last {
                self.lost += 1;
                self.gap = true;
                continue;
            }
            frames.push(Frame {
                present_ns: r.time - start,
                call_ns: r.call,
                flags: r.flags & 2 | u32::from(self.gap),
            });
            self.last = r.time;
            self.gap = false
        }
        frames
    }
}

pub struct Recorder {
    pub start: u64,
    pub end: u64,
    next: u64,
    rows: Vec<Record>,
    stream: Stream,
    writer: Option<Writer<File>>,
    path: PathBuf,
    lost_before: u64,
    reported: u64,
}
impl Recorder {
    pub fn new(o: &Options, info: &Info, start: u64, seconds: Option<u32>, lost: u64) -> Self {
        let path = o.out.clone().unwrap_or_else(|| {
            let name: String = o
                .name
                .clone()
                .unwrap_or_else(|| names::program(info))
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '-' })
                .take(64)
                .collect();
            let time = created().replace([':', 'Z'], "").replace('T', "-");
            let dir = o.dir.clone().unwrap_or_default();
            (1..)
                .map(|n| dir.join(format!("{name}-{time}-{n}.gobench")))
                .find(|p| !p.exists())
                .unwrap()
        });
        Self {
            start,
            end: seconds.map_or(u64::MAX, |n| start + u64::from(n) * SEC),
            next: start + SEC,
            rows: vec![],
            stream: Stream::default(),
            writer: None,
            path,
            lost_before: lost,
            reported: 0,
        }
    }
    /// Returns false once the requested duration has been written.
    pub fn tick(
        &mut self,
        o: &Options,
        info: &Info,
        t: u64,
        rows: &[Record],
        lost: u64,
        overlays: impl FnOnce() -> Vec<&'static str>,
    ) -> Result<bool> {
        self.rows.extend(
            rows.iter()
                .filter(|r| r.time >= self.start && r.time < self.end),
        );
        if t < self.start {
            return Ok(true);
        }
        if self.writer.is_none() {
            if let Some(dir) = self.path.parent() {
                fs::create_dir_all(dir)?
            }
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&self.path)?;
            self.writer = Some(Writer::new(file, &metadata(o, info, overlays())?)?);
        }
        if t >= self.next || t >= self.end {
            self.flush(t, lost)?;
            self.next = self.start + ((t - self.start) / SEC + 1) * SEC
        }
        Ok(t < self.end)
    }
    fn flush(&mut self, t: u64, lost: u64) -> io::Result<()> {
        let Some(w) = self.writer.as_mut() else {
            return Ok(());
        };
        w.frames(&self.stream.select(&mut self.rows, self.start))?;
        self.rows.clear();
        let lost = lost
            .saturating_sub(self.lost_before)
            .saturating_add(self.stream.lost);
        if lost > self.reported {
            let elapsed = t.min(self.end) - self.start;
            w.event(elapsed, "lost", json!({"count": lost - self.reported}))?;
            self.reported = lost
        }
        Ok(())
    }
    pub fn sensors(&mut self, t: u64, values: &sensors::Values) -> io::Result<()> {
        match self.writer.as_mut() {
            Some(w) if t <= self.end => {
                w.sensors(&[json!({"t_ns": t - self.start, "values": values})])
            }
            _ => Ok(()),
        }
    }
    pub fn finish(mut self, reason: &str, t: u64, lost: u64) -> io::Result<()> {
        self.flush(t.max(self.start), lost)?;
        if let Some(w) = self.writer {
            w.finish(reason, self.reported)?;
            eprintln!("{} ({reason})", self.path.display());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(time: u64, swap: u64) -> Record {
        Record {
            time,
            swap,
            call: 321,
            flags: 0,
        }
    }
    #[test]
    fn main_swap_and_gaps() {
        let mut s = Stream::default();
        let a = s.select(&mut [row(3, 2), row(1, 2), row(1, 1)], 1);
        assert_eq!(
            (a.len(), a[0].present_ns, a[0].flags, a[1].flags),
            (2, 0, 1, 0)
        );
        let b = s.select(&mut [row(4, 1), row(4, 2)], 1);
        assert_eq!(b[0].flags, 0);
        let c = s.select(&mut [row(1, 1), row(5, 1)], 1);
        assert_eq!((c.len(), c[0].flags, s.lost), (1, 1, 1));
        let mut lossy = [row(6, 1), row(7, 2), row(8, 1), row(9, 1)];
        lossy[1].flags = 1;
        let d = s.select(&mut lossy, 1);
        assert_eq!(d.iter().map(|f| f.flags).collect::<Vec<_>>(), [0, 1, 0])
    }
}

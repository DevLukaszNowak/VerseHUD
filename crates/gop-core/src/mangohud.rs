use crate::{metrics::duration_ns, Frame, Session, INVALID, MAGIC};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

const MAX_LINE: usize = 16 * 1024;
const MAX_BYTES: u64 = 128 << 20;
const GIB: f64 = (1 << 30) as f64;
const NAMES: [(&str, &str, f64); 10] = [
    ("cpu_temp", "cpu.temperature_c", 1.),
    ("cpu_power", "cpu.power_w", 1.),
    ("gpu_temp", "gpu.temperature_c", 1.),
    ("gpu_power", "gpu.power_w", 1.),
    ("gpu_core_clock", "gpu.mhz", 1.),
    ("gpu_mem_clock", "gpu.memory_mhz", 1.),
    ("gpu_vram_used", "gpu.vram_used_bytes", GIB),
    ("ram_used", "ram.used_bytes", GIB),
    ("swap_used", "swap.used_bytes", GIB),
    ("process_rss", "process.rss_bytes", GIB),
];

impl Session {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let file = std::fs::File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(INVALID.into());
        }
        let mut reader = BufReader::new(file);
        if reader.fill_buf()?.starts_with(MAGIC) {
            return Self::read(reader);
        }
        let mut session = import(reader)?;
        session.meta["name"] = json!(path.file_stem().and_then(|s| s.to_str()));
        Ok(session)
    }
}

fn system(headers: &[&str], line: &str) -> Value {
    let mut system = json!({});
    let mut fields: Vec<_> = line.split(',').map(str::trim).collect();
    if let Some(i) = headers.iter().position(|&s| s == "gpu") {
        if fields.len() > headers.len() {
            let end = i + fields.len() - headers.len();
            system["gpu"] = json!(fields[i..=end].join(", ").trim_matches('"'));
            fields.drain(i + 1..=end);
        }
    }
    for (&key, v) in headers.iter().zip(fields) {
        if v.is_empty() {
            continue;
        }
        match key {
            "ram" => {
                system["ram_bytes"] = json!(v.parse::<u64>().ok().and_then(|n| n.checked_mul(1024)))
            }
            "os" | "cpu" | "driver" | "kernel" | "gpu" if system[key].is_null() => {
                system[key] = json!(v.trim_matches('"'))
            }
            _ => (),
        }
    }
    let renderer = format!("{} {}", system["gpu"], system["driver"]).to_lowercase();
    system["software_rendering"] = json!(["llvmpipe", "lavapipe", "softpipe", "swiftshader"]
        .iter()
        .any(|name| renderer.contains(name)));
    system
}

fn columns(line: &str) -> Vec<&str> {
    line.trim_start_matches('\u{feff}')
        .split(',')
        .map(|v| v.trim().trim_matches('"'))
        .collect()
}
fn header(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    if reader.take(MAX_LINE as u64 + 1).read_line(&mut line)? > MAX_LINE {
        return Err(INVALID.into());
    }
    Ok(line)
}

pub fn import(mut reader: impl BufRead) -> io::Result<Session> {
    let mut first = header(&mut reader)?;
    let mut line = || loop {
        let line = header(&mut reader)?;
        if !line.starts_with("--") {
            break io::Result::Ok(line);
        }
    };
    // with log_versioning: "v1", the version of MangoHud, then titles between dashes
    if first.trim() == "v1" {
        line()?;
        first = line()?;
    }
    let mut s = Session::default();
    let mut sys = json!({});
    let names = if columns(&first).contains(&"frametime") {
        first
    } else {
        sys = system(&columns(&first), line()?.trim_end());
        line()?
    };
    let keys = columns(&names);
    if keys.len() > 64
        || keys
            .iter()
            .enumerate()
            .any(|(i, k)| k.is_empty() || k.len() > 64 || keys[..i].contains(k))
    {
        return Err(INVALID.into());
    }
    let index = |name| keys.iter().position(|&k| k == name).ok_or(INVALID);
    let (fps, ft, elapsed) = (index("fps")?, index("frametime")?, index("elapsed")?);
    let sensors: Vec<_> = keys
        .iter()
        .enumerate()
        .filter(|(i, _)| ![fps, ft, elapsed].contains(i))
        .map(|(i, k)| {
            let known = NAMES.iter().find(|n| n.0 == *k);
            (
                i,
                known.map_or_else(|| k.replacen('_', ".", 1), |n| n.1.into()),
                known.map_or(1., |n| n.2),
                k.contains("temp") || k.contains("power"),
            )
        })
        .collect();
    let mut data = reader.take(MAX_BYTES + 1);
    let mut line = vec![];
    let mut skipped = 0;
    let mut gap = false;
    let mut cells = 0;
    let mut sensed = false;
    let mut span = 0u128;
    let mut covered = 0u128;
    loop {
        line.clear();
        let len = data
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if len == 0 {
            break;
        }
        if len > MAX_LINE || data.limit() == 0 || s.frames.len() + skipped >= 1_000_000 {
            return Err(INVALID.into());
        }
        let parsed = std::str::from_utf8(&line).ok().and_then(|line| {
            let row = columns(line);
            if row.len() != keys.len() {
                return None;
            }
            let t = row[elapsed].parse::<u64>().ok()?;
            if s.frames.last().is_some_and(|last| last.present_ns >= t) {
                return None;
            }
            let rate = row[fps].parse::<f64>().ok()?;
            if !rate.is_finite() || rate <= 0. {
                return None;
            }
            let ns = duration_ns(row[ft].parse().ok()?)?;
            let mut values = json!({});
            for (i, key, scale, zero_missing) in &sensors {
                if row[*i].is_empty() {
                    continue;
                }
                let v = row[*i].parse::<f64>().ok()?;
                if !v.is_finite() {
                    return None;
                }
                if !zero_missing || v != 0. {
                    values[key] = json!(v * scale)
                }
            }
            Some((t, ns, values))
        });
        let Some((t, ns, values)) = parsed else {
            skipped += 1;
            gap = true;
            continue;
        };
        if let Some(last) = s.frames.last().filter(|_| !gap) {
            span += (t - last.present_ns) as u128;
            covered += ns as u128;
        }
        s.frames.push(Frame {
            present_ns: t,
            call_ns: 0,
            flags: gap as u32,
        });
        s.logged_ns.push(ns);
        gap = false;
        let count = values.as_object().unwrap().len();
        // an empty sample ends the readings that were there before
        if count > 0 || std::mem::take(&mut sensed) {
            sensed = count > 0;
            cells += count;
            if cells > 3_000_000 {
                return Err(INVALID.into());
            }
            s.sensors.push(json!({"t_ns":t,"values":values}));
        }
    }
    if s.frames.is_empty() {
        return Err(INVALID.into());
    }
    let sampled = span == 0 || !(span * 9..=span * 11).contains(&(covered * 10));
    s.meta = json!({"schema":1,"source":"mangohud-csv","clock":"elapsed_ns","system":sys,
        "frame_kind":if sampled {"sampled"}else{"presented"},"skipped_rows":skipped});
    s.end = Some(json!({"reason":"import","frames":s.frames.len(),"lost":skipped}));
    Ok(s)
}

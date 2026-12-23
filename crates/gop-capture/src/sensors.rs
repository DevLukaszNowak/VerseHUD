use serde_json::{json, Map, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub type Values = Map<String, Value>;
type Cpu = BTreeMap<String, (u64, u64)>;
fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
fn ticks() -> Cpu {
    read("/proc/stat")
        .lines()
        .take_while(|l| l.starts_with("cpu"))
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?.to_owned();
            let t = fields
                .take(8)
                .map(str::parse::<u64>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            Some((name, (t.iter().sum(), t.get(3)? + t.get(4)?)))
        })
        .collect()
}
fn kb(s: &str, key: &str) -> Option<u64> {
    s.lines()
        .find_map(|l| l.strip_prefix(key))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}
// utime + stime in the same unit as /proc/stat
fn process_ticks(pid: u32) -> Option<u64> {
    let stat = read(format!("/proc/{pid}/stat"));
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace().skip(11);
    Some(fields.next()?.parse::<u64>().ok()? + fields.next()?.parse::<u64>().ok()?)
}
pub fn ram() -> Option<u64> {
    kb(&read("/proc/meminfo"), "MemTotal:")
}
pub fn cpu() -> Option<String> {
    read("/proc/cpuinfo")
        .lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| Some(l.split_once(':')?.1.trim().to_owned()))
}
#[derive(Default)]
struct Files(Vec<(PathBuf, String, f64)>);
fn paths(dir: impl AsRef<Path>) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
}
fn hex_id(path: PathBuf) -> Option<u32> {
    u32::from_str_radix(read(path).trim().strip_prefix("0x")?, 16).ok()
}
impl Files {
    fn add(&mut self, path: PathBuf, key: String, scale: f64) {
        if path.is_file() && !self.0.iter().any(|x| x.1 == key) {
            self.0.push((path, key, scale))
        }
    }
    fn cpu(&mut self) {
        for hw in paths("/sys/class/hwmon") {
            let name = read(hw.join("name"));
            if !["k10temp", "zenpower", "coretemp"].contains(&name.trim()) {
                continue;
            }
            for wanted in ["Tdie", "Tctl", "Package id 0"] {
                for i in 1..=16 {
                    if read(hw.join(format!("temp{i}_label"))).trim() == wanted {
                        let file = hw.join(format!("temp{i}_input"));
                        self.add(file, "cpu.temperature_c".into(), 1e3)
                    }
                }
            }
        }
    }
    fn gpu(&mut self, vendor: u32, device: u32) {
        let mut cards: Vec<_> = paths("/sys/class/drm")
            .filter_map(|p| {
                let name = p.file_name()?.to_str()?;
                let index: u32 = name.strip_prefix("card")?.parse().ok()?;
                let dev = p.join("device");
                let game = hex_id(dev.join("vendor")) == Some(vendor)
                    && hex_id(dev.join("device")) == Some(device);
                Some((!game, index, p))
            })
            .collect();
        cards.sort();
        for (other, index, card) in cards {
            let prefix = if other {
                format!("gpu.card{index}")
            } else {
                "gpu".into()
            };
            let mut add =
                |p: PathBuf, key: &str, scale: f64| self.add(p, format!("{prefix}.{key}"), scale);
            let dev = card.join("device");
            for (file, key) in [
                ("gpu_busy_percent", "load"),
                ("mem_busy_percent", "memory_load"),
                ("mem_info_vram_used", "vram_used_bytes"),
                ("mem_info_vram_total", "vram_total_bytes"),
            ] {
                add(dev.join(file), key, 1.)
            }
            add(card.join("gt_act_freq_mhz"), "mhz", 1.);
            add(card.join("gt/gt0/rps_act_freq_mhz"), "mhz", 1.);
            add(dev.join("tile0/gt0/freq0/act_freq"), "mhz", 1.);
            for hw in paths(dev.join("hwmon")) {
                for i in 1..=4 {
                    let key = match read(hw.join(format!("temp{i}_label"))).trim() {
                        "edge" => "temperature_c",
                        "junction" => "hotspot_c",
                        "mem" => "memory_temperature_c",
                        "" if i == 1 => "temperature_c",
                        _ => continue,
                    };
                    add(hw.join(format!("temp{i}_input")), key, 1e3)
                }
                for (file, key, scale) in [
                    ("power1_average", "power_w", 1e6),
                    ("power1_input", "power_w", 1e6),
                    ("freq1_input", "mhz", 1e6),
                    ("freq2_input", "memory_mhz", 1e6),
                    ("fan1_input", "fan_rpm", 1.),
                ] {
                    add(hw.join(file), key, scale)
                }
            }
        }
    }
    fn batteries(&mut self) {
        self.0.retain(|f| !f.1.contains("battery"));
        let marks = [
            "controller",
            "gamepad",
            "joy-con",
            "dualsense",
            "dualshock",
            "xpadneo",
        ];
        for supply in paths("/sys/class/power_supply") {
            if read(supply.join("type")).trim() != "Battery" {
                continue;
            }
            let own = read(supply.join("scope")).trim() != "Device";
            let name = supply.file_name().unwrap_or_default().to_string_lossy();
            let label = format!("{name} {}", read(supply.join("model_name"))).to_lowercase();
            let key = if own {
                "battery.percent"
            } else if marks.iter().any(|m| label.contains(m)) {
                "controller.battery_percent"
            } else {
                continue;
            };
            self.add(supply.join("capacity"), key.into(), 1.);
        }
    }
    fn sample(&self, out: &mut Values) {
        for (path, key, scale) in &self.0 {
            if let Ok(n) = read(path).trim().parse::<i64>() {
                out.insert(key.clone(), json!(n as f64 / scale));
            }
        }
    }
}
pub struct Sensors {
    last: Cpu,
    last_process: Option<u64>,
    last_own: Option<u64>,
    files: Files,
    pid: u32,
    round: u32,
}
impl Sensors {
    pub fn new(pid: u32, vendor: u32, device: u32) -> Self {
        let mut files = Files::default();
        files.cpu();
        files.gpu(vendor, device);
        Self {
            last: ticks(),
            last_process: process_ticks(pid),
            last_own: process_ticks(std::process::id()),
            files,
            pid,
            round: 0,
        }
    }
    pub fn sample(&mut self) -> Values {
        let mut out = Values::new();
        let current = ticks();
        for (name, (total, idle)) in &current {
            if let Some((t, i)) = self.last.get(name) {
                if let (Some(dt), Some(di)) = (total.checked_sub(*t), idle.checked_sub(*i)) {
                    if dt > 0 && di <= dt {
                        let key = if name == "cpu" {
                            "cpu.load".into()
                        } else {
                            format!("cpu.{}.load", &name[3..])
                        };
                        out.insert(key, json!((dt - di) as f64 * 100. / dt as f64));
                    }
                }
            }
        }
        let elapsed = current
            .get("cpu")
            .zip(self.last.get("cpu"))
            .map_or(0, |(now, last)| now.0.saturating_sub(last.0));
        let mut share = |key: &str, pid: u32, last: &mut Option<u64>| {
            let now = process_ticks(pid);
            let used = now.zip(*last).and_then(|(n, l)| n.checked_sub(l));
            if let Some(used) = used.filter(|_| elapsed > 0) {
                let pct = (used as f64 * 100. / elapsed as f64).min(100.);
                out.insert(key.into(), json!(pct));
            }
            *last = now
        };
        share("process.cpu_load", self.pid, &mut self.last_process);
        share("collector.cpu_load", std::process::id(), &mut self.last_own);
        self.last = current;
        let mut sum = 0.;
        let mut count = 0;
        for mhz in read("/proc/cpuinfo")
            .lines()
            .filter(|l| l.starts_with("cpu MHz"))
            .filter_map(|l| l.split_once(':')?.1.trim().parse::<f64>().ok())
        {
            sum += mhz;
            count += 1;
        }
        if count > 0 {
            out.insert("cpu.mhz".into(), json!(sum / count as f64));
        }
        let mem = read("/proc/meminfo");
        for (key, total, free) in [
            ("ram", "MemTotal:", "MemAvailable:"),
            ("swap", "SwapTotal:", "SwapFree:"),
        ] {
            if let Some(t) = kb(&mem, total) {
                out.insert(format!("{key}.total_bytes"), json!(t));
                if let Some(used) = kb(&mem, free).and_then(|free| t.checked_sub(free)) {
                    out.insert(format!("{key}.used_bytes"), json!(used));
                }
            }
        }
        if let Some(rss) = kb(&read(format!("/proc/{}/status", self.pid)), "VmRSS:") {
            out.insert("process.rss_bytes".into(), json!(rss));
        }
        // pads come and go while the game runs
        if self.round.is_multiple_of(8) {
            self.files.batteries()
        }
        self.round = self.round.wrapping_add(1);
        self.files.sample(&mut out);
        out
    }
}

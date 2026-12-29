use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[path = "sensors/extra.rs"]
mod extra;
#[path = "sensors/intel.rs"]
mod intel;
#[path = "sensors/power.rs"]
mod power;
use power::Energy;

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
        if path.is_file() && !self.0.iter().any(|x| x.0 == path) {
            self.0.push((path, key, scale))
        }
    }
    fn cpu(&mut self, sys: &Path) {
        for hw in paths(sys.join("class/hwmon")) {
            let name = read(hw.join("name"));
            if !["k10temp", "zenpower", "coretemp"].contains(&name.trim()) {
                continue;
            }
            for i in 1..=8 {
                let label = read(hw.join(format!("power{i}_label"))).to_lowercase();
                if label.contains("package")
                    || label.contains("ppt")
                    || label.contains("core power")
                    || label.contains("svi2_p_core")
                    || (i == 1 && label.trim().is_empty())
                {
                    for kind in ["average", "input"] {
                        self.add(
                            hw.join(format!("power{i}_{kind}")),
                            "cpu.power_w".into(),
                            1e6,
                        );
                    }
                }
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
    fn gpu(&mut self, gpu: &Gpu) -> Option<Energy> {
        let mut energy = None;
        let intel = gpu.vendor == 0x8086;
        let dev = &gpu.dev;
        let mut add = |p: PathBuf, key: &str, scale: f64| self.add(p, format!("gpu.{key}"), scale);
        for (file, key) in [
            ("gpu_busy_percent", "load"),
            ("mem_busy_percent", "memory_load"),
            ("mem_info_vram_used", "vram_used_bytes"),
            ("mem_info_vram_total", "vram_total_bytes"),
        ] {
            add(dev.join(file), key, 1.)
        }
        if let Some(card) = &gpu.card {
            add(card.join("gt_act_freq_mhz"), "mhz", 1.);
            add(card.join("gt/gt0/rps_act_freq_mhz"), "mhz", 1.);
        }
        add(dev.join("tile0/gt0/freq0/act_freq"), "mhz", 1.);
        for hw in paths(dev.join("hwmon")) {
            if intel {
                for label in ["card", "pkg", ""] {
                    for i in 1..=2 {
                        let path = hw.join(format!("energy{i}_input"));
                        if energy.is_none()
                            && path.is_file()
                            && read(hw.join(format!("energy{i}_label"))).trim() == label
                        {
                            energy = Some(Energy::new(path, None));
                        }
                        if read(hw.join(format!("power{i}_label"))).trim() == label {
                            add(hw.join(format!("power{i}_max")), "power_limit_w", 1e6);
                            for kind in ["average", "input"] {
                                add(hw.join(format!("power{i}_{kind}")), "power_w", 1e6);
                            }
                        }
                    }
                }
            }
            for i in 1..=4 {
                let key = match read(hw.join(format!("temp{i}_label"))).trim() {
                    "pkg" | "gpu" if intel => "temperature_c",
                    "vram" if intel => "memory_temperature_c",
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
                ("in0_input", "voltage_mv", 1.),
                ("power1_cap", "power_limit_w", 1e6),
                ("power1_max", "power_limit_w", 1e6),
            ] {
                add(hw.join(file), key, scale)
            }
        }
        energy
    }
    fn batteries(&mut self, sys: &Path) {
        self.0.retain(|f| !f.1.contains("battery"));
        let marks = [
            "controller",
            "gamepad",
            "joy-con",
            "dualsense",
            "dualshock",
            "xpadneo",
        ];
        for supply in paths(sys.join("class/power_supply")) {
            if read(supply.join("type")).trim() != "Battery" {
                continue;
            }
            if read(supply.join("scope")).trim() != "Device" {
                continue;
            }
            let name = supply.file_name().unwrap_or_default().to_string_lossy();
            let label = format!("{name} {}", read(supply.join("model_name"))).to_lowercase();
            let key = if marks.iter().any(|m| label.contains(m)) {
                "controller.battery_percent"
            } else {
                continue;
            };
            self.add(supply.join("capacity"), key.into(), 1.);
        }
    }
    fn sample(&self, out: &mut Values) -> Option<(&Path, u64)> {
        let mut junction = None;
        for (path, key, scale) in &self.0 {
            if out.contains_key(key) {
                continue;
            }
            if let Some(n) = reading(path, key) {
                out.insert(key.clone(), json!(n as f64 / scale));
                if key == "gpu.hotspot_c" {
                    junction = Some((path.as_path(), n));
                }
            }
        }
        junction
    }
}

fn reading(path: &Path, key: &str) -> Option<u64> {
    let n = read(path).trim().parse::<u64>().ok()?;
    if matches!(n, 65535 | 4294967295 | u64::MAX) {
        return None;
    }
    let valid = match key {
        "gpu.load" | "gpu.memory_load" | "controller.battery_percent" => n <= 100,
        "gpu.fan_rpm" => n < 65535,
        "gpu.vram_used_bytes" => true,
        "gpu.vram_total_bytes" => n > 0,
        _ if key.ends_with("_c") => (1..256000).contains(&n),
        _ if key.ends_with("mhz") => n > 0 && n < 100_000_000_000,
        _ => n > 0 && n < i32::MAX as u64,
    };
    valid.then_some(n)
}

pub(crate) struct Gpu {
    pub(crate) vendor: u32,
    pub(crate) pci: Option<String>,
    dev: PathBuf,
    card: Option<PathBuf>,
    single: bool,
    nodes: BTreeSet<PathBuf>,
}

enum GpuError {
    Missing,
    Ambiguous,
}

impl Gpu {
    fn find(sys: &Path, pid: &Path, vendor: u32, device: u32) -> Result<Self, GpuError> {
        if vendor == 0 {
            return Err(GpuError::Missing);
        }
        let drm = sys.join("class/drm");
        let cards = paths(&drm).filter_map(|p| {
            p.file_name()?
                .to_str()?
                .strip_prefix("card")?
                .parse::<u32>()
                .ok()?;
            Some((p.join("device"), Some(p)))
        });
        let mut devices = BTreeMap::new();
        for (path, card) in paths(sys.join("bus/pci/devices"))
            .map(|p| (p, None))
            .chain(cards)
        {
            if hex_id(path.join("vendor")) != Some(vendor) {
                continue;
            }
            if card.is_none()
                && !read(path.join("class")).trim().starts_with("0x03")
                && hex_id(path.join("device")) != Some(device)
            {
                continue;
            }
            if let Ok(dev) = path.canonicalize() {
                devices.insert(dev, card);
            }
        }
        let single = devices.len() == 1;
        devices.retain(|dev, _| hex_id(dev.join("device")) == Some(device));
        if devices.len() > 1 {
            let open: BTreeSet<_> = paths(pid.join("fd"))
                .filter_map(|p| fs::read_link(p).ok())
                .filter(|p| p.parent() == Some(Path::new("/dev/dri")))
                .filter_map(|p| drm.join(p.file_name()?).join("device").canonicalize().ok())
                .collect();
            if !open.is_empty() {
                devices.retain(|dev, _| open.contains(dev));
            } else {
                let addresses: BTreeSet<_> = paths(pid.join("fdinfo"))
                    .filter_map(|p| {
                        let data = read(p);
                        Some(
                            data.lines()
                                .find_map(|l| l.strip_prefix("drm-pdev:"))?
                                .trim()
                                .to_owned(),
                        )
                    })
                    .collect();
                devices.retain(|dev, _| {
                    dev.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|s| addresses.contains(s))
                });
            }
            if devices.len() != 1 {
                return Err(GpuError::Ambiguous);
            }
        }
        let (dev, card) = devices.pop_first().ok_or(GpuError::Missing)?;
        let name = dev
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(GpuError::Missing)?;
        let pci = name.contains(':').then(|| name.to_owned());
        let nodes = paths(drm)
            .filter(|p| p.join("device").canonicalize().is_ok_and(|d| d == dev))
            .filter_map(|p| Some(Path::new("/dev/dri").join(p.file_name()?)))
            .collect();
        Ok(Self {
            nodes,
            dev,
            card,
            pci,
            vendor,
            single,
        })
    }
    pub(crate) fn active(&self) -> bool {
        match fs::read_to_string(self.dev.join("power/runtime_status")) {
            Ok(state) => matches!(state.trim(), "active" | "unsupported"),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound && self.dev.exists(),
        }
    }
    pub(crate) fn nouveau(&self) -> bool {
        read(self.dev.join("uevent"))
            .lines()
            .any(|l| l == "DRIVER=nouveau")
            || fs::read_link(self.dev.join("driver")).is_ok_and(|d| d.ends_with("nouveau"))
    }
}

pub struct Sensors {
    pub(crate) gpu: Option<Gpu>,
    gpu_files: Option<Files>,
    gpu_retry: Option<(Instant, u32, u32)>,
    packages: Vec<Energy>,
    energy: Option<Energy>,
    clients: Option<intel::Clients>,
    extra: extra::Extra,
    last: Cpu,
    last_process: Option<u64>,
    last_own: Option<u64>,
    files: Files,
    pid: u32,
    round: u32,
}
impl Sensors {
    pub fn new(pid: u32, vendor: u32, device: u32) -> Self {
        Self::at(pid, vendor, device, Path::new("/sys"), Path::new("/proc"))
    }
    fn at(pid: u32, vendor: u32, device: u32, sys: &Path, proc: &Path) -> Self {
        let mut files = Files::default();
        files.cpu(sys);
        let mut sensors = Self {
            packages: power::packages(sys),
            gpu: None,
            gpu_files: None,
            gpu_retry: None,
            energy: None,
            clients: None,
            extra: extra::Extra::new(pid, sys, proc),
            last: ticks(),
            last_process: process_ticks(pid),
            last_own: process_ticks(std::process::id()),
            files,
            pid,
            round: 0,
        };
        sensors.find_gpu(Instant::now(), vendor, device);
        sensors.prepare_gpu();
        sensors
    }

    fn find_gpu(&mut self, now: Instant, vendor: u32, device: u32) {
        self.gpu_retry = None;
        match Gpu::find(&self.extra.sys, &self.extra.pid, vendor, device) {
            Ok(gpu) => {
                if matches!(vendor, 0x8086 | 0x1002 | 0x10de) {
                    self.clients = Some(intel::Clients::new(self.extra.pid.join("fdinfo"), &gpu));
                }
                self.gpu = Some(gpu);
            }
            Err(GpuError::Ambiguous) => {
                self.gpu_retry = Some((now + Duration::from_secs(3), vendor, device));
            }
            Err(GpuError::Missing) => {}
        }
    }

    fn prepare_gpu(&mut self) {
        if let Some(gpu) = self.gpu.as_ref().filter(|g| g.active()) {
            if self.gpu_files.is_none() {
                let mut files = Files::default();
                self.energy = files.gpu(gpu);
                self.gpu_files = Some(files);
            }
        } else {
            self.gpu_files = None;
            self.energy = None;
            if let Some(clients) = &mut self.clients {
                clients.reset();
            }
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
            self.files.batteries(&self.extra.sys)
        }
        self.round = self.round.wrapping_add(1);
        self.files.sample(&mut out);
        let now = Instant::now();
        if !out.contains_key("cpu.power_w") && !self.packages.is_empty() {
            if let Some(w) = self
                .packages
                .iter_mut()
                .map(|p| p.watts(now))
                .sum::<Option<f64>>()
            {
                out.insert("cpu.power_w".into(), json!(w));
            }
        }
        if let Some((_, vendor, device)) = self.gpu_retry.filter(|(at, _, _)| now >= *at) {
            self.find_gpu(now, vendor, device);
        }
        self.prepare_gpu();
        if let Some(files) = &self.gpu_files {
            let junction = files.sample(&mut out);
            if let Some(gpu) = self.gpu.as_ref().filter(|g| g.vendor == 0x1002) {
                extra::radeon(&gpu.dev, junction, &mut out);
            }
            if let Some(w) = self.energy.as_mut().and_then(|e| e.watts(now)) {
                out.entry("gpu.power_w").or_insert(json!(w));
            }
            if let Some(clients) = &mut self.clients {
                clients.sample(now, &mut out);
            }
        }
        self.extra.sample(now, &mut out);
        out
    }
}

//! Readings of the game itself, the network, the battery and the limits of a Radeon card.
use super::{json, paths, read, reading, Path, PathBuf, Values};
use std::{fs, io::Read, time::Instant};

/// Firmware of RDNA 3 reports the hot spot flag almost all the time.
const HOTSPOT: u64 = 1 << 36;

#[derive(Default)]
struct Rate(Option<(Instant, u64)>);
impl Rate {
    fn per_second(&mut self, now: Instant, value: u64) -> Option<f64> {
        let (then, prev) = self.0.replace((now, value))?;
        let seconds = now.duration_since(then).as_secs_f64();
        (seconds > 0.).then_some(value.checked_sub(prev)? as f64 / seconds)
    }
}

pub(super) struct Extra {
    pub(super) pid: PathBuf,
    pub(super) sys: PathBuf,
    net: PathBuf,
    links: Vec<String>,
    memory: Option<PathBuf>,
    rates: [Rate; 4],
    texts: Values,
    round: u32,
}

fn number(path: PathBuf) -> Option<f64> {
    read(path)
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|v| !matches!(v.unsigned_abs(), 65535 | 4294967295) && *v != -1)
        .map(|v| v as f64)
}

/// What holds the card back, from the table the kernel publishes for Radeon cards.
pub(super) fn limit(table: &[u8], junction: Option<(&Path, u64)>) -> Option<&'static str> {
    let at = match table.get(2..4)? {
        [1, 3] => 112,
        [2, 2..=4] => 120,
        _ => return None,
    };
    let flags = u64::from_le_bytes(table.get(at..at + 8)?.try_into().ok()?);
    if flags == u64::MAX {
        return None;
    }
    if flags == HOTSPOT {
        let (input, temperature) = junction?;
        let sensor = input.file_name()?.to_str()?.strip_suffix("_input")?;
        let crit = reading(
            &input.with_file_name(format!("{sensor}_crit")),
            "gpu.hotspot_c",
        )?;
        return Some(if temperature + 5000 >= crit {
            "Temperature"
        } else {
            "OK"
        });
    }
    let flags = flags & !HOTSPOT;
    Some(if flags >> 32 & 0xffff != 0 {
        "Temperature"
    } else if flags & 0xff != 0 {
        "Power"
    } else if flags >> 16 & 0xff != 0 {
        "Current"
    } else if flags >> 56 != 0 {
        "Other"
    } else {
        "OK"
    })
}

pub(super) fn radeon(dev: &Path, junction: Option<(&Path, u64)>, out: &mut Values) {
    if let Some(name) = fs::read(dev.join("gpu_metrics"))
        .ok()
        .and_then(|b| limit(&b, junction))
    {
        out.insert("gpu.limit".into(), json!(name));
    }
}

impl Extra {
    pub(super) fn new(pid: u32, sys: &Path, proc: &Path) -> Self {
        let memory = paths(sys.join("class/hwmon"))
            .find(|p| ["spd5118", "jc42"].contains(&read(p.join("name")).trim()));
        Self {
            pid: proc.join(pid.to_string()),
            sys: sys.into(),
            net: proc.join("net/dev"),
            links: vec![],
            memory: memory.map(|p| p.join("temp1_input")),
            rates: Default::default(),
            texts: Values::new(),
            round: 0,
        }
    }

    fn describe(&mut self) {
        // real cards only, a bridge or a VPN would count the same data twice
        self.links = paths(self.sys.join("class/net"))
            .filter(|p| p.join("device").exists())
            .filter_map(|p| Some(p.file_name()?.to_str()?.to_owned()))
            .collect();
        let mut head = [0; 5];
        let exe = fs::File::open(self.pid.join("exe"));
        if exe.is_ok_and(|mut f| f.read_exact(&mut head).is_ok()) && head.starts_with(b"\x7fELF") {
            let bits = if head[4] == 1 { "32-bit" } else { "64-bit" };
            self.texts.insert("arch".into(), json!(bits));
        }
        let maps = read(self.pid.join("maps"));
        let active: Vec<_> = [
            ("libgamemode", "GameMode"),
            ("libvkbasalt", "vkBasalt"),
            ("lsfg-vk", "Lossless Scaling"),
        ]
        .into_iter()
        .filter(|(file, _)| maps.contains(file))
        .map(|(_, name)| name)
        .collect();
        let active = if active.is_empty() {
            "–".into()
        } else {
            active.join(", ")
        };
        self.texts.insert("tools".into(), json!(active));
    }

    fn battery(&self, out: &mut Values) {
        let mut power = Some(0.);
        let mut energy = Some((0., 0.));
        let mut capacity = None;
        let mut count = 0;
        for supply in paths(self.sys.join("class/power_supply")) {
            if read(supply.join("type")).trim() != "Battery"
                || read(supply.join("scope")).trim() == "Device"
                || read(supply.join("present")).trim() == "0"
            {
                continue;
            }
            count += 1;
            let get = |name: &str| number(supply.join(name)).filter(|&v| v >= 0.);
            capacity = get("capacity").filter(|&v| v <= 100.);
            let volts = get("voltage_now").filter(|&v| v > 0.).map(|v| v / 1e6);
            let pair = |now: &str, full: &str| {
                let (now, full) = (get(now)?, get(full)?);
                (full > 0. && now <= full).then_some((now, full))
            };
            let stored = pair("energy_now", "energy_full").or_else(|| {
                let (now, full) = pair("charge_now", "charge_full")?;
                let v = get("voltage_min_design")
                    .filter(|&v| v > 0.)
                    .map(|v| v / 1e6)
                    .or(volts)?;
                Some((now * v, full * v))
            });
            energy = energy
                .zip(stored)
                .map(|((a, b), (now, full))| (a + now, b + full));
            let rate = |name: &str| number(supply.join(name)).map(f64::abs).filter(|&v| v > 0.);
            let draw = rate("power_now").or_else(|| Some(rate("current_now")? * volts?));
            let signed = match read(supply.join("status")).trim() {
                "Charging" => draw.map(|v| -v),
                "Discharging" => draw,
                "Full" | "Not charging" => Some(0.),
                _ => None,
            };
            power = power.zip(signed).map(|(sum, v)| sum + v);
        }
        if count == 0 {
            return;
        }
        if let Some(percent) = energy
            .map(|(now, full)| now / full * 100.)
            .or(capacity.filter(|_| count == 1))
        {
            out.insert("battery.percent".into(), json!(percent));
        }
        if let Some(net) = power.filter(|v| v.abs() > 0.) {
            out.insert("battery.power_w".into(), json!(net.abs() / 1e6));
            if let Some((now, full)) = energy {
                let left = if net < 0. { full - now } else { now };
                if left > 0. {
                    out.insert("battery.minutes".into(), json!(left / net.abs() * 60.));
                }
            }
        }
    }

    pub(super) fn sample(&mut self, now: Instant, out: &mut Values) {
        if self.round.is_multiple_of(20) {
            self.describe()
        }
        self.round = self.round.wrapping_add(1);
        out.extend(self.texts.clone());

        let busiest = out
            .iter()
            .filter(|(k, _)| k.starts_with("cpu.") && k.ends_with(".load"))
            .filter_map(|(k, v)| {
                k[4..]
                    .split('.')
                    .next()?
                    .parse::<u32>()
                    .ok()
                    .and(v.as_f64())
            })
            .reduce(f64::max);
        if let Some(load) = busiest {
            out.insert("cpu.busiest_core_load".into(), json!(load));
        }

        let io = read(self.pid.join("io"));
        let field = |key: &str| {
            let line = io.lines().find_map(|l| l.strip_prefix(key))?;
            line.trim().parse().ok()
        };
        let traffic = read(&self.net)
            .lines()
            .filter_map(|l| l.split_once(':'))
            .filter(|(name, _)| self.links.iter().any(|l| l == name.trim()))
            .filter_map(|(_, rest)| {
                let mut n = rest.split_whitespace().map(|v| v.parse::<u64>().ok());
                Some((n.next()??, n.nth(7)??))
            })
            .reduce(|a, b| (a.0 + b.0, a.1 + b.1));
        let values = [
            ("process.read_bytes_s", field("read_bytes:")),
            ("process.write_bytes_s", field("write_bytes:")),
            ("network.down_bytes_s", traffic.map(|t| t.0)),
            ("network.up_bytes_s", traffic.map(|t| t.1)),
        ];
        for (rate, (key, value)) in self.rates.iter_mut().zip(values) {
            if let Some(v) = value.and_then(|v| rate.per_second(now, v)) {
                out.insert(key.into(), json!(v));
            }
        }

        if let Some(t) = self
            .memory
            .as_ref()
            .and_then(|p| reading(p, "ram.temperature_c"))
        {
            out.insert("ram.temperature_c".into(), json!(t as f64 / 1e3));
        }
        self.battery(out);
    }
}

use super::{json, paths, read, BTreeMap, Gpu, PathBuf, Values};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Clients {
    fdinfo: PathBuf,
    pci: Option<String>,
    single: bool,
    vendor: u32,
    nodes: std::collections::BTreeSet<PathBuf>,
    last: BTreeMap<(u64, String), (u64, u64)>,
    time: Option<Instant>,
}

fn bytes(value: &str) -> Option<u64> {
    let mut fields = value.split_whitespace();
    let n: u64 = fields.next()?.parse().ok()?;
    n.checked_mul(match fields.next() {
        None | Some("B") => 1,
        Some("KiB") => 1024,
        Some("GiB") => 1 << 30,
        Some("MiB") => 1024 * 1024,
        _ => return None,
    })
}

impl Clients {
    pub(super) fn new(fdinfo: PathBuf, gpu: &Gpu) -> Self {
        Self {
            fdinfo,
            pci: gpu.pci.clone(),
            single: gpu.single,
            vendor: gpu.vendor,
            nodes: gpu.nodes.clone(),
            ..Self::default()
        }
    }

    pub(super) fn reset(&mut self) {
        self.last.clear();
        self.time = None;
    }

    // fdinfo measures only the game's clients, not the entire card.
    pub(super) fn sample(&mut self, now: Instant, out: &mut Values) {
        let elapsed = self
            .time
            .replace(now)
            .map_or(0, |t| now.duration_since(t).as_nanos() as u64);
        let mut clients = std::collections::BTreeSet::new();
        let mut loads = BTreeMap::new();
        let mut current = BTreeMap::new();
        let mut used = None;
        let fd = self.fdinfo.with_file_name("fd");
        for path in paths(&self.fdinfo) {
            let node = std::fs::read_link(fd.join(path.file_name().unwrap_or_default())).ok();
            if node.as_ref().is_some_and(|n| !self.nodes.contains(n)) {
                continue;
            }
            let data = read(path);
            let fields: BTreeMap<_, _> = data
                .lines()
                .filter_map(|s| s.split_once(':'))
                .map(|(k, v)| (k, v.trim()))
                .collect();
            let xe = match (self.vendor, fields.get("drm-driver")) {
                (0x8086, Some(&"xe")) => true,
                (0x8086, Some(&"i915"))
                | (0x1002, Some(&"amdgpu"))
                | (0x10de, Some(&"nouveau")) => false,
                _ => continue,
            };
            match fields.get("drm-pdev") {
                Some(dev) if self.pci.as_deref() != Some(*dev) => continue,
                None if !self.single && node.is_none() => continue,
                _ => {}
            }
            let number = |name: &str| {
                fields
                    .get(name)?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            };
            let Some(id) = number("drm-client-id") else {
                continue;
            };
            if !clients.insert(id) {
                continue;
            }
            let mut regions = BTreeMap::new();
            for (&key, &value) in &fields {
                if let Some(region) = key
                    .strip_prefix("drm-resident-")
                    .or_else(|| key.strip_prefix("drm-total-"))
                    .or_else(|| key.strip_prefix("drm-memory-"))
                {
                    if region.starts_with("local") || region.starts_with("vram") {
                        if let Some(n) = bytes(value) {
                            if key.starts_with("drm-resident-") {
                                regions.insert(region, n);
                            } else {
                                regions.entry(region).or_insert(n);
                            }
                        }
                    }
                    continue;
                }
                if self.vendor == 0x1002 {
                    continue;
                }
                let prefix = if xe { "drm-cycles-" } else { "drm-engine-" };
                let Some(class) = key.strip_prefix(prefix) else {
                    continue;
                };
                if class.starts_with("capacity-") {
                    continue;
                }
                let Some(mut busy) = number(key) else {
                    continue;
                };
                let cap = number(&format!("drm-engine-capacity-{class}")).unwrap_or(1);
                let mut total = 0;
                if xe {
                    let Some(cycles) = number(&format!("drm-total-cycles-{class}")) else {
                        continue;
                    };
                    total = cycles;
                }
                let key = (id, class.to_owned());
                if let Some(&(prev, base)) = self.last.get(&key) {
                    busy = busy.max(prev);
                    total = total.max(base);
                    let span = if xe { total - base } else { elapsed };
                    if span > 0 && cap > 0 {
                        *loads.entry(class.to_owned()).or_insert(0.) +=
                            (busy - prev) as f64 * 100. / span as f64 / cap as f64;
                    }
                }
                current.insert(key, (busy, total));
            }
            for n in regions.into_values() {
                let Some(sum) = used.unwrap_or(0u64).checked_add(n) else {
                    self.last.clear();
                    return;
                };
                used = Some(sum);
            }
        }
        self.last = current;
        if let Some(load) = loads.into_values().reduce(f64::max) {
            out.entry("gpu.load").or_insert(json!(load.min(100.)));
        }
        if let Some(n) = used {
            if self.vendor == 0x8086 {
                out.entry("gpu.vram_used_bytes").or_insert(json!(n));
            }
            out.insert("process.vram_bytes".into(), json!(n));
        }
    }
}

use super::{paths, read, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const STALE: Duration = Duration::from_secs(3);

pub(super) struct Energy {
    path: PathBuf,
    range: Option<u64>,
    last: Option<(Instant, SystemTime, u64)>,
    watts: Option<f64>,
}

impl Energy {
    pub(super) fn new(path: PathBuf, range: Option<u64>) -> Self {
        Self {
            path,
            range,
            last: None,
            watts: None,
        }
    }

    pub(super) fn watts(&mut self, now: Instant) -> Option<f64> {
        let value = read(&self.path)
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|&n| !matches!(n, 65535 | 4294967295 | u64::MAX))?;
        let sample = (now, SystemTime::now(), value);
        let (then, wall, prev) = *self.last.get_or_insert(sample);
        let elapsed = now.duration_since(then);
        // linux monotonic time stops during suspend
        let stale = elapsed >= STALE || sample.1.duration_since(wall).is_ok_and(|d| d >= STALE);
        if value == prev {
            return self.watts.filter(|_| !stale);
        }
        self.last = Some(sample);
        self.watts = None;
        if elapsed.is_zero() || stale {
            return None;
        }
        let delta = value.checked_sub(prev).or_else(|| {
            let range = self.range?;
            let wrapped = range.checked_sub(prev)?.checked_add(value)?;
            // treat a wrap exceeding half the counter range as a reset
            (wrapped <= range / 2).then_some(wrapped)
        })?;
        self.watts = (delta > 0).then(|| delta as f64 / 1e6 / elapsed.as_secs_f64());
        self.watts
    }
}

pub(super) fn packages(sys: &Path) -> Vec<Energy> {
    paths(sys.join("class/powercap"))
        .filter(|p| read(p.join("name")).trim().starts_with("package-"))
        .map(|p| {
            Energy::new(
                p.join("energy_uj"),
                read(p.join("max_energy_range_uj")).trim().parse().ok(),
            )
        })
        .collect()
}

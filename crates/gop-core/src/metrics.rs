use crate::Session;
use serde_json::{json, Value};

#[derive(Clone, Copy)]
pub struct Thresholds {
    pub factor: f64,
    pub excess_ms: f64,
}
impl Default for Thresholds {
    fn default() -> Self {
        Self {
            factor: 2.5,
            excess_ms: 4.,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Interval {
    pub frame: usize,
    pub time_ns: u64,
    pub ns: u64,
}
pub fn duration_ns(ms: f64) -> Option<u64> {
    let ns = (ms * 1e6).round();
    (1.0..u64::MAX as f64).contains(&ns).then_some(ns as u64)
}

pub type Range = std::ops::RangeInclusive<u64>;
impl Session {
    pub fn intervals(&self, range: Range) -> impl Iterator<Item = Interval> + '_ {
        self.frames
            .iter()
            .enumerate()
            .filter_map(move |(frame, f)| {
                // bit 0: records are missing before the frame, bit 1: the present failed
                if !range.contains(&f.present_ns) || f.flags & 3 != 0 {
                    return None;
                }
                let ns = if let Some(&logged) = self.logged_ns.get(frame) {
                    logged
                } else {
                    let last = self.frames.get(frame.checked_sub(1)?)?;
                    let previous = last.present_ns;
                    if !range.contains(&previous) || last.flags & 2 != 0 {
                        return None;
                    }
                    f.present_ns.checked_sub(previous)?
                };
                (ns > 0).then_some(Interval {
                    frame,
                    time_ns: f.present_ns,
                    ns,
                })
            })
    }
    pub fn stats(&self, range: Range, thresholds: Thresholds) -> Value {
        let intervals: Vec<_> = self.intervals(range.clone()).collect();
        let mut stats = calculate(&intervals, self.meta["frame_kind"] == "sampled", thresholds);
        stats["schema"] = json!(1);
        stats["meta"] = self.meta.clone();
        stats["truncated"] = json!(self.truncated);
        stats["frame_count"] = json!(self.frames.iter().filter(|f| f.flags & 2 == 0).count());
        stats["span_ms"] = json!(self.frames.last().map_or(0., |f| f
            .present_ns
            .saturating_sub(self.start_ns)
            as f64
            / 1e6));
        stats["range_ns"] = json!([range.start(), range.end()]);
        stats
    }
}

fn quantile(sorted: &[u64], p: f64) -> f64 {
    let pos = p * (sorted.len() - 1) as f64;
    let a = sorted[pos as usize] as f64;
    a + (sorted[pos.ceil() as usize] as f64 - a) * pos.fract()
}

fn detect(run: &[Interval], thresholds: Thresholds, spikes: &mut Vec<Value>) -> u128 {
    let mut window = [0u64; 31];
    let mut len = run.len().min(15);
    for (slot, d) in window.iter_mut().zip(run).take(len) {
        *slot = d.ns;
    }
    window[..len].sort_unstable();
    let mut total = 0;
    for (i, d) in run.iter().enumerate() {
        if i >= 16 {
            let at = window[..len].binary_search(&run[i - 16].ns).unwrap();
            window.copy_within(at + 1..len, at);
            len -= 1;
        }
        if let Some(next) = run.get(i + 15) {
            let at = window[..len].partition_point(|&x| x < next.ns);
            window.copy_within(at..len, at + 1);
            window[at] = next.ns;
            len += 1;
        }
        let ns = d.ns as f64;
        if ns <= thresholds.excess_ms * 1e6 {
            continue;
        }
        let neighbor = |rank: usize| window[rank + usize::from(window[rank] >= d.ns)] as f64;
        let median = (neighbor((len - 2) / 2) + neighbor((len - 1) / 2)) / 2.;
        if ns >= thresholds.factor * median && ns - median >= thresholds.excess_ms * 1e6 {
            total += d.ns as u128;
            spikes.push(json!({"frame":d.frame,"time_ns":d.time_ns,"frametime_ms":ns/1e6}));
        }
    }
    total
}

pub fn calculate(intervals: &[Interval], sampled: bool, thresholds: Thresholds) -> Value {
    let mut sorted: Vec<_> = intervals.iter().map(|d| d.ns).filter(|&x| x > 0).collect();
    sorted.sort_unstable();
    let n = sorted.len();
    let sum = sorted.iter().map(|&v| v as u128).sum::<u128>();
    let mean = sum as f64 / n.max(1) as f64;
    let mut diff = 0u128;
    let mut pairs = 0;
    let mut spikes = vec![];
    let mut spike_ns = 0;
    if !sampled {
        for run in intervals
            .chunk_by(|a, b| a.ns > 0 && b.ns > 0 && a.frame.checked_add(1) == Some(b.frame))
        {
            if run.len() < 2 {
                continue;
            }
            pairs += run.len() - 1;
            diff += run
                .windows(2)
                .map(|p| p[1].ns.abs_diff(p[0].ns) as u128)
                .sum::<u128>();
            if n >= 31 {
                spike_ns += detect(run, thresholds, &mut spikes);
            }
        }
    }
    let mut metrics = json!({});
    let mut reasons = json!({});
    let mut field = |key: &str, min: usize, complete: bool, value: &dyn Fn() -> f64| {
        let reason = if complete && sampled {
            Some("sampled".to_string())
        } else if n < min {
            Some(format!("need {min} intervals"))
        } else if complete
            && matches!(key, "pacing_ms" | "stutter_count" | "stutter_time_pct")
            && pairs == 0
        {
            Some("no adjacent intervals".into())
        } else {
            None
        };
        metrics[key] = if let Some(reason) = reason {
            reasons[key] = json!(reason);
            Value::Null
        } else if key == "stutter_count" {
            json!(spikes.len())
        } else {
            json!(value())
        };
    };
    field("avg_fps", 1, false, &|| 1e9 / mean);
    field("min_fps", 1, false, &|| 1e9 / sorted[n - 1] as f64);
    field("max_fps", 1, false, &|| 1e9 / sorted[0] as f64);
    for (name, p, min) in [
        ("median_fps", 0.5, 1),
        ("p5_fps", 0.95, 20),
        ("p1_fps", 0.99, 100),
        ("p01_fps", 0.999, 1000),
        ("p95_fps", 0.05, 20),
        ("p99_fps", 0.01, 100),
    ] {
        field(name, min, false, &|| 1e9 / quantile(&sorted, p));
    }
    for (name, p, min) in [
        ("frametime_p50_ms", 0.5, 1),
        ("frametime_p95_ms", 0.95, 20),
        ("frametime_p99_ms", 0.99, 100),
        ("frametime_p999_ms", 0.999, 1000),
    ] {
        field(name, min, false, &|| quantile(&sorted, p) / 1e6);
    }
    for (label, divisor) in [("low1", 100), ("low01", 1000)] {
        field(&format!("{label}_avg_fps"), divisor, true, &|| {
            let k = n.div_ceil(divisor);
            1e9 * k as f64 / sorted[n - k..].iter().map(|&v| v as f64).sum::<f64>()
        });
        field(&format!("{label}_time_fps"), divisor, true, &|| {
            let mut time = 0u128;
            let target = sum.div_ceil(divisor as u128);
            let d = sorted
                .iter()
                .rev()
                .find(|&&x| {
                    time += x as u128;
                    time >= target
                })
                .unwrap();
            1e9 / *d as f64
        });
    }
    field("frametime_stddev_ms", 2, false, &|| {
        (sorted
            .iter()
            .map(|&x| (x as f64 - mean).powi(2))
            .sum::<f64>()
            / (n - 1) as f64)
            .sqrt()
            / 1e6
    });
    field("pacing_ms", 2, true, &|| diff as f64 / pairs as f64 / 1e6);
    field("stutter_count", 31, true, &|| spikes.len() as f64);
    field("stutter_time_pct", 31, true, &|| {
        100. * spike_ns as f64 / sum as f64
    });
    let mut result = json!({
        "intervals": n, "duration_ms": sum as f64/1e6,
        "metrics": metrics, "reasons": reasons,
        "thresholds": {"factor": thresholds.factor, "excess_ms": thresholds.excess_ms, "window": 31}
    });
    result["stutters"] = Value::Array(spikes);
    result
}

impl Session {
    pub fn chart(&self, range: Range, columns: usize) -> std::io::Result<Value> {
        if !(1..=65536).contains(&columns) || range.is_empty() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let start = *range.start();
        let end = if *range.end() == u64::MAX {
            self.frames
                .last()
                .map_or(start, |f| f.present_ns.max(start))
        } else {
            *range.end()
        };
        let width = (end - start) as u128 + 1;
        let mut bins: Vec<Option<(Interval, Interval)>> = vec![None; columns];
        for d in self.intervals(start..=end) {
            let bucket = ((d.time_ns - start) as u128 * columns as u128 / width) as usize;
            let (low, high) = bins[bucket].get_or_insert((d, d));
            if d.ns < low.ns {
                *low = d
            }
            if d.ns > high.ns {
                *high = d
            }
        }
        let point = |d: Interval| json!({"frame":d.frame,"time_ns":d.time_ns,"frametime_ms":d.ns as f64/1e6});
        let points: Vec<_> = bins
            .into_iter()
            .enumerate()
            .filter_map(|(column, pair)| {
                let (low, high) = pair?;
                Some(json!({"column":column,"min":point(low),"max":point(high)}))
            })
            .collect();
        Ok(
            json!({"range_ns":[start,end],"columns":columns,"bins":points,"software_rendering":self.meta["system"]["software_rendering"]}),
        )
    }
}

use std::collections::{BTreeMap, VecDeque};

const STEP: f64 = 0.005;
const BASE_NS: f64 = 1e5;
const BINS: usize = 2304;

fn bin(ns: u64) -> usize {
    (((ns as f64 / BASE_NS).max(1.).ln() / STEP) as usize).min(BINS - 1)
}

/// Rolling frame statistics. Low averages come from a histogram and stay within 0.5%.
pub struct Live {
    frames: VecDeque<(u64, u64)>,
    counts: Vec<u32>,
    sums: Vec<u64>,
    total: u64,
    window_ns: u64,
}
impl Live {
    pub fn new(window_s: f64) -> Self {
        Self {
            frames: VecDeque::new(),
            counts: vec![0; BINS],
            sums: vec![0; BINS],
            total: 0,
            window_ns: (window_s.clamp(1., 3600.) * 1e9) as u64,
        }
    }
    pub fn clear(&mut self) {
        *self = Self::new(self.window_ns as f64 / 1e9)
    }
    pub fn push(&mut self, time: u64, ns: u64) {
        if ns == 0 {
            return;
        }
        let b = bin(ns);
        self.frames.push_back((time, ns));
        self.counts[b] += 1;
        self.sums[b] += ns;
        self.total += ns;
        self.expire(time)
    }
    pub fn expire(&mut self, now: u64) {
        while let Some(&(t, ns)) = self.frames.front() {
            if now.saturating_sub(t) <= self.window_ns {
                break;
            }
            let b = bin(ns);
            self.counts[b] -= 1;
            self.sums[b] -= ns;
            self.total -= ns;
            self.frames.pop_front();
        }
    }
    pub fn history(&self) -> &VecDeque<(u64, u64)> {
        &self.frames
    }
    pub fn frames(&self) -> impl DoubleEndedIterator<Item = (u64, u64)> + '_ {
        self.frames.iter().copied()
    }
    /// Mean over the frames presented during the last span_ns.
    pub fn recent_ms(&self, now: u64, span_ns: u64) -> Option<f64> {
        let (mut n, mut sum) = (0u64, 0u64);
        for (_, ns) in self
            .frames()
            .rev()
            .take_while(|(t, _)| now.saturating_sub(*t) <= span_ns)
        {
            n += 1;
            sum += ns;
        }
        (n > 0).then(|| sum as f64 / n as f64 / 1e6)
    }
    /// Frames that took over two and a half times the average of the span.
    pub fn spikes(&self, now: u64, span_ns: u64) -> Option<f64> {
        let limit = self.recent_ms(now, span_ns)? * 2.5e6;
        let recent = self.frames().rev();
        let recent = recent.take_while(|(t, _)| now.saturating_sub(*t) <= span_ns);
        Some(recent.filter(|(_, ns)| *ns as f64 > limit).count() as f64)
    }
    /// Readings of a played recording. Frames sampled at intervals say nothing about the slowest ones.
    pub fn fill(&self, now: u64, sampled: bool, out: &mut BTreeMap<String, f64>) {
        let second = self.recent_ms(now, 1_000_000_000);
        let whole = |v: Option<f64>| v.filter(|_| !sampled);
        for (key, v) in [
            ("frametime_ms", second),
            ("fps", second.map(|v| 1000. / v)),
            ("avg_fps", self.average_fps()),
            ("low1_avg_fps", whole(self.low_average_fps(100))),
            ("low01_avg_fps", whole(self.low_average_fps(1000))),
            ("spikes_10s", whole(self.spikes(now, 10_000_000_000))),
        ] {
            match v {
                Some(v) => out.insert(key.into(), v),
                None => out.remove(key),
            };
        }
    }
    pub fn average_fps(&self) -> Option<f64> {
        (self.total > 0).then(|| self.frames.len() as f64 * 1e9 / self.total as f64)
    }
    pub fn low_average_fps(&self, divisor: usize) -> Option<f64> {
        let n = self.frames.len();
        if n < divisor {
            return None;
        }
        let k = n.div_ceil(divisor) as f64;
        let (mut left, mut sum) = (k, 0.);
        for (&count, &ns) in self.counts.iter().zip(&self.sums).rev() {
            if count == 0 {
                continue;
            }
            let take = left.min(count as f64);
            sum += ns as f64 * take / count as f64;
            left -= take;
            if left <= 0. {
                break;
            }
        }
        Some(k * 1e9 / sum)
    }
}

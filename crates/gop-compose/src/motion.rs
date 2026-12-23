use crate::{draw::Paint, node::Easing};

pub trait Blend: Clone + PartialEq {
    fn blend(&self, to: &Self, k: f32) -> Self;
}
impl Blend for f32 {
    fn blend(&self, to: &Self, k: f32) -> Self {
        self + (to - self) * k
    }
}
impl Blend for Paint {
    fn blend(&self, to: &Self, k: f32) -> Self {
        let mix = |a: &[f32; 4], b: &[f32; 4]| std::array::from_fn(|i| a[i].blend(&b[i], k));
        match (self, to) {
            _ if k >= 1. => to.clone(),
            (Self::Solid(a), Self::Solid(b)) => Self::Solid(mix(a, b)),
            (
                Self::Gradient { kind, angle, stops },
                Self::Gradient {
                    kind: k2,
                    angle: a2,
                    stops: s2,
                },
            ) if kind == k2 && stops.len() == s2.len() => Self::Gradient {
                kind: *kind,
                angle: angle.blend(a2, k),
                stops: stops
                    .iter()
                    .zip(s2)
                    .map(|(a, b)| (a.0.blend(&b.0, k), mix(&a.1, &b.1)))
                    .collect(),
            },
            _ => to.clone(),
        }
    }
}

/// A value on its way from one state to the next. Depends on time only, not on how often it is read.
#[derive(Clone, Debug)]
pub struct Track<T> {
    from: T,
    to: T,
    start: u64,
    ns: u64,
    easing: Easing,
}
impl<T: Blend> Track<T> {
    pub fn still(v: T) -> Self {
        Self {
            from: v.clone(),
            to: v,
            start: 0,
            ns: 0,
            easing: Easing::Linear,
        }
    }
    pub fn target(&self) -> &T {
        &self.to
    }
    pub fn moving(&self, t: u64) -> bool {
        self.from != self.to && t < self.start + self.ns
    }
    pub fn at(&self, t: u64) -> T {
        if !self.moving(t) {
            return self.to.clone();
        }
        let k = t.saturating_sub(self.start) as f64 / self.ns as f64;
        self.from.blend(&self.to, self.easing.at(k as f32))
    }
    pub fn aim(&mut self, to: T, t: u64, ms: u32, easing: Easing) {
        if to != self.to {
            *self = Self {
                from: self.at(t),
                to,
                start: t,
                ns: u64::from(ms) * 1_000_000,
                easing,
            };
        }
    }
}

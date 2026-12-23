use crate::{
    data::{Data, Sample, Values},
    document::{Document, Scaling, Tables},
    draw::Paint,
    expand::{self, Raw},
    motion::{Blend, Track},
    node::*,
    rules::{Latch, Tree},
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, VecDeque};

pub struct Item {
    pub id: String,
    pub(crate) common: Common,
    pub(crate) kind: Kind,
    pub(crate) children: Vec<usize>,
    pub(crate) rules: Vec<(Tree, Rule)>,
}

/// Flat, typed form of a composition, ready to be evaluated.
pub struct Scene {
    pub(crate) size: [f64; 2],
    pub(crate) scaling: Scaling,
    pub(crate) items: Vec<Item>,
    pub(crate) roots: Vec<usize>,
    pub(crate) tests: Vec<Test>,
    series: BTreeMap<String, u64>,
    pub warnings: Vec<String>,
}

#[derive(Default)]
struct Builder {
    items: Vec<Item>,
    tests: Vec<Test>,
}

pub fn typed(raw: Raw) -> Result<(), String> {
    Builder::default().add(raw).map(|_| ())
}

fn read<T: DeserializeOwned>(id: &str, props: &Map<String, Value>) -> Result<T, String> {
    serde_json::from_value(Value::Object(props.clone())).map_err(|e| {
        // name the property at fault, untagged enums do not
        let culprit = props.keys().filter(|k| *k != "type").find(|k| {
            let mut rest = props.clone();
            rest.remove(*k);
            serde_json::from_value::<T>(Value::Object(rest))
                .err()
                .is_none_or(|other| other.to_string() != e.to_string())
        });
        match culprit {
            Some(k) => format!("node {id}: {k} = {}: {e}", props[k]),
            None => format!("node {id}: {e}"),
        }
    })
}

impl Builder {
    fn add(&mut self, raw: Raw) -> Result<usize, String> {
        let id = raw.id;
        let (common, own): (Map<_, _>, Map<_, _>) = raw
            .props
            .into_iter()
            .partition(|(k, _)| COMMON.contains(&k.as_str()));
        let common: Common = read(&id, &common)?;
        let kind: Kind = read(&id, &own)?;
        check(&common, &kind).map_err(|why| format!("node {id}: {why}"))?;
        let mut rules: Vec<_> = common
            .rules
            .iter()
            .map(|r| Ok((Tree::build(&r.when, &mut self.tests, 0)?, r.clone())))
            .collect::<Result<_, String>>()
            .map_err(|why| format!("node {id}: {why}"))?;
        rules.sort_by_key(|(_, r)| r.priority);
        if self.tests.len() > 256 {
            return Err(format!("node {id}: more than 256 conditions"));
        }
        let index = self.items.len();
        self.items.push(Item {
            id,
            common,
            kind,
            children: vec![],
            rules,
        });
        for child in raw.children {
            let child = self.add(child)?;
            self.items[index].children.push(child);
        }
        Ok(index)
    }
}

pub(crate) fn paint(fill: &Fill) -> Paint {
    match fill {
        Fill::Solid(c) => Paint::Solid(c.0),
        Fill::Gradient(g) => Paint::Gradient {
            kind: g.gradient,
            angle: g.angle,
            stops: g.stops.iter().map(|(at, c)| (*at, c.0)).collect(),
        },
    }
}

fn check(c: &Common, kind: &Kind) -> Result<(), String> {
    let finite = |v: f64, max: f64| v.abs() <= max;
    let positive = |v: f32, max: f32| (0.0..=max).contains(&v);
    let fill = |f: &Option<Fill>| match f {
        Some(Fill::Gradient(g)) => {
            (2..=8).contains(&g.stops.len())
                && g.stops.iter().all(|s| (0.0..=1.).contains(&s.0))
                && g.stops.windows(2).all(|w| w[0].0 <= w[1].0)
                && finite(g.angle.into(), 360.)
        }
        _ => true,
    };
    let edge = |s: &Option<Stroke>| s.as_ref().is_none_or(|s| positive(s.width, 512.));
    let shade = |s: &Option<Shadow>| {
        s.as_ref().is_none_or(|s| {
            positive(s.blur, 64.) && s.offset.iter().all(|v| finite((*v).into(), 512.))
        })
    };
    let pivot = c.pivot.unwrap_or(c.anchor).xy();
    if !c
        .anchor
        .xy()
        .iter()
        .chain(&pivot)
        .all(|v| (0.0..=1.).contains(v))
        || !c.offset.iter().all(|v| finite(*v, 32768.))
        || !positive(c.opacity, 1.)
        || !positive(c.scale, 16.)
        || !(0.0..=1e4).contains(&c.grow)
        || c.aspect.is_some_and(|a| !(1e-3..=1e3).contains(&a))
    {
        return Err("position, opacity, scale or aspect out of range".into());
    }
    let sized = matches!(
        kind,
        Kind::Container { .. } | Kind::Repeat { .. } | Kind::Text { .. }
    );
    for i in 0..2 {
        match (c.size[i], c.stretch[i]) {
            (Length::Fixed(v), None) if (0.01..=32768.).contains(&v) => {}
            (Length::Unset, Some(pair)) if pair.iter().all(|v| finite(*v, 32768.)) => {}
            (Length::Unset, None)
                if c.aspect.is_some()
                    && (c.size[1 - i] != Length::Unset || c.stretch[1 - i].is_some()) => {}
            (Length::Unset | Length::Auto(_), None) if sized => {
                if i == 1 && matches!(kind, Kind::Text { .. }) {
                    return Err("text needs a height".into());
                }
            }
            (_, Some(_)) => return Err("give either size or stretch per axis".into()),
            _ => return Err("missing or invalid size".into()),
        }
    }
    let presence = |p: &Option<Presence>| {
        p.as_ref().is_none_or(|p| {
            p.ms <= 10_000
                && positive(p.scale, 4.)
                && p.effect.len() <= 3
                && p.offset.iter().all(|v| finite((*v).into(), 4096.))
        })
    };
    let pulse = |p: &Option<Pulse>| {
        p.is_none_or(|p| {
            (200..=60_000).contains(&p.period_ms)
                && positive(p.opacity, 1.)
                && positive(p.scale, 4.)
        })
    };
    if !presence(&c.motion.appear)
        || !presence(&c.motion.disappear)
        || !pulse(&c.motion.pulse)
        || c.motion.smooth_ms > 10_000
    {
        return Err("motion out of range, pulse needs a period of at least 200 ms".into());
    }
    if c.rules.len() > 64 {
        return Err("more than 64 rules".into());
    }
    let colored = !matches!(
        kind,
        Kind::Group {} | Kind::Instance { .. } | Kind::Image { .. } | Kind::Repeat { .. }
    );
    let tracked = matches!(kind, Kind::Bar { .. } | Kind::Gauge { .. });
    let textual = matches!(kind, Kind::Text { .. });
    let solid = matches!(
        kind,
        Kind::Text { .. }
            | Kind::Icon { .. }
            | Kind::Line { .. }
            | Kind::Gauge { .. }
            | Kind::Graph { .. }
    );
    for r in &c.rules {
        let s = &r.set;
        let moves = [s.x, s.y]
            .iter()
            .flatten()
            .all(|v| finite((*v).into(), 32768.));
        if !moves
            || s.opacity.is_some_and(|v| !positive(v, 1.))
            || s.scale.is_some_and(|v| !positive(v, 16.))
            || r.transition_ms > 10_000
            || !pulse(&s.pulse)
            || !fill(&s.color)
            || !fill(&s.track)
            || s.text.as_ref().is_some_and(|t| t.len() > 512)
        {
            return Err("rule sets a value out of range, a pulse needs at least 200 ms".into());
        }
        if (s.color.is_some() && !colored)
            || (s.track.is_some() && !tracked)
            || (s.text.is_some() && !textual)
        {
            return Err("rule sets a property this object does not have".into());
        }
        let gradient = |f: &Option<Fill>| matches!(f, Some(Fill::Gradient(_)));
        if (solid && gradient(&s.color))
            || (matches!(kind, Kind::Gauge { .. }) && gradient(&s.track))
        {
            return Err("this object takes a plain color, not a gradient".into());
        }
    }
    fn curve<T>(c: &Option<Curve<T>>, valid: impl Fn(&T) -> bool) -> bool {
        c.as_ref().is_none_or(|c| {
            expand::key(&c.key)
                && (1..=16).contains(&c.map.len())
                && c.map.iter().all(|(at, v)| at.is_finite() && valid(v))
                && c.map.windows(2).all(|w| w[0].0 < w[1].0)
        })
    }
    let shift = |v: &f32| finite((*v).into(), 32768.);
    let b = &c.bind;
    if !curve(&b.opacity, |v| positive(*v, 1.))
        || !curve(&b.scale, |v| positive(*v, 16.))
        || !curve(&b.x, shift)
        || !curve(&b.y, shift)
        || !curve(&b.color, |_| true)
        || !curve(&b.track, |_| true)
    {
        return Err("binding needs 1 to 16 rising points in range".into());
    }
    if (b.color.is_some() && !colored)
        || (b.track.is_some() && !tracked)
        || (b.text.is_some() && !textual)
    {
        return Err("binding for a property this object does not have".into());
    }
    if let Some(f) = &b.text {
        if !expand::key(&f.key)
            || f.decimals > 6
            || !(1e-15..=1e15).contains(&f.scale.abs())
            || !f.add.is_finite()
            || f.prefix.len() + f.suffix.len() + f.missing.len() > 256
        {
            return Err("invalid text binding".into());
        }
    }
    let source = |s: &Source| match s {
        Source::Number(v) => v.is_finite(),
        Source::Key(k) => expand::key(k),
        Source::Scaled(s) => expand::key(&s.key) && s.scale.is_finite() && s.add.is_finite(),
    };
    let valid = match kind {
        Kind::Text {
            text, weight, font, ..
        } => {
            (text.is_some() != b.text.is_some())
                && text.as_ref().is_none_or(|t| t.len() <= 512)
                && (1..=1000).contains(weight)
                && font.as_ref().is_none_or(|f| expand::key(f))
        }
        Kind::Icon {
            icon, path, view, ..
        } => match (icon, path, view) {
            (Some(name), None, None) => {
                if crate::icons::path(name).is_none() {
                    return Err(format!("unknown icon {name}"));
                }
                true
            }
            (None, Some(p), Some(v)) => {
                p.len() <= 8192 && v.iter().all(|v| (1.0..=4096.).contains(v))
            }
            _ => false,
        },
        Kind::Image { asset, .. } => expand::key(asset),
        Kind::Rect {
            color,
            stroke,
            radius,
            shadow,
        } => fill(color) && edge(stroke) && positive(*radius, 32768.) && shade(shadow),
        Kind::Ellipse {
            color,
            stroke,
            shadow,
        } => fill(color) && edge(stroke) && shade(shadow),
        Kind::Line { width, .. } => positive(*width, 512.),
        Kind::Bar {
            value,
            min,
            max,
            color,
            track,
            radius,
            segments,
            gap,
            ..
        } => {
            [value, min, max].into_iter().all(source)
                && fill(&Some(color.clone()))
                && fill(track)
                && positive(*radius, 32768.)
                && *segments <= 100
                && positive(*gap, 4096.)
        }
        Kind::Gauge {
            value,
            min,
            max,
            thickness,
            start,
            sweep,
            segments,
            gap,
            ..
        } => {
            [value, min, max].into_iter().all(source)
                && positive(*thickness, 4096.)
                && finite((*start).into(), 720.)
                && (1.0..=360.).contains(sweep)
                && *segments <= 100
                && positive(*gap, 90.)
        }
        Kind::Graph {
            source,
            seconds,
            min,
            max,
            target,
            fill: under,
            stroke,
            ..
        } => {
            expand::key(source)
                && (0.5..=60.).contains(seconds)
                && min.is_finite()
                && max.is_none_or(|m| m.is_finite() && m > *min)
                && target.is_none_or(f32::is_finite)
                && fill(under)
                && positive(*stroke, 32.)
        }
        Kind::Group {} => true,
        Kind::Instance { .. } => true,
        Kind::Container {
            gap,
            padding,
            color,
            stroke,
            radius,
            shadow,
            ..
        } => {
            (0.0..=32768.).contains(gap)
                && padding.sides().iter().all(|v| (0.0..=32768.).contains(v))
                && fill(color)
                && edge(stroke)
                && positive(*radius, 32768.)
                && shade(shadow)
        }
        Kind::Repeat { gap, .. } => (0.0..=32768.).contains(gap),
    };
    if valid {
        Ok(())
    } else {
        Err("invalid content or value out of range".into())
    }
}

impl Scene {
    pub(crate) fn build(doc: &Document, tables: &Tables) -> Result<Self, String> {
        let (raw, warnings) = expand::expand(&doc.raw, tables)?;
        let mut b = Builder::default();
        let roots = raw
            .into_iter()
            .map(|r| b.add(r))
            .collect::<Result<Vec<_>, _>>()?;
        let mut ids: Vec<_> = b.items.iter().map(|i| &i.id).collect();
        ids.sort();
        if let Some(pair) = ids.windows(2).find(|w| w[0] == w[1]) {
            return Err(format!("node {}: duplicate id", pair[0]));
        }
        let mut series = BTreeMap::new();
        for item in &b.items {
            if let Kind::Graph {
                source, seconds, ..
            } = &item.kind
            {
                let span = (*seconds as f64 * 1e9) as u64;
                let longest = series.entry(source.clone()).or_insert(0);
                *longest = span.max(*longest);
            }
        }
        series.remove("frames");
        Ok(Self {
            size: doc.size,
            scaling: doc.scaling,
            items: b.items,
            roots,
            tests: b.tests,
            series,
            warnings,
        })
    }

    pub fn fonts(&self) -> impl Iterator<Item = &str> {
        self.items.iter().filter_map(|i| match &i.kind {
            Kind::Text { font, .. } => font.as_deref(),
            _ => None,
        })
    }
    pub fn images(&self) -> impl Iterator<Item = &str> {
        self.items.iter().filter_map(|i| match &i.kind {
            Kind::Image { asset, .. } => Some(asset.as_str()),
            _ => None,
        })
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Pace(u32, Easing);

pub(crate) struct Live {
    pub visible: bool,
    pub presence: Track<f32>,
    pub opacity: Track<f32>,
    pub scale: Track<f32>,
    pub x: Track<f32>,
    pub y: Track<f32>,
    pub color: Option<Track<Paint>>,
    pub track: Option<Track<Paint>>,
    pub text: Option<String>,
    pub pulse: Option<(Pulse, u64)>,
    pub fraction: Option<Track<f32>>,
    ruled: [Option<Pace>; 6],
}

/// Everything that depends on the past: rule memory, transitions and short histories.
pub struct State {
    now: u64,
    started: bool,
    animate: bool,
    pub(crate) values: Values,
    latches: Vec<Latch>,
    pub(crate) items: Vec<Live>,
    pub(crate) series: BTreeMap<String, VecDeque<(u64, Option<f32>)>>,
}

impl State {
    pub fn new(scene: &Scene, animate: bool) -> Self {
        let items = scene
            .items
            .iter()
            .map(|i| {
                let [color, track] = Self::bases(&i.kind);
                Live {
                    visible: i.common.visible,
                    presence: Track::still(if i.common.visible { 1. } else { 0. }),
                    opacity: Track::still(i.common.opacity),
                    scale: Track::still(i.common.scale),
                    x: Track::still(0.),
                    y: Track::still(0.),
                    color: color.map(Track::still),
                    track: track.map(Track::still),
                    text: None,
                    pulse: None,
                    fraction: None,
                    ruled: [None; 6],
                }
            })
            .collect();
        Self {
            now: 0,
            started: false,
            animate,
            values: Values::default(),
            latches: vec![Latch::default(); scene.tests.len()],
            items,
            series: scene
                .series
                .keys()
                .map(|k| (k.clone(), VecDeque::new()))
                .collect(),
        }
    }

    pub fn animate(&mut self, scene: &Scene, on: bool) {
        self.animate = on;
        if !on {
            for l in &mut self.items {
                l.presence = Track::still(*l.presence.target());
                for t in [&mut l.opacity, &mut l.scale, &mut l.x, &mut l.y] {
                    *t = Track::still(*t.target())
                }
                for t in [&mut l.color, &mut l.track].into_iter().flatten() {
                    *t = Track::still(t.target().clone())
                }
                if let Some(t) = &mut l.fraction {
                    *t = Track::still(*t.target())
                }
            }
        }
        self.settle(scene, self.now);
    }

    /// New measurements taken at time t. Times must not go back.
    pub fn feed(&mut self, scene: &Scene, t: u64, values: &Values) {
        let t = t.max(self.now);
        // a measurement comes before a delay that runs out at the same moment
        self.advance(scene, t.saturating_sub(1));
        self.now = t;
        self.values = values.clone();
        for (latch, test) in self.latches.iter_mut().zip(&scene.tests) {
            latch.feed(test, t, values);
        }
        for (key, list) in &mut self.series {
            let v = match Data::lookup(values, key) {
                Sample::Number(v) => Some(v as f32),
                _ => None,
            };
            list.push_back((t, v));
            let span = scene.series[key];
            // one older sample keeps the line reaching the left edge
            while list.len() > 1 && t.saturating_sub(list[1].0) > span {
                list.pop_front();
            }
        }
        self.settle(scene, t);
        self.started = true;
    }

    /// Applies delays that ran out since the last call, each at its own moment.
    pub fn advance(&mut self, scene: &Scene, t: u64) {
        while let Some(due) = self
            .latches
            .iter()
            .zip(&scene.tests)
            .filter_map(|(l, test)| l.deadline(test))
            .min()
            .filter(|&d| d <= t)
        {
            for (latch, test) in self.latches.iter_mut().zip(&scene.tests) {
                latch.settle(test, due);
            }
            self.now = self.now.max(due);
            self.settle(scene, due);
        }
        self.now = self.now.max(t);
    }

    /// Whether the picture can change before the next measurement.
    pub fn moving(&self, t: u64) -> bool {
        self.latches.iter().any(Latch::waiting)
            || self.items.iter().any(|l| {
                l.presence.moving(t)
                    || (l.visible
                        && (l.pulse.is_some()
                            || [&l.opacity, &l.scale, &l.x, &l.y]
                                .into_iter()
                                .chain(&l.fraction)
                                .any(|v| v.moving(t))
                            || [&l.color, &l.track]
                                .into_iter()
                                .flatten()
                                .any(|v| v.moving(t))))
            })
    }
    fn number(&self, s: &Source) -> Option<f64> {
        let read = |key: &str| match Data::lookup(&self.values, key) {
            Sample::Number(v) => Some(v),
            _ => None,
        };
        match s {
            Source::Number(v) => Some(*v),
            Source::Key(k) => read(k),
            Source::Scaled(s) => Some(read(&s.key)? * s.scale + s.add).filter(|v| v.is_finite()),
        }
    }

    fn settle(&mut self, scene: &Scene, t: u64) {
        let snap = !self.animate || !self.started;
        for (i, item) in scene.items.iter().enumerate() {
            let c = &item.common;
            let mut won = Set::default();
            let mut pace = [None; 6];
            for (tree, rule) in &item.rules {
                if tree.eval(&self.latches) != Some(true) {
                    continue;
                }
                let s = &rule.set;
                let mut take = |slot: usize, given: bool| {
                    if given {
                        pace[slot] = Some(Pace(rule.transition_ms, rule.easing));
                    }
                };
                take(0, s.opacity.is_some());
                take(1, s.scale.is_some());
                take(2, s.x.is_some());
                take(3, s.y.is_some());
                take(4, s.color.is_some());
                take(5, s.track.is_some());
                won.visible = s.visible.or(won.visible);
                won.opacity = s.opacity.or(won.opacity);
                won.scale = s.scale.or(won.scale);
                won.x = s.x.or(won.x);
                won.y = s.y.or(won.y);
                won.color = s.color.clone().or(won.color);
                won.track = s.track.clone().or(won.track);
                won.text = s.text.clone().or(won.text);
                won.pulse = s.pulse.or(won.pulse);
            }
            let bound = |c: &Option<Curve<f32>>| curve(c.as_ref()?, &self.values);
            let tint = |c: &Option<Curve<Color>>| {
                let c = c.as_ref()?;
                let map = c.map.iter().map(|(at, v)| (*at, Paint::Solid(v.0)));
                curve_of(&c.key, map.collect::<Vec<_>>(), c.mode, &self.values)
            };
            let fraction = match &item.kind {
                Kind::Bar {
                    value, min, max, ..
                }
                | Kind::Gauge {
                    value, min, max, ..
                } => (|| {
                    let [v, lo, hi] = [value, min, max].map(|s| self.number(s));
                    let (v, lo, hi) = (v?, lo?, hi?);
                    (hi > lo).then(|| ((v - lo) / (hi - lo)).clamp(0., 1.) as f32)
                })(),
                _ => None,
            };
            let numbers = [
                won.opacity
                    .or_else(|| bound(&c.bind.opacity))
                    .unwrap_or(c.opacity),
                won.scale
                    .or_else(|| bound(&c.bind.scale))
                    .unwrap_or(c.scale),
                won.x.or_else(|| bound(&c.bind.x)).unwrap_or(0.),
                won.y.or_else(|| bound(&c.bind.y)).unwrap_or(0.),
            ];
            let paints = [
                won.color
                    .as_ref()
                    .map(paint)
                    .or_else(|| tint(&c.bind.color)),
                won.track
                    .as_ref()
                    .map(paint)
                    .or_else(|| tint(&c.bind.track)),
            ];
            let l = &mut self.items[i];
            let smooth = Pace(c.motion.smooth_ms, Easing::Out);
            let speed = |slot: usize, l: &Live| {
                if snap {
                    Pace(0, Easing::Linear)
                } else {
                    pace[slot].or(l.ruled[slot]).unwrap_or(smooth)
                }
            };
            let speeds: [Pace; 6] = std::array::from_fn(|slot| speed(slot, l));
            for (slot, track) in [&mut l.opacity, &mut l.scale, &mut l.x, &mut l.y]
                .into_iter()
                .enumerate()
            {
                track.aim(numbers[slot], t, speeds[slot].0, speeds[slot].1);
            }
            let bases = State::bases(&item.kind);
            for (slot, ((track, to), base)) in [&mut l.color, &mut l.track]
                .into_iter()
                .zip(paints)
                .zip(bases)
                .enumerate()
            {
                if let (Some(track), Some(base)) = (track, base) {
                    let Pace(ms, easing) = speeds[4 + slot];
                    track.aim(to.unwrap_or(base), t, ms, easing);
                }
            }
            l.ruled = pace;
            l.text = won.text;
            l.pulse = match (won.pulse.or(c.motion.pulse), l.pulse) {
                _ if !self.animate => None,
                (Some(p), Some((old, since))) if p == old => Some((p, since)),
                (Some(p), _) => Some((p, t)),
                (None, _) => None,
            };
            l.fraction = match (fraction, l.fraction.take()) {
                (Some(v), Some(mut track)) => {
                    let ms = if snap { 0 } else { c.motion.smooth_ms };
                    track.aim(v, t, ms, Easing::Out);
                    Some(track)
                }
                (Some(v), None) => Some(Track::still(v)),
                (None, _) => None,
            };
            let visible = won.visible.unwrap_or(c.visible);
            if visible != l.visible {
                l.visible = visible;
                let way = if visible {
                    &c.motion.appear
                } else {
                    &c.motion.disappear
                };
                let (ms, easing) = match way {
                    Some(p) if !snap => (p.ms, p.easing),
                    _ => (0, Easing::Linear),
                };
                l.presence.aim(if visible { 1. } else { 0. }, t, ms, easing);
            }
        }
    }

    fn bases(kind: &Kind) -> [Option<Paint>; 2] {
        let solid = |c: &Color| Some(Paint::Solid(c.0));
        let clear = || Some(Paint::Solid([0.; 4]));
        match kind {
            Kind::Text { color, .. }
            | Kind::Icon { color, .. }
            | Kind::Line { color, .. }
            | Kind::Graph { color, .. } => [solid(color), None],
            Kind::Gauge { color, track, .. } => {
                [solid(color), track.as_ref().map_or_else(clear, solid)]
            }
            Kind::Bar { color, track, .. } => {
                [Some(paint(color)), track.as_ref().map(paint).or_else(clear)]
            }
            Kind::Rect { color, .. }
            | Kind::Ellipse { color, .. }
            | Kind::Container { color, .. } => [color.as_ref().map(paint).or_else(clear), None],
            _ => [None, None],
        }
    }
}

fn curve(c: &Curve<f32>, values: &Values) -> Option<f32> {
    curve_of(&c.key, c.map.clone(), c.mode, values)
}
fn curve_of<T: Blend>(
    key: &str,
    map: Vec<(f64, T)>,
    mode: CurveMode,
    values: &Values,
) -> Option<T> {
    let Sample::Number(v) = Data::lookup(values, key) else {
        return None;
    };
    let after = map.iter().position(|p| p.0 > v);
    Some(match after {
        Some(0) => map[0].1.clone(),
        None => map.last()?.1.clone(),
        Some(i) => {
            let (a, b) = (&map[i - 1], &map[i]);
            if mode == CurveMode::Step {
                a.1.clone()
            } else {
                a.1.blend(&b.1, ((v - a.0) / (b.0 - a.0)) as f32)
            }
        }
    })
}

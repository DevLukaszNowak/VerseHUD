use crate::{
    data::{Data, Sample},
    document::Scaling,
    draw::{Area, Graph, Op, Paint},
    eval::bin,
    node::*,
    scene::{Scene, State},
};
use std::collections::VecDeque;

/// Width of a text whose capitals are `height` tall: text, weight, font, height.
pub type Measure<'a> = &'a dyn Fn(&str, u16, Option<&str>, f32) -> f32;

#[derive(Clone, Copy)]
struct Frame {
    at: [f64; 2],
    size: [f64; 2],
}
impl Frame {
    fn area(self) -> Area {
        [self.at[0], self.at[1], self.size[0], self.size[1]].map(|v| v as f32)
    }
}

pub struct View<'a> {
    pub scene: &'a Scene,
    pub state: &'a State,
    pub frames: &'a VecDeque<(u64, u64)>,
    pub now: u64,
    pub measure: Measure<'a>,
}

/// Worst case of a composition: everything visible, at its largest and furthest.
#[derive(Default)]
pub struct Reserve {
    pub areas: Vec<Area>,
    pub painted: f64,
}

impl State {
    pub fn view<'a>(
        &'a mut self,
        scene: &'a Scene,
        frames: &'a VecDeque<(u64, u64)>,
        now: u64,
        measure: Measure<'a>,
    ) -> View<'a> {
        self.advance(scene, now);
        View {
            scene,
            state: self,
            frames,
            now,
            measure,
        }
    }
}

impl View<'_> {
    fn root(&self, size: [u32; 2]) -> (Frame, f64) {
        let [w, h] = size.map(f64::from);
        let [cw, ch] = self.scene.size;
        let whole = Frame {
            at: [0.; 2],
            size: [w, h],
        };
        match self.scene.scaling {
            Scaling::None => (whole, 1.),
            Scaling::Height => (whole, h / ch),
            Scaling::Fit => {
                let s = (h / ch).min(w / cw);
                let size = [cw * s, ch * s];
                let at = [(w - size[0]) / 2., (h - size[1]) / 2.];
                (Frame { at, size }, s)
            }
        }
    }

    pub fn draw(&self, size: [u32; 2]) -> Vec<Op> {
        let (root, s) = self.root(size);
        let mut out = Out::default();
        self.free(&self.scene.roots, root, s, &mut out);
        out.ops
    }

    pub fn reserve(&self, size: [u32; 2]) -> Reserve {
        let (root, s) = self.root(size);
        let mut out = Out {
            reserve: Some(Reserve::default()),
            ..Out::default()
        };
        self.free(&self.scene.roots, root, s, &mut out);
        out.reserve.unwrap()
    }

    /// Where every visible object is now, for editors.
    pub fn bounds(&self, size: [u32; 2]) -> Vec<(&str, Area)> {
        let (root, s) = self.root(size);
        let mut out = Out {
            trace: Some(vec![]),
            ..Out::default()
        };
        self.free(&self.scene.roots, root, s, &mut out);
        let found = out.trace.unwrap().into_iter();
        found
            .map(|(i, a)| (self.scene.items[i].id.as_str(), a))
            .collect()
    }

    fn occupies(&self, i: usize, reserve: bool) -> bool {
        let l = &self.state.items[i];
        let c = &self.scene.items[i].common;
        let may = || c.visible || c.rules.iter().any(|r| r.set.visible == Some(true));
        l.visible || l.presence.moving(self.now) || (reserve && may())
    }

    fn sorted(&self, list: &[usize]) -> Vec<usize> {
        let mut list = list.to_vec();
        list.sort_by_key(|&i| self.scene.items[i].common.z);
        list
    }

    /// Children placed by their own anchors.
    fn free(&self, list: &[usize], parent: Frame, s: f64, out: &mut Out) {
        for i in self.sorted(list) {
            if self.occupies(i, out.reserve.is_some()) {
                let frame = self.anchored(i, parent, s, out.reserve.is_some());
                self.emit(i, frame, s, out);
            }
        }
    }

    fn anchored(&self, i: usize, parent: Frame, s: f64, reserve: bool) -> Frame {
        let c = &self.scene.items[i].common;
        let size = self.natural(i, parent.size, s, reserve);
        let (anchor, pivot) = (c.anchor.xy(), c.pivot.unwrap_or(c.anchor).xy());
        let at = std::array::from_fn(|k| match c.stretch[k] {
            Some([a, _]) => parent.at[k] + a * s,
            None => {
                parent.at[k] + anchor[k] * parent.size[k] + c.offset[k] * s - pivot[k] * size[k]
            }
        });
        Frame { at, size }
    }

    fn natural(&self, i: usize, parent: [f64; 2], s: f64, reserve: bool) -> [f64; 2] {
        let item = &self.scene.items[i];
        let c = &item.common;
        let mut known: [Option<f64>; 2] =
            std::array::from_fn(|k| match (c.size[k], c.stretch[k]) {
                (Length::Fixed(v), _) => Some(v * s),
                (_, Some([a, b])) => Some((parent[k] - (a + b) * s).max(0.)),
                _ => None,
            });
        if let Some(aspect) = c.aspect {
            match known {
                [Some(w), None] => known[1] = Some(w / aspect),
                [None, Some(h)] => known[0] = Some(h * aspect),
                _ => {}
            }
        }
        if let [Some(w), Some(h)] = known {
            return [w, h];
        }
        match &item.kind {
            Kind::Text { weight, font, .. } => {
                let h = known[1].unwrap_or(0.);
                let mut text = self.text(i);
                if reserve {
                    if let Some(f) = &c.bind.text {
                        let sample = format!("{}88888{}", f.prefix, f.suffix);
                        if sample.chars().count() > text.chars().count() {
                            text = sample;
                        }
                    }
                }
                let w = (self.measure)(&text, *weight, font.as_deref(), h as f32).ceil();
                [known[0].unwrap_or(w.into()), h]
            }
            Kind::Container {
                direction,
                gap,
                padding,
                ..
            } => {
                let pad = padding.sides().map(|v| v * s);
                self.packed(item, known, *direction, *gap, pad, s, reserve)
            }
            Kind::Repeat { direction, gap } => {
                self.packed(item, known, *direction, *gap, [0.; 4], s, reserve)
            }
            _ => known.map(|v| v.unwrap_or(0.)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn packed(
        &self,
        item: &crate::scene::Item,
        known: [Option<f64>; 2],
        direction: Direction,
        gap: f64,
        pad: [f64; 4],
        s: f64,
        reserve: bool,
    ) -> [f64; 2] {
        let around = [pad[0] + pad[2], pad[1] + pad[3]];
        let inner = std::array::from_fn(|k| known[k].map_or(0., |v| (v - around[k]).max(0.)));
        let main = (direction == Direction::Column) as usize;
        let mut total = [0.; 2];
        let mut count = 0;
        for &child in &item.children {
            if self.scene.items[child].common.flow == Flow::Auto && self.occupies(child, reserve) {
                let size = self.natural(child, inner, s, reserve);
                total[main] += size[main];
                total[1 - main] = size[1 - main].max(total[1 - main]);
                count += 1;
            }
        }
        total[main] += gap * s * (count.max(1) - 1) as f64;
        std::array::from_fn(|k| known[k].unwrap_or(total[k] + around[k]))
    }

    #[allow(clippy::too_many_arguments)]
    fn flow(
        &self,
        list: &[usize],
        content: Frame,
        direction: Direction,
        gap: f64,
        align: Cross,
        justify: Pack,
        s: f64,
        out: &mut Out,
    ) {
        let reserve = out.reserve.is_some();
        let main = (direction == Direction::Column) as usize;
        let cross = 1 - main;
        let mut placed: Vec<(usize, Frame)> = vec![];
        for &i in list {
            if self.scene.items[i].common.flow == Flow::Auto && self.occupies(i, reserve) {
                let size = self.natural(i, content.size, s, reserve);
                placed.push((i, Frame { at: [0.; 2], size }));
            }
        }
        let count = placed.len();
        let used: f64 = placed.iter().map(|p| p.1.size[main]).sum::<f64>()
            + gap * s * (count.max(1) - 1) as f64;
        let spare = (content.size[main] - used).max(0.);
        let grow: f64 = placed
            .iter()
            .map(|p| self.scene.items[p.0].common.grow)
            .sum();
        let (mut pen, between) = match justify {
            _ if grow > 0. => (0., 0.),
            Pack::Start => (0., 0.),
            Pack::Center => (spare / 2., 0.),
            Pack::End => (spare, 0.),
            Pack::Between if count > 1 => (0., spare / (count - 1) as f64),
            Pack::Between => (0., 0.),
        };
        for (i, frame) in &mut placed {
            let c = &self.scene.items[*i].common;
            if grow > 0. {
                frame.size[main] += spare * c.grow / grow;
            }
            if align == Cross::Stretch {
                frame.size[cross] = content.size[cross];
            }
            let room = content.size[cross] - frame.size[cross];
            let side = match align {
                Cross::Start | Cross::Stretch => 0.,
                Cross::Center => room / 2.,
                Cross::End => room,
            };
            frame.at[main] = content.at[main] + pen + c.offset[main] * s;
            frame.at[cross] = content.at[cross] + side + c.offset[cross] * s;
            pen += frame.size[main] + gap * s + between;
        }
        for i in self.sorted(list) {
            if let Some((_, frame)) = placed.iter().find(|p| p.0 == i) {
                self.emit(i, *frame, s, out);
            } else if self.scene.items[i].common.flow == Flow::Absolute {
                self.free(&[i], content, s, out);
            }
        }
    }

    fn text(&self, i: usize) -> String {
        let item = &self.scene.items[i];
        if let Some(s) = &self.state.items[i].text {
            return s.clone();
        }
        if let Some(f) = &item.common.bind.text {
            return format(f, &Data::lookup(&self.state.values, &f.key));
        }
        match &item.kind {
            Kind::Text { text, .. } => text.clone().unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn emit(&self, i: usize, frame: Frame, s: f64, out: &mut Out) {
        let (item, live) = (&self.scene.items[i], &self.state.items[i]);
        let c = &item.common;
        let reserve = out.reserve.is_some();
        let mut opacity = live.opacity.at(self.now);
        let mut k = live.scale.at(self.now);
        let mut shift = [live.x.at(self.now), live.y.at(self.now)];
        let mut slop = out.slop;
        if reserve {
            opacity = 1.;
            k = largest(c);
            shift = [0.; 2];
            let far = furthest(c);
            slop = [slop[0] + far[0] * s as f32, slop[1] + far[1] * s as f32];
        } else {
            let p = live.presence.at(self.now);
            let way = if live.visible {
                &c.motion.appear
            } else {
                &c.motion.disappear
            };
            if let Some(way) = way.as_ref().filter(|_| live.presence.moving(self.now)) {
                if way.effect.contains(&Effect::Fade) {
                    opacity *= p;
                }
                if way.effect.contains(&Effect::Scale) {
                    k *= way.scale + (1. - way.scale) * p;
                }
                if way.effect.contains(&Effect::Slide) {
                    for (to, by) in shift.iter_mut().zip(way.offset) {
                        *to += by * (1. - p)
                    }
                }
            }
            if let Some((pulse, since)) = live.pulse {
                let period = f64::from(pulse.period_ms) * 1e6;
                let phase = (self.now.saturating_sub(since) as f64 % period) / period;
                let wave = (0.5 - 0.5 * (phase * std::f64::consts::TAU).cos()) as f32;
                opacity *= 1. + (pulse.opacity - 1.) * wave;
                k *= 1. + (pulse.scale - 1.) * wave;
            }
            if opacity <= 0. || k <= 0. {
                return;
            }
        }
        let pivot = c.pivot.unwrap_or(c.anchor).xy();
        let k = f64::from(k);
        let frame = Frame {
            at: std::array::from_fn(|n| {
                frame.at[n] + pivot[n] * frame.size[n] * (1. - k) + f64::from(shift[n]) * s
            }),
            size: frame.size.map(|v| v * k),
        };
        let s = s * k;
        if frame.size.iter().any(|v| *v > 65536. || v.is_nan())
            || (frame.size.contains(&0.) && item.children.is_empty())
        {
            return;
        }
        if let Some(t) = &mut out.trace {
            t.push((i, frame.area()));
        }
        let single = matches!(
            item.kind,
            Kind::Text { .. } | Kind::Icon { .. } | Kind::Line { .. }
        ) || matches!(
            &item.kind,
            Kind::Rect {
                stroke: None,
                shadow: None,
                ..
            } | Kind::Ellipse {
                stroke: None,
                shadow: None,
                ..
            }
        );
        let fades = c.opacity < 1.
            || c.bind.opacity.is_some()
            || c.rules
                .iter()
                .any(|r| r.set.opacity.is_some() || r.set.pulse.is_some())
            || c.motion.appear.is_some()
            || c.motion.disappear.is_some()
            || c.motion.pulse.is_some();
        let isolated = !single && if reserve { fades } else { opacity < 1. };
        let outer = std::mem::replace(&mut out.slop, slop);
        if let Some(r) = &mut out.reserve {
            let [dx, dy] = slop;
            let mut touch = |x: f64, y: f64, w: f64, h: f64| {
                let [x, y, w, h] = [x, y, w, h].map(|v| v as f32);
                r.areas.push([x - dx, y - dy, w + 2. * dx, h + 2. * dy]);
            };
            if resizes(c) {
                // while it shrinks, everything travels towards the pivot
                let at = |n: usize| frame.at[n] + pivot[n] * frame.size[n];
                touch(at(0), at(1), 0., 0.);
            }
            let settles = |i: &usize| {
                let c = &self.scene.items[*i].common;
                !c.visible
                    || c.rules.iter().any(|r| r.set.visible.is_some())
                    || c.bind.text.is_some()
            };
            let packs = matches!(item.kind, Kind::Container { .. } | Kind::Repeat { .. });
            if packs && item.children.iter().any(settles) {
                touch(frame.at[0], frame.at[1], frame.size[0], frame.size[1]);
            }
        }
        if isolated {
            out.push(Op::Begin(opacity));
            if let Some(r) = &mut out.reserve {
                r.painted += 2. * frame.size[0] * frame.size[1];
            }
        }
        let fade = if isolated { 1. } else { opacity };
        self.body(i, frame, s, fade, out);
        if isolated {
            out.push(Op::End);
        }
        out.slop = outer;
    }

    fn body(&self, i: usize, frame: Frame, s: f64, fade: f32, out: &mut Out) {
        let (item, live) = (&self.scene.items[i], &self.state.items[i]);
        let area = frame.area();
        let [x, y, w, h] = area;
        let z = s as f32;
        let tint = |[r, g, b, a]: [f32; 4]| [r, g, b, a * fade];
        let fill = |p: &Option<crate::motion::Track<Paint>>| {
            let p = p.as_ref()?.at(self.now);
            Some(match p {
                Paint::Solid(c) => Paint::Solid(tint(c)),
                Paint::Gradient { kind, angle, stops } => Paint::Gradient {
                    kind,
                    angle,
                    stops: stops.into_iter().map(|(at, c)| (at, tint(c))).collect(),
                },
            })
        };
        let solid = |p: &Option<crate::motion::Track<Paint>>| match fill(p) {
            Some(Paint::Solid(c)) => c,
            _ => [0.; 4],
        };
        let panel = |out: &mut Out,
                     stroke: &Option<Stroke>,
                     radius: f32,
                     ellipse: bool,
                     shadow: &Option<Shadow>| {
            if let Some(d) = shadow {
                let [dx, dy] = d.offset.map(|v| v * z);
                out.push(Op::Shadow {
                    area: [x + dx, y + dy, w, h],
                    radius: radius * z,
                    ellipse,
                    color: tint(d.color.0),
                    blur: d.blur * z,
                });
            }
            if let Some(fill) = fill(&live.color) {
                out.push(if ellipse {
                    Op::Ellipse { area, fill }
                } else {
                    Op::Rect {
                        area,
                        shade: area,
                        radius: radius * z,
                        fill,
                    }
                });
            }
            if let Some(edge) = stroke.as_ref().filter(|e| e.width > 0.) {
                out.push(Op::Border {
                    area,
                    radius: radius * z,
                    ellipse,
                    color: tint(edge.color.0),
                    width: edge.width * z,
                });
            }
        };
        match &item.kind {
            Kind::Text {
                weight,
                font,
                align,
                fit,
                ..
            } => {
                let text = self.text(i);
                let mut area = area;
                if out.reserve.is_some() {
                    // accents and descenders leave the frame, unfitted text also its sides
                    let wide = match fit {
                        TextFit::None => (self.measure)(&text, *weight, font.as_deref(), h),
                        TextFit::Shrink => w,
                    };
                    let spare = (wide - w).max(0.) + h * 0.2;
                    area = [x - spare, y - h * 0.6, w + 2. * spare, h * 2.];
                }
                out.push(Op::Text {
                    area,
                    text,
                    weight: *weight,
                    font: font.clone(),
                    align: *align,
                    shrink: *fit == TextFit::Shrink,
                    color: solid(&live.color),
                })
            }
            Kind::Icon {
                icon, path, view, ..
            } => {
                let builtin = icon.as_deref().and_then(crate::icons::path);
                out.push(Op::Icon {
                    area,
                    view: view.unwrap_or([24.; 2]),
                    path: builtin
                        .map(str::to_owned)
                        .or(path.clone())
                        .unwrap_or_default(),
                    color: solid(&live.color),
                })
            }
            Kind::Image { asset, fit } => out.push(Op::Image {
                area,
                asset: asset.clone(),
                fit: *fit,
            }),
            Kind::Rect {
                stroke,
                radius,
                shadow,
                ..
            } => panel(out, stroke, *radius, false, shadow),
            Kind::Ellipse { stroke, shadow, .. } => panel(out, stroke, 0., true, shadow),
            Kind::Line {
                width, direction, ..
            } => {
                let (from, to) = match direction {
                    LineDirection::Horizontal => ([x, y + h / 2.], [x + w, y + h / 2.]),
                    LineDirection::Vertical => ([x + w / 2., y], [x + w / 2., y + h]),
                    LineDirection::Down => ([x, y], [x + w, y + h]),
                    LineDirection::Up => ([x, y + h], [x + w, y]),
                };
                out.push(Op::Line {
                    from,
                    to,
                    color: solid(&live.color),
                    width: width * z,
                })
            }
            Kind::Bar {
                radius,
                direction,
                segments,
                gap,
                ..
            } => {
                let upright = matches!(direction, Side::Up | Side::Down);
                let back = matches!(direction, Side::Left | Side::Up);
                let length = if upright { h } else { w };
                let n = (*segments).max(1);
                let gap = if n > 1 { gap * z } else { 0. };
                let piece = (length - gap * (n - 1) as f32) / n as f32;
                if piece <= 0. {
                    return;
                }
                let part = |from: f32, len: f32| {
                    let from = if back { length - from - len } else { from };
                    if upright {
                        [x, y + from, w, len]
                    } else {
                        [x + from, y, len, h]
                    }
                };
                // no reading is not a zero: an empty track would look like one
                let share = live.fraction.as_ref().map(|f| f.at(self.now));
                let Some(share) = share.or(out.reserve.as_ref().map(|_| 1.)) else {
                    return;
                };
                let share = if out.reserve.is_some() { 1. } else { share };
                let mut layer = |paint: Option<Paint>, share: f32| {
                    let Some(paint) = paint.filter(Paint::visible) else {
                        return;
                    };
                    for k in 0..n {
                        let lit = (share * n as f32 - k as f32).clamp(0., 1.);
                        if lit > 0. {
                            out.push(Op::Rect {
                                area: part(k as f32 * (piece + gap), piece * lit),
                                shade: area,
                                radius: radius * z,
                                fill: paint.clone(),
                            });
                        }
                    }
                };
                layer(fill(&live.track), 1.);
                layer(fill(&live.color), share);
            }
            Kind::Gauge {
                thickness,
                start,
                sweep,
                segments,
                gap,
                cap,
                ..
            } => {
                let side = w.min(h);
                let area = [x + (w - side) / 2., y + (h - side) / 2., side, side];
                let n = (*segments).max(1);
                let gap = if n > 1 { *gap } else { 0. };
                let piece = (sweep - gap * (n - 1) as f32) / n as f32;
                if piece <= 0. {
                    return;
                }
                // no reading is not a zero: an empty track would look like one
                let share = live.fraction.as_ref().map(|f| f.at(self.now));
                let Some(share) = share.or(out.reserve.as_ref().map(|_| 1.)) else {
                    return;
                };
                let share = if out.reserve.is_some() { 1. } else { share };
                let mut layer = |color: [f32; 4], share: f32| {
                    for k in 0..n {
                        let lit = (share * n as f32 - k as f32).clamp(0., 1.);
                        if lit > 0. && color[3] > 0. {
                            out.push(Op::Arc {
                                area,
                                thickness: thickness * z,
                                start: start + k as f32 * (piece + gap),
                                sweep: piece * lit,
                                color,
                                cap: *cap,
                            });
                        }
                    }
                };
                layer(solid(&live.track), 1.);
                layer(solid(&live.color), share);
            }
            Kind::Graph { .. } => self.graph(i, area, z, solid(&live.color), fade, out),
            Kind::Group {} => self.free(&item.children, frame, s, out),
            Kind::Instance { base, fit } => {
                let mut inner = s;
                let mut frame = frame;
                if *fit == InstanceFit::Scale {
                    let k = (frame.size[0] / (base[0] * s)).min(frame.size[1] / (base[1] * s));
                    inner = s * k;
                    let size = base.map(|v| v * inner);
                    for ((at, had), has) in frame.at.iter_mut().zip(frame.size).zip(size) {
                        *at += (had - has) / 2.;
                    }
                    frame.size = size;
                }
                self.free(&item.children, frame, inner, out)
            }
            Kind::Container {
                direction,
                gap,
                padding,
                align,
                justify,
                stroke,
                radius,
                shadow,
                ..
            } => {
                panel(out, stroke, *radius, false, shadow);
                let p = padding.sides().map(|v| v * s);
                let content = Frame {
                    at: [frame.at[0] + p[0], frame.at[1] + p[1]],
                    size: [
                        (frame.size[0] - p[0] - p[2]).max(0.),
                        (frame.size[1] - p[1] - p[3]).max(0.),
                    ],
                };
                self.flow(
                    &item.children,
                    content,
                    *direction,
                    *gap,
                    *align,
                    *justify,
                    s,
                    out,
                )
            }
            Kind::Repeat { direction, gap } => self.flow(
                &item.children,
                frame,
                *direction,
                *gap,
                Cross::Start,
                Pack::Start,
                s,
                out,
            ),
        }
    }

    fn graph(&self, i: usize, area: Area, z: f32, color: [f32; 4], fade: f32, out: &mut Out) {
        let Kind::Graph {
            source,
            kind,
            seconds,
            min,
            max,
            target,
            fill,
            guide,
            stroke,
            ..
        } = &self.scene.items[i].kind
        else {
            return;
        };
        let [x, y, w, h] = area;
        let columns = match kind {
            GraphKind::Bars => (w / (6. * z)).clamp(4., 120.),
            _ => w.max(1.),
        };
        let runs = if source == "frames" {
            vec![bin(self.frames, self.now, *seconds, columns, false).0]
        } else {
            self.history(source, *seconds, columns as usize, *kind == GraphKind::Bars)
        };
        let peak = runs.iter().flatten().fold(0f32, |m, b| m.max(b.1));
        let top = max.unwrap_or_else(|| {
            let floor = target.map_or(min + 1., |t| min + (t - min) * 1.25);
            (min + (peak - min) * 1.1).max(floor)
        });
        let range = (top - min).max(1e-6);
        if let (Some(at), Some(c)) = (target, guide) {
            if (*min..top).contains(at) {
                let line = z.max(1.);
                let [r, g, b, a] = c.0;
                out.push(Op::Rect {
                    area: [x, y + h * (1. - (at - min) / range), w, line],
                    shade: area,
                    radius: 0.,
                    fill: Paint::Solid([r, g, b, a * fade]),
                });
            }
        }
        // an empty column has no maximum, a measured zero keeps a trace of one
        let lift = |(lo, hi): (f32, f32)| {
            if hi == 0. {
                (f32::MAX, 0.)
            } else {
                ((lo - min).max(0.), (hi - min).max(1e-6))
            }
        };
        let under = fill.as_ref().map(crate::scene::paint).or_else(|| {
            let [r, g, b, a] = color;
            (*kind == GraphKind::Area).then_some(Paint::Solid([r, g, b, a * 0.3]))
        });
        if out.reserve.is_some() {
            // the line is as thick as its stroke, the guide can lie on the lower edge
            let d = (stroke * z / 2.).max(z.max(1.)) + 1.;
            out.push(Op::Rect {
                area: [x - d, y - d, w + 2. * d, h + 2. * d],
                shade: area,
                radius: 0.,
                fill: Paint::Solid([1.; 4]),
            });
            return;
        }
        for bins in runs {
            let bins: Vec<_> = bins.into_iter().map(lift).collect();
            if bins.iter().all(|b| b.1 == 0.) {
                continue;
            }
            if *kind == GraphKind::Bars {
                let step = w / bins.len() as f32;
                for (k, (_, hi)) in bins.iter().enumerate().filter(|b| b.1 .1 > 0.) {
                    let height = h * (hi / range).min(1.);
                    out.push(Op::Rect {
                        area: [x + k as f32 * step, y + h - height, step * 0.7, height],
                        shade: area,
                        radius: 0.,
                        fill: Paint::Solid(color),
                    });
                }
            } else {
                out.push(Op::Graph {
                    area,
                    graph: Graph {
                        bins,
                        max: range,
                        stroke: stroke * z,
                        color: Some(color),
                        fill: under.clone(),
                    },
                });
            }
        }
    }

    /// Columns of a slowly sampled value, one list per stretch without missing data.
    fn history(&self, key: &str, seconds: f32, columns: usize, bars: bool) -> Vec<Vec<(f32, f32)>> {
        let Some(list) = self.state.series.get(key) else {
            return vec![];
        };
        let span = f64::from(seconds) * 1e9;
        let empty = vec![(f32::MAX, 0f32); columns];
        let column = |t: u64| {
            let age = self.now.saturating_sub(t) as f64;
            ((1. - age / span).max(0.) * columns as f64) as usize
        };
        let mut runs = vec![];
        let mut run = empty.clone();
        let mut open = false;
        let samples: Vec<_> = list.iter().filter(|p| p.0 <= self.now).collect();
        for (n, (t, v)) in samples.iter().map(|p| (p.0, p.1)).enumerate() {
            let Some(v) = v else {
                if open {
                    runs.push(std::mem::replace(&mut run, empty.clone()));
                    open = false;
                }
                continue;
            };
            open = true;
            let v = v.max(f32::MIN_POSITIVE);
            let until = samples.get(n + 1).map_or(self.now, |p| p.0);
            let last = if bars || n + 1 == samples.len() {
                column(until)
            } else {
                column(t)
            };
            for c in column(t)..=last {
                let b = &mut run[c.min(columns - 1)];
                *b = (b.0.min(v), b.1.max(v));
            }
        }
        if open {
            runs.push(run);
        }
        runs
    }
}

#[derive(Default)]
struct Out {
    ops: Vec<Op>,
    slop: [f32; 2],
    reserve: Option<Reserve>,
    trace: Option<Vec<(usize, Area)>>,
}
impl Out {
    fn push(&mut self, op: Op) {
        let Some(r) = &mut self.reserve else {
            self.ops.push(op);
            return;
        };
        if let Some([x, y, w, h]) = op.extent() {
            let [dx, dy] = self.slop;
            r.areas.push([x - dx, y - dy, w + 2. * dx, h + 2. * dy]);
            let times = if matches!(op, Op::Shadow { .. }) {
                3.
            } else {
                1.
            };
            r.painted += f64::from(w.max(0.)) * f64::from(h.max(0.)) * times;
        }
    }
}

fn resizes(c: &Common) -> bool {
    let way = |p: &Option<Presence>| {
        p.as_ref()
            .is_some_and(|p| p.effect.contains(&Effect::Scale))
    };
    c.bind.scale.is_some()
        || c.rules
            .iter()
            .any(|r| r.set.scale.is_some() || r.set.pulse.is_some())
        || way(&c.motion.appear)
        || way(&c.motion.disappear)
        || c.motion.pulse.is_some()
}

fn largest(c: &Common) -> f32 {
    let rules = c.rules.iter().filter_map(|r| r.set.scale);
    let bound = c.bind.scale.iter().flat_map(|b| b.map.iter().map(|p| p.1));
    let base = rules.chain(bound).fold(c.scale, f32::max);
    let ways = [&c.motion.appear, &c.motion.disappear];
    let ways = ways
        .into_iter()
        .flatten()
        .filter(|p| p.effect.contains(&Effect::Scale))
        .map(|p| p.scale);
    let pulses = c
        .rules
        .iter()
        .filter_map(|r| r.set.pulse)
        .chain(c.motion.pulse);
    let extra = ways.fold(1f32, f32::max) * pulses.map(|p| p.scale).fold(1f32, f32::max);
    base * extra
}

fn furthest(c: &Common) -> [f32; 2] {
    let axis = |rule: fn(&Set) -> Option<f32>, curve: &Option<Curve<f32>>, k: usize| {
        let rules = c.rules.iter().filter_map(|r| rule(&r.set));
        let bound = curve.iter().flat_map(|b| b.map.iter().map(|p| p.1));
        let base = rules.chain(bound).fold(0f32, |m, v| m.max(v.abs()));
        let ways = [&c.motion.appear, &c.motion.disappear];
        let slide = ways
            .into_iter()
            .flatten()
            .filter(|p| p.effect.contains(&Effect::Slide))
            .fold(0f32, |m, p| m.max(p.offset[k].abs()));
        base + slide
    };
    [axis(|s| s.x, &c.bind.x, 0), axis(|s| s.y, &c.bind.y, 1)]
}

fn format(f: &Format, sample: &Sample) -> String {
    let text = match sample {
        Sample::Missing => return f.missing.clone(),
        Sample::Text(s) => s.chars().take(128).collect(),
        Sample::Number(v) => {
            let v = v * f.scale + f.add;
            let digits = f.decimals as usize;
            if !v.is_finite() || v.abs() > 1e15 {
                return f.missing.clone();
            }
            match f.format {
                Style::Number => {
                    let s = format!("{v:.digits$}");
                    // a rounded negative zero
                    if s.trim_start_matches(['-', '0', '.']).is_empty() {
                        s.trim_start_matches('-').to_owned()
                    } else {
                        s
                    }
                }
                Style::Bytes => {
                    let v = v.max(0.);
                    let step = (v.max(1.).log2() / 10.).floor().min(4.);
                    let unit = ["B", "KiB", "MiB", "GiB", "TiB"][step as usize];
                    format!("{:.digits$} {unit}", v / 1024f64.powf(step))
                }
                Style::Duration => {
                    let t = v.max(0.) as u64;
                    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
                    if h > 0 {
                        format!("{h}:{m:02}:{s:02}")
                    } else {
                        format!("{m}:{s:02}")
                    }
                }
            }
        }
    };
    format!("{}{text}{}", f.prefix, f.suffix)
}

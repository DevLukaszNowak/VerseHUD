use crate::{
    data::{Data, Values},
    draw::{Graph, Op, Paint},
    plan::{Plan, Primitive, When},
};
use std::collections::VecDeque;

pub fn expand(template: &str, v: &Values) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let Some((token, tail)) = after.split_once('}') else {
            break;
        };
        rest = tail;
        let (key, format) = token.split_once(':').unwrap_or((token, ".0"));
        if let Some(s) = v.texts.get(key) {
            out.extend(s.chars().take(128));
        } else if let Some(&n) = v.numbers.get(key).filter(|n| n.is_finite()) {
            match format
                .strip_prefix('.')
                .and_then(|d| d.parse::<usize>().ok())
            {
                Some(digits) => out += &format!("{n:.*}", digits.min(6)),
                None if format == "GiB" => out += &format!("{:.1}", n / 1073741824.),
                None => out.push('?'),
            }
        } else {
            out.push('–')
        }
    }
    out + rest
}

impl Plan {
    pub fn evaluate(&self, data: &Data, peak_ms: &mut f32) -> Vec<Op> {
        let mut ops = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            if (step.when == When::Recording && !data.values.recording)
                || (step.when == When::Idle && data.values.recording)
            {
                continue;
            }
            let area = step.area;
            let [x, y, w, h] = area;
            match &step.primitive {
                Primitive::Rect { color, radius } => {
                    if let Some(color) = color {
                        ops.push(Op::Rect {
                            area,
                            shade: area,
                            radius: *radius,
                            fill: Paint::Solid(*color),
                        });
                    }
                }
                Primitive::Text {
                    template,
                    weight,
                    align,
                    color,
                } => ops.push(Op::Text {
                    area,
                    text: expand(template, data.values),
                    weight: *weight,
                    font: None,
                    align: *align,
                    shrink: true,
                    color: *color,
                }),
                Primitive::Bar {
                    key,
                    max,
                    radius,
                    track,
                    color,
                } => {
                    if let Some(color) = track {
                        ops.push(Op::Rect {
                            area,
                            shade: area,
                            radius: *radius,
                            fill: Paint::Solid(*color),
                        });
                    }
                    if let (Some(&n), Some(color)) = (data.values.numbers.get(key), color) {
                        let part = (n as f32 / max).clamp(0., 1.);
                        if part > 0. {
                            ops.push(Op::Rect {
                                area: [x, y, w * part, h],
                                shade: area,
                                radius: *radius,
                                fill: Paint::Solid(*color),
                            });
                        }
                    }
                }
                Primitive::Graph {
                    seconds,
                    max_ms,
                    target_ms,
                    guide,
                    guide_width,
                    stroke,
                    color,
                    fill,
                } => {
                    let (bins, peak) = bin(data.frames, data.now_ns, *seconds, w, true);
                    let wanted =
                        max_ms.unwrap_or_else(|| (peak * 1.1).max(target_ms.unwrap_or(1.) * 1.25));
                    *peak_ms = if max_ms.is_some() {
                        wanted
                    } else {
                        wanted.max(*peak_ms * 0.97)
                    };
                    let max = *peak_ms;
                    if let (Some(ms), Some(color)) = (target_ms, guide) {
                        if *ms < max {
                            let top = y + h * (1. - (ms / max).min(1.));
                            ops.push(Op::Rect {
                                area: [x, top, w, *guide_width],
                                shade: area,
                                radius: 0.,
                                fill: Paint::Solid(*color),
                            });
                        }
                    }
                    if peak > 0. {
                        ops.push(Op::Graph {
                            area,
                            graph: Graph {
                                bins,
                                max,
                                stroke: *stroke,
                                color: *color,
                                fill: fill.map(Paint::Solid),
                            },
                        });
                    }
                }
            }
        }
        ops
    }
}

pub(crate) fn bin(
    frames: &VecDeque<(u64, u64)>,
    now: u64,
    seconds: f32,
    width: f32,
    hud1: bool,
) -> (Vec<(f32, f32)>, f32) {
    let span = (seconds as f64 * 1e9) as u64;
    let columns = width.max(1.) as usize;
    let mut bins = vec![(f32::MAX, 0f32); columns];
    let mut peak = 0f32;
    for &(t, ns) in frames
        .iter()
        .rev()
        .take_while(|(t, _)| now.saturating_sub(*t) < span)
    {
        if !hud1 && t > now {
            continue;
        }
        let c = ((span - now.saturating_sub(t)) as f64 / span as f64 * columns as f64) as usize;
        let ms = ns as f32 / 1e6;
        let b = &mut bins[c.min(columns - 1)];
        *b = (b.0.min(ms), b.1.max(ms));
        peak = peak.max(ms);
    }
    (bins, peak)
}

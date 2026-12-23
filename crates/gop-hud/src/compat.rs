use crate::layout::{self, Kind, Layout, Paint};
use gop_compose::{
    draw::Rgba,
    node::Align,
    plan::{Plan, Primitive, Step, When},
};

fn color(p: Paint) -> Option<Rgba> {
    p.0.map(|c| [c.red(), c.green(), c.blue(), c.alpha()])
}

pub fn plan(l: &Layout, scale: f32) -> Plan {
    let fit = (1048576. / (l.size[0] * l.size[1])).sqrt();
    let scale = scale.min(fit).min(4096. / l.size[0].max(l.size[1]));
    let [w, h] = l.size.map(|v| ((v * scale).floor() as u32).max(1));
    let mut steps = Vec::with_capacity(l.elements.len() + 1);
    steps.push(Step {
        area: [0., 0., w as f32, h as f32],
        when: When::Always,
        primitive: Primitive::Rect {
            radius: l.radius * scale,
            color: color(l.background),
        },
    });
    for e in &l.elements {
        let area = [e.x, e.y, e.width, e.height].map(|v| v * scale);
        let when = match e.when {
            layout::When::Always => When::Always,
            layout::When::Recording => When::Recording,
            layout::When::Idle => When::Idle,
        };
        let primitive = match &e.kind {
            Kind::Rect { radius } => Primitive::Rect {
                radius: radius * scale,
                color: color(e.color),
            },
            Kind::Text {
                text,
                weight,
                align,
            } => Primitive::Text {
                template: text.clone(),
                weight: *weight,
                align: match align {
                    layout::Align::Left => Align::Left,
                    layout::Align::Center => Align::Center,
                    layout::Align::Right => Align::Right,
                },
                color: color(e.color).unwrap_or([1.; 4]),
            },
            Kind::Bar {
                value,
                max,
                track,
                radius,
            } => Primitive::Bar {
                key: value.clone(),
                max: *max,
                radius: radius * scale,
                track: color(*track),
                color: color(e.color),
            },
            Kind::Graph {
                seconds,
                max_ms,
                target_ms,
                stroke,
                fill,
                guide,
            } => Primitive::Graph {
                seconds: *seconds,
                max_ms: *max_ms,
                target_ms: *target_ms,
                stroke: stroke * scale,
                fill: color(*fill),
                guide: color(*guide),
                guide_width: scale.max(1.),
                color: color(e.color),
            },
        };
        steps.push(Step {
            area,
            when,
            primitive,
        });
    }
    Plan {
        size: [w, h],
        steps,
    }
}

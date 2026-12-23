use serde::Deserialize;
use std::io::{Error, Result};
use tiny_skia::Color;

#[derive(Deserialize, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    #[default]
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}
#[derive(Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}
#[derive(Deserialize, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum When {
    #[default]
    Always,
    Recording,
    Idle,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub schema: u32,
    pub size: [f32; 2],
    #[serde(default)]
    pub anchor: Anchor,
    #[serde(default = "margin")]
    pub margin: [f32; 2],
    #[serde(default = "one")]
    pub scale: f32,
    #[serde(default = "window")]
    pub window_s: f64,
    #[serde(default)]
    pub background: Paint,
    #[serde(default)]
    pub radius: f32,
    pub elements: Vec<Element>,
}
#[derive(Deserialize)]
pub struct Element {
    #[serde(flatten)]
    pub kind: Kind,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub color: Paint,
    #[serde(default)]
    pub when: When,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Kind {
    Text {
        text: String,
        #[serde(default = "weight")]
        weight: u16,
        #[serde(default)]
        align: Align,
    },
    Rect {
        #[serde(default)]
        radius: f32,
    },
    Bar {
        value: String,
        #[serde(default = "hundred")]
        max: f32,
        #[serde(default)]
        track: Paint,
        #[serde(default)]
        radius: f32,
    },
    Graph {
        #[serde(default = "seconds")]
        seconds: f32,
        #[serde(default)]
        max_ms: Option<f32>,
        #[serde(default)]
        target_ms: Option<f32>,
        #[serde(default = "stroke")]
        stroke: f32,
        #[serde(default)]
        fill: Paint,
        #[serde(default)]
        guide: Paint,
    },
}
fn margin() -> [f32; 2] {
    [24.; 2]
}
fn one() -> f32 {
    1.
}
fn window() -> f64 {
    60.
}
fn weight() -> u16 {
    500
}
fn hundred() -> f32 {
    100.
}
fn seconds() -> f32 {
    5.
}
fn stroke() -> f32 {
    1.5
}

/// "#RRGGBB", "#RRGGBBAA" or absent for nothing.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(try_from = "String")]
pub struct Paint(pub Option<Color>);
impl TryFrom<String> for Paint {
    type Error = String;
    fn try_from(s: String) -> std::result::Result<Self, String> {
        let hex = s
            .strip_prefix('#')
            .filter(|h| matches!(h.len(), 6 | 8) && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| format!("bad color {s:?}"))?;
        let v = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
        let a = if hex.len() == 8 { v(6) } else { 255 };
        Ok(Self(Some(Color::from_rgba8(v(0), v(2), v(4), a))))
    }
}

const BUILTIN: [(&str, &str); 3] = [
    ("compact", include_str!("../layouts/compact.json")),
    ("full", include_str!("../layouts/full.json")),
    (
        "mangohud-equivalent",
        include_str!("../layouts/mangohud-equivalent.json"),
    ),
];

impl Layout {
    pub fn builtin(name: &str) -> Option<&'static str> {
        BUILTIN.iter().find(|x| x.0 == name).map(|x| x.1)
    }
    pub fn parse(json: &str) -> Result<Self> {
        let l: Self = serde_json::from_str(json)?;
        let range = |v: f32, lo: f32, hi: f32| (lo..=hi).contains(&v);
        if l.schema != 1
            || !range(l.scale, 0.25, 4.)
            || !l.size.iter().all(|&v| range(v, 1., 4096.))
            || !l.margin.iter().all(|&v| range(v, 0., 4096.))
            || l.elements.len() > 256
        {
            return Err(Error::other(
                "invalid schema, size, margin, scale or element count",
            ));
        }
        for (i, e) in l.elements.iter().enumerate() {
            let shape = match &e.kind {
                Kind::Text { text, .. } => text.len() <= 512,
                Kind::Graph {
                    seconds,
                    stroke,
                    max_ms,
                    target_ms,
                    ..
                } => {
                    range(*seconds, 0.5, 60.)
                        && range(*stroke, 0.25, 32.)
                        && [max_ms, target_ms]
                            .into_iter()
                            .flatten()
                            .all(|&v| range(v, 0.01, 1e5))
                }
                Kind::Bar { max, radius, .. } => {
                    range(*max, 1e-3, 1e15) && range(*radius, 0., 4096.)
                }
                Kind::Rect { radius } => range(*radius, 0., 4096.),
            };
            if !shape
                || ![e.x, e.y].iter().all(|&v| range(v, -4096., 4096.))
                || ![e.width, e.height].iter().all(|&v| range(v, 0.1, 4096.))
            {
                return Err(Error::other(format!("element {i}: value out of range")));
            }
        }
        Ok(l)
    }
    /// Offset of the image inside the game surface.
    pub fn place(&self, scale: f32, image: [u32; 2], surface: [u32; 2]) -> [i32; 2] {
        let column = match self.anchor {
            Anchor::TopLeft | Anchor::Left | Anchor::BottomLeft => 0,
            Anchor::Top | Anchor::Center | Anchor::Bottom => 1,
            _ => 2,
        };
        let row = match self.anchor {
            Anchor::TopLeft | Anchor::Top | Anchor::TopRight => 0,
            Anchor::Left | Anchor::Center | Anchor::Right => 1,
            _ => 2,
        };
        let at = |side: i32, axis: usize| {
            let margin = (self.margin[axis] * scale).round() as i32;
            let free = surface[axis] as i32 - image[axis] as i32;
            [margin, free / 2, free - margin][side as usize].max(0)
        };
        [at(column, 0), at(row, 1)]
    }
}

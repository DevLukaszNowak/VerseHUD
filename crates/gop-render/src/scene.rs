use serde::Deserialize;
use serde_json::Value;
use std::{
    fs,
    io::{Error, Read, Result},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub schema: u32,
    pub size: [u32; 2],
    pub background: Background,
    #[serde(default)]
    pub system_fonts: bool,
    pub elements: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Background {
    Color(String),
    Image {
        file: String,
        #[serde(default)]
        fit: Fit,
    },
}
#[derive(Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    #[default]
    Contain,
    Cover,
}
#[derive(Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Rect,
    Line,
    Image,
    Bars,
    Frametime,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metric {
    pub key: String,
    pub label: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Element {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default = "one")]
    pub opacity: f64,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub fit: Fit,
    #[serde(default)]
    pub metrics: Vec<Metric>,
    #[serde(default)]
    pub max_ms: Option<f64>,
    #[serde(default)]
    pub target_ms: Option<f64>,
    #[serde(default)]
    pub style: Style,
}
fn yes() -> bool {
    true
}
fn one() -> f64 {
    1.
}
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    pub color: String,
    pub secondary: String,
    pub grid: String,
    pub series: String,
    pub series_b: String,
    pub marker: String,
    pub font: String,
    pub font_size: f64,
    pub weight: u16,
    pub align: Align,
    pub radius: f64,
    pub border: String,
    pub border_width: f64,
    pub stroke_width: f64,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            color: "#F2F6FA".into(),
            secondary: "#AAB6C5".into(),
            grid: "#2A3545".into(),
            series: "#1BAF7A".into(),
            series_b: "#4A7DE0".into(),
            marker: "#F2C260".into(),
            font: "Barlow Semi Condensed".into(),
            font_size: 24.,
            weight: 500,
            align: Align::Left,
            radius: 0.,
            border: "#2A3545".into(),
            border_width: 0.,
            stroke_width: 2.,
        }
    }
}
pub fn color(value: &str) -> bool {
    value == "transparent"
        || (value.len() == 7
            && value.starts_with('#')
            && value[1..].bytes().all(|b| b.is_ascii_hexdigit()))
}
pub fn size([w, h]: [u32; 2]) -> Result<()> {
    if w.min(h) == 0 || w.max(h) > 7680 || w as u64 * h as u64 > 7680 * 4320 {
        return Err(Error::other("size outside 8K limits"));
    }
    Ok(())
}
impl Element {
    fn validate(&self) -> Result<()> {
        let s = &self.style;
        if self.id.is_empty()
            || self.id.len() > 128
            || ![self.x, self.y, self.width, self.height]
                .iter()
                .all(|x| x.abs() <= 7680.)
            || (self.width.min(self.height) <= 0. && self.kind != Kind::Line)
            || !(0. ..=1.).contains(&self.opacity)
            || !(1..=1000).contains(&s.weight)
            || !(1. ..=7680.).contains(&s.font_size)
            || ![s.border_width, s.radius, s.stroke_width]
                .iter()
                .all(|x| (0. ..=7680.).contains(x))
        {
            return Err(Error::other("invalid id, geometry, opacity or style"));
        }
        if ![
            &s.color,
            &s.secondary,
            &s.grid,
            &s.series,
            &s.series_b,
            &s.marker,
            &s.border,
        ]
        .iter()
        .all(|v| color(v))
        {
            return Err(Error::other("expected #RRGGBB or transparent"));
        }
        if s.font.is_empty()
            || s.font.len() > 128
            || !s
                .font
                .chars()
                .all(|c| c.is_alphanumeric() || " -_".contains(c))
        {
            return Err(Error::other("invalid font family"));
        }
        if self.text.len() > 4096
            || (self.kind == Kind::Text && self.text.is_empty())
            || (self.kind == Kind::Image && self.file.is_empty())
            || (self.kind == Kind::Bars && !(1..=32).contains(&self.metrics.len()))
            || [self.target_ms, self.max_ms]
                .into_iter()
                .flatten()
                .any(|v| !(1e-6..=2e13).contains(&v))
        {
            return Err(Error::other("invalid text, file, metrics or chart scale"));
        }
        Ok(())
    }
}
pub fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    if !path.metadata()?.is_file() {
        return Err(Error::other("expected regular file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Error::other("file size limit exceeded"));
    }
    Ok(bytes)
}
pub fn load(path: &Path) -> Result<(Scene, Vec<Element>, PathBuf)> {
    let builtin = match path.to_str() {
        Some("benchmark-16x9") => Some(include_str!("../scenes/benchmark-16x9.json")),
        Some("frametime-16x9") => Some(include_str!("../scenes/frametime-16x9.json")),
        Some("compare-16x9") => Some(include_str!("../scenes/compare-16x9.json")),
        Some("vertical-9x16") => Some(include_str!("../scenes/vertical-9x16.json")),
        Some("lower-third") => Some(include_str!("../scenes/lower-third.json")),
        _ => None,
    };
    let mut scene: Scene = if let Some(json) = builtin {
        serde_json::from_str(json)?
    } else {
        serde_json::from_slice(&read(path, 1 << 20)?)?
    };
    if scene.schema != 1 || scene.elements.len() > 256 {
        return Err(Error::other("expected schema 1 and at most 256 elements"));
    }
    size(scene.size)?;
    let mut elements = Vec::new();
    for (i, v) in scene.elements.drain(..).enumerate() {
        let id = format!("element {i} ({})", v["id"].as_str().unwrap_or("?"));
        let e: Element =
            serde_json::from_value(v).map_err(|err| Error::other(format!("{id}: {err}")))?;
        e.validate()
            .map_err(|err| Error::other(format!("{id}: {err}")))?;
        if elements.iter().any(|other: &Element| other.id == e.id) {
            return Err(Error::other(format!("{id}: duplicate id")));
        }
        elements.push(e)
    }
    elements.sort_by_key(|e| e.order);
    Ok((
        scene,
        elements,
        path.parent().unwrap_or(Path::new(".")).to_owned(),
    ))
}

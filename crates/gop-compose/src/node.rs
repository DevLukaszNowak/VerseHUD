use crate::draw::Rgba;
use serde::Deserialize;

/// Visual properties a shared style may carry.
pub const STYLE_FIELDS: &[&str] = &[
    "color",
    "opacity",
    "weight",
    "font",
    "align",
    "fit",
    "stroke",
    "radius",
    "shadow",
    "track",
    "segments",
    "thickness",
    "cap",
    "fill",
    "guide",
    "gap",
    "padding",
    "motion",
    "width",
];
/// Properties a rule may change.
pub const DYNAMIC: &[&str] = &[
    "visible", "opacity", "scale", "x", "y", "color", "track", "text", "pulse",
];

pub fn style_applies(kind: &str, field: &str) -> bool {
    match field {
        "opacity" | "motion" => true,
        "color" => !matches!(kind, "group" | "instance" | "image" | "repeat"),
        "weight" | "font" | "align" => kind == "text",
        "fit" => kind == "text",
        "stroke" => matches!(kind, "rect" | "ellipse" | "container" | "graph"),
        "radius" => matches!(kind, "rect" | "container" | "bar"),
        "shadow" => matches!(kind, "rect" | "ellipse" | "container"),
        "track" | "segments" => matches!(kind, "bar" | "gauge"),
        "gap" => matches!(kind, "bar" | "gauge" | "container" | "repeat"),
        "thickness" | "cap" => kind == "gauge",
        "fill" | "guide" => kind == "graph",
        "padding" => kind == "container",
        "width" => kind == "line",
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Point {
    Fraction([f64; 2]),
    Named(Anchor),
}
impl Default for Point {
    fn default() -> Self {
        Self::Fraction([0.; 2])
    }
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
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
impl Point {
    pub fn xy(self) -> [f64; 2] {
        use Anchor::*;
        match self {
            Self::Fraction(p) => p,
            Self::Named(a) => match a {
                TopLeft => [0., 0.],
                Top => [0.5, 0.],
                TopRight => [1., 0.],
                Left => [0., 0.5],
                Center => [0.5, 0.5],
                Right => [1., 0.5],
                BottomLeft => [0., 1.],
                Bottom => [0.5, 1.],
                BottomRight => [1., 1.],
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Length {
    Fixed(f64),
    Auto(AutoWord),
    #[default]
    Unset,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum AutoWord {
    Auto,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(try_from = "String")]
pub struct Color(pub Rgba);
impl TryFrom<String> for Color {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        let hex = s
            .strip_prefix('#')
            .filter(|v| matches!(v.len(), 6 | 8) && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| format!("expected color #RRGGBB or #RRGGBBAA, got {s:?}"))?;
        let mut rgba = [1.; 4];
        for (i, c) in rgba.iter_mut().take(hex.len() / 2).enumerate() {
            *c = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap() as f32 / 255.;
        }
        Ok(Self(rgba))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Fill {
    Solid(Color),
    Gradient(Gradient),
}
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Gradient {
    pub gradient: GradientKind,
    #[serde(default)]
    pub angle: f32,
    pub stops: Vec<(f32, Color)>,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum GradientKind {
    Linear,
    Radial,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    pub color: Color,
    pub width: f32,
}
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Shadow {
    pub color: Color,
    #[serde(default)]
    pub offset: [f32; 2],
    #[serde(default)]
    pub blur: f32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Easing {
    Linear,
    In,
    #[default]
    Out,
    InOut,
}
impl Easing {
    pub fn at(self, x: f32) -> f32 {
        let x = x.clamp(0., 1.);
        match self {
            Self::Linear => x,
            Self::In => x * x * x,
            Self::Out => 1. - (1. - x).powi(3),
            Self::InOut if x < 0.5 => 4. * x * x * x,
            Self::InOut => 1. - (2. - 2. * x).powi(3) / 2.,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Fade,
    Slide,
    Scale,
}
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Presence {
    pub effect: Vec<Effect>,
    pub ms: u32,
    #[serde(default)]
    pub offset: [f32; 2],
    #[serde(default = "shrunk")]
    pub scale: f32,
    #[serde(default)]
    pub easing: Easing,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pulse {
    pub period_ms: u32,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default = "one")]
    pub scale: f32,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Motion {
    pub appear: Option<Presence>,
    pub disappear: Option<Presence>,
    pub pulse: Option<Pulse>,
    pub smooth_ms: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub enum Op {
    #[serde(rename = "<")]
    Below,
    #[serde(rename = "<=")]
    AtMost,
    #[serde(rename = ">")]
    Above,
    #[serde(rename = ">=")]
    AtLeast,
    #[serde(rename = "==")]
    Equal,
    #[serde(rename = "!=")]
    Differs,
    #[serde(rename = "missing")]
    Missing,
    #[serde(rename = "present")]
    Present,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Condition {
    All(All),
    Any(Any),
    Not(Not),
    Test(Test),
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct All {
    pub all: Vec<Condition>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Any {
    pub any: Vec<Condition>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Not {
    pub not: Box<Condition>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Test {
    pub key: String,
    pub op: Op,
    #[serde(default)]
    pub value: Operand,
    #[serde(default)]
    pub hysteresis: f64,
    #[serde(default)]
    pub for_ms: u32,
    #[serde(default)]
    pub release_ms: u32,
}
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Operand {
    Number(f64),
    Flag(bool),
    Text(String),
    #[default]
    None,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub when: Condition,
    pub set: Set,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub transition_ms: u32,
    #[serde(default)]
    pub easing: Easing,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Set {
    pub visible: Option<bool>,
    pub opacity: Option<f32>,
    pub scale: Option<f32>,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub color: Option<Fill>,
    pub track: Option<Fill>,
    pub text: Option<String>,
    pub pulse: Option<Pulse>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    #[default]
    Number,
    Duration,
    Bytes,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Format {
    pub key: String,
    #[serde(default)]
    pub decimals: u8,
    #[serde(default = "unit")]
    pub scale: f64,
    #[serde(default)]
    pub add: f64,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
    #[serde(default)]
    pub format: Style,
    #[serde(default = "dash")]
    pub missing: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Curve<T> {
    pub key: String,
    pub map: Vec<(f64, T)>,
    #[serde(default)]
    pub mode: CurveMode,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CurveMode {
    #[default]
    Linear,
    Step,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Bind {
    pub text: Option<Format>,
    pub opacity: Option<Curve<f32>>,
    pub scale: Option<Curve<f32>>,
    pub x: Option<Curve<f32>>,
    pub y: Option<Curve<f32>>,
    pub color: Option<Curve<Color>>,
    pub track: Option<Curve<Color>>,
}

/// A number written in the document or a key read from live data.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Source {
    Number(f64),
    Key(String),
    Scaled(Scaled),
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scaled {
    pub key: String,
    #[serde(default = "unit")]
    pub scale: f64,
    #[serde(default)]
    pub add: f64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum TextFit {
    #[default]
    Shrink,
    None,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ImageFit {
    #[default]
    Contain,
    Cover,
    Fill,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    #[default]
    Right,
    Left,
    Up,
    Down,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum LineDirection {
    #[default]
    Horizontal,
    Vertical,
    Down,
    Up,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Cap {
    #[default]
    Butt,
    Round,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum GraphKind {
    #[default]
    Line,
    Area,
    Bars,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Row,
    #[default]
    Column,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Pack {
    #[default]
    Start,
    Center,
    End,
    Between,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Cross {
    #[default]
    Start,
    Center,
    End,
    Stretch,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum InstanceFit {
    #[default]
    Layout,
    Scale,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Flow {
    #[default]
    Auto,
    Absolute,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Common {
    pub anchor: Point,
    pub pivot: Option<Point>,
    pub offset: [f64; 2],
    pub size: [Length; 2],
    pub stretch: [Option<[f64; 2]>; 2],
    pub aspect: Option<f64>,
    pub z: i32,
    pub opacity: f32,
    pub visible: bool,
    pub scale: f32,
    pub flow: Flow,
    pub grow: f64,
    pub bind: Bind,
    pub rules: Vec<Rule>,
    pub motion: Motion,
}
impl Default for Common {
    fn default() -> Self {
        Self {
            anchor: Point::default(),
            pivot: None,
            offset: [0.; 2],
            size: [Length::Unset; 2],
            stretch: [None; 2],
            aspect: None,
            z: 0,
            opacity: 1.,
            visible: true,
            scale: 1.,
            flow: Flow::Auto,
            grow: 0.,
            bind: Bind::default(),
            rules: vec![],
            motion: Motion::default(),
        }
    }
}
pub const COMMON: &[&str] = &[
    "anchor", "pivot", "offset", "size", "stretch", "aspect", "z", "opacity", "visible", "scale",
    "flow", "grow", "bind", "rules", "motion",
];

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Kind {
    Text {
        #[serde(default, deserialize_with = "written")]
        text: Option<String>,
        #[serde(default = "white")]
        color: Color,
        #[serde(default = "regular")]
        weight: u16,
        font: Option<String>,
        #[serde(default)]
        align: Align,
        #[serde(default)]
        fit: TextFit,
    },
    Icon {
        icon: Option<String>,
        path: Option<String>,
        view: Option<[f32; 2]>,
        #[serde(default = "white")]
        color: Color,
    },
    Image {
        asset: String,
        #[serde(default)]
        fit: ImageFit,
    },
    Rect {
        color: Option<Fill>,
        stroke: Option<Stroke>,
        #[serde(default)]
        radius: f32,
        shadow: Option<Shadow>,
    },
    Ellipse {
        color: Option<Fill>,
        stroke: Option<Stroke>,
        shadow: Option<Shadow>,
    },
    Line {
        #[serde(default = "white")]
        color: Color,
        #[serde(default = "thin")]
        width: f32,
        #[serde(default)]
        direction: LineDirection,
    },
    Bar {
        value: Source,
        #[serde(default = "zero_source")]
        min: Source,
        #[serde(default = "hundred")]
        max: Source,
        color: Fill,
        track: Option<Fill>,
        #[serde(default)]
        radius: f32,
        #[serde(default)]
        direction: Side,
        #[serde(default)]
        segments: u32,
        #[serde(default)]
        gap: f32,
    },
    Gauge {
        value: Source,
        #[serde(default = "zero_source")]
        min: Source,
        #[serde(default = "hundred")]
        max: Source,
        color: Color,
        track: Option<Color>,
        #[serde(default = "thick")]
        thickness: f32,
        #[serde(default = "left_down")]
        start: f32,
        #[serde(default = "three_quarters")]
        sweep: f32,
        #[serde(default)]
        segments: u32,
        #[serde(default)]
        gap: f32,
        #[serde(default)]
        cap: Cap,
    },
    Graph {
        #[serde(default = "frames")]
        source: String,
        #[serde(default)]
        kind: GraphKind,
        #[serde(default = "five")]
        seconds: f32,
        #[serde(default)]
        min: f32,
        max: Option<f32>,
        target: Option<f32>,
        #[serde(default = "white")]
        color: Color,
        fill: Option<Fill>,
        guide: Option<Color>,
        #[serde(default = "line_width")]
        stroke: f32,
    },
    Group {},
    Instance {
        base: [f64; 2],
        #[serde(default)]
        fit: InstanceFit,
    },
    Container {
        #[serde(default)]
        direction: Direction,
        #[serde(default)]
        gap: f64,
        #[serde(default)]
        padding: Padding,
        #[serde(default)]
        align: Cross,
        #[serde(default)]
        justify: Pack,
        color: Option<Fill>,
        stroke: Option<Stroke>,
        #[serde(default)]
        radius: f32,
        shadow: Option<Shadow>,
    },
    Repeat {
        #[serde(default)]
        direction: Direction,
        #[serde(default)]
        gap: f64,
    },
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(untagged)]
pub enum Padding {
    All(f64),
    Axes([f64; 2]),
    Sides([f64; 4]),
}
impl Default for Padding {
    fn default() -> Self {
        Self::All(0.)
    }
}
impl Padding {
    /// left, top, right, bottom
    pub fn sides(self) -> [f64; 4] {
        match self {
            Self::All(v) => [v; 4],
            Self::Axes([x, y]) => [x, y, x, y],
            Self::Sides(s) => s,
        }
    }
}

/// Text or a number handed over by a component parameter, shown with up to two decimals.
fn written<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        Text(String),
        Number(f64),
    }
    Ok(Option::<Written>::deserialize(d)?.map(|w| match w {
        Written::Text(s) => s,
        Written::Number(n) => {
            let s = format!("{n:.2}");
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
    }))
}
fn white() -> Color {
    Color([1.; 4])
}
fn regular() -> u16 {
    500
}
fn thin() -> f32 {
    1.
}
fn one() -> f32 {
    1.
}
fn unit() -> f64 {
    1.
}
fn shrunk() -> f32 {
    0.9
}
fn dash() -> String {
    "–".into()
}
fn zero_source() -> Source {
    Source::Number(0.)
}
fn hundred() -> Source {
    Source::Number(100.)
}
fn thick() -> f32 {
    8.
}
fn left_down() -> f32 {
    135.
}
fn three_quarters() -> f32 {
    270.
}
fn frames() -> String {
    "frames".into()
}
fn five() -> f32 {
    5.
}
fn line_width() -> f32 {
    1.5
}

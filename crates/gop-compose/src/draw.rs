use crate::node::{Align, Cap, GradientKind, ImageFit};

pub type Area = [f32; 4];
pub type Rgba = [f32; 4];

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Solid(Rgba),
    Gradient {
        kind: GradientKind,
        angle: f32,
        stops: Vec<(f32, Rgba)>,
    },
}
impl Paint {
    pub fn visible(&self) -> bool {
        match self {
            Self::Solid(c) => c[3] > 0.,
            Self::Gradient { stops, .. } => stops.iter().any(|s| s.1[3] > 0.),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Everything up to the matching End is composed first, then faded once.
    Begin(f32),
    End,
    Shadow {
        area: Area,
        radius: f32,
        ellipse: bool,
        color: Rgba,
        blur: f32,
    },
    Rect {
        area: Area,
        /// Box the gradient spans, so a half-full bar keeps the colors of the full one.
        shade: Area,
        radius: f32,
        fill: Paint,
    },
    Ellipse {
        area: Area,
        fill: Paint,
    },
    Border {
        area: Area,
        radius: f32,
        ellipse: bool,
        color: Rgba,
        width: f32,
    },
    Line {
        from: [f32; 2],
        to: [f32; 2],
        color: Rgba,
        width: f32,
    },
    Arc {
        area: Area,
        thickness: f32,
        start: f32,
        sweep: f32,
        color: Rgba,
        cap: Cap,
    },
    Icon {
        area: Area,
        view: [f32; 2],
        path: String,
        color: Rgba,
    },
    Image {
        area: Area,
        asset: String,
        fit: ImageFit,
    },
    Text {
        area: Area,
        text: String,
        weight: u16,
        font: Option<String>,
        align: Align,
        shrink: bool,
        color: Rgba,
    },
    Graph {
        area: Area,
        graph: Graph,
    },
}

impl Op {
    /// Extent of everything the operation can touch, text excluded.
    pub fn extent(&self) -> Option<Area> {
        let grow = |[x, y, w, h]: Area, d: f32| [x - d, y - d, w + 2. * d, h + 2. * d];
        Some(match self {
            Self::Shadow { area, blur, .. } => grow(*area, blur.ceil() + 1.),
            Self::Rect { area, .. }
            | Self::Ellipse { area, .. }
            | Self::Icon { area, .. }
            | Self::Image { area, .. }
            | Self::Text { area, .. } => *area,
            // one more pixel, thin strokes vanish on the very edge of a picture
            Self::Border { area, width, .. } => grow(*area, width / 2. + 1.),
            Self::Line {
                from, to, width, ..
            } => {
                let [x, y] = [from[0].min(to[0]), from[1].min(to[1])];
                let area = [x, y, (from[0] - to[0]).abs(), (from[1] - to[1]).abs()];
                grow(area, width / 2. + 1.)
            }
            Self::Graph { area, graph } => grow(*area, graph.stroke / 2. + 1.),
            Self::Arc { area, .. } => grow(*area, 1.),
            Self::Begin(_) | Self::End => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Graph {
    /// Lowest and highest value per column, columns with a zero maximum are empty.
    pub bins: Vec<(f32, f32)>,
    pub max: f32,
    pub stroke: f32,
    pub color: Option<Rgba>,
    pub fill: Option<Paint>,
}

use crate::{
    draw::{Area, Rgba},
    node::Align,
};

#[derive(Clone, Copy, PartialEq, Default)]
pub enum When {
    #[default]
    Always,
    Recording,
    Idle,
}

/// Layouts of schema 1, evaluated exactly as version 0.3.0 did.
pub struct Plan {
    pub size: [u32; 2],
    pub steps: Vec<Step>,
}
pub struct Step {
    pub area: Area,
    pub when: When,
    pub primitive: Primitive,
}
pub enum Primitive {
    Rect {
        radius: f32,
        color: Option<Rgba>,
    },
    Text {
        template: String,
        weight: u16,
        align: Align,
        color: Rgba,
    },
    Bar {
        key: String,
        max: f32,
        radius: f32,
        track: Option<Rgba>,
        color: Option<Rgba>,
    },
    Graph {
        seconds: f32,
        max_ms: Option<f32>,
        target_ms: Option<f32>,
        guide: Option<Rgba>,
        guide_width: f32,
        stroke: f32,
        color: Option<Rgba>,
        fill: Option<Rgba>,
    },
}

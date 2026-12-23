//! Geometry helpers for dragging and arranging. They know nothing about documents.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub at: [f64; 2],
    pub size: [f64; 2],
}
impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self {
            at: [x, y],
            size: [w, h],
        }
    }
    fn end(&self, axis: usize) -> f64 {
        self.at[axis] + self.size[axis]
    }
    /// Start, middle and end.
    fn marks(&self, axis: usize) -> [f64; 3] {
        [
            self.at[axis],
            self.at[axis] + self.size[axis] / 2.,
            self.end(axis),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Grid,
    Guide,
    Canvas,
    Object,
    Gap,
}
/// A line to show: `axis` 0 is a vertical line at x, 1 a horizontal line at y.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub axis: usize,
    pub at: f64,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Targets<'a> {
    pub canvas: [f64; 2],
    pub grid: Option<f64>,
    pub guides: [&'a [f64]; 2],
    pub others: &'a [Rect],
}

/// Moves a rectangle by at most `tolerance` per axis onto the nearest line.
pub fn snap(moving: Rect, targets: &Targets, tolerance: f64) -> (Rect, Vec<Line>) {
    let mut out = moving;
    let mut lines = vec![];
    for axis in 0..2 {
        // distance to move, rank of the target, line
        let mut best: Option<(f64, u8, Line)> = None;
        let mut offer = |by: f64, rank: u8, at: f64, kind: Kind| {
            let nearer = best.is_none_or(|(had, r, _)| {
                (by.abs(), rank) < (had.abs(), r) && (by.abs() - had.abs()).abs() > 1e-9
                    || ((by.abs() - had.abs()).abs() <= 1e-9 && rank < r)
            });
            if by.abs() <= tolerance && nearer {
                best = Some((by, rank, Line { axis, at, kind }));
            }
        };
        let marks = moving.marks(axis);
        for m in marks {
            for &g in targets.guides[axis] {
                offer(g - m, 0, g, Kind::Guide);
            }
        }
        let canvas = Rect {
            at: [0.; 2],
            size: targets.canvas,
        };
        for (m, c) in marks.into_iter().zip(canvas.marks(axis)) {
            offer(c - m, 1, c, Kind::Canvas);
        }
        for other in targets.others {
            for (i, o) in other.marks(axis).into_iter().enumerate() {
                for (k, m) in marks.into_iter().enumerate() {
                    // a middle only meets a middle
                    if (i == 1) == (k == 1) {
                        offer(o - m, 2, o, Kind::Object);
                    }
                }
            }
        }
        let cross = 1 - axis;
        let mut row: Vec<_> = targets
            .others
            .iter()
            .filter(|o| o.at[cross] < moving.end(cross) && o.end(cross) > moving.at[cross])
            .collect();
        row.sort_by(|a, b| a.at[axis].total_cmp(&b.at[axis]));
        for pair in row.windows(2) {
            let gap = pair[1].at[axis] - pair[0].end(axis);
            if gap >= 0. {
                let after = pair[1].end(axis) + gap;
                offer(after - moving.at[axis], 3, after, Kind::Gap);
                let before = pair[0].at[axis] - gap;
                offer(before - moving.end(axis), 3, before, Kind::Gap);
            }
            let middle = (pair[0].end(axis) + pair[1].at[axis] - moving.size[axis]) / 2.;
            if gap > moving.size[axis] {
                offer(middle - moving.at[axis], 3, middle, Kind::Gap);
            }
        }
        if let Some(step) = targets.grid.filter(|g| *g > 0.) {
            let at = (moving.at[axis] / step).round() * step;
            offer(at - moving.at[axis], 4, at, Kind::Grid);
        }
        if let Some((by, _, line)) = best {
            out.at[axis] += by;
            lines.push(line);
        }
    }
    (out, lines)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Start,
    Middle,
    End,
}

/// Aligns rectangles to their common bounds. Axis 0 is horizontal.
pub fn align(rects: &mut [Rect], axis: usize, edge: Edge) {
    let lo = rects.iter().map(|r| r.at[axis]).fold(f64::MAX, f64::min);
    let hi = rects.iter().map(|r| r.end(axis)).fold(f64::MIN, f64::max);
    for r in rects {
        r.at[axis] = match edge {
            Edge::Start => lo,
            Edge::Middle => (lo + hi - r.size[axis]) / 2.,
            Edge::End => hi - r.size[axis],
        };
    }
}

/// Equal gaps between neighbours, the outermost rectangles stay.
pub fn distribute(rects: &mut [Rect], axis: usize) {
    if rects.len() < 3 {
        return;
    }
    let mut order: Vec<_> = (0..rects.len()).collect();
    order.sort_by(|&a, &b| rects[a].at[axis].total_cmp(&rects[b].at[axis]));
    let first = rects[order[0]].at[axis];
    let last = rects.iter().map(|r| r.end(axis)).fold(f64::MIN, f64::max);
    let used: f64 = rects.iter().map(|r| r.size[axis]).sum();
    let gap = (last - first - used) / (rects.len() - 1) as f64;
    let mut pen = first;
    for i in order {
        rects[i].at[axis] = pen;
        pen += rects[i].size[axis] + gap;
    }
}

/// Drags a side or corner, `handle` holds -1, 0 or 1 per axis. The opposite side stays.
pub fn resize(r: Rect, handle: [i8; 2], by: [f64; 2], keep_ratio: bool, smallest: f64) -> Rect {
    let mut size: [f64; 2] =
        std::array::from_fn(|i| (r.size[i] + by[i] * f64::from(handle[i])).max(smallest));
    if keep_ratio {
        let k = match handle {
            [0, _] => size[1] / r.size[1],
            [_, 0] => size[0] / r.size[0],
            _ => (size[0] / r.size[0]).max(size[1] / r.size[1]),
        };
        let least = smallest / r.size[0].min(r.size[1]);
        size = r.size.map(|v| v * k.max(least));
    }
    let at = std::array::from_fn(|i| match handle[i] {
        -1 => r.end(i) - size[i],
        1 => r.at[i],
        _ => r.at[i] + (r.size[i] - size[i]) / 2.,
    });
    Rect { at, size }
}

/// Offset and size that put a node at `wanted` inside `parent`, both in screen units.
pub fn place(
    wanted: Rect,
    parent: Rect,
    anchor: [f64; 2],
    pivot: [f64; 2],
    scale: f64,
) -> ([f64; 2], [f64; 2]) {
    let offset = std::array::from_fn(|i| {
        let start = wanted.at[i] - parent.at[i];
        (start - anchor[i] * parent.size[i] + pivot[i] * wanted.size[i]) / scale
    });
    (offset, wanted.size.map(|v| v / scale))
}

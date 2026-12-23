use crate::{
    raster::{join, pixels},
    Renderer, Values,
};
use gop_compose::{
    document::{Document, Tables},
    draw::{Area, Op},
    scene::{Scene, State},
};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Error, Result},
};
use tiny_skia::Pixmap;

pub type Frames = VecDeque<(u64, u64)>;

/// What one picture may cost.
#[derive(Clone, Copy)]
pub struct Limits {
    pub pixels: u64,
    pub side: u32,
    pub painted: f64,
}
impl Limits {
    /// The single image slot shared with the game.
    pub const GAME: Self = Self {
        pixels: 1 << 20,
        side: 4096,
        painted: 16777216.,
    };
    pub const EXPORT: Self = Self {
        pixels: 7680 * 4320,
        side: 7680,
        painted: 1e9,
    };
}

pub struct Cost {
    pub size: [u32; 2],
    pub painted: f64,
    pub objects: usize,
}

/// Plays one composition: feeds it with measurements and draws it only when it looks different.
pub struct Player {
    scene: Scene,
    state: State,
    surface: [u32; 2],
    place: ([i32; 2], [u32; 2]),
    limits: Limits,
    last: Option<Vec<Op>>,
}

impl Player {
    pub fn new(doc: &Document, tables: &Tables, animate: bool, limits: Limits) -> Result<Self> {
        let scene = doc.scene(tables).map_err(Error::other)?;
        let state = State::new(&scene, animate);
        Ok(Self {
            scene,
            state,
            surface: [0; 2],
            place: ([0; 2], [1; 2]),
            limits,
            last: None,
        })
    }

    /// Loads the assets the composition uses. The renderer keeps the ones of the last project only.
    pub fn assets(&self, r: &mut Renderer, files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
        r.clear_assets();
        for id in self.scene.images().chain(self.scene.fonts()) {
            if r.has_image(id) || r.has_font(id) {
                continue;
            }
            let bytes = files
                .get(id)
                .ok_or_else(|| Error::other(format!("missing asset {id}")))?;
            r.load_asset(id, bytes)?;
        }
        if let Some(id) = self.scene.images().find(|id| !r.has_image(id)) {
            return Err(Error::other(format!("asset {id} is not an image")));
        }
        if let Some(id) = self.scene.fonts().find(|id| !r.has_font(id)) {
            return Err(Error::other(format!("asset {id} is not a font")));
        }
        Ok(())
    }

    pub fn warnings(&self) -> &[String] {
        &self.scene.warnings
    }
    pub fn animate(&mut self, on: bool) {
        self.state.animate(&self.scene, on);
        self.last = None;
    }
    pub fn feed(&mut self, t: u64, values: &Values) {
        self.state.feed(&self.scene, t, values)
    }
    pub fn moving(&self, t: u64) -> bool {
        self.state.moving(t)
    }

    /// Fixes the picture area for a surface size, or tells why the composition is too expensive.
    pub fn resize(
        &mut self,
        r: &Renderer,
        surface: [u32; 2],
        now: u64,
        frames: &Frames,
    ) -> Result<Cost> {
        let measure = |s: &str, w: u16, f: Option<&str>, h: f32| r.measure(s, w, f, h);
        let view = self.state.view(&self.scene, frames, now, &measure);
        let reserve = view.reserve(surface);
        let ops = view.draw(surface);
        let mut area: Option<Area> = None;
        for a in reserve
            .areas
            .into_iter()
            .chain(ops.iter().filter_map(|o| r.reach(o)))
        {
            area = join(area, a);
        }
        let place = area
            .and_then(|a| pixels(a, surface))
            .unwrap_or(([0; 2], [1; 2]));
        self.fits(place.1)?;
        if reserve.painted > self.limits.painted {
            return Err(Error::other(format!(
                "composition paints {:.0} pixels per frame, limit {:.0}",
                reserve.painted, self.limits.painted
            )));
        }
        self.place = place;
        self.surface = surface;
        self.last = None;
        Ok(Cost {
            size: place.1,
            painted: reserve.painted,
            objects: self.scene.len(),
        })
    }

    /// Where every visible object is on a surface of this size.
    pub fn bounds(
        &mut self,
        r: &Renderer,
        surface: [u32; 2],
        now: u64,
        frames: &Frames,
    ) -> Vec<(String, Area)> {
        let measure = |s: &str, w: u16, f: Option<&str>, h: f32| r.measure(s, w, f, h);
        let view = self.state.view(&self.scene, frames, now, &measure);
        let found = view.bounds(surface).into_iter();
        found.map(|(id, a)| (id.to_owned(), a)).collect()
    }

    /// The reserved area is a forecast. Whatever leaves it enlarges the picture while the limits allow.
    fn grow(&mut self, r: &Renderer, ops: &[Op]) {
        let area = ops.iter().filter_map(|o| r.reach(o)).fold(None, join);
        let Some((at, size)) = area.and_then(|a| pixels(a, self.surface)) else {
            return;
        };
        let (had, room) = self.place;
        let low: [i32; 2] = std::array::from_fn(|i| at[i].min(had[i]));
        let high: [i32; 2] =
            std::array::from_fn(|i| (at[i] + size[i] as i32).max(had[i] + room[i] as i32));
        let place = (low, std::array::from_fn(|i| (high[i] - low[i]) as u32));
        if place != self.place && self.fits(place.1).is_ok() {
            self.place = place;
        }
    }

    fn fits(&self, [w, h]: [u32; 2]) -> Result<()> {
        let count = w as u64 * h as u64;
        if count > self.limits.pixels || w.max(h) > self.limits.side {
            return Err(Error::other(format!(
                "GOPHUD01: {w}x{h}, {count} pixels exceeds {} per side or {} pixels",
                self.limits.side, self.limits.pixels
            )));
        }
        Ok(())
    }

    /// None when the picture is the same as the one drawn before.
    pub fn frame<'r>(
        &mut self,
        r: &'r mut Renderer,
        now: u64,
        frames: &Frames,
    ) -> Option<([i32; 2], &'r Pixmap)> {
        let ops = {
            let measure = |s: &str, w: u16, f: Option<&str>, h: f32| r.measure(s, w, f, h);
            let view = self.state.view(&self.scene, frames, now, &measure);
            view.draw(self.surface)
        };
        if self.last.as_ref() == Some(&ops) {
            return None;
        }
        self.grow(r, &ops);
        let (at, size) = self.place;
        r.execute(&ops, at, size);
        self.last = Some(ops);
        Some((at, &r.canvas))
    }

    /// Whole surface, for exports.
    pub fn full<'r>(&mut self, r: &'r mut Renderer, now: u64, frames: &Frames) -> &'r Pixmap {
        self.place = ([0; 2], self.surface);
        self.last = None;
        self.frame(r, now, frames);
        &r.canvas
    }
    pub fn repeat(&mut self) {
        self.last = None
    }
}

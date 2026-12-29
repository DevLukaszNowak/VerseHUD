pub mod compat;
pub mod layout;
pub mod live;
pub mod player;
mod raster;

pub use gop_compose::{data::Values, eval::expand};
use layout::Layout;
use live::Live;
pub use raster::Renderer;
pub use tiny_skia::Pixmap;

impl Renderer {
    pub fn draw(&mut self, l: &Layout, scale: f32, v: &Values, live: &Live, now: u64) -> &Pixmap {
        let plan = compat::plan(l, scale);
        self.plan(&plan, v, live, now)
    }
}

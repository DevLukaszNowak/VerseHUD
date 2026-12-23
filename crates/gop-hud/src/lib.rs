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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn templates() {
        let mut v = Values::default();
        v.numbers.insert("fps".into(), 71.96);
        v.numbers.insert("ram".into(), 1610612736.);
        assert_eq!(
            expand("{fps} {fps:.1} {ram:GiB} {gpu.load}%", &v),
            "72 72.0 1.5 –%"
        );
    }
    #[test]
    fn builtin_layouts_draw() {
        let mut r = Renderer::new().unwrap();
        for name in ["compact", "full", "mangohud-equivalent"] {
            let l = Layout::parse(Layout::builtin(name).unwrap()).unwrap();
            for scale in [0.75, 1., 4.] {
                let image = r.draw(&l, scale, &Values::default(), &Live::new(60.), 0);
                assert!(
                    image.data().len() <= 4 << 20 && image.pixels().iter().any(|p| p.alpha() > 0)
                );
            }
        }
        assert!(Layout::parse(r#"{"schema":1,"size":[1,1],"elements":[],"x":1}"#).is_err());
    }
}

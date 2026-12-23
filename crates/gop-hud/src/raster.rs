use crate::{live::Live, Values};
use fontdue::{Font, FontSettings, Metrics};
use gop_compose::{
    data::Data,
    draw::{Area, Graph, Op, Paint, Rgba},
    node::{Align, Cap, GradientKind, ImageFit},
    plan::Plan,
};
use std::{
    collections::{hash_map::Entry, HashMap},
    io::{Error, Result},
    panic::{catch_unwind, AssertUnwindSafe},
};
use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Path,
    PathBuilder, Pixmap, PixmapPaint, Point, PremultipliedColorU8, RadialGradient, Rect, Shader,
    SpreadMode, Stroke, Transform,
};

const FONTS: [&[u8]; 3] = [
    include_bytes!("../../gop-render/fonts/Barlow-500.ttf"),
    include_bytes!("../../gop-render/fonts/Barlow-600.ttf"),
    include_bytes!("../../gop-render/fonts/Barlow-700.ttf"),
];
// cap height of the embedded family
const CAPITAL: f32 = 0.7;
const MAX_FONT: usize = 8 << 20;
const MAX_IMAGE: usize = 16 << 20;

struct Face {
    font: Font,
    capital: f32,
}

/// Executes draw operations. Holds every cache that survives between frames.
pub struct Renderer {
    faces: Vec<Face>,
    named: HashMap<String, usize>,
    images: HashMap<String, Pixmap>,
    resized: HashMap<(String, u32, u32), Pixmap>,
    shadows: HashMap<[u32; 9], Pixmap>,
    icons: HashMap<String, Option<Path>>,
    glyphs: HashMap<(usize, char, u32), (Metrics, Vec<u8>)>,
    pub(crate) canvas: Pixmap,
    pub(crate) peak_ms: f32,
}

fn color([r, g, b, a]: Rgba) -> Color {
    let v = |v: f32| v.clamp(0., 1.);
    Color::from_rgba(v(r), v(g), v(b), v(a)).unwrap_or(Color::TRANSPARENT)
}

struct TextLayout {
    font: usize,
    px: f32,
    pen: f32,
    baseline: i32,
}

fn paint(color: Color) -> tiny_skia::Paint<'static> {
    let mut p = tiny_skia::Paint::default();
    p.set_color(color);
    p
}
fn shade(fill: &Paint, [x, y, w, h]: Area) -> tiny_skia::Paint<'static> {
    let (kind, angle, stops) = match fill {
        Paint::Solid(c) => return paint(color(*c)),
        Paint::Gradient { kind, angle, stops } => (kind, angle, stops),
    };
    let points: Vec<_> = stops
        .iter()
        .map(|(at, c)| GradientStop::new(*at, color(*c)))
        .collect();
    let center = Point::from_xy(x + w / 2., y + h / 2.);
    let shader = match kind {
        GradientKind::Linear => {
            let (sin, cos) = angle.to_radians().sin_cos();
            let half = (w * cos.abs() + h * sin.abs()) / 2.;
            let d = Point::from_xy(cos * half, sin * half);
            LinearGradient::new(
                center - d,
                center + d,
                points,
                SpreadMode::Pad,
                Transform::identity(),
            )
        }
        GradientKind::Radial => {
            let radius = w.max(h) / 2.;
            RadialGradient::new(
                center,
                0.,
                center,
                radius,
                points,
                SpreadMode::Pad,
                Transform::identity(),
            )
        }
    };
    tiny_skia::Paint {
        shader: shader.unwrap_or(Shader::SolidColor(color(stops[0].1))),
        ..tiny_skia::Paint::default()
    }
}
fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.).min(h / 2.);
    let mut p = PathBuilder::new();
    if r <= 0. {
        p.push_rect(Rect::from_xywh(x, y, w, h)?);
        return p.finish();
    }
    let k = r * 0.44771525;
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - k, y, x + w, y + k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.cubic_to(x + k, y + h, x, y + h - k, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + k, x + k, y, x + r, y);
    p.close();
    p.finish()
}

fn shape(area: Area, radius: f32, ellipse: bool) -> Option<Path> {
    let [x, y, w, h] = area;
    if ellipse {
        Rect::from_xywh(x, y, w, h).and_then(PathBuilder::from_oval)
    } else {
        rounded(x, y, w, h, radius)
    }
}

fn arc([x, y, side, _]: Area, inset: f32, start: f32, sweep: f32) -> Option<Path> {
    let r = side / 2. - inset;
    if r <= 0. {
        return None;
    }
    let center = [x + side / 2., y + side / 2.];
    let steps = (sweep.abs() / 45.).ceil().max(1.);
    let step = (sweep / steps).to_radians();
    let k = 4. / 3. * (step / 4.).tan() * r;
    let mut p = PathBuilder::new();
    let at = |a: f32| {
        let (sin, cos) = a.sin_cos();
        (
            [center[0] + r * cos, center[1] + r * sin],
            [-sin * k, cos * k],
        )
    };
    let mut angle = start.to_radians();
    let ([px, py], _) = at(angle);
    p.move_to(px, py);
    for _ in 0..steps as usize {
        let (a, da) = at(angle);
        angle += step;
        let (b, db) = at(angle);
        p.cubic_to(
            a[0] + da[0],
            a[1] + da[1],
            b[0] - db[0],
            b[1] - db[1],
            b[0],
            b[1],
        );
    }
    p.finish()
}

/// Outline in absolute M, L, H, V, C, Q and Z commands.
fn outline(s: &str) -> Option<Path> {
    let mut p = PathBuilder::new();
    let mut at = [0f32; 2];
    let mut rest = s.trim_start();
    let mut command = None;
    let mut started = false;
    while !rest.is_empty() {
        let first = rest.chars().next()?;
        if first.is_ascii_alphabetic() {
            command = Some(first);
            rest = rest[1..].trim_start();
            if first == 'Z' {
                p.close();
                command = None;
                continue;
            }
        }
        let command = command?;
        let count = match command {
            'M' | 'L' => 2,
            'H' | 'V' => 1,
            'Q' => 4,
            'C' => 6,
            _ => return None,
        };
        let mut v = [0f32; 6];
        for n in &mut v[..count] {
            rest = rest.trim_start_matches([' ', ',', '\n', '\t']);
            let end = rest
                .char_indices()
                .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (c == '-' && i == 0)))
                .map_or(rest.len(), |(i, _)| i);
            *n = rest[..end].parse().ok().filter(|v: &f32| v.abs() < 1e5)?;
            rest = &rest[end..];
        }
        rest = rest.trim_start_matches([' ', ',', '\n', '\t']);
        if !started && command != 'M' {
            return None;
        }
        started = true;
        match command {
            'M' => {
                at = [v[0], v[1]];
                p.move_to(at[0], at[1])
            }
            'H' => {
                at[0] = v[0];
                p.line_to(at[0], at[1])
            }
            'V' => {
                at[1] = v[0];
                p.line_to(at[0], at[1])
            }
            'L' => {
                at = [v[0], v[1]];
                p.line_to(at[0], at[1])
            }
            'Q' => {
                at = [v[2], v[3]];
                p.quad_to(v[0], v[1], v[2], v[3])
            }
            _ => {
                at = [v[4], v[5]];
                p.cubic_to(v[0], v[1], v[2], v[3], v[4], v[5])
            }
        }
    }
    p.finish()
}

fn blur(p: &mut Pixmap, radius: usize) {
    let (w, h) = (p.width() as usize, p.height() as usize);
    let mut alpha: Vec<u8> = p.pixels().iter().map(|p| p.alpha()).collect();
    let mut line = vec![0u8; w.max(h)];
    let window = 2 * radius as u32 + 1;
    let mut pass = |alpha: &mut [u8], start: usize, stride: usize, n: usize| {
        for (i, v) in line[..n].iter_mut().enumerate() {
            *v = alpha[start + i * stride]
        }
        let mut sum: u32 = line[..n.min(radius)].iter().map(|v| *v as u32).sum();
        for i in 0..n {
            if i + radius < n {
                sum += line[i + radius] as u32
            }
            alpha[start + i * stride] = ((sum + window / 2) / window) as u8;
            if i >= radius {
                sum -= line[i - radius] as u32
            }
        }
    };
    for _ in 0..3 {
        for y in 0..h {
            pass(&mut alpha, y * w, 1, w)
        }
        for x in 0..w {
            pass(&mut alpha, x, w, h)
        }
    }
    for (p, a) in p.pixels_mut().iter_mut().zip(alpha) {
        *p = PremultipliedColorU8::from_rgba(a, a, a, a).unwrap()
    }
}

fn jpeg(bytes: &[u8]) -> Option<Pixmap> {
    use zune_jpeg::{
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
        JpegDecoder,
    };
    if bytes.len() > MAX_IMAGE {
        return None;
    }
    let options = DecoderOptions::new_safe()
        .set_max_width(4096)
        .set_max_height(4096)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let data = decoder.decode().ok()?;
    let (w, h) = decoder.dimensions()?;
    let size = tiny_skia::IntSize::from_wh(w as u32, h as u32)?;
    Pixmap::from_vec(data, size)
}

pub(crate) fn join(a: Option<Area>, b: Area) -> Option<Area> {
    let Some(a) = a else { return Some(b) };
    let [x, y] = [a[0].min(b[0]), a[1].min(b[1])];
    let right = (a[0] + a[2]).max(b[0] + b[2]);
    let bottom = (a[1] + a[3]).max(b[1] + b[3]);
    Some([x, y, right - x, bottom - y])
}

/// Whole pixels covering an area, cut to the surface. None when nothing is left.
pub(crate) fn pixels(area: Area, [w, h]: [u32; 2]) -> Option<([i32; 2], [u32; 2])> {
    let [x, y, dx, dy] = area;
    let left = x.floor().clamp(0., w as f32);
    let top = y.floor().clamp(0., h as f32);
    let right = (x + dx).ceil().clamp(0., w as f32);
    let bottom = (y + dy).ceil().clamp(0., h as f32);
    (right > left && bottom > top).then_some((
        [left as i32, top as i32],
        [(right - left) as u32, (bottom - top) as u32],
    ))
}

impl Renderer {
    pub fn new() -> Result<Self> {
        let faces = FONTS
            .iter()
            .map(|f| {
                let font = Font::from_bytes(*f, FontSettings::default()).map_err(Error::other)?;
                Ok(Face {
                    font,
                    capital: CAPITAL,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            faces,
            named: HashMap::new(),
            images: HashMap::new(),
            resized: HashMap::new(),
            shadows: HashMap::new(),
            icons: HashMap::new(),
            glyphs: HashMap::new(),
            canvas: Pixmap::new(1, 1).unwrap(),
            peak_ms: 0.,
        })
    }

    /// Forgets the images and fonts of the previous project.
    pub fn clear_assets(&mut self) {
        self.named.clear();
        self.images.clear();
        self.resized.clear();
        self.faces.truncate(FONTS.len());
        self.glyphs.clear();
    }
    /// Adds a project asset: PNG, JPEG or a TrueType or OpenType font, told apart by content.
    pub fn load_asset(&mut self, id: &str, bytes: &[u8]) -> Result<()> {
        let fail = |why: &str| Error::other(format!("asset {id}: {why}"));
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            let side = |at: usize| {
                bytes
                    .get(at..at + 4)
                    .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
            };
            let fits = |v: Option<u32>| v.is_some_and(|v| (1..=4096).contains(&v));
            if bytes.len() > MAX_IMAGE || !fits(side(16)) || !fits(side(20)) {
                return Err(fail("image larger than 4096 x 4096 or 16 MiB"));
            }
            let image = Pixmap::decode_png(bytes).map_err(|e| fail(&e.to_string()))?;
            self.images.insert(id.into(), image);
            return Ok(());
        }
        if bytes.starts_with(b"\xff\xd8\xff") {
            self.images.insert(
                id.into(),
                jpeg(bytes).ok_or_else(|| fail("damaged or too large JPEG"))?,
            );
            return Ok(());
        }
        let font = [&b"\0\x01\0\0"[..], b"OTTO", b"true"];
        if !font.iter().any(|m| bytes.starts_with(m)) {
            return Err(fail("expected PNG, JPEG, TTF or OTF"));
        }
        if bytes.len() > MAX_FONT {
            return Err(fail("font larger than 8 MiB"));
        }
        let font = catch_unwind(|| Font::from_bytes(bytes, FontSettings::default()))
            .map_err(|_| fail("damaged font"))?
            .map_err(fail)?;
        let height = font.metrics('H', 100.).height as f32 / 100.;
        self.named.insert(id.into(), self.faces.len());
        self.faces.push(Face {
            font,
            capital: if height > 0.2 { height } else { CAPITAL },
        });
        Ok(())
    }
    pub fn has_font(&self, id: &str) -> bool {
        self.named.contains_key(id)
    }
    pub fn has_image(&self, id: &str) -> bool {
        self.images.contains_key(id)
    }

    fn face(&self, weight: u16, font: Option<&str>) -> usize {
        font.and_then(|f| self.named.get(f).copied())
            .unwrap_or(match weight {
                ..=549 => 0,
                550..=649 => 1,
                _ => 2,
            })
    }
    fn width(&self, f: usize, px: f32, s: &str) -> f32 {
        let font = &self.faces[f].font;
        let mut last = None;
        s.chars()
            .map(|c| {
                let kern = last
                    .replace(c)
                    .and_then(|l| font.horizontal_kern(l, c, px))
                    .unwrap_or(0.);
                font.metrics(c, px).advance_width + kern
            })
            .sum::<f32>()
    }
    pub fn measure(&self, s: &str, weight: u16, font: Option<&str>, height: f32) -> f32 {
        let f = self.face(weight, font);
        self.width(f, (height / self.faces[f].capital).min(512.), s)
    }

    fn layout(
        &self,
        [x, y, w, h]: Area,
        f: usize,
        align: Align,
        shrink: bool,
        s: &str,
    ) -> TextLayout {
        let capital = self.faces[f].capital;
        let mut px = (h / capital).min(512.);
        let mut width = self.width(f, px, s);
        if width > w && shrink {
            px *= w / width;
            width = self.width(f, px, s);
        }
        let pen = match align {
            Align::Left => x,
            Align::Center => x + (w - width) / 2.,
            Align::Right => x + w - width,
        };
        let baseline = (y + (h + px * capital) / 2.).round() as i32;
        TextLayout {
            font: f,
            px,
            pen,
            baseline,
        }
    }

    fn text(&mut self, layout: TextLayout, [ox, oy]: [i32; 2], color: Color, s: &str) {
        let TextLayout {
            font: f,
            px,
            mut pen,
            baseline,
        } = layout;
        if self.glyphs.len() > 2048 {
            self.glyphs.clear()
        }
        let (cw, ch) = (self.canvas.width() as i32, self.canvas.height() as i32);
        let rgb = [color.red(), color.green(), color.blue()].map(|v| v * 255.);
        let mut last = None;
        for c in s.chars() {
            if let Some(k) = last
                .replace(c)
                .and_then(|l| self.faces[f].font.horizontal_kern(l, c, px))
            {
                pen += k
            }
            let font = &self.faces[f].font;
            let (m, mask) = self
                .glyphs
                .entry((f, c, px.to_bits()))
                .or_insert_with(|| font.rasterize(c, px));
            let left = pen.round() as i32 + m.xmin - ox;
            let top = baseline - m.height as i32 - m.ymin - oy;
            let pixels = self.canvas.pixels_mut();
            for (i, &cover) in mask.iter().enumerate() {
                let (px, py) = (left + (i % m.width) as i32, top + (i / m.width) as i32);
                if cover == 0 || px < 0 || py < 0 || px >= cw || py >= ch {
                    continue;
                }
                let a = cover as f32 / 255. * color.alpha();
                let to = &mut pixels[(py * cw + px) as usize];
                let mix = |s: f32, d: u8| (s * a + d as f32 * (1. - a)).round() as u8;
                let alpha = mix(255., to.alpha());
                *to = PremultipliedColorU8::from_rgba(
                    mix(rgb[0], to.red()).min(alpha),
                    mix(rgb[1], to.green()).min(alpha),
                    mix(rgb[2], to.blue()).min(alpha),
                    alpha,
                )
                .unwrap();
            }
            pen += m.advance_width;
        }
    }

    fn graph(&mut self, [x, y, w, h]: Area, graph: &Graph) {
        let max = graph.max;
        let at = |ms: f32| y + h * (1. - (ms / max).min(1.));
        let mut line = PathBuilder::new();
        let mut area = PathBuilder::new();
        let mut last = None;
        for (i, &(lo, hi)) in graph.bins.iter().enumerate() {
            if hi == 0. {
                continue;
            }
            let px = x + i as f32 + 0.5;
            if last.is_none() {
                line.move_to(px, at(lo));
                area.move_to(px, y + h);
                area.line_to(px, at(lo))
            }
            line.line_to(px, at(lo));
            if hi > lo {
                line.line_to(px, at(hi))
            }
            area.line_to(px, at(hi));
            last = Some(px)
        }
        let Some(last) = last else { return };
        area.line_to(last, y + h);
        area.close();
        if let (Some(fill), Some(p)) = (&graph.fill, area.finish()) {
            self.fill(&p, &shade(fill, [x, y, w, h]))
        }
        if let (Some(c), Some(p)) = (graph.color.map(color), line.finish()) {
            let stroke = Stroke {
                width: graph.stroke,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            self.stroke(&p, c, &stroke)
        }
    }

    fn fill(&mut self, path: &Path, paint: &tiny_skia::Paint) {
        self.canvas
            .fill_path(path, paint, FillRule::Winding, Transform::identity(), None)
    }
    fn stroke(&mut self, path: &Path, c: Color, stroke: &Stroke) {
        // zero width would mean a hairline here
        if stroke.width <= 0. {
            return;
        }
        self.canvas
            .stroke_path(path, &paint(c), stroke, Transform::identity(), None)
    }

    fn shadow(
        &mut self,
        [x, y, w, h]: Area,
        [ox, oy]: [i32; 2],
        radius: f32,
        ellipse: bool,
        c: Rgba,
        soft: f32,
    ) {
        if c[3] <= 0. || w < 0.5 || h < 0.5 {
            return;
        }
        // three box passes of this radius look like a gaussian of half the blur
        let reach = (soft / 2.).round() as usize;
        let margin = 3 * reach as i32 + 1;
        let [r, g, b, a] = c.map(f32::to_bits);
        let sizes = [w, h, radius].map(|v| (v * 4.).round() as u32);
        let key = [
            sizes[0],
            sizes[1],
            sizes[2],
            ellipse as u32,
            reach as u32,
            r,
            g,
            b,
            a,
        ];
        if self.shadows.len() > 64 {
            self.shadows.clear()
        }
        if let Entry::Vacant(slot) = self.shadows.entry(key) {
            let m = margin as f32;
            let side = |v: f32| v.ceil() as u32 + 2 * margin as u32;
            let made = Pixmap::new(side(w), side(h)).and_then(|mut p| {
                let path = shape([m, m, w, h], radius, ellipse)?;
                p.fill_path(
                    &path,
                    &paint(Color::WHITE),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
                if reach > 0 {
                    blur(&mut p, reach)
                }
                for p in p.pixels_mut() {
                    let k = p.alpha() as f32 * c[3];
                    let v = |v: f32| (v * k).round() as u8;
                    *p = PremultipliedColorU8::from_rgba(v(c[0]), v(c[1]), v(c[2]), v(1.)).unwrap();
                }
                Some(p)
            });
            let Some(made) = made else { return };
            slot.insert(made);
        }
        self.canvas.draw_pixmap(
            x.round() as i32 - ox - margin,
            y.round() as i32 - oy - margin,
            self.shadows[&key].as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }

    fn image(&mut self, [x, y, w, h]: Area, origin: [i32; 2], id: &str, fit: ImageFit) {
        let Some(source) = self.images.get(id) else {
            return;
        };
        let (sw, sh) = (source.width() as f32, source.height() as f32);
        let (kx, ky) = (w / sw, h / sh);
        let (kx, ky) = match fit {
            ImageFit::Fill => (kx, ky),
            ImageFit::Contain => (kx.min(ky), kx.min(ky)),
            ImageFit::Cover => (kx.max(ky), kx.max(ky)),
        };
        let size = [(sw * kx).round().max(1.), (sh * ky).round().max(1.)];
        if size[0] * size[1] > 33_554_432. {
            return;
        }
        let key = (id.to_owned(), size[0] as u32, size[1] as u32);
        if self.resized.len() > 32 {
            self.resized.clear()
        }
        if !self.resized.contains_key(&key) {
            // halving first keeps thin lines of a large logo
            let mut small = source.clone();
            while small.width() as f32 >= 2. * size[0] && small.height() as f32 >= 2. * size[1] {
                let Some(mut half) = Pixmap::new(small.width() / 2, small.height() / 2) else {
                    break;
                };
                let from = small.pixels();
                let wide = small.width() as usize;
                let across = half.width() as usize;
                for (i, to) in half.pixels_mut().iter_mut().enumerate() {
                    let at = i / across * 2 * wide + i % across * 2;
                    let four = [from[at], from[at + 1], from[at + wide], from[at + wide + 1]];
                    let mean = |f: fn(&PremultipliedColorU8) -> u8| {
                        (four.iter().map(|p| f(p) as u32).sum::<u32>() / 4) as u8
                    };
                    *to = PremultipliedColorU8::from_rgba(
                        mean(|p| p.red()),
                        mean(|p| p.green()),
                        mean(|p| p.blue()),
                        mean(|p| p.alpha()),
                    )
                    .unwrap();
                }
                small = half;
            }
            let Some(mut made) = Pixmap::new(key.1, key.2) else {
                return;
            };
            let scale = Transform::from_scale(
                size[0] / small.width() as f32,
                size[1] / small.height() as f32,
            );
            let smooth = PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..PixmapPaint::default()
            };
            made.draw_pixmap(0, 0, small.as_ref(), &smooth, scale, None);
            self.resized.insert(key.clone(), made);
        }
        let [ox, oy] = origin.map(|v| v as f32);
        let at = [
            (x + (w - size[0]) / 2.).round() - ox,
            (y + (h - size[1]) / 2.).round() - oy,
        ];
        let picture = &self.resized[&key];
        if fit == ImageFit::Cover {
            let Some(frame) = Rect::from_xywh(x - ox, y - oy, w, h) else {
                return;
            };
            let p = tiny_skia::Paint {
                shader: tiny_skia::Pattern::new(
                    picture.as_ref(),
                    SpreadMode::Pad,
                    FilterQuality::Nearest,
                    1.,
                    Transform::from_translate(at[0], at[1]),
                ),
                ..tiny_skia::Paint::default()
            };
            self.canvas
                .fill_rect(frame, &p, Transform::identity(), None);
        } else {
            self.canvas.draw_pixmap(
                at[0] as i32,
                at[1] as i32,
                picture.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
    }

    fn icon(&mut self, [x, y, w, h]: Area, view: [f32; 2], source: &str, c: Rgba) {
        if self.icons.len() > 256 {
            self.icons.clear()
        }
        let path = self
            .icons
            .entry(source.to_owned())
            .or_insert_with(|| outline(source));
        let Some(path) = path else { return };
        let k = (w / view[0]).min(h / view[1]);
        let place = Transform::from_row(
            k,
            0.,
            0.,
            k,
            x + (w - view[0] * k) / 2.,
            y + (h - view[1] * k) / 2.,
        );
        self.canvas
            .fill_path(path, &paint(color(c)), FillRule::EvenOdd, place, None);
    }

    /// Pixels an operation can touch.
    pub(crate) fn reach(&self, op: &Op) -> Option<Area> {
        let Op::Text {
            area,
            text,
            weight,
            font,
            align,
            shrink,
            ..
        } = op
        else {
            return op.extent();
        };
        let f = self.face(*weight, font.as_deref());
        let TextLayout {
            px,
            mut pen,
            baseline,
            ..
        } = self.layout(*area, f, *align, *shrink, text);
        let font = &self.faces[f].font;
        let mut last = None;
        let mut out = None;
        for c in text.chars() {
            if let Some(k) = last.replace(c).and_then(|l| font.horizontal_kern(l, c, px)) {
                pen += k;
            }
            let m = font.metrics(c, px);
            if m.width > 0 && m.height > 0 {
                let glyph = [
                    pen.round() + m.xmin as f32,
                    (baseline - m.height as i32 - m.ymin) as f32,
                    m.width as f32,
                    m.height as f32,
                ];
                out = join(out, glyph);
            }
            pen += m.advance_width;
        }
        out
    }

    pub(crate) fn execute(&mut self, ops: &[Op], origin: [i32; 2], [w, h]: [u32; 2]) {
        if (self.canvas.width(), self.canvas.height()) != (w, h) {
            self.canvas = Pixmap::new(w, h).unwrap();
            self.glyphs.clear()
        }
        self.canvas.fill(Color::TRANSPARENT);
        let mut layers: Vec<(Pixmap, [i32; 2], f32)> = vec![];
        let mut origin = origin;
        for (i, op) in ops.iter().enumerate() {
            let [ox, oy] = origin.map(|v| v as f32);
            let local = |[x, y, w, h]: Area| [x - ox, y - oy, w, h];
            match op {
                Op::Begin(opacity) => {
                    let mut depth = 0;
                    let mut extent = None;
                    for op in &ops[i..] {
                        match op {
                            Op::Begin(_) => depth += 1,
                            Op::End => depth -= 1,
                            _ => {
                                if let Some(a) = self.reach(op) {
                                    extent = join(extent, local(a))
                                }
                            }
                        }
                        if depth == 0 {
                            break;
                        }
                    }
                    let size = [self.canvas.width(), self.canvas.height()];
                    let (at, [lw, lh]) = extent
                        .and_then(|e| pixels(e, size))
                        .unwrap_or(([0; 2], [1; 2]));
                    let layer = Pixmap::new(lw, lh).unwrap();
                    let parent = std::mem::replace(&mut self.canvas, layer);
                    layers.push((parent, origin, *opacity));
                    origin = [origin[0] + at[0], origin[1] + at[1]];
                }
                Op::End => {
                    let (mut parent, outer, opacity) = layers.pop().unwrap();
                    let paint = PixmapPaint {
                        opacity,
                        ..PixmapPaint::default()
                    };
                    parent.draw_pixmap(
                        origin[0] - outer[0],
                        origin[1] - outer[1],
                        self.canvas.as_ref(),
                        &paint,
                        Transform::identity(),
                        None,
                    );
                    self.canvas = parent;
                    origin = outer;
                }
                Op::Shadow {
                    area,
                    radius,
                    ellipse,
                    color,
                    blur,
                } => self.shadow(*area, origin, *radius, *ellipse, *color, *blur),
                Op::Rect {
                    area,
                    shade: span,
                    radius,
                    fill,
                } => {
                    let [x, y, w, h] = local(*area);
                    if let Some(path) = rounded(x, y, w, h, *radius).filter(|_| fill.visible()) {
                        self.fill(&path, &shade(fill, local(*span)))
                    }
                }
                Op::Ellipse { area, fill } => {
                    if let Some(path) = shape(local(*area), 0., true).filter(|_| fill.visible()) {
                        self.fill(&path, &shade(fill, local(*area)))
                    }
                }
                Op::Border {
                    area,
                    radius,
                    ellipse,
                    color: c,
                    width,
                } => {
                    if let Some(path) = shape(local(*area), *radius, *ellipse) {
                        let stroke = Stroke {
                            width: *width,
                            ..Stroke::default()
                        };
                        self.stroke(&path, color(*c), &stroke)
                    }
                }
                Op::Line {
                    from,
                    to,
                    color: c,
                    width,
                } => {
                    let mut p = PathBuilder::new();
                    p.move_to(from[0] - ox, from[1] - oy);
                    p.line_to(to[0] - ox, to[1] - oy);
                    if let Some(path) = p.finish() {
                        let stroke = Stroke {
                            width: *width,
                            ..Stroke::default()
                        };
                        self.stroke(&path, color(*c), &stroke)
                    }
                }
                Op::Arc {
                    area,
                    thickness,
                    start,
                    sweep,
                    color: c,
                    cap,
                } => {
                    if let Some(path) = arc(local(*area), thickness / 2., *start, *sweep) {
                        let stroke = Stroke {
                            width: *thickness,
                            line_cap: match cap {
                                Cap::Butt => LineCap::Butt,
                                Cap::Round => LineCap::Round,
                            },
                            ..Stroke::default()
                        };
                        self.stroke(&path, color(*c), &stroke)
                    }
                }
                Op::Icon {
                    area,
                    view,
                    path,
                    color,
                } => self.icon(local(*area), *view, path, *color),
                Op::Image { area, asset, fit } => self.image(*area, origin, asset, *fit),
                Op::Text {
                    area,
                    text,
                    weight,
                    font,
                    align,
                    shrink,
                    color: c,
                } => {
                    let f = self.face(*weight, font.as_deref());
                    let layout = self.layout(*area, f, *align, *shrink, text);
                    let c = color(*c);
                    // a damaged font may only spoil its own text
                    let _ = catch_unwind(AssertUnwindSafe(|| self.text(layout, origin, c, text)));
                }
                Op::Graph { area, graph } => self.graph(local(*area), graph),
            }
        }
    }

    /// Schema 1 layouts.
    pub fn plan(&mut self, plan: &Plan, v: &Values, live: &Live, now: u64) -> &Pixmap {
        let data = Data {
            values: v,
            frames: live.history(),
            now_ns: now,
        };
        let ops = plan.evaluate(&data, &mut self.peak_ms);
        self.execute(&ops, [0; 2], plan.size);
        &self.canvas
    }
}

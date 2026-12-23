mod chart;
mod html;
mod scene;
pub use html::chart_html;

use base64::{engine::general_purpose::STANDARD, Engine};
use gop_core::{export::write_atomic, Session};
use resvg::{tiny_skia, usvg};
use scene::*;
use serde_json::Value;
use std::{
    fmt::Write,
    io::{Error, Result},
    path::Path,
};

const WARNING: &str = "Software rendering, not representative of a GPU";
const FONTS: [&[u8]; 3] = [
    include_bytes!("../fonts/Barlow-500.ttf"),
    include_bytes!("../fonts/Barlow-600.ttf"),
    include_bytes!("../fonts/Barlow-700.ttf"),
];

#[derive(Default)]
pub struct Labels<'a> {
    pub title: Option<&'a str>,
    pub subtitle: Option<&'a str>,
    pub author: Option<&'a str>,
}

pub enum Source<'a> {
    Single(&'a Session),
    Comparison(&'a Value),
}

fn xml(s: &str) -> String {
    s.chars()
        .filter(|&c| !c.is_control() && c != '\u{fffe}' && c != '\u{ffff}')
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn expand(template: &str, stats: &Value, labels: &Labels) -> Result<String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let (token, tail) = after
            .split_once('}')
            .ok_or_else(|| Error::other("unclosed placeholder"))?;
        rest = tail;
        let (key, digits) = if let Some((key, p)) = token.split_once(":.") {
            (
                key,
                Some(
                    p.parse::<usize>()
                        .ok()
                        .filter(|&n| n <= 9)
                        .ok_or_else(|| Error::other("expected precision 0–9"))?,
                ),
            )
        } else {
            (token, None)
        };
        let name = stats["meta"]["name"].as_str();
        let text = match key {
            "name" => name,
            "title" => labels.title.or(name),
            "subtitle" => labels
                .subtitle
                .or_else(|| stats["meta"]["system"]["gpu"].as_str()),
            "author" => Some(labels.author.unwrap_or_default()),
            _ => None,
        };
        let v = if let Some(metric) = stats["metrics"].get(key) {
            metric
        } else {
            key.split('.').fold(stats, |v, k| &v[k])
        };
        let value = if let Some(s) = text.or_else(|| v.as_str()) {
            s.chars().take(4096).collect()
        } else if let (Some(n), Some(p)) = (v.as_f64(), digits) {
            format!("{n:.p$}")
        } else if v.is_number() || v.is_boolean() {
            v.to_string()
        } else {
            String::from("–")
        };
        out.push_str(&value);
        if out.len() > 8192 {
            return Err(Error::other("expanded text too long"));
        }
    }
    out.push_str(rest);
    Ok(out)
}

struct Canvas<'a> {
    body: String,
    options: usvg::Options<'static>,
    scale: f64,
    dir: &'a Path,
    files: u32,
    bytes: usize,
    pixels: u64,
}

impl Canvas<'_> {
    fn text(&mut self, s: &Style, area: [f64; 4], align: Align, color: &str, text: &str) {
        let [x, y, w, h] = area;
        if text.is_empty() || w <= 0. || h <= 0. {
            return;
        }
        let family = match (s.font.as_str(), s.weight) {
            ("Barlow Semi Condensed", ..=549) => "Barlow Semi Condensed Medium",
            ("Barlow Semi Condensed", 550..=649) => "Barlow Semi Condensed SemiBold",
            _ => &s.font,
        };
        let label = format!(
            r#"<text font-family="{family}, Barlow Semi Condensed" font-size="{}" font-weight="{}" fill="{color}">{}</text>"#,
            s.font_size,
            s.weight,
            xml(text)
        );
        let sample = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{label}</svg>"#
        );
        let Ok(tree) = usvg::Tree::from_str(&sample, &self.options) else {
            return;
        };
        let bb = tree.root().bounding_box();
        let bw = bb.width() as f64;
        let bh = bb.height() as f64;
        let scale = (w / bw).min(h / bh).min(1.);
        let dx = match align {
            Align::Left => 0.,
            Align::Center => 0.5,
            Align::Right => 1.,
        };
        let left = x + (w - scale * bw) * dx - scale * bb.x() as f64;
        let base = y + (h - scale * bh) * 0.5 - scale * bb.y() as f64;
        write!(
            self.body,
            r#"<g transform="translate({left} {base}) scale({scale})">{label}</g>"#
        )
        .unwrap();
    }

    fn image(&mut self, file: &str, fit: Fit, w: f64, h: f64) -> Result<()> {
        self.files += 1;
        if self.files > 16 {
            return Err(Error::other("at most 16 images"));
        }
        let base = self.dir.join(".").canonicalize()?;
        let path = base.join(file).canonicalize()?;
        if Path::new(file).is_absolute() || !path.starts_with(base) {
            return Err(Error::other("image outside scene directory"));
        }
        let bytes = read(&path, 16 << 20)?;
        self.bytes += bytes.len();
        if self.bytes > 32 << 20
            || bytes.len() < 24
            || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        {
            return Err(Error::other("expected PNG, up to 32 MiB total"));
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        size([width, height])?;
        self.pixels += width as u64 * height as u64;
        if self.pixels > 7680 * 4320 {
            return Err(Error::other("image pixel budget exceeded"));
        }
        tiny_skia::Pixmap::decode_png(&bytes).map_err(Error::other)?;
        let mode = match fit {
            Fit::Contain => "meet",
            Fit::Cover => "slice",
        };
        write!(self.body,r#"<image width="{w}" height="{h}" preserveAspectRatio="xMidYMid {mode}" xlink:href="data:image/png;base64,{}"/>"#,STANDARD.encode(bytes)).unwrap();
        Ok(())
    }

    fn element(
        &mut self,
        i: usize,
        e: &Element,
        stats: &Value,
        session: Option<&Session>,
        labels: &Labels,
    ) -> Result<()> {
        let s = &e.style;
        let (w, h) = (e.width, e.height);
        let frame = format!(r#"<rect width="{w}" height="{h}" rx="{}""#, s.radius);
        write!(
            self.body,
            r#"<g transform="translate({} {})" opacity="{}">"#,
            e.x, e.y, e.opacity
        )
        .unwrap();
        if e.kind != Kind::Line {
            write!(
                self.body,
                r#"<clipPath id="c{i}">{frame}/></clipPath><g clip-path="url(#c{i})">"#
            )
            .unwrap();
        }
        match e.kind {
            Kind::Rect => write!(self.body, r#"{frame} fill="{}"/>"#, s.color).unwrap(),
            Kind::Line => {
                let cap = if s.radius > 0. { "round" } else { "butt" };
                let mut line = |color: &str, width: f64| {
                    write!(self.body,r#"<line x2="{w}" y2="{h}" stroke="{color}" stroke-width="{width}" stroke-linecap="{cap}"/>"#).unwrap()
                };
                if s.border_width > 0. {
                    line(&s.border, s.stroke_width + 2. * s.border_width)
                }
                line(&s.color, s.stroke_width)
            }
            Kind::Text => self.text(
                s,
                [0., 0., w, h],
                s.align,
                &s.color,
                &expand(&e.text, stats, labels)?,
            ),
            Kind::Image => self.image(&e.file, e.fit, w, h)?,
            Kind::Bars => self.bars(e, stats),
            Kind::Frametime => self.chart(
                e,
                stats,
                session.ok_or_else(|| Error::other("frametime requires a single session"))?,
            )?,
        }
        if e.kind != Kind::Line {
            if s.border_width > 0. {
                write!(
                    self.body,
                    r#"{frame} fill="none" stroke="{}" stroke-width="{}"/>"#,
                    s.border,
                    2. * s.border_width
                )
                .unwrap()
            }
            self.body.push_str("</g>");
        }
        self.body.push_str("</g>");
        Ok(())
    }
}

pub fn render(source: Source, scene: &Path, path: &Path, width: u32, labels: Labels) -> Result<()> {
    let (doc, elements, dir) = load(scene)?;
    let (w, h) = (doc.size[0] as f64, doc.size[1] as f64);
    let scale = width as f64 / w;
    let height = (h * scale).round() as u32;
    size([width, height])?;
    let summary;
    let (stats, session, software) = match source {
        Source::Single(session) => {
            summary = session.summary();
            (
                &summary,
                Some(session),
                session.meta["system"]["software_rendering"] == true,
            )
        }
        Source::Comparison(v) => (
            v,
            None,
            v["a"]["software_rendering"] == true || v["b"]["software_rendering"] == true,
        ),
    };
    let band = if software { (w / 22.).min(h / 3.) } else { 0. };
    let content = h - band;
    let fit = content / h;
    let svg = match path.extension().and_then(|e| e.to_str()) {
        Some("svg") => true,
        Some("png") => false,
        _ => return Err(Error::other("expected .png or .svg")),
    };
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    options.image_href_resolver.resolve_data =
        Box::new(|mime, data, _| (mime == "image/png").then_some(usvg::ImageKind::PNG(data)));
    let mut body = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="0 0 {w} {}">"#,
        h
    );
    if svg {
        write!(
            body,
            "<metadata>{}</metadata>",
            xml(include_str!("../fonts/OFL.txt"))
        )
        .unwrap()
    }
    for (font, name) in FONTS.into_iter().zip([
        "Barlow Semi Condensed Medium",
        "Barlow Semi Condensed SemiBold",
        "Barlow Semi Condensed",
    ]) {
        options.fontdb_mut().load_font_data(font.to_vec());
        if svg {
            write!(body,"<style>@font-face{{font-family:'{name}';src:url(data:font/ttf;base64,{})}}</style>",STANDARD.encode(font)).unwrap()
        }
    }
    if doc.system_fonts {
        options.fontdb_mut().load_system_fonts()
    }
    let mut c = Canvas {
        body,
        options,
        scale: scale * fit,
        dir: &dir,
        files: 0,
        bytes: 0,
        pixels: 0,
    };
    if let Background::Color(bg) = &doc.background {
        if color(bg) {
            write!(c.body, r#"<rect width="{w}" height="{h}" fill="{bg}"/>"#).unwrap()
        } else {
            return Err(Error::other("invalid background color"));
        }
    }
    write!(
        c.body,
        r#"<g transform="translate({} 0) scale({fit})">"#,
        (w - w * fit) / 2.
    )
    .unwrap();
    if let Background::Image { file, fit } = doc.background {
        c.image(&file, fit, w, h)?
    }
    for (i, e) in elements.iter().enumerate().filter(|(_, e)| e.visible) {
        c.element(i, e, stats, session, &labels)
            .map_err(|err| Error::other(format!("element {}: {err}", e.id)))?;
        if c.body.len() > 64 << 20 {
            return Err(Error::other("SVG size limit exceeded"));
        }
    }
    c.body.push_str("</g>");
    if software {
        write!(
            c.body,
            r##"<rect y="{content}" width="{w}" height="{band}" fill="#0B1018"/>"##
        )
        .unwrap();
        let s = Style {
            font_size: band * 0.56,
            weight: 600,
            ..Style::default()
        };
        c.text(
            &s,
            [0., content, w, band],
            Align::Center,
            "#F2C260",
            WARNING,
        );
    }
    c.body.push_str("</svg>");
    if svg {
        return write_atomic(path, |out| out.write_all(c.body.as_bytes()));
    }
    let tree = usvg::Tree::from_str(&c.body, &c.options).map_err(Error::other)?;
    let mut pixmap =
        tiny_skia::Pixmap::new(width, height).ok_or_else(|| Error::other("bad canvas size"))?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    let bytes = pixmap.encode_png().map_err(Error::other)?;
    write_atomic(path, |out| out.write_all(&bytes))
}

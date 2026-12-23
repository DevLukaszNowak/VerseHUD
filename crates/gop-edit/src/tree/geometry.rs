use super::*;
use gop_compose::node::{Common, Length};

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    at: [f64; 2],
    size: [f64; 2],
    scale: f64,
}

pub(crate) fn neutral(g: &Value) -> bool {
    g["stretch"] == json!([[0, 0], [0, 0]]) && g.get("scale").is_none()
}

fn common(doc: &Value, n: &Value) -> Result<Common> {
    let mut m = Object::new();
    for key in [
        "anchor", "pivot", "offset", "size", "stretch", "aspect", "scale",
    ] {
        if let Some(v) = n.get(key) {
            m.insert(key.to_owned(), components::resolve_tokens(doc, v, 0)?);
        }
    }
    serde_json::from_value(Value::Object(m)).map_err(|e| e.to_string())
}

fn frame(doc: &Value, s: Scope, p: Option<&str>) -> Result<Option<Frame>> {
    let r = root(doc, s)?;
    let Some(id) = p else {
        let v = if s == Scope::Page { &doc["canvas"] } else { r };
        let size = serde_json::from_value(v["size"].clone()).map_err(|e| e.to_string())?;
        return Ok(Some(Frame {
            at: [0.; 2],
            size,
            scale: 1.,
        }));
    };
    let n = find(r, id).ok_or("unknown parent")?;
    if n["type"] != "group" {
        return Ok(None);
    }
    let Some(base) = frame(doc, s, parent(r, id)?.0)? else {
        return Ok(None);
    };
    let c = common(doc, n)?;
    let anchor = c.anchor.xy();
    let pivot = c.pivot.unwrap_or(c.anchor).xy();
    let scale = base.scale * f64::from(c.scale);
    let mut size = std::array::from_fn(|i| match (c.size[i], c.stretch[i]) {
        (Length::Fixed(v), _) => v,
        (_, Some([a, b])) => (base.size[i] / base.scale - a - b).max(0.),
        _ => f64::NAN,
    });
    if let Some(ratio) = c.aspect {
        if size[0].is_nan() {
            size[0] = size[1] * ratio
        }
        if size[1].is_nan() {
            size[1] = size[0] / ratio
        }
    }
    if !size.iter().all(|v| v.is_finite()) || scale <= 0. {
        return Err("undefined group geometry".into());
    }
    let at = std::array::from_fn(|i| {
        base.at[i]
            + match c.stretch[i] {
                Some([start, _]) => start * base.scale + pivot[i] * size[i] * (base.scale - scale),
                None => {
                    anchor[i] * base.size[i] + c.offset[i] * base.scale - pivot[i] * size[i] * scale
                }
            }
    });
    Ok(Some(Frame {
        at,
        size: size.map(|v| v * scale),
        scale,
    }))
}

pub(crate) fn frames(
    d: &Value,
    s: Scope,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Option<(Frame, Frame)>> {
    Ok(frame(d, s, from)?.zip(frame(d, s, to)?))
}

pub(crate) fn relocate(doc: &Value, n: &mut Value, old: Frame, new: Frame) -> Result<()> {
    let c = common(doc, n)?;
    let anchor = c.anchor.xy();
    let pivot = c.pivot.unwrap_or(c.anchor).xy();
    let mut offset = c.offset;
    let mut stretch = c.stretch;
    for i in 0..2 {
        if let Some([a, b]) = stretch[i] {
            let width = (old.size[i] / old.scale - a - b).max(0.);
            let center = old.at[i] + (a + pivot[i] * width) * old.scale;
            let left = (center - new.at[i]) / new.scale - pivot[i] * width;
            stretch[i] = Some([left, new.size[i] / new.scale - left - width]);
        } else {
            offset[i] = (old.at[i] - new.at[i]
                + anchor[i] * (old.size[i] - new.size[i])
                + offset[i] * old.scale)
                / new.scale;
        }
    }
    if offset != c.offset {
        n["offset"] = json!(offset)
    }
    if stretch != c.stretch {
        n["stretch"] = json!(stretch)
    }
    if old.scale != new.scale {
        n["scale"] = json!(f64::from(c.scale) * old.scale / new.scale)
    }
    Ok(())
}

pub(crate) fn base_size(doc: &Value, s: Scope, id: &str) -> Result<[f64; 2]> {
    let r = root(doc, s)?;
    let n = find(r, id).ok_or("unknown node")?;
    let c = common(doc, n)?;
    let p = frame(doc, s, parent(r, id)?.0)?;
    let mut size = [0.; 2];
    for (i, v) in size.iter_mut().enumerate() {
        *v = match (c.size[i], c.stretch[i]) {
            (Length::Fixed(x), _) => x,
            (_, Some([a, b])) => {
                let f = p.ok_or("stretch inside container requires measured size")?;
                f.size[i] / f.scale - a - b
            }
            _ if n["type"] == "instance" && n.get("size").is_none() => doc["components"]
                [n["component"].as_str().ok_or("invalid component")?]["size"][i]
                .as_f64()
                .ok_or("invalid instance size")?,
            _ => 0.,
        };
    }
    if let Some(a) = c.aspect {
        if size[0] == 0. {
            size[0] = size[1] * a
        }
        if size[1] == 0. {
            size[1] = size[0] / a
        }
    }
    if size.iter().any(|v| *v <= 0.) {
        return Err("component needs a measurable size".into());
    }
    Ok(size)
}

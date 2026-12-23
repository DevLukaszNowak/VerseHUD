//! Taking a finished panel apart. Every reading becomes an object of its own and stays where it was.
use gop_edit::layout::Rect;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn list(n: &Value) -> &[Value] {
    n["nodes"].as_array().map_or(&[], Vec::as_slice)
}

/// Whether a container only arranges readings. One with a text, a bar or a chart of its own is a reading.
fn arranges(n: &Value) -> bool {
    let inner = list(n);
    n["type"] == "container"
        && !inner.is_empty()
        && inner.iter().all(|c| c["type"] == "container")
        && (inner.len() > 1 || arranges(&inner[0]))
}

/// Readings of a panel with the scale they are shown in.
fn readings<'a>(n: &'a Value, scale: f64, out: &mut Vec<(&'a Value, f64)>) {
    for c in list(n) {
        if arranges(c) {
            readings(c, scale * number(c, "scale", 1.), out)
        } else {
            out.push((c, scale))
        }
    }
}

fn number(n: &Value, key: &str, or: f64) -> f64 {
    n[key].as_f64().unwrap_or(or)
}

fn side(n: &Value) -> f64 {
    let p = &n["padding"];
    p.as_f64().or(p[0].as_f64()).unwrap_or(0.)
}

pub fn split(panel: &Value, rects: &BTreeMap<String, Rect>) -> Vec<Value> {
    let id = panel["id"].as_str().unwrap_or_default();
    let whole = rects.get(id).copied().unwrap_or(Rect::new(0., 0., 0., 0.));
    let k = number(panel, "scale", 1.);
    let mut found = vec![];
    readings(panel, k, &mut found);
    let mut inner = panel;
    while let [(only, scale)] = found[..] {
        // a single reading: its text, bar and symbol
        if list(only).is_empty() {
            break;
        }
        inner = only;
        found = list(only)
            .iter()
            .map(|c| (c, scale * number(only, "scale", 1.)))
            .collect();
    }
    let single = !std::ptr::eq(inner, panel) || found.iter().all(|(c, _)| c["type"] != "container");
    let painted = !panel["color"].is_null();
    let mut out = vec![];
    if single && painted {
        let size = whole.size.map(|v| v.round().max(1.));
        let mut back = json!({"id": id, "type": "rect", "name": panel["name"], "color": panel["color"],
            "size": size, "offset": whole.at.map(f64::round)});
        for key in ["radius", "stroke", "shadow", "opacity"] {
            if !panel[key].is_null() {
                back[key] = panel[key].clone()
            }
        }
        out.push(back)
    }
    let mut hidden = 0.;
    for (c, scale) in found {
        let mut n = c.clone();
        let r = c["id"].as_str().and_then(|id| rects.get(id)).copied();
        // a reading turned off has no place yet, it waits under the panel
        let r = r.unwrap_or_else(|| {
            hidden += 1.;
            let y = whole.at[1] + whole.size[1] + (hidden - 1.) * 40. * scale;
            Rect::new(whole.at[0] + side(panel) * k, y, 0., 0.)
        });
        let own = scale * number(c, "scale", 1.);
        let (mut at, mut size) = (r.at, r.size.map(|v| v / own));
        let fields = n.as_object_mut().unwrap();
        for key in ["stretch", "grow", "flow", "pivot", "z", "aspect"] {
            fields.remove(key);
        }
        if !single && painted && c["type"] == "container" && c["color"].is_null() {
            // the background of the panel is divided between the readings
            let pad = side(panel) * scale / own;
            at[0] -= pad * own;
            size[0] += 2. * pad;
            n["color"] = panel["color"].clone();
            let old = &c["padding"];
            let get = |i: usize| old.as_f64().or(old[i].as_f64());
            let (left, top) = (get(0).unwrap_or(0.), get(1).unwrap_or(0.));
            n["padding"] = json!([
                left + pad,
                top,
                get(2).unwrap_or(left) + pad,
                get(3).unwrap_or(top)
            ]);
        }
        if r.size[0] > 0. && (n["type"] != "text" || n["size"].is_null()) {
            n["size"] = json!(size.map(|v| (v * 10.).round() / 10.))
        }
        if n["size"].is_null() && n["type"] == "container" {
            n["size"] = json!(["auto", "auto"])
        }
        n["anchor"] = json!("top-left");
        n["offset"] = json!(at.map(f64::round));
        if (own - 1.).abs() > 1e-6 {
            n["scale"] = json!((own * 1000.).round() / 1000.)
        }
        out.push(n)
    }
    out
}

/// (parent, index, node)
pub fn find<'a>(root: &'a Value, id: &str) -> Option<(Option<&'a str>, usize, &'a Value)> {
    for (i, n) in list(root).iter().enumerate() {
        if n["id"] == id {
            return Some((root["id"].as_str(), i, n));
        }
        if let Some(v) = find(n, id) {
            return Some(v);
        }
    }
    None
}

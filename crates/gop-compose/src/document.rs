use crate::{expand, scene::Scene};
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const MAX_BYTES: usize = 1 << 20;
pub type Row = Map<String, Value>;
pub type Tables = BTreeMap<String, Vec<Row>>;

/// A checked composition. Keeps the source JSON, so saving never loses editor data.
#[derive(Clone, Debug)]
pub struct Document {
    pub(crate) raw: Value,
    pub(crate) size: [f64; 2],
    pub(crate) scaling: Scaling,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scaling {
    Height,
    Fit,
    None,
}

impl Serialize for Document {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.raw.serialize(s)
    }
}

const FIELDS: &[&str] = &[
    "format",
    "version",
    "use",
    "requires",
    "canvas",
    "tokens",
    "styles",
    "components",
    "assets",
    "nodes",
    "editor",
    "extensions",
];

pub(crate) fn section<'a>(
    raw: &'a Value,
    name: &str,
) -> Result<Option<&'a Map<String, Value>>, String> {
    match raw.get(name) {
        None => Ok(None),
        Some(Value::Object(m)) => Ok(Some(m)),
        Some(_) => Err(format!("{name}: expected an object")),
    }
}

impl Document {
    pub fn parse(json: &str) -> Result<Self, String> {
        if json.len() > MAX_BYTES {
            return Err("composition exceeds 1 MiB".into());
        }
        Self::from_value(serde_json::from_str(json).map_err(|e| e.to_string())?)
    }

    pub fn from_value(raw: Value) -> Result<Self, String> {
        let top = raw.as_object().ok_or("expected a composition object")?;
        if raw["format"] != "gop-composition" {
            return Err(format!("unsupported format {}", raw["format"]));
        }
        let version: [u32; 2] = serde_json::from_value(raw["version"].clone())
            .map_err(|_| "version: expected [major, minor]")?;
        if version[0] != 1 {
            return Err(format!("unsupported major version {}", version[0]));
        }
        if let Some(name) = top.keys().find(|k| !FIELDS.contains(&k.as_str())) {
            return Err(format!("unknown field {name}"));
        }
        let requires: Vec<String> = match top.get("requires") {
            None => vec![],
            Some(v) => serde_json::from_value(v.clone()).map_err(|_| "requires: expected names")?,
        };
        if let Some(feature) = requires.first() {
            return Err(format!("unsupported requirement {feature}"));
        }
        let canvas = section(&raw, "canvas")?.ok_or("missing canvas")?;
        if let Some(name) = canvas.keys().find(|k| *k != "size" && *k != "scaling") {
            return Err(format!("canvas: unknown field {name}"));
        }
        let size: [f64; 2] = serde_json::from_value(raw["canvas"]["size"].clone())
            .map_err(|_| "canvas: expected size [width, height]")?;
        if !size.iter().all(|v| (1.0..=32768.).contains(v)) {
            return Err("canvas: size out of range".into());
        }
        let scaling = match canvas.get("scaling").and_then(Value::as_str) {
            None | Some("height") => Scaling::Height,
            Some("fit") => Scaling::Fit,
            Some("none") => Scaling::None,
            Some(other) => return Err(format!("canvas: unknown scaling {other}")),
        };
        for name in ["tokens", "styles", "components", "assets"] {
            section(&raw, name)?;
        }
        let doc = Self { raw, size, scaling };
        expand::check_definitions(&doc.raw)?;
        doc.scene(&Tables::new())?;
        Ok(doc)
    }

    pub fn scene(&self, tables: &Tables) -> Result<Scene, String> {
        Scene::build(self, tables)
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }

    /// Asset id to file name inside the project directory.
    pub fn assets(&self) -> BTreeMap<String, String> {
        self.raw["assets"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, v)| Some((id.clone(), v["file"].as_str()?.to_owned())))
            .collect()
    }
}

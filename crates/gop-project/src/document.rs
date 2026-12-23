use crate::{asset_path, check, invalid, Result};
use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;

struct Depth(u8);

impl<'de> DeserializeSeed<'de> for Depth {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Depth {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        if self.0 >= 64 {
            return Err(A::Error::custom("JSON depth exceeded"));
        }
        let mut obj = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if obj.contains_key(&key) {
                return Err(A::Error::custom("duplicate JSON key"));
            }
            obj.insert(key, map.next_value_seed(Depth(self.0 + 1))?);
        }
        Ok(Value::Object(obj))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        if self.0 >= 64 {
            return Err(A::Error::custom("JSON depth exceeded"));
        }
        let mut arr = Vec::new();
        while let Some(value) = seq.next_element_seed(Depth(self.0 + 1))? {
            arr.push(value)
        }
        Ok(Value::Array(arr))
    }
    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_str<E>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
}

pub fn json(bytes: &[u8]) -> Result<Value> {
    let mut d = serde_json::Deserializer::from_slice(bytes);
    let value = Depth(0).deserialize(&mut d)?;
    d.end()?;
    Ok(value)
}

// units such as "/s" are text, "/home/name" is somebody's directory
fn absolute(s: &str) -> bool {
    let directory = |rest: &str| {
        rest.split_once('/')
            .is_some_and(|(d, _)| !d.contains(' ') && !d.is_empty())
    };
    s.strip_prefix('/').is_some_and(directory)
        || s.starts_with("\\\\")
        || (s.as_bytes().get(1) == Some(&b':') && matches!(s.as_bytes().get(2), Some(b'/' | b'\\')))
}

pub fn has_path(v: &Value) -> bool {
    match v {
        Value::Object(m) => m.iter().any(|(k, v)| absolute(k) || has_path(v)),
        Value::Array(a) => a.iter().any(has_path),
        Value::String(s) => absolute(s),
        _ => false,
    }
}

pub struct Composition {
    pub kind: String,
    pub assets: BTreeMap<String, String>,
}

#[derive(PartialEq)]
pub enum Source {
    Local,
    Export,
    Package,
}

pub fn parse(bytes: &mut Vec<u8>, source: Source) -> Result<Composition> {
    let mut doc = json(bytes)?;
    check(
        doc["format"] == "gop-composition",
        "invalid composition format",
    )?;
    check(
        doc["version"]
            .as_array()
            .is_some_and(|v| v.len() == 2 && v[0] == 1 && v[1].is_u64()),
        "unsupported composition version",
    )?;
    let kind = match doc.get("use") {
        None => "hud",
        Some(v) => v
            .as_str()
            .ok_or_else(|| invalid("invalid composition use"))?,
    };
    check(
        matches!(kind, "hud" | "benchmark" | "stream" | "graphic"),
        "unsupported composition use",
    )?;
    let mut composition = Composition {
        kind: kind.to_owned(),
        assets: BTreeMap::new(),
    };
    if let Some(assets) = doc.get("assets") {
        let assets = assets
            .as_object()
            .ok_or_else(|| invalid("assets must be a map"))?;
        for (id, asset) in assets {
            let path = asset["file"]
                .as_str()
                .ok_or_else(|| invalid("missing asset file"))?;
            check(asset_path(path), "invalid asset path")?;
            composition.assets.insert(id.clone(), path.to_owned());
        }
    }
    if source == Source::Export
        && doc
            .as_object_mut()
            .and_then(|o| o.remove("editor"))
            .is_some()
    {
        *bytes = serde_json::to_vec(&doc)?;
    }
    if source != Source::Local {
        check(
            doc.get("editor").is_none() && !has_path(&doc),
            "private data or absolute path in composition",
        )?;
    }
    Ok(composition)
}

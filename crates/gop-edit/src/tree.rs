use super::*;
use std::collections::BTreeSet;

pub(crate) mod geometry;
use geometry::*;

pub(crate) fn root<'a>(doc: &'a Value, scope: Scope) -> Result<&'a Value> {
    match scope {
        Scope::Page => Ok(doc),
        Scope::Component(c) => doc["components"]
            .get(c)
            .ok_or_else(|| format!("unknown component {c}")),
    }
}

pub(crate) fn root_mut<'a>(doc: &'a mut Value, scope: Scope) -> Result<&'a mut Value> {
    match scope {
        Scope::Page => Ok(doc),
        Scope::Component(c) => doc
            .get_mut("components")
            .and_then(|v| v.get_mut(c))
            .ok_or_else(|| format!("unknown component {c}")),
    }
}

pub(crate) fn children(v: &Value) -> &[Value] {
    v["nodes"].as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn find<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    children(v)
        .iter()
        .find_map(|n| if n["id"] == id { Some(n) } else { find(n, id) })
}

pub(crate) fn find_mut<'a>(v: &'a mut Value, id: &str) -> Option<&'a mut Value> {
    v.get_mut("nodes")?
        .as_array_mut()?
        .iter_mut()
        .find_map(|n| {
            if n["id"] == id {
                Some(n)
            } else {
                find_mut(n, id)
            }
        })
}

pub(crate) fn node_mut<'a>(doc: &'a mut Value, scope: Scope, id: &str) -> Result<&'a mut Value> {
    find_mut(root_mut(doc, scope)?, id).ok_or_else(|| format!("unknown node {id}"))
}

pub(crate) fn walk(v: &Value, f: &mut impl FnMut(&Value)) {
    for n in children(v) {
        f(n);
        walk(n, f)
    }
}

pub(crate) fn visit(v: &mut Value, f: &mut impl FnMut(&mut Value) -> Result<()>) -> Result<()> {
    if let Some(nodes) = v.get_mut("nodes").and_then(Value::as_array_mut) {
        for n in nodes {
            f(n)?;
            visit(n, f)?;
        }
    }
    Ok(())
}

pub(crate) fn validate_tree(doc: &Value) -> Result<()> {
    for r in std::iter::once(doc).chain(
        doc["components"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values()),
    ) {
        let mut ids = BTreeSet::new();
        let mut error = None;
        walk(r, &mut |n| {
            let id = n["id"].as_str().unwrap_or_default();
            if id.trim().is_empty()
                || id.contains('/')
                || id.len() > 128
                || !ids.insert(id.to_owned())
            {
                error = Some(format!("invalid or duplicate node id {id}"));
            }
        });
        if let Some(e) = error {
            return Err(e);
        }
    }
    Ok(())
}

pub(crate) fn parent<'a>(v: &'a Value, id: &str) -> Result<(Option<&'a str>, usize)> {
    for (i, n) in children(v).iter().enumerate() {
        if n["id"] == id {
            return Ok((v["id"].as_str(), i));
        }
        if let Ok(p) = parent(n, id) {
            return Ok(p);
        }
    }
    Err(format!("unknown node {id}"))
}

pub(crate) fn list<'a>(
    doc: &'a mut Value,
    s: Scope,
    p: Option<&str>,
) -> Result<&'a mut Vec<Value>> {
    let owner = if let Some(id) = p {
        let n = node_mut(doc, s, id)?;
        if n["type"] != "group" && n["type"] != "container" {
            return Err(format!("{id} cannot contain nodes"));
        }
        n
    } else {
        root_mut(doc, s)?
    };
    owner
        .as_object_mut()
        .ok_or("invalid parent")?
        .entry("nodes")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| "invalid nodes".into())
}

pub(crate) fn unlocked(n: &Value) -> Result<()> {
    if n["editor"]["locked"] == true {
        return Err(format!("node {} is locked", n["id"]));
    }
    for child in children(n) {
        unlocked(child)?
    }
    Ok(())
}

pub(crate) fn geometry_field(key: &str) -> bool {
    matches!(
        key,
        "anchor"
            | "pivot"
            | "offset"
            | "size"
            | "stretch"
            | "aspect"
            | "scale"
            | "flow"
            | "grow"
            | "z"
            | "padding"
            | "gap"
            | "direction"
            | "justify"
            | "fit"
            | "align"
            | "x"
            | "y"
    )
}

fn property(node: &mut Value, path: &str, value: Option<Value>) -> Result<()> {
    let keys: Vec<_> = path.split('.').collect();
    let (last, parents) = keys.split_last().unwrap();
    if keys.contains(&"") || keys.len() > 64 || matches!(keys[0], "nodes" | "id" | "type") {
        return Err(format!("invalid property path {path}"));
    }
    if geometry_field(keys[0])
        || matches!(
            keys[0],
            "bind" | "rules" | "overrides" | "params" | "component" | "style"
        )
    {
        unlocked(node)?
    }
    let mut target = node;
    for key in parents {
        target = match target {
            Value::Object(map) => {
                if value.is_none() && !map.contains_key(*key) {
                    return Err("missing property".into());
                }
                map.entry(*key).or_insert_with(|| json!({}))
            }
            Value::Array(a) => a.get_mut(index(key)?).ok_or("index out of range")?,
            _ => return Err(format!("cannot descend into {key}")),
        };
    }
    match target {
        Value::Object(map) => {
            if let Some(v) = value {
                map.insert(last.to_string(), v);
            } else {
                map.remove(*last).ok_or("missing property")?;
            }
        }
        Value::Array(a) => {
            let i = index(last)?;
            if i >= a.len() {
                return Err("index out of range".into());
            }
            if let Some(v) = value {
                a[i] = v
            } else {
                a.remove(i);
            }
        }
        _ => return Err("invalid property parent".into()),
    }
    Ok(())
}

fn index(key: &str) -> Result<usize> {
    key.parse()
        .map_err(|_| format!("expected array index, got {key}"))
}

fn z(node: &Value) -> i64 {
    node["z"].as_i64().unwrap_or_default()
}

impl Editor {
    pub fn insert(&mut self, s: Scope, p: Option<&str>, index: usize, node: Value) -> Result<()> {
        self.edit("insert", |d| {
            let nodes = list(d, s, p)?;
            if index > nodes.len() {
                return Err("index out of range".into());
            }
            nodes.insert(index, node);
            Ok(())
        })
    }

    pub fn remove(&mut self, s: Scope, id: &str) -> Result<()> {
        self.edit("remove", |d| {
            let (p, i) = parent(root(d, s)?, id)?;
            let nodes = list(d, s, p.map(str::to_owned).as_deref())?;
            unlocked(&nodes[i])?;
            nodes.remove(i);
            Ok(())
        })
    }

    pub fn set(&mut self, s: Scope, id: &str, path: &str, value: Value) -> Result<()> {
        self.edit("set property", |d| {
            property(node_mut(d, s, id)?, path, Some(value))
        })
    }

    /// Several properties at once. `None` removes one. Only the result has to be valid.
    pub fn set_all(
        &mut self,
        s: Scope,
        id: &str,
        values: Vec<(String, Option<Value>)>,
    ) -> Result<()> {
        self.edit("set properties", |d| {
            let node = node_mut(d, s, id)?;
            for (path, value) in values {
                property(node, &path, value)?;
            }
            Ok(())
        })
    }

    pub fn clear(&mut self, s: Scope, id: &str, path: &str) -> Result<()> {
        self.edit("clear property", |d| {
            property(node_mut(d, s, id)?, path, None)
        })
    }

    pub fn lock(&mut self, s: Scope, id: &str, locked: bool) -> Result<()> {
        self.edit("lock", |d| {
            property(node_mut(d, s, id)?, "editor.locked", Some(json!(locked)))
        })
    }

    pub fn hide(&mut self, s: Scope, id: &str, hidden: bool) -> Result<()> {
        self.edit("hide", |d| {
            property(node_mut(d, s, id)?, "editor.hidden", Some(json!(hidden)))
        })
    }

    pub fn rename(&mut self, s: Scope, id: &str, new: &str) -> Result<()> {
        self.edit("rename", |d| {
            components::rewrite_paths(d, s, &[(id.to_owned(), new.to_owned())])?;
            node_mut(d, s, id)?["id"] = json!(new);
            Ok(())
        })
    }

    pub fn reorder(&mut self, s: Scope, id: &str, layer: Layer) -> Result<()> {
        self.edit("reorder", |d| {
            let (p, _) = parent(root(d, s)?, id)?;
            let nodes = list(d, s, p.map(str::to_owned).as_deref())?;
            nodes.sort_by_key(z);
            let from = nodes.iter().position(|v| v["id"] == id).unwrap();
            let last = nodes.len() - 1;
            let to = match layer {
                Layer::Front => last,
                Layer::Back => 0,
                Layer::Up => (from + 1).min(last),
                Layer::Down => from.saturating_sub(1),
                Layer::Index(i) => i,
            };
            if to > last {
                return Err("index out of range".into());
            }
            unlocked(&nodes[from])?;
            let level = z(&nodes[to]);
            let mut n = nodes.remove(from);
            if z(&n) != level {
                n["z"] = json!(level)
            }
            nodes.insert(to, n);
            Ok(())
        })
    }

    pub fn reparent(&mut self, s: Scope, id: &str, to: Option<&str>, index: usize) -> Result<()> {
        self.edit("reparent", |d| {
            let r = root(d, s)?;
            let (from, i) = parent(r, id)?;
            let frames = if from != to {
                frames(d, s, from, to)?
            } else {
                None
            };
            let mut n = list(d, s, from.map(str::to_owned).as_deref())?.remove(i);
            unlocked(&n)?;
            if let Some((old, new)) = frames {
                relocate(d, &mut n, old, new)?;
            }
            let dest = list(d, s, to)?;
            if index > dest.len() {
                return Err("index out of range".into());
            }
            dest.insert(index, n);
            Ok(())
        })
    }

    pub fn group(&mut self, s: Scope, ids: &[&str], id: &str) -> Result<()> {
        self.edit("group", |d| {
            let (p, _) = parent(root(d, s)?, ids.first().ok_or("empty selection")?)?;
            let in_flow =
                p.is_some_and(|p| find(root(d, s).unwrap(), p).unwrap()["type"] == "container");
            let nodes = list(d, s, p.map(str::to_owned).as_deref())?;
            let mut inner = Vec::new();
            let mut first = nodes.len();
            for i in (0..nodes.len()).rev() {
                if ids.contains(&nodes[i]["id"].as_str().unwrap_or_default()) {
                    unlocked(&nodes[i])?;
                    first = i;
                    inner.push(nodes.remove(i));
                }
            }
            if inner.len() != ids.len() {
                return Err("expected distinct siblings".into());
            }
            inner.reverse();
            let level = inner.iter().map(z).min().unwrap();
            let mut group = json!({"id":id,"type":"group","stretch":[[0,0],[0,0]],"nodes":inner});
            if level != 0 {
                group["z"] = json!(level)
            }
            if in_flow {
                group["flow"] = json!("absolute")
            }
            nodes.insert(first, group);
            Ok(())
        })
    }

    pub fn ungroup(&mut self, s: Scope, id: &str) -> Result<()> {
        self.edit("ungroup", |d| {
            let (p, i) = parent(root(d, s)?, id)?;
            let g = find(root(d, s)?, id).unwrap();
            if g["type"] != "group" {
                return Err("expected a group".into());
            }
            unlocked(g)?;
            let mut inner = children(g).to_vec();
            if !neutral(g) {
                if let Some((old, new)) = frames(d, s, Some(id), p)? {
                    for n in &mut inner {
                        relocate(d, n, old, new)?;
                    }
                }
            }
            let nodes = list(d, s, p.map(str::to_owned).as_deref())?;
            nodes.splice(i..=i, inner);
            Ok(())
        })
    }
}

use super::*;
use std::collections::{BTreeMap, BTreeSet};

const TABLES: [&str; 4] = ["components", "styles", "tokens", "assets"];
type Names = BTreeMap<(&'static str, String), String>;

fn references(
    v: &mut Value,
    kind: &'static str,
    doc: &Value,
    f: &mut impl FnMut(&'static str, &mut String),
) {
    match v {
        Value::String(s) if s.starts_with('$') && !s.starts_with("$$") => {
            let mut key = s[1..].to_string();
            f("tokens", &mut key);
            *s = format!("${key}");
        }
        Value::String(s) if !kind.is_empty() && !s.starts_with('@') => f(kind, s),
        Value::Array(a) => {
            for item in a {
                references(item, kind, doc, f)
            }
        }
        Value::Object(m) => {
            let owner = m
                .get("component")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let asset = m.get("type").is_some_and(|t| t == "asset");
            for (key, value) in m {
                match (kind, key.as_str()) {
                    ("node", "id" | "name" | "extensions" | "editor")
                    | ("definition", "name" | "editor" | "extensions" | "revision" | "size") => {
                        continue
                    }
                    ("node" | "definition", "nodes") => references(value, "node", doc, f),
                    ("node", "params") => {
                        for (k, v) in value.as_object_mut().into_iter().flatten() {
                            let kind = if doc["components"][&owner]["params"][k]["type"] == "asset"
                            {
                                "assets"
                            } else {
                                ""
                            };
                            references(v, kind, doc, f)
                        }
                    }
                    ("node", "overrides") => {
                        for patch in value
                            .as_object_mut()
                            .into_iter()
                            .flat_map(|m| m.values_mut())
                        {
                            references(patch, "node", doc, f)
                        }
                    }
                    ("definition", "params") => {
                        for spec in value
                            .as_object_mut()
                            .into_iter()
                            .flat_map(|m| m.values_mut())
                        {
                            references(spec, "param", doc, f)
                        }
                    }
                    ("param", "default") if asset => references(value, "assets", doc, f),
                    ("node", "component") => references(value, "components", doc, f),
                    ("node", "asset") => references(value, "assets", doc, f),
                    ("node" | "", "style") => references(value, "styles", doc, f),
                    _ => references(value, "", doc, f),
                }
            }
        }
        _ => {}
    }
}

fn rewrite(doc: &mut Value, names: &Names) {
    let model = doc.clone();
    let mut replace = |table, key: &mut String| {
        if let Some(new) = names.get(&(table, key.clone())) {
            key.clone_from(new)
        }
    };
    references(&mut doc["nodes"], "node", &model, &mut replace);
    for table in ["components", "tokens", "styles"] {
        let kind = if table == "components" {
            "definition"
        } else {
            ""
        };
        for value in doc
            .get_mut(table)
            .and_then(Value::as_object_mut)
            .into_iter()
            .flat_map(|m| m.values_mut())
        {
            references(value, kind, &model, &mut replace)
        }
    }
}

pub(crate) fn rename(doc: &mut Value, table: &'static str, old: &str, new: &str) -> Result<()> {
    if new.trim().is_empty() || doc[table].get(new).is_some() {
        return Err(format!("invalid or duplicate name {new}"));
    }
    if doc[table].get(old).is_none() {
        return Err(format!("unknown name {old}"));
    }
    rewrite(
        doc,
        &Names::from([((table, old.to_owned()), new.to_owned())]),
    );
    let t = section(doc, table)?;
    let v = t.remove(old).ok_or("missing entry")?;
    t.insert(new.to_owned(), v);
    Ok(())
}

pub(crate) fn delete(doc: &mut Value, table: &'static str, name: &str) -> Result<()> {
    let mut used = false;
    let mut copy = doc.clone();
    let mut see = |t: &'static str, k: &mut String| used |= t == table && k == name;
    references(&mut copy["nodes"], "node", doc, &mut see);
    for part in ["components", "tokens", "styles"] {
        let kind = if part == "components" {
            "definition"
        } else {
            ""
        };
        for v in copy
            .get_mut(part)
            .and_then(Value::as_object_mut)
            .into_iter()
            .flat_map(|m| m.values_mut())
        {
            references(v, kind, doc, &mut see)
        }
    }
    if used {
        return Err(format!("{name} is still used"));
    }
    section(doc, table)?
        .remove(name)
        .ok_or_else(|| format!("unknown name {name}"))?;
    Ok(())
}

fn export(doc: &Value, nodes: Vec<Value>, component: Option<&str>) -> Result<Value> {
    let mut part =
        json!({"format":"gop-composition","version":[1,0],"canvas":doc["canvas"],"nodes":nodes});
    let mut pending = Vec::new();
    if let Some(name) = component {
        pending.push(("components", name.to_owned()))
    }
    references(&mut part["nodes"], "node", doc, &mut |t, k| {
        pending.push((t, k.clone()))
    });
    while let Some((table, key)) = pending.pop() {
        if part[table].get(&key).is_some() {
            continue;
        }
        let mut v = doc[table]
            .get(&key)
            .ok_or_else(|| format!("missing {table} entry {key}"))?
            .clone();
        if table != "assets" {
            let kind = if table == "components" {
                "definition"
            } else {
                ""
            };
            references(&mut v, kind, doc, &mut |t, k| pending.push((t, k.clone())));
        }
        section(&mut part, table)?.insert(key, v);
    }
    Ok(json!({"document":part,"component":component}))
}

fn import(doc: &mut Value, fragment: &Value, library: bool) -> Result<(Value, Option<String>)> {
    encode(fragment)?;
    let mut part = fragment["document"].clone();
    validate_tree(&part)?;
    Document::from_value(part.clone())?;
    let component = fragment["component"].as_str();
    if library != component.is_some()
        || component
            .is_some_and(|k| part["components"].get(k).is_none() || !children(&part).is_empty())
    {
        return Err("wrong fragment kind or missing component".into());
    }
    let mut names = Names::new();
    // what the document already has in the same form is shared, the rest only joins it
    let agrees = !library
        && TABLES.iter().all(|t| {
            let entries = part[*t].as_object().into_iter().flatten();
            entries
                .into_iter()
                .all(|(k, v)| doc[*t].get(k).is_none_or(|old| old == v))
        });
    if agrees {
        for table in TABLES {
            if let Some(entries) = part.get_mut(table).and_then(Value::as_object_mut) {
                let entries = std::mem::take(entries);
                if !entries.is_empty() {
                    section(doc, table)?.extend(entries)
                }
            }
        }
    } else {
        for table in TABLES {
            let mut reserved: BTreeSet<_> = part[table]
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys().cloned())
                .collect();
            for key in part[table].as_object().into_iter().flat_map(|m| m.keys()) {
                if doc[table].get(key).is_none() {
                    continue;
                }
                let new = unique(key, |k| reserved.contains(k) || doc[table].get(k).is_some());
                reserved.insert(new.clone());
                names.insert((table, key.clone()), new);
            }
        }
        rewrite(&mut part, &names);
        for table in TABLES {
            if let Some(entries) = part.get_mut(table).and_then(Value::as_object_mut) {
                let dest = section(doc, table)?;
                for (key, v) in std::mem::take(entries) {
                    let new = names.get(&(table, key.clone())).cloned().unwrap_or(key);
                    dest.insert(new, v);
                }
            }
        }
    }
    let name = component.map(|key| {
        names
            .get(&("components", key.to_owned()))
            .cloned()
            .unwrap_or_else(|| key.to_owned())
    });
    Ok((part, name))
}

fn paste(
    doc: &mut Value,
    s: Scope,
    p: Option<&str>,
    index: usize,
    mut part: Value,
) -> Result<Vec<String>> {
    let ids = |v: &Value| {
        let mut out = BTreeSet::new();
        walk(v, &mut |n| {
            out.insert(n["id"].as_str().unwrap_or_default().to_owned());
        });
        out
    };
    let mut used = ids(root(doc, s)?);
    let own = ids(&part);
    visit(&mut part, &mut |n| {
        let old = n["id"].as_str().ok_or("missing id")?;
        let new = unique(old, |key| {
            used.contains(key) || (key != old && own.contains(key))
        });
        used.insert(new.clone());
        n["id"] = json!(new);
        Ok(())
    })?;
    let dest = list(doc, s, p)?;
    let nodes = part["nodes"].as_array_mut().ok_or("missing nodes")?;
    if nodes.is_empty() || index > dest.len() {
        return Err("empty clipboard or invalid index".into());
    }
    let ids = nodes
        .iter()
        .map(|n| n["id"].as_str().unwrap().to_owned())
        .collect();
    dest.splice(index..index, std::mem::take(nodes));
    Ok(ids)
}

impl Editor {
    pub fn export_component(&self, name: &str) -> Result<Value> {
        export(self.raw(), vec![], Some(name))
    }

    pub fn import_component(&mut self, fragment: &Value) -> Result<String> {
        self.edit("import component", |doc| {
            import(doc, fragment, true)?
                .1
                .ok_or_else(|| "missing component".into())
        })
    }

    pub fn copy(&self, s: Scope, ids: &[&str]) -> Result<Value> {
        if ids.is_empty() {
            return Err("empty selection".into());
        }
        let nodes = ids
            .iter()
            .map(|id| self.node(s, id).cloned())
            .collect::<Result<Vec<_>>>()?;
        let fragment = export(self.raw(), nodes, None)?;
        validate_tree(&fragment["document"])?;
        Ok(fragment)
    }

    pub fn paste(
        &mut self,
        s: Scope,
        p: Option<&str>,
        index: usize,
        fragment: &Value,
    ) -> Result<Vec<String>> {
        self.edit("paste", |doc| {
            let (part, _) = import(doc, fragment, false)?;
            paste(doc, s, p, index, part)
        })
    }

    pub fn duplicate(&mut self, s: Scope, id: &str) -> Result<String> {
        self.edit("duplicate", |doc| {
            let r = root(doc, s)?;
            let (p, i) = parent(r, id)?;
            let part = json!({"nodes":[find(r,id).unwrap()]});
            Ok(paste(doc, s, p.map(str::to_owned).as_deref(), i + 1, part)?.remove(0))
        })
    }
}

use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn resolve_tokens(doc: &Value, v: &Value, depth: usize) -> Result<Value> {
    if depth > 16 {
        return Err("token nesting too deep".into());
    }
    match v {
        Value::String(s) if s.starts_with('$') && !s.starts_with("$$") => resolve_tokens(
            doc,
            doc["tokens"].get(&s[1..]).ok_or("missing token")?,
            depth + 1,
        ),
        Value::Array(a) => a
            .iter()
            .map(|x| resolve_tokens(doc, x, depth + 1))
            .collect::<Result<Vec<_>>>()
            .map(Value::Array),
        Value::Object(m) => m
            .iter()
            .map(|(k, x)| Ok((k.clone(), resolve_tokens(doc, x, depth + 1)?)))
            .collect::<Result<Object>>()
            .map(Value::Object),
        _ => Ok(v.clone()),
    }
}

fn instance(n: &Value) -> Result<&str> {
    if n["type"] != "instance" {
        return Err("expected an instance".into());
    }
    n["component"]
        .as_str()
        .ok_or_else(|| "missing component".into())
}

fn rewrite_path(
    doc: &Value,
    mut owner: String,
    path: &str,
    target: &str,
    changes: &[(String, String)],
) -> String {
    let mut parts = path.split('/').peekable();
    let mut prefix: Vec<String> = Vec::new();
    while let Some(part) = parts.next() {
        if owner == target {
            let rest = std::iter::once(part)
                .chain(parts)
                .collect::<Vec<_>>()
                .join("/");
            for (old, new) in changes {
                if rest == *old || rest.strip_prefix(old).is_some_and(|s| s.starts_with('/')) {
                    prefix.push(format!("{new}{}", &rest[old.len()..]));
                    return prefix.join("/");
                }
            }
            break;
        }
        let Some(n) = find(&doc["components"][&owner], part) else {
            break;
        };
        let Some(next) = n["component"].as_str() else {
            break;
        };
        owner = next.to_owned();
        prefix.push(part.to_owned());
        if n["type"] == "repeat" {
            if let Some(row) = parts.next() {
                prefix.push(row.to_owned())
            }
        }
    }
    path.to_owned()
}

pub(crate) fn rewrite_paths(doc: &mut Value, s: Scope, changes: &[(String, String)]) -> Result<()> {
    let Scope::Component(target) = s else {
        return Ok(());
    };
    let old = doc.clone();
    let mut update = |node: &mut Value| {
        if node["type"] != "instance" {
            return Ok(());
        }
        let owner = instance(node)?.to_owned();
        if let Some(overrides) = node.get_mut("overrides").and_then(Value::as_object_mut) {
            for (path, v) in std::mem::take(overrides) {
                let new = rewrite_path(&old, owner.clone(), &path, target, changes);
                if overrides.insert(new, v).is_some() {
                    return Err("conflicting override paths".into());
                }
            }
        }
        Ok(())
    };
    visit(doc, &mut update)?;
    for def in section(doc, "components")?.values_mut() {
        visit(def, &mut update)?
    }
    Ok(())
}

fn substitute(v: &mut Value, params: &Object) -> Result<()> {
    match v {
        Value::String(s)
            if s.starts_with('@') && !s.starts_with("@@") && !s.starts_with("@row.") =>
        {
            *v = params
                .get(&s[1..])
                .ok_or_else(|| format!("unknown parameter {s}"))?
                .clone();
        }
        Value::Object(m) => {
            for child in m.values_mut() {
                substitute(child, params)?
            }
        }
        Value::Array(a) => {
            for child in a {
                substitute(child, params)?
            }
        }
        _ => {}
    }
    Ok(())
}

fn materialize(doc: &Value, n: &Value, def: &mut Value) -> Result<()> {
    let mut params = Object::new();
    for (key, spec) in def["params"].as_object().into_iter().flatten() {
        let mut v = n["params"]
            .get(key)
            .or_else(|| spec.get("default"))
            .ok_or_else(|| format!("missing parameter {key}"))?
            .clone();
        if spec["type"] == "text" {
            let resolved = resolve_tokens(doc, &v, 0)?;
            if resolved.is_number() {
                v = json!(resolved.to_string())
            }
            if resolved.is_null() {
                v = json!("–")
            }
        }
        params.insert(key.clone(), v);
    }
    visit(def, &mut |child| {
        for (k, v) in child.as_object_mut().ok_or("invalid child")? {
            if !matches!(
                k.as_str(),
                "id" | "name" | "nodes" | "editor" | "extensions"
            ) {
                substitute(v, &params)?
            }
        }
        Ok(())
    })?;
    apply_overrides(def, &n["overrides"], false)
}

fn apply_overrides(def: &mut Value, overrides: &Value, pushing: bool) -> Result<()> {
    for (path, patch) in overrides.as_object().into_iter().flatten() {
        let (id, rest) = path
            .split_once('/')
            .map_or((path.as_str(), None), |(a, b)| (a, Some(b)));
        let Some(child) = find_mut(def, id) else {
            if pushing {
                return Err(format!("unknown override target {id}"));
            }
            continue;
        };
        let m = patch.as_object().ok_or("invalid override")?;
        if pushing && m.keys().any(|k| geometry_field(k)) {
            unlocked(child)?
        }
        if let Some(rest) = rest {
            if child["type"] != "instance" {
                return Err(format!("cannot transfer override {path}"));
            }
            let map = section(child, "overrides")?
                .entry(rest)
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .ok_or("invalid nested override")?;
            overlay(map, m);
        } else {
            merge(child.as_object_mut().ok_or("invalid node")?, m);
        }
    }
    Ok(())
}

fn overlay(dst: &mut Object, src: &Object) {
    for (k, v) in src {
        if let (Some(Value::Object(a)), Value::Object(b)) = (dst.get_mut(k), v) {
            overlay(a, b)
        } else {
            dst.insert(k.clone(), v.clone());
        }
    }
}

fn available_ids(r: &Value, def: &mut Value) -> Result<BTreeMap<String, String>> {
    let mut used = BTreeSet::new();
    walk(r, &mut |n| {
        used.insert(n["id"].as_str().unwrap_or_default().to_owned());
    });
    let mut names = BTreeMap::new();
    visit(def, &mut |n| {
        let old = n["id"].as_str().ok_or("missing id")?.to_owned();
        let id = unique(&old, |name| used.contains(name));
        used.insert(id.clone());
        names.insert(old, id.clone());
        n["id"] = json!(id);
        Ok(())
    })?;
    Ok(names)
}

impl Editor {
    /// `measured` is the size on screen, needed when the node takes it from its content.
    pub fn create_component(
        &mut self,
        s: Scope,
        id: &str,
        base: &str,
        measured: Option<[f64; 2]>,
    ) -> Result<String> {
        self.edit("create component", |doc| {
            let size = match measured {
                Some(size) => size,
                None => geometry::base_size(doc, s, id)?,
            };
            let name = unique(base, |k| doc["components"].get(k).is_some());
            let mut child = node_mut(doc, s, id)?.clone();
            unlocked(&child)?;
            let mut instance = json!({"id":id,"type":"instance","component":name});
            let m = child.as_object_mut().ok_or("invalid node")?;
            let pivot = m.get("pivot").or_else(|| m.get("anchor")).cloned();
            for key in [
                "name", "anchor", "pivot", "offset", "size", "stretch", "aspect", "z", "flow",
                "grow", "editor",
            ] {
                if let Some(v) = m.remove(key) {
                    instance[key] = v
                }
            }
            if let Some(p) = pivot {
                child["pivot"] = p
            }
            child["stretch"] = json!([[0, 0], [0, 0]]);
            let mut def = json!({"size":size,"revision":1,"nodes":[child]});
            let mut changes = vec![];
            walk(&def, &mut |n| {
                let key = n["id"].as_str().unwrap_or_default();
                changes.push((key.to_owned(), format!("{id}/{key}")));
            });
            rewrite_paths(doc, s, &changes)?;
            if let Some(params) = root(doc, s)?.get("params") {
                let mut pass = Object::new();
                for key in params.as_object().ok_or("invalid parameters")?.keys() {
                    pass.insert(key.clone(), json!(format!("@{key}")));
                }
                if !pass.is_empty() {
                    def["params"] = params.clone();
                    instance["params"] = Value::Object(pass);
                }
            }
            *node_mut(doc, s, id)? = instance;
            section(doc, "components")?.insert(name.clone(), def);
            Ok(name)
        })
    }

    pub fn create_instance(
        &mut self,
        s: Scope,
        p: Option<&str>,
        id: &str,
        component: &str,
        params: Value,
    ) -> Result<()> {
        self.edit("create instance", |doc| {
            if doc["components"].get(component).is_none() {
                return Err("unknown component".into());
            }
            list(doc, s, p)?
                .push(json!({"type":"instance","id":id,"component":component,"params":params}));
            Ok(())
        })
    }

    pub fn overrides(&self, s: Scope, id: &str) -> Result<Object> {
        let n = self.node(s, id)?;
        instance(n)?;
        Ok(n["overrides"].as_object().cloned().unwrap_or_default())
    }

    pub fn set_override(
        &mut self,
        s: Scope,
        id: &str,
        path: &str,
        field: &str,
        value: Value,
    ) -> Result<()> {
        self.edit("set override", |doc| {
            if path.split('/').any(str::is_empty)
                || matches!(field, "nodes" | "type" | "id" | "component" | "")
            {
                return Err("invalid override".into());
            }
            let n = node_mut(doc, s, id)?;
            instance(n)?;
            if geometry_field(field) {
                unlocked(n)?
            }
            let patch = section(n, "overrides")?
                .entry(path)
                .or_insert_with(|| json!({}));
            patch
                .as_object_mut()
                .ok_or("invalid override")?
                .insert(field.to_string(), value);
            Ok(())
        })
    }

    pub fn clear_override(&mut self, s: Scope, id: &str, path: &str, field: &str) -> Result<()> {
        self.edit("clear override", |doc| {
            let n = node_mut(doc, s, id)?;
            instance(n)?;
            if geometry_field(field) {
                unlocked(n)?
            }
            let overrides = section(n, "overrides")?;
            let patch = overrides
                .get_mut(path)
                .and_then(Value::as_object_mut)
                .ok_or("unknown override")?;
            patch.remove(field).ok_or("unknown override field")?;
            if patch.is_empty() {
                overrides.remove(path);
            }
            if overrides.is_empty() {
                n.as_object_mut().unwrap().remove("overrides");
            }
            Ok(())
        })
    }

    pub fn set_param(&mut self, s: Scope, id: &str, key: &str, value: Value) -> Result<()> {
        self.edit("set parameter", |doc| {
            let name = instance(find(root(doc, s)?, id).ok_or("unknown instance")?)?;
            if doc["components"][name]["params"].get(key).is_none() {
                return Err(format!("unknown parameter {key}"));
            }
            let n = node_mut(doc, s, id)?;
            unlocked(n)?;
            section(n, "params")?.insert(key.to_owned(), value);
            Ok(())
        })
    }

    pub fn push_overrides(&mut self, s: Scope, id: &str) -> Result<()> {
        self.edit("push overrides", |doc| {
            let n = node_mut(doc, s, id)?;
            let name = instance(n)?.to_owned();
            let patches = n
                .as_object_mut()
                .unwrap()
                .remove("overrides")
                .ok_or("no overrides")?;
            apply_overrides(root_mut(doc, Scope::Component(&name))?, &patches, true)
        })
    }

    pub fn detach(&mut self, s: Scope, id: &str) -> Result<()> {
        self.edit("detach",|doc|{
            let n=find(root(doc,s)?,id).ok_or("unknown node")?;
            unlocked(n)?;
            let name=instance(n)?;
            let mut def=root(doc,Scope::Component(name))?.clone();
            materialize(doc,n,&mut def)?;
            let names=available_ids(root(doc,s)?,&mut def)?;
            let changes=names.into_iter().map(|(k,v)|(format!("{id}/{k}"),v)).collect::<Vec<_>>();
            let mut group=n.clone();
            let fields=group.as_object_mut().unwrap();
            for k in ["component","overrides","params","fit"]{fields.remove(k);}
            if !fields.contains_key("stretch") && !fields.contains_key("size"){fields.insert("size".into(),def["size"].clone());}
            group["type"]=json!("group");
            let mut inner=json!(children(&def));
            if n["fit"]=="scale"{
                let size=geometry::base_size(doc,s,id)?;
                let [w,h]:[f64;2]=serde_json::from_value(def["size"].clone()).map_err(|e|e.to_string())?;
                let scale=(size[0]/w).min(size[1]/h);
                let wrapper=unique("content",|key|find(root(doc,s).unwrap(),key).is_some()||find(&def,key).is_some());
                inner=json!([{"id":wrapper,"type":"group","anchor":"center","size":[w,h],"scale":scale,"nodes":inner}]);
            }
            group["nodes"]=inner;
            rewrite_paths(doc,s,&changes)?;
            *node_mut(doc,s,id)?=group;
            Ok(())
        })
    }

    pub fn component_users(&self, name: &str) -> Vec<(Scope<'_>, String)> {
        let mut users = Vec::new();
        let mut scan = |s, r: &Value| {
            walk(r, &mut |n| {
                if n["component"] == name {
                    users.push((s, n["id"].as_str().unwrap_or_default().to_owned()))
                }
            })
        };
        scan(Scope::Page, self.raw());
        for (k, r) in self.raw()["components"].as_object().into_iter().flatten() {
            scan(Scope::Component(k), r)
        }
        users
    }

    pub fn rename_component(&mut self, old: &str, new: &str) -> Result<()> {
        self.edit("rename component", |doc| {
            fragment::rename(doc, "components", old, new)
        })
    }

    pub fn delete_component(&mut self, name: &str) -> Result<()> {
        let users = self.component_users(name);
        if !users.is_empty() {
            return Err(format!("component {name} is used by {users:?}"));
        }
        self.edit("delete component", |doc| {
            let def = section(doc, "components")?
                .remove(name)
                .ok_or("unknown component")?;
            unlocked(&def)
        })
    }
}

use crate::document::{section, Row, Tables};
use crate::node::{style_applies, DYNAMIC, STYLE_FIELDS};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

type Object = Map<String, Value>;

pub const MAX_NODES: usize = 512;
pub const MAX_DEPTH: usize = 8;
pub const MAX_ROWS: usize = 64;
const PRIVATE: [&str; 4] = ["id", "name", "editor", "extensions"];

/// One object after styles, tokens, parameters and overrides have been applied.
pub struct Raw {
    pub id: String,
    pub props: Object,
    pub children: Vec<Raw>,
}

struct Overrides {
    path: String,
    values: Object,
    used: HashSet<String>,
}

struct Scope<'a> {
    prefix: String,
    params: Option<&'a Object>,
    row: Option<&'a Row>,
    stack: Vec<String>,
}

pub struct Expander<'a> {
    doc: &'a Value,
    tables: &'a Tables,
    overrides: Vec<Overrides>,
    count: usize,
    pub warnings: Vec<String>,
}

pub fn key(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 128 && !s.contains(|c: char| c.is_control())
}
fn local_id(s: &str) -> bool {
    key(s) && !s.contains('/')
}

pub fn merge(to: &mut Object, from: &Object) {
    for (k, v) in from {
        match (to.get_mut(k), v) {
            (_, Value::Null) => {
                to.remove(k);
            }
            (Some(Value::Object(a)), Value::Object(b)) => merge(a, b),
            _ => {
                to.insert(k.clone(), v.clone());
            }
        }
    }
}

pub fn check_definitions(doc: &Value) -> Result<(), String> {
    let empty = Tables::new();
    for (name, style) in section(doc, "styles")?.into_iter().flatten() {
        let style = style
            .as_object()
            .ok_or_else(|| format!("style {name}: expected an object"))?;
        if let Some(k) = style.keys().find(|k| !STYLE_FIELDS.contains(&k.as_str())) {
            return Err(format!("style {name}: unknown property {k}"));
        }
    }
    let mut e = Expander::new(doc, &empty);
    let scope = Scope {
        prefix: String::new(),
        params: None,
        row: None,
        stack: vec![],
    };
    for (name, value) in section(doc, "tokens")?.into_iter().flatten() {
        e.resolve(value, &scope, 0)
            .map_err(|why| format!("token {name}: {why}"))?;
    }
    for (name, asset) in section(doc, "assets")?.into_iter().flatten() {
        let file = asset["file"].as_str().unwrap_or_default();
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c);
        let valid = file
            .strip_prefix("assets/")
            .is_some_and(|f| !f.is_empty() && !f.starts_with('.') && f.chars().all(plain));
        if !valid || asset.as_object().is_some_and(|a| a.len() != 1) {
            return Err(format!(
                "asset {name}: expected {{\"file\": \"assets/name\"}}"
            ));
        }
    }
    for (name, c) in section(doc, "components")?.into_iter().flatten() {
        let c = c
            .as_object()
            .ok_or_else(|| format!("component {name}: expected an object"))?;
        let known = [
            "name",
            "revision",
            "size",
            "params",
            "nodes",
            "editor",
            "extensions",
        ];
        if !local_id(name) {
            return Err(format!("component {name:?}: invalid id"));
        }
        if let Some(k) = c.keys().find(|k| !known.contains(&k.as_str())) {
            return Err(format!("component {name}: unknown field {k}"));
        }
        let params = c.get("params").and_then(Value::as_object);
        let complete = params
            .into_iter()
            .flatten()
            .all(|(_, p)| p.get("default").is_some());
        if complete {
            e.count = 0;
            let probe = json!({"id": "probe", "type": "instance", "component": name});
            let node = e.node(&probe, &scope, 1)?;
            crate::scene::typed(node).map_err(|why| format!("component {name}: {why}"))?;
        }
    }
    Ok(())
}

pub fn expand(doc: &Value, tables: &Tables) -> Result<(Vec<Raw>, Vec<String>), String> {
    let mut e = Expander::new(doc, tables);
    let scope = Scope {
        prefix: String::new(),
        params: None,
        row: None,
        stack: vec![],
    };
    let nodes = doc.get("nodes").ok_or("missing nodes")?;
    let nodes = e.nodes(nodes, &scope, 1, "composition")?;
    Ok((nodes, e.warnings))
}

impl<'a> Expander<'a> {
    fn new(doc: &'a Value, tables: &'a Tables) -> Self {
        Self {
            doc,
            tables,
            overrides: vec![],
            count: 0,
            warnings: vec![],
        }
    }

    fn resolve(&self, v: &Value, scope: &Scope, depth: usize) -> Result<Value, String> {
        if depth > 16 {
            return Err("references nested too deeply or in a cycle".into());
        }
        Ok(match v {
            Value::String(s) if s.starts_with("$$") || s.starts_with("@@") => {
                Value::String(s[1..].to_owned())
            }
            Value::String(s) if s.starts_with('$') => {
                let token = self.doc["tokens"]
                    .get(&s[1..])
                    .ok_or_else(|| format!("unknown token {s}"))?;
                self.resolve(token, scope, depth + 1)?
            }
            Value::String(s) if s.starts_with("@row.") => match scope.row {
                Some(row) => row.get(&s[5..]).cloned().unwrap_or(Value::Null),
                None => return Err(format!("{s} used outside repeat")),
            },
            Value::String(s) if s.starts_with('@') => scope
                .params
                .and_then(|p| p.get(&s[1..]))
                .cloned()
                .ok_or_else(|| format!("unknown parameter {s}"))?,
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|v| self.resolve(v, scope, depth + 1))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(m) => Value::Object(self.resolve_map(m, scope, depth + 1)?),
            _ => v.clone(),
        })
    }
    fn resolve_map(&self, m: &Object, scope: &Scope, depth: usize) -> Result<Object, String> {
        m.iter()
            .map(|(k, v)| Ok((k.clone(), self.resolve(v, scope, depth)?)))
            .collect()
    }

    fn nodes(
        &mut self,
        list: &Value,
        scope: &Scope,
        depth: usize,
        owner: &str,
    ) -> Result<Vec<Raw>, String> {
        let list = list
            .as_array()
            .ok_or_else(|| format!("{owner}: nodes must be a list"))?;
        // a layer switched off in the editor is off everywhere, whatever its rules say
        let shown = list.iter().filter(|n| n["editor"]["hidden"] != true);
        shown.map(|n| self.node(n, scope, depth)).collect()
    }

    fn style(&self, name: &Value, kind: &str, id: &str) -> Result<Object, String> {
        let names = match name {
            Value::Array(list) => list.clone(),
            one => vec![one.clone()],
        };
        let mut out = Object::new();
        for name in names {
            let style = name
                .as_str()
                .and_then(|n| self.doc["styles"].get(n)?.as_object())
                .ok_or_else(|| format!("node {id}: unknown style {name}"))?;
            for (k, v) in style {
                if style_applies(kind, k) {
                    out.insert(k.clone(), v.clone());
                }
            }
        }
        Ok(out)
    }

    fn node(&mut self, v: &Value, scope: &Scope, depth: usize) -> Result<Raw, String> {
        let source = v.as_object().ok_or("expected a node object")?;
        let local = source.get("id").and_then(Value::as_str).unwrap_or_default();
        if !local_id(local) {
            return Err(format!("node {local:?}: invalid id"));
        }
        let id = format!("{}{local}", scope.prefix);
        self.count += 1;
        if self.count > MAX_NODES {
            return Err(format!("node {id}: more than {MAX_NODES} nodes"));
        }
        if depth > MAX_DEPTH {
            return Err(format!("node {id}: depth exceeds {MAX_DEPTH}"));
        }
        let kind = source
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("node {id}: missing type"))?
            .to_owned();

        let mut own = source.clone();
        let nodes = own.remove("nodes");
        for name in PRIVATE {
            own.remove(name);
        }
        // row references get their values per row, inside repeat
        let late = if kind == "repeat" {
            own.remove("params")
        } else {
            None
        };
        let mut own = self
            .resolve_map(&own, scope, 0)
            .map_err(|why| format!("node {id}: {why}"))?;
        if let Some(params) = late {
            own.insert("params".into(), params);
        }
        for layer in &mut self.overrides {
            let path = format!("{}{local}", layer.path);
            if let Some(change) = layer.values.get(&path).and_then(Value::as_object) {
                merge(&mut own, change);
                layer.used.insert(path);
            }
        }
        let mut props = Object::new();
        if let Some(style) = own.remove("style") {
            let style = self.style(&style, &kind, &id)?;
            props = self
                .resolve_map(&style, scope, 0)
                .map_err(|why| format!("node {id}: {why}"))?;
        }
        merge(&mut props, &own);
        for rule in props
            .get_mut("rules")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            let Some(set) = rule.get_mut("set").and_then(Value::as_object_mut) else {
                continue;
            };
            if let Some(name) = set.remove("style") {
                let style = self.style(&name, &kind, &id)?;
                let mut merged = self
                    .resolve_map(&style, scope, 0)
                    .map_err(|why| format!("node {id}: {why}"))?;
                merged.retain(|k, _| DYNAMIC.contains(&k.as_str()));
                merge(&mut merged, set);
                *set = merged;
            }
        }
        let children = match kind.as_str() {
            "group" | "container" => {
                let nodes = nodes.unwrap_or_else(|| json!([]));
                self.nodes(&nodes, scope, depth + 1, &id)?
            }
            "instance" => self.instance(&mut props, &id, local, scope, depth)?,
            "repeat" => self.repeat(&mut props, &id, local, scope, depth)?,
            _ if nodes.is_some() => return Err(format!("node {id}: {kind} has no children")),
            _ => vec![],
        };
        Ok(Raw {
            id,
            props,
            children,
        })
    }

    fn instance(
        &mut self,
        props: &mut Object,
        id: &str,
        local: &str,
        scope: &Scope,
        depth: usize,
    ) -> Result<Vec<Raw>, String> {
        let name = match props.remove("component") {
            Some(Value::String(s)) => s,
            _ => return Err(format!("node {id}: missing component")),
        };
        let doc = self.doc;
        let definition = doc["components"]
            .get(&name)
            .ok_or_else(|| format!("node {id}: unknown component {name}"))?;
        if scope.stack.contains(&name) {
            return Err(format!("node {id}: component {name} contains itself"));
        }
        let object = |v: Option<Value>, what: &str| match v {
            None => Ok(Object::new()),
            Some(Value::Object(m)) => Ok(m),
            Some(_) => Err(format!("node {id}: {what} must be an object")),
        };
        let given = object(props.remove("params"), "params")?;
        let empty = Object::new();
        let declared = match definition.get("params") {
            None => &empty,
            Some(Value::Object(m)) => m,
            Some(_) => return Err(format!("component {name}: params must be an object")),
        };
        if let Some(k) = given.keys().find(|k| !declared.contains_key(*k)) {
            self.warnings
                .push(format!("node {id}: component {name} has no parameter {k}"));
        }
        let mut params = Object::new();
        for (k, p) in declared {
            let value = match given.get(k) {
                Some(v) => v.clone(),
                None => {
                    let default = p
                        .get("default")
                        .ok_or_else(|| format!("node {id}: missing parameter {k}"))?;
                    let outside = Scope {
                        prefix: String::new(),
                        params: None,
                        row: None,
                        stack: vec![],
                    };
                    self.resolve(default, &outside, 0)
                        .map_err(|why| format!("component {name}, parameter {k}: {why}"))?
                }
            };
            let valid = match p["type"].as_str() {
                Some("source") => value.as_str().is_some_and(key),
                Some("number") => value.is_number(),
                Some("bool") => value.is_boolean(),
                Some("text") => value.is_string() || value.is_number() || value.is_null(),
                Some("color") => value.is_string() || value.is_object(),
                Some("icon") => value.is_string(),
                Some("asset") => value.as_str().is_some_and(key),
                _ => return Err(format!("component {name}: parameter {k} has no known type")),
            };
            if !valid {
                return Err(format!(
                    "node {id}: parameter {k} expects {}, got {value}",
                    p["type"]
                ));
            }
            let value = match (p["type"].as_str(), value) {
                (Some("text"), Value::Number(n)) => Value::String(n.to_string()),
                (Some("text"), Value::Null) => Value::String("–".into()),
                (_, v) => v,
            };
            params.insert(k.clone(), value);
        }
        let overrides = object(props.remove("overrides"), "overrides")?;
        for (path, change) in &overrides {
            let change = change
                .as_object()
                .ok_or_else(|| format!("node {id}: override {path} must be an object"))?;
            for fixed in ["id", "type", "nodes", "component"] {
                if change.contains_key(fixed) {
                    return Err(format!("node {id}: override {path} cannot change {fixed}"));
                }
            }
        }
        let size = definition.get("size").cloned().unwrap_or(Value::Null);
        let base: [f64; 2] = serde_json::from_value(size)
            .ok()
            .filter(|s: &[f64; 2]| s.iter().all(|v| (0.01..=32768.).contains(v)))
            .ok_or_else(|| format!("component {name}: expected size [width, height]"))?;
        props.insert("base".into(), json!(base));
        if !props.contains_key("stretch") {
            props.entry("size").or_insert_with(|| json!(base));
        }
        let mut stack = scope.stack.clone();
        stack.push(name.clone());
        let inner = Scope {
            prefix: format!("{id}/"),
            params: Some(&params),
            row: None,
            stack,
        };
        let outer: Vec<_> = self.overrides.iter().map(|l| l.path.clone()).collect();
        for layer in &mut self.overrides {
            layer.path += &format!("{local}/");
        }
        // the outermost instance has the last word
        self.overrides.insert(
            0,
            Overrides {
                path: String::new(),
                values: overrides,
                used: HashSet::new(),
            },
        );
        let nodes = definition.get("nodes").cloned().unwrap_or(json!([]));
        let children = self.nodes(&nodes, &inner, depth + 1, &format!("component {name}"));
        let layer = self.overrides.remove(0);
        for (layer, path) in self.overrides.iter_mut().zip(outer) {
            layer.path = path;
        }
        for path in layer.values.keys().filter(|p| !layer.used.contains(*p)) {
            self.warnings.push(format!(
                "node {id}: override target {path} no longer exists"
            ));
        }
        children
    }

    fn repeat(
        &mut self,
        props: &mut Object,
        id: &str,
        local: &str,
        scope: &Scope,
        depth: usize,
    ) -> Result<Vec<Raw>, String> {
        let component = props
            .remove("component")
            .ok_or_else(|| format!("node {id}: missing component"))?;
        let params = props.remove("params").unwrap_or_else(|| json!({}));
        let mut rows: Vec<Row> = match props.remove("rows") {
            Some(Value::String(name)) => self.tables.get(&name).cloned().unwrap_or_default(),
            Some(list) => serde_json::from_value(list).map_err(|_| {
                format!("node {id}: rows must be a table name or a list of objects")
            })?,
            None => return Err(format!("node {id}: missing rows")),
        };
        if let Some(sort) = props.remove("sort") {
            let field = sort.as_str().unwrap_or_default().to_owned();
            let (field, down) = match field.strip_prefix('-') {
                Some(f) => (f.to_owned(), true),
                None => (field, false),
            };
            let number = |r: &Row| r.get(&field).and_then(Value::as_f64).unwrap_or(f64::MIN);
            rows.sort_by(|a, b| number(a).total_cmp(&number(b)));
            if down {
                rows.reverse();
            }
        }
        let limit = props
            .remove("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(MAX_ROWS as u64) as usize;
        if rows.len().min(limit) > MAX_ROWS {
            return Err(format!("node {id}: more than {MAX_ROWS} rows"));
        }
        rows.truncate(limit);
        let outer: Vec<_> = self.overrides.iter().map(|l| l.path.clone()).collect();
        for layer in &mut self.overrides {
            layer.path += &format!("{local}/");
        }
        let mut seen = HashSet::new();
        let mut out = vec![];
        for (i, row) in rows.iter().enumerate() {
            let name = match row.get("id") {
                Some(Value::String(s)) => s.replace('/', "_"),
                Some(Value::Number(n)) => n.to_string(),
                _ => i.to_string(),
            };
            if !seen.insert(name.clone()) {
                return Err(format!("node {id}: duplicate row {name}"));
            }
            let inner = Scope {
                prefix: format!("{id}/"),
                params: scope.params,
                row: Some(row),
                stack: scope.stack.clone(),
            };
            let node =
                json!({"id": name, "type": "instance", "component": component, "params": params});
            out.push(self.node(&node, &inner, depth + 1)?);
        }
        for (layer, path) in self.overrides.iter_mut().zip(outer) {
            layer.path = path;
        }
        Ok(out)
    }
}

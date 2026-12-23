use super::*;
use gop_compose::node::style_applies;

fn own(node: &Value) -> Object {
    let kind = node["type"].as_str().unwrap_or_default();
    let visual = |k: &str| style_applies(kind, k);
    let fields = node.as_object().into_iter().flatten();
    fields
        .filter(|(k, _)| visual(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// Visual properties of a node with its shared styles folded in.
fn look(doc: &Value, node: &Value) -> Object {
    let names = match &node["style"] {
        Value::Array(list) => list.clone(),
        Value::Null => vec![],
        one => vec![one.clone()],
    };
    let mut out = Object::new();
    for name in names.iter().filter_map(Value::as_str) {
        let kind = node["type"].as_str().unwrap_or_default();
        for (k, v) in doc["styles"][name].as_object().into_iter().flatten() {
            if style_applies(kind, k) {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    merge(&mut out, &own(node));
    out
}

fn free_name(doc: &Value, table: &str, name: &str) -> Result<()> {
    if name.trim().is_empty() || doc[table].get(name).is_some() {
        return Err(format!("invalid or duplicate name {name}"));
    }
    Ok(())
}

impl Editor {
    pub fn copy_style(&self, s: Scope, id: &str) -> Result<Value> {
        let node = self.node(s, id)?;
        let style = Value::Object(look(self.raw(), node));
        let rules = node.get("rules").cloned().unwrap_or(json!([]));
        Ok(json!({
            "plain": {"style": components::resolve_tokens(self.raw(), &style, 0)?,
                      "rules": components::resolve_tokens(self.raw(), &rules, 0)?},
            "style": style,
            "rules": rules,
        }))
    }

    /// Colors stay linked to the palette when the target document can resolve the same names.
    pub fn paste_style(&mut self, s: Scope, ids: &[&str], from: &Value, rules: bool) -> Result<()> {
        self.edit("paste style", |doc| {
            let linked = components::resolve_tokens(doc, &from["style"], 0)
                .is_ok_and(|v| v == from["plain"]["style"])
                && components::resolve_tokens(doc, &from["rules"], 0)
                    .is_ok_and(|v| v == from["plain"]["rules"]);
            let source = if linked { from } else { &from["plain"] };
            let style = source["style"]
                .as_object()
                .ok_or("expected a copied style")?;
            for id in ids {
                let node = node_mut(doc, s, id)?;
                let kind = node["type"].as_str().unwrap_or_default().to_owned();
                let node = node.as_object_mut().ok_or("invalid node")?;
                for (k, v) in style {
                    if style_applies(&kind, k) {
                        node.insert(k.clone(), v.clone());
                    }
                }
                if rules {
                    node.insert("rules".into(), source["rules"].clone());
                }
            }
            Ok(())
        })
    }

    /// Moves the look of a node into a shared style and links the node to it.
    pub fn create_style(&mut self, s: Scope, id: &str, name: &str) -> Result<()> {
        self.edit("create style", |doc| {
            free_name(doc, "styles", name)?;
            let node = node_mut(doc, s, id)?;
            let style = own(node);
            if style.is_empty() {
                return Err(format!("node {id} has no visual properties of its own"));
            }
            for k in style.keys() {
                node.as_object_mut().unwrap().remove(k);
            }
            node["style"] = match node.get("style") {
                None => json!(name),
                Some(Value::Array(list)) => {
                    let mut list = list.clone();
                    list.push(json!(name));
                    Value::Array(list)
                }
                Some(one) => json!([one, name]),
            };
            section(doc, "styles")?.insert(name.into(), Value::Object(style));
            Ok(())
        })
    }

    /// With `reset` the node gives up its own look and follows the style alone.
    pub fn apply_style(&mut self, s: Scope, id: &str, name: &str, reset: bool) -> Result<()> {
        self.edit("apply style", |doc| {
            let node = node_mut(doc, s, id)?;
            if reset {
                for k in own(node).keys() {
                    node.as_object_mut().unwrap().remove(k);
                }
            }
            node["style"] = json!(name);
            Ok(())
        })
    }

    pub fn set_style(&mut self, name: &str, property: &str, value: Option<Value>) -> Result<()> {
        self.edit("change style", |doc| {
            let style = section(doc, "styles")?
                .get_mut(name)
                .and_then(Value::as_object_mut)
                .ok_or_else(|| format!("unknown style {name}"))?;
            match value {
                Some(v) => style.insert(property.into(), v),
                None => style.remove(property),
            };
            Ok(())
        })
    }
    pub fn rename_style(&mut self, old: &str, new: &str) -> Result<()> {
        self.edit("rename style", |doc| {
            fragment::rename(doc, "styles", old, new)
        })
    }
    pub fn delete_style(&mut self, name: &str) -> Result<()> {
        self.edit("delete style", |doc| fragment::delete(doc, "styles", name))
    }

    pub fn set_token(&mut self, name: &str, value: Value) -> Result<()> {
        self.edit("change token", |doc| {
            if name.trim().is_empty() || name.starts_with('$') {
                return Err("invalid token name".into());
            }
            section(doc, "tokens")?.insert(name.into(), value);
            Ok(())
        })
    }
    pub fn rename_token(&mut self, old: &str, new: &str) -> Result<()> {
        self.edit("rename token", |doc| {
            fragment::rename(doc, "tokens", old, new)
        })
    }
    pub fn delete_token(&mut self, name: &str) -> Result<()> {
        self.edit("delete token", |doc| fragment::delete(doc, "tokens", name))
    }
}

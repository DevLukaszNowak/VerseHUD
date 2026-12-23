mod components;
mod fragment;
pub mod layout;
mod styles;
mod tree;

use gop_compose::document::{Document, MAX_BYTES};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use tree::*;

pub type Result<T> = std::result::Result<T, String>;
type Object = Map<String, Value>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope<'a> {
    Page,
    Component(&'a str),
}

#[derive(Debug, Clone, Copy)]
pub enum Layer {
    Front,
    Back,
    Up,
    Down,
    Index(usize),
}

struct Step {
    name: String,
    gesture: Option<u64>,
    before: Vec<u8>,
    after: Vec<u8>,
}

impl Step {
    fn bytes(&self) -> usize {
        self.name.len() + self.before.len() + self.after.len()
    }
}

pub struct Editor {
    document: Document,
    saved: Value,
    history: VecDeque<Step>,
    cursor: usize,
    max_steps: usize,
    max_bytes: usize,
    continuous: bool,
}

impl Editor {
    pub fn new(document: Document) -> Self {
        Self::with_limits(document, 256, 32 << 20)
    }

    pub fn with_limits(document: Document, max_steps: usize, max_bytes: usize) -> Self {
        Self {
            saved: document.raw().clone(),
            document,
            history: VecDeque::new(),
            cursor: 0,
            max_steps,
            max_bytes,
            continuous: false,
        }
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn raw(&self) -> &Value {
        self.document.raw()
    }

    pub fn node(&self, scope: Scope, id: &str) -> Result<&Value> {
        find(root(self.raw(), scope)?, id).ok_or_else(|| format!("unknown node {id}"))
    }

    pub fn dirty(&self) -> bool {
        self.raw() != &self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.raw().clone();
        self.continuous = false;
    }

    pub fn undo_name(&self) -> Option<&str> {
        self.history
            .get(self.cursor.checked_sub(1)?)
            .map(|s| s.name.as_str())
    }

    pub fn redo_name(&self) -> Option<&str> {
        self.history.get(self.cursor).map(|s| s.name.as_str())
    }

    pub fn undo(&mut self) -> Result<()> {
        let i = self.cursor.checked_sub(1).ok_or("nothing to undo")?;
        self.document = restore(&self.history[i].before)?;
        self.cursor = i;
        self.continuous = false;
        Ok(())
    }

    pub fn redo(&mut self) -> Result<()> {
        let step = self.history.get(self.cursor).ok_or("nothing to redo")?;
        self.document = restore(&step.after)?;
        self.cursor += 1;
        self.continuous = false;
        Ok(())
    }

    pub fn transaction<T>(
        &mut self,
        name: &str,
        gesture: Option<u64>,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let mut draft = Self::with_limits(self.document.clone(), 0, 0);
        let result = f(&mut draft)?;
        self.commit(name, gesture, draft.document)?;
        Ok(result)
    }

    fn edit<T>(&mut self, name: &str, change: impl FnOnce(&mut Value) -> Result<T>) -> Result<T> {
        let mut doc = self.raw().clone();
        let result = change(&mut doc)?;
        validate_tree(&doc)?;
        let checked = Document::from_value(doc)?;
        self.commit(name, None, checked)?;
        Ok(result)
    }

    fn commit(&mut self, name: &str, gesture: Option<u64>, document: Document) -> Result<()> {
        if document.raw() == self.raw() {
            return Ok(());
        }
        let after = encode(document.raw())?;
        let before = encode(self.raw())?;
        self.history.truncate(self.cursor);
        let join = self.continuous
            && gesture.is_some()
            && self.history.back().is_some_and(|s| s.gesture == gesture);
        let before = if join {
            self.history.pop_back().unwrap().before
        } else {
            before
        };
        self.continuous = gesture.is_some() && before != after;
        if before != after && self.max_steps > 0 {
            self.history.push_back(Step {
                name: name.to_owned(),
                gesture,
                before,
                after,
            });
        }
        let mut used: usize = self.history.iter().map(Step::bytes).sum();
        while self.history.len() > self.max_steps || used > self.max_bytes {
            used -= self.history.pop_front().unwrap().bytes();
        }
        self.cursor = self.history.len();
        self.document = document;
        Ok(())
    }

    pub fn set_grid(&mut self, size: f64, enabled: bool) -> Result<()> {
        if !size.is_finite() || size <= 0. {
            return Err("invalid grid spacing".into());
        }
        self.edit("grid", |doc| {
            section(doc, "editor")?.insert("grid".into(), json!({"size":size,"enabled":enabled}));
            Ok(())
        })
    }

    /// Puts another document in place of this one, as a single step.
    pub fn replace(&mut self, name: &str, document: Document) -> Result<()> {
        validate_tree(document.raw())?;
        self.commit(name, None, document)
    }

    pub fn set_canvas(&mut self, size: [f64; 2]) -> Result<()> {
        if !size.iter().all(|v| (64. ..=7680.).contains(v)) {
            return Err("canvas size out of range".into());
        }
        self.edit("canvas", |doc| {
            section(doc, "canvas")?.insert("size".into(), json!(size));
            Ok(())
        })
    }

    /// Registers a project file, the caller keeps its content. Returns the free id it got.
    pub fn add_asset(&mut self, base: &str, extension: &str) -> Result<String> {
        self.edit("add file", |doc| {
            let mut n = 1;
            let mut id = base.to_owned();
            while doc["assets"].get(&id).is_some() {
                n += 1;
                id = format!("{base}-{n}");
            }
            let file = json!({"file": format!("assets/{id}.{extension}")});
            section(doc, "assets")?.insert(id.clone(), file);
            Ok(id)
        })
    }

    pub fn set_guides(&mut self, x: &[f64], y: &[f64]) -> Result<()> {
        if !x.iter().chain(y).all(|n| n.is_finite()) {
            return Err("invalid guide".into());
        }
        self.edit("guides", |doc| {
            section(doc, "editor")?.insert("guides".into(), json!({"x":x,"y":y}));
            Ok(())
        })
    }
}

fn encode(v: &Value) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("composition exceeds 1 MiB".into());
    }
    serde_json::from_slice::<Value>(&bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn restore(bytes: &[u8]) -> Result<Document> {
    Document::from_value(serde_json::from_slice(bytes).map_err(|e| e.to_string())?)
}

fn section<'a>(v: &'a mut Value, key: &str) -> Result<&'a mut Object> {
    v.as_object_mut()
        .ok_or("expected an object")?
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("{key}: expected an object"))
}

fn unique(base: &str, used: impl Fn(&str) -> bool) -> String {
    if !used(base) {
        return base.to_owned();
    }
    for n in 2u64.. {
        let suffix = format!("_{n}");
        let mut cut = base.len().min(128 - suffix.len());
        while !base.is_char_boundary(cut) {
            cut -= 1
        }
        let name = format!("{}{suffix}", &base[..cut]);
        if !used(&name) {
            return name;
        }
    }
    unreachable!()
}

fn merge(dst: &mut Object, src: &Object) {
    for (k, v) in src {
        match (dst.get_mut(k), v) {
            (_, Value::Null) => {
                dst.remove(k);
            }
            (Some(Value::Object(a)), Value::Object(b)) => merge(a, b),
            _ => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

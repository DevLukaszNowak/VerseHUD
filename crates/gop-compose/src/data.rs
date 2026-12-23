use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Default)]
pub struct Values {
    pub numbers: BTreeMap<String, f64>,
    pub texts: BTreeMap<String, String>,
    pub recording: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sample<'a> {
    Number(f64),
    Text(&'a str),
    Missing,
}

pub struct Data<'a> {
    pub values: &'a Values,
    pub frames: &'a VecDeque<(u64, u64)>,
    pub now_ns: u64,
}

impl<'a> Data<'a> {
    pub fn sample(&self, key: &str) -> Sample<'a> {
        Self::lookup(self.values, key)
    }
    pub fn lookup<'b>(values: &'b Values, key: &str) -> Sample<'b> {
        if key == "recording" {
            Sample::Number(values.recording.into())
        } else if let Some(s) = values.texts.get(key) {
            Sample::Text(s)
        } else if let Some(&v) = values.numbers.get(key).filter(|v| v.is_finite()) {
            Sample::Number(v)
        } else {
            Sample::Missing
        }
    }
}

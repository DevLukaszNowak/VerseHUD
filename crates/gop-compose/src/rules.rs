use crate::{
    data::{Data, Sample, Values},
    node::{Condition, Op, Operand, Test},
};

pub enum Tree {
    Leaf(usize),
    All(Vec<Tree>),
    Any(Vec<Tree>),
    Not(Box<Tree>),
}

/// Memory of one comparison. None means the data is missing, which is neither true nor false.
#[derive(Clone, Debug, Default)]
pub struct Latch {
    raw: Option<bool>,
    since: u64,
    pub out: Option<bool>,
}

impl Tree {
    pub fn build(c: &Condition, tests: &mut Vec<Test>, depth: usize) -> Result<Self, String> {
        if depth > 6 {
            return Err("condition nested too deeply".into());
        }
        let list = |all: &[Condition], tests: &mut Vec<Test>| {
            if all.is_empty() {
                return Err("empty list of conditions".to_owned());
            }
            all.iter()
                .map(|c| Self::build(c, tests, depth + 1))
                .collect::<Result<Vec<_>, _>>()
        };
        Ok(match c {
            Condition::All(c) => Self::All(list(&c.all, tests)?),
            Condition::Any(c) => Self::Any(list(&c.any, tests)?),
            Condition::Not(c) => Self::Not(Box::new(Self::build(&c.not, tests, depth + 1)?)),
            Condition::Test(t) => {
                use Op::*;
                let valid = match (t.op, &t.value) {
                    (Missing | Present, Operand::None) => true,
                    (Below | AtMost | Above | AtLeast, Operand::Number(n)) => n.is_finite(),
                    (Equal | Differs, Operand::None) => false,
                    (Equal | Differs, _) => t.hysteresis == 0.,
                    _ => false,
                };
                if !valid
                    || !crate::expand::key(&t.key)
                    || !(0.0..=1e12).contains(&t.hysteresis)
                    || t.for_ms.max(t.release_ms) > 600_000
                {
                    return Err(format!("invalid condition on {}", t.key));
                }
                tests.push(t.clone());
                Self::Leaf(tests.len() - 1)
            }
        })
    }
    pub fn eval(&self, latches: &[Latch]) -> Option<bool> {
        match self {
            Self::Leaf(i) => latches[*i].out,
            Self::Not(t) => t.eval(latches).map(|v| !v),
            Self::All(list) => Self::fold(list, latches, false),
            Self::Any(list) => Self::fold(list, latches, true),
        }
    }
    fn fold(list: &[Self], latches: &[Latch], decisive: bool) -> Option<bool> {
        let mut out = Some(!decisive);
        for t in list {
            match t.eval(latches) {
                Some(v) if v == decisive => return Some(decisive),
                None => out = None,
                _ => {}
            }
        }
        out
    }
}

fn compare(t: &Test, before: Option<bool>, values: &Values) -> Option<bool> {
    let sample = Data::lookup(values, &t.key);
    match t.op {
        Op::Missing => return Some(sample == Sample::Missing),
        Op::Present => return Some(sample != Sample::Missing),
        _ => {}
    }
    let same = match (&sample, &t.value) {
        (Sample::Missing, _) => return None,
        (Sample::Text(a), Operand::Text(b)) => a == b,
        (Sample::Number(a), Operand::Flag(b)) => (*a != 0.) == *b,
        (Sample::Number(a), Operand::Number(b)) => {
            let slack = if before == Some(true) {
                t.hysteresis
            } else {
                0.
            };
            match t.op {
                Op::Below => return Some(*a < b + slack),
                Op::AtMost => return Some(*a <= b + slack),
                Op::Above => return Some(*a > b - slack),
                Op::AtLeast => return Some(*a >= b - slack),
                _ => a == b,
            }
        }
        _ => return None,
    };
    Some(same == (t.op == Op::Equal))
}

impl Latch {
    pub fn feed(&mut self, t: &Test, now: u64, values: &Values) {
        let raw = compare(t, self.raw, values);
        if raw != self.raw {
            self.raw = raw;
            self.since = now;
            if raw.is_none() {
                self.out = None;
            } else if self.out.is_none() {
                self.out = Some(false);
            }
        }
        self.settle(t, now);
    }
    pub fn deadline(&self, t: &Test) -> Option<u64> {
        let wait = if self.raw? { t.for_ms } else { t.release_ms };
        (self.out != self.raw).then(|| self.since + u64::from(wait) * 1_000_000)
    }
    pub fn waiting(&self) -> bool {
        self.raw.is_some() && self.out != self.raw
    }
    pub fn settle(&mut self, t: &Test, now: u64) {
        if self.deadline(t).is_some_and(|d| d <= now) {
            self.out = self.raw;
        }
    }
}

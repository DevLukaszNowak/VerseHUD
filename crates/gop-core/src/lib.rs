pub mod compare;
pub mod export;
pub mod mangohud;
pub mod metrics;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
const MAX: usize = 16 << 20;
const MAGIC: &[u8; 8] = b"GOBENCH1";
const INVALID: io::ErrorKind = io::ErrorKind::InvalidData;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub present_ns: u64,
    pub call_ns: u32,
    pub flags: u32,
}
pub struct Writer<W> {
    file: W,
    count: u64,
}
impl<W: Write> Writer<W> {
    pub fn new(mut file: W, meta: &Value) -> io::Result<Self> {
        if !meta.is_object() {
            return Err(INVALID.into());
        }
        file.write_all(MAGIC)?;
        let mut w = Self { file, count: 0 };
        w.json(1, meta)?;
        Ok(w)
    }
    fn block(&mut self, kind: u32, data: &[u8]) -> io::Result<()> {
        if data.len() > MAX {
            return Err(INVALID.into());
        }
        for v in [kind, data.len() as u32, crc32fast::hash(data)] {
            self.file.write_all(&v.to_le_bytes())?
        }
        self.file.write_all(data)
    }
    fn json(&mut self, kind: u32, v: &Value) -> io::Result<()> {
        self.block(kind, &serde_json::to_vec(v)?)
    }
    pub fn frames(&mut self, frames: &[Frame]) -> io::Result<()> {
        for chunk in frames.chunks((MAX - 8) / 16) {
            let mut b = Vec::with_capacity(8 + 16 * chunk.len());
            b.extend((chunk.len() as u32).to_le_bytes());
            b.extend([0; 4]);
            for f in chunk {
                b.extend(f.present_ns.to_le_bytes())
            }
            for f in chunk {
                b.extend(f.call_ns.to_le_bytes())
            }
            for f in chunk {
                b.extend(f.flags.to_le_bytes())
            }
            self.block(2, &b)?;
            self.count += chunk.len() as u64;
        }
        Ok(())
    }
    pub fn sensors(&mut self, samples: &[Value]) -> io::Result<()> {
        self.block(3, &serde_json::to_vec(samples)?)
    }
    pub fn event(&mut self, t_ns: u64, kind: &str, data: Value) -> io::Result<()> {
        self.json(4, &json!({"t_ns":t_ns,"type":kind,"data":data}))
    }
    pub fn finish(mut self, reason: &str, lost: u64) -> io::Result<W> {
        self.json(5, &json!({"reason":reason,"frames":self.count,"lost":lost}))?;
        self.file.flush()?;
        Ok(self.file)
    }
}
#[derive(Default, Debug)]
pub struct Session {
    pub meta: Value,
    pub frames: Vec<Frame>,
    pub logged_ns: Vec<u64>,
    pub sensors: Vec<Value>,
    pub events: Vec<Value>,
    pub end: Option<Value>,
    pub truncated: bool,
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
impl Session {
    fn decode(&mut self, kind: u32, b: &[u8]) -> bool {
        if self.meta.is_null() && kind != 1 {
            return false;
        }
        if kind == 2 {
            if b.len() < 8 {
                return false;
            }
            let n = u32_at(b, 0) as usize;
            if n > (MAX - 8) / 16 || b.len() != 8 + 16 * n {
                return false;
            }
            for i in 0..n {
                let pos = 8 + 8 * i;
                self.frames.push(Frame {
                    present_ns: u64::from_le_bytes(b[pos..pos + 8].try_into().unwrap()),
                    call_ns: u32_at(b, 8 + 8 * n + 4 * i),
                    flags: u32_at(b, 8 + 12 * n + 4 * i),
                })
            }
            return true;
        }
        if !matches!(kind, 1 | 3..=5) {
            return true;
        }
        let Ok(v) = serde_json::from_slice::<Value>(b) else {
            return false;
        };
        match kind {
            1 if self.meta.is_null() && v.is_object() => self.meta = v,
            3 => {
                if let Value::Array(samples) = v {
                    self.sensors.extend(samples)
                } else {
                    return false;
                }
            }
            4 if v.is_object() => self.events.push(v),
            5 if v.is_object() => self.end = Some(v),
            _ => return false,
        }
        true
    }
    pub fn read(mut file: impl Read) -> io::Result<Self> {
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(INVALID.into());
        }
        let mut s = Self::default();
        let mut header = [0; 12];
        let mut data = vec![];
        while s.end.is_none() {
            if !complete(&mut file, &mut header)? {
                break;
            }
            let len = u32_at(&header, 4) as usize;
            if len > MAX {
                break;
            }
            data.resize(len, 0);
            if !complete(&mut file, &mut data)?
                || crc32fast::hash(&data) != u32_at(&header, 8)
                || !s.decode(u32_at(&header, 0), &data)
            {
                break;
            }
        }
        if s.meta.is_null() {
            return Err(INVALID.into());
        }
        s.truncated = s.end.is_none();
        Ok(s)
    }
}
fn complete(file: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    match file.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Vec<u8> {
        let mut w = Writer::new(vec![], &json!({"schema":1})).unwrap();
        w.block(200, b"skip").unwrap();
        w.frames(&[
            Frame {
                present_ns: 100,
                call_ns: 3,
                flags: 1,
            },
            Frame {
                present_ns: 222,
                call_ns: 9,
                flags: 2,
            },
        ])
        .unwrap();
        w.finish("exit", 0).unwrap()
    }
    #[test]
    fn truncated_tail() {
        let b = sample();
        let s = Session::read(&b[..b.len() - 1]).unwrap();
        assert!(s.truncated);
        assert_eq!(
            s.frames[1],
            Frame {
                present_ns: 222,
                call_ns: 9,
                flags: 2
            }
        );
        assert!(!Session::read(&b[..]).unwrap().truncated);
    }
    #[test]
    fn bad_crc() {
        let mut b = sample();
        let n = b.len();
        b[n - 2] ^= 1;
        let s = Session::read(&b[..]).unwrap();
        assert!(s.truncated);
        assert_eq!(s.frames.len(), 2);
    }
    #[test]
    fn oversized() {
        let mut b = sample();
        let pos = 20 + u32_at(&b, 12) as usize;
        b[pos + 4..pos + 8].fill(255);
        assert!(Session::read(&b[..]).unwrap().truncated);
    }
}

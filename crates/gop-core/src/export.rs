use crate::{metrics::Thresholds, Session};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub enum Format {
    Json { frames: bool },
    FramesCsv,
    SummaryCsv,
}
impl Format {
    pub fn parse(name: &str) -> io::Result<Self> {
        match name {
            "json" => Ok(Self::Json { frames: false }),
            "json-frames" => Ok(Self::Json { frames: true }),
            "frames-csv" => Ok(Self::FramesCsv),
            "summary-csv" => Ok(Self::SummaryCsv),
            _ => Err(io::Error::other("unknown export format")),
        }
    }
}

fn safe_name(name: &str) -> String {
    let prefix = if name.trim_start().starts_with(['=', '+', '-', '@']) {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", name.replace('"', "\"\""))
}
fn cell(v: &Value) -> String {
    if v.is_null() {
        String::new()
    } else {
        v.to_string()
    }
}

impl Session {
    pub fn summary(&self) -> Value {
        self.stats(0..=u64::MAX, Thresholds::default())
    }
    pub fn write_export(&self, mut out: impl Write, format: Format) -> io::Result<()> {
        let software = self.meta["system"]["software_rendering"]
            .as_bool()
            .map(|b| b.to_string())
            .unwrap_or_default();
        match format {
            Format::Json { frames } => {
                let mut summary = serde_json::to_string(&self.summary())?;
                if !frames {
                    return writeln!(out, "{summary}");
                }
                summary.pop();
                write!(out, "{summary},\"frames\":[")?;
                for (i, f) in self.frames.iter().enumerate() {
                    if i > 0 {
                        write!(out, ",")?
                    }
                    let mut frame =
                        json!({"present_ns":f.present_ns,"call_ns":f.call_ns,"flags":f.flags});
                    if let Some(ns) = self.logged_ns.get(i) {
                        frame["frametime_ns"] = json!(ns);
                        frame["call_ns"] = Value::Null;
                    }
                    serde_json::to_writer(&mut out, &frame)?;
                }
                writeln!(out, "]}}")
            }
            Format::FramesCsv => {
                writeln!(
                    out,
                    "frame,time_s,frametime_ms,fps,present_call_ms,flags,software_rendering"
                )?;
                let mut times = self.intervals(0..=u64::MAX).peekable();
                for (i, f) in self.frames.iter().enumerate() {
                    write!(
                        out,
                        "{i},{}.{:09},",
                        f.present_ns / 1_000_000_000,
                        f.present_ns % 1_000_000_000
                    )?;
                    if let Some(d) = times.next_if(|d| d.frame == i) {
                        write!(out, "{},{}", d.ns as f64 / 1e6, 1e9 / d.ns as f64)?;
                    } else {
                        write!(out, ",")?
                    }
                    write!(out, ",")?;
                    if self.logged_ns.is_empty() {
                        write!(out, "{}", f.call_ns as f64 / 1e6)?
                    }
                    writeln!(out, ",{},{software}", f.flags)?;
                }
                Ok(())
            }
            Format::SummaryCsv => {
                let summary = self.summary();
                let fields = summary["metrics"].as_object().unwrap();
                writeln!(
                    out,
                    "name,software_rendering,{}",
                    fields.keys().cloned().collect::<Vec<_>>().join(",")
                )?;
                let name = safe_name(self.meta["name"].as_str().unwrap_or(""));
                writeln!(
                    out,
                    "{name},{software},{}",
                    fields.values().map(cell).collect::<Vec<_>>().join(",")
                )
            }
        }
    }
    pub fn export(&self, path: impl AsRef<Path>, format: Format) -> io::Result<()> {
        write_atomic(path, |out| self.write_export(out, format))
    }
}

pub fn write_atomic(
    path: impl AsRef<Path>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = path.as_ref();
    let temp = path.with_file_name(format!(
        ".gop-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| {
        let mut out = BufWriter::new(file);
        write(&mut out)?;
        out.flush()?;
        out.get_ref().sync_all()?;
        match fs::hard_link(&temp, path) {
            // exFAT and some network mounts have no hard links
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                use std::ffi::CString;
                use std::os::unix::ffi::OsStrExt;
                let old = CString::new(temp.as_os_str().as_bytes())?;
                let new = CString::new(path.as_os_str().as_bytes())?;
                if unsafe {
                    libc::renameat2(
                        libc::AT_FDCWD,
                        old.as_ptr(),
                        libc::AT_FDCWD,
                        new.as_ptr(),
                        libc::RENAME_NOREPLACE,
                    )
                } == 0
                {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            }
            linked => linked,
        }
    })();
    let _ = fs::remove_file(temp);
    result
}

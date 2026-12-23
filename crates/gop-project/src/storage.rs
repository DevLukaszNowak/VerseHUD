use crate::{check, invalid, Files, ARCHIVE};
use std::ffi::CString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const READ: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY;

pub fn directory(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(READ | libc::O_DIRECTORY)
        .open(path)
}

fn child(dir: &File, name: &str, flags: i32) -> Result<File> {
    check(
        !name.contains('/') && !matches!(name, "." | ".."),
        "invalid path component",
    )?;
    let name = CString::new(name)?;
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), READ | flags) };
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn read(file: File, limit: usize) -> Result<Vec<u8>> {
    let meta = file.metadata()?;
    check(
        meta.is_file() && meta.len() <= limit as u64,
        "expected bounded regular file",
    )?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    check(bytes.len() <= limit, "file too large")?;
    Ok(bytes)
}

pub fn archive(path: &Path) -> Result<Vec<u8>> {
    read(
        OpenOptions::new()
            .read(true)
            .custom_flags(READ)
            .open(path)?,
        ARCHIVE,
    )
}

pub fn project_file(dir: &File, path: &str, limit: usize) -> Result<Vec<u8>> {
    let file = if let Some(name) = path.strip_prefix("assets/") {
        child(&child(dir, "assets", libc::O_DIRECTORY)?, name, 0)?
    } else {
        child(dir, path, 0)?
    };
    read(file, limit)
}

fn create(path: &Path) -> Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

fn mkdir(path: &Path) -> Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

fn temporary(parent: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    parent.join(format!(
        ".gop-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn write(mut file: File, bytes: &[u8]) -> Result<()> {
    file.write_all(bytes)?;
    file.sync_all()
}

pub fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = directory(parent)?;
    loop {
        let temp = temporary(parent);
        if path.file_name() == temp.file_name() {
            continue;
        }
        let file = match create(&temp) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        let result = write(file, bytes).and_then(|_| fs::rename(&temp, path));
        if result.is_err() {
            fs::remove_file(&temp)?
        }
        result?;
        return dir.sync_all();
    }
}

fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            if gap && !out.is_empty() {
                out.push('-')
            }
            out.push(c.to_ascii_lowercase());
            if out.len() >= 64 {
                break;
            }
            gap = false;
        } else {
            gap = true
        }
    }
    if out.is_empty() {
        "project".to_owned()
    } else {
        out
    }
}

struct Pending(PathBuf);
impl Drop for Pending {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

pub fn install(library: &Path, title: &str, files: Files) -> Result<PathBuf> {
    let dir = directory(library)?;
    let mut pending = loop {
        let path = temporary(library);
        match mkdir(&path) {
            Ok(()) => break Pending(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let assets = pending.0.join("assets");
    mkdir(&assets)?;
    for (name, bytes) in files {
        write(create(&pending.0.join(name))?, &bytes)?;
    }
    directory(&assets)?.sync_all()?;
    directory(&pending.0)?.sync_all()?;
    let base = slug(title);
    let from = CString::new(
        pending
            .0
            .file_name()
            .ok_or_else(|| invalid("missing temp name"))?
            .as_encoded_bytes(),
    )?;
    for i in 1u64.. {
        let name = if i == 1 {
            base.clone()
        } else {
            format!("{base}-{i}")
        };
        let to = CString::new(name.as_str())?;
        let fd = dir.as_raw_fd();
        if unsafe { libc::renameat2(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_NOREPLACE) }
            == 0
        {
            pending.0 = library.join(name);
            dir.sync_all()?;
            return Ok(std::mem::take(&mut pending.0));
        }
        let err = Error::last_os_error();
        if err.kind() != ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    Err(invalid("project names exhausted"))
}

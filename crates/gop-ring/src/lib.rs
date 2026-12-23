use std::{
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
    sync::atomic::{AtomicU64, Ordering::*},
};

pub mod surface;

pub const CAP: usize = 16384;
const INFO_VERSION: u32 = 2;
const HEADER: usize = 4096;
const SIZE: usize = HEADER + CAP * 32;
const BUSY: u64 = 1 << 63;
const MAGIC: u64 = u64::from_le_bytes(*b"GOPRING1");

pub fn now() -> u64 {
    unsafe {
        let mut ts = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
        ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
    }
}
pub fn bytes<const N: usize>(s: &str) -> [u8; N] {
    let mut b = [0; N];
    let n = s.len().min(N);
    b[..n].copy_from_slice(&s.as_bytes()[..n]);
    b
}
pub fn string(b: &[u8]) -> String {
    String::from_utf8_lossy(b.split(|&v| v == 0).next().unwrap_or_default())
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Info {
    pub version: u32,
    pub pid: u32,
    pub api: [u8; 16],
    pub width: u32,
    pub height: u32,
    pub vendor_id: u32,
    pub device_id: u32,
    pub software: u32,
    pub driver_version: u32,
    pub device: [u8; 256],
    pub driver: [u8; 256],
    pub executable: [u8; 256],
    pub engine: [u8; 64],
}
impl Default for Info {
    fn default() -> Self {
        let exe = std::env::current_exe().ok();
        Self {
            version: INFO_VERSION,
            pid: std::process::id(),
            api: bytes("Vulkan"),
            executable: bytes(
                exe.as_deref()
                    .and_then(Path::file_name)
                    .and_then(|s| s.to_str())
                    .unwrap_or("unknown"),
            ),
            ..unsafe { std::mem::zeroed() }
        }
    }
}
#[repr(C)]
struct Header {
    magic: AtomicU64,
    head: AtomicU64,
    info: Info,
    padding: [u8; HEADER - 16 - size_of::<Info>()],
}
#[repr(C)]
struct Slot {
    seq: AtomicU64,
    time: AtomicU64,
    stats: AtomicU64,
    swap: AtomicU64,
}
#[repr(C)]
struct Ring {
    header: Header,
    slots: [Slot; CAP],
}
const _: () =
    assert!(size_of::<Slot>() == 32 && size_of::<Header>() == 4096 && size_of::<Ring>() == SIZE);

pub fn directory(path: &Path) -> io::Result<File> {
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = dir.metadata()?;
    if !path.is_absolute()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o7777 != 0o700
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}
fn open(dir: &File, name: &str, flags: i32) -> io::Result<File> {
    let name = std::ffi::CString::new(name)?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
pub struct Writer {
    ring: &'static Ring,
    _file: File,
    pub name: String,
}
impl Drop for Writer {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(std::ptr::from_ref(self.ring).cast_mut().cast(), SIZE);
        }
    }
}
impl Writer {
    pub fn create(path: &Path, info: Info) -> io::Result<Self> {
        let dir = directory(path)?;
        let name = format!("{}-{:016x}.ring", info.pid, now());
        let file = open(&dir, &name, libc::O_CREAT | libc::O_EXCL | libc::O_RDWR)?;
        let fd = file.as_raw_fd();
        if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let err = unsafe { libc::posix_fallocate(fd, 0, SIZE as _) };
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err));
        }
        unsafe {
            let ptr = libc::mmap(
                std::ptr::null_mut(),
                SIZE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            if ptr == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            let p = ptr.cast::<Ring>();
            std::ptr::write_bytes(p, 0, 1);
            (*p).header.info = info;
            let ring = &*p;
            ring.header.magic.store(MAGIC, Release);
            Ok(Self {
                ring,
                _file: file,
                name,
            })
        }
    }
    #[inline]
    pub fn record(&self, time: u64, call: u32, flags: u32, swap: u64) {
        let ticket = self.ring.header.head.fetch_add(1, Relaxed) + 1;
        let slot = &self.ring.slots[(ticket - 1) as usize % CAP];
        let old = slot.seq.load(Relaxed);
        if old >= ticket
            || slot
                .seq
                .compare_exchange(old, ticket | BUSY, AcqRel, Relaxed)
                .is_err()
        {
            return;
        }
        slot.time.store(time, Relaxed);
        slot.stats
            .store((flags as u64) << 32 | call as u64, Relaxed);
        slot.swap.store(swap, Relaxed);
        slot.seq.store(ticket, Release)
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    pub time: u64,
    pub call: u32,
    pub flags: u32,
    pub swap: u64,
}

pub struct Reader {
    file: File,
    pub info: Info,
    pub lost: u64,
    gap: bool,
    cursor: u64,
    stalled: Option<u64>,
}
fn word(bytes: &[u8]) -> u64 {
    u64::from_ne_bytes(bytes[..8].try_into().unwrap())
}
impl Reader {
    pub fn open(dir: &File, name: &str) -> io::Result<Self> {
        let invalid = io::ErrorKind::InvalidData;
        if name.contains('/') || !name.ends_with(".ring") {
            return Err(invalid.into());
        }
        let file = open(dir, name, libc::O_RDONLY)?;
        let m = file.metadata()?;
        if !m.is_file()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o7777 != 0o600
            || m.len() != SIZE as u64
        {
            return Err(invalid.into());
        }
        let mut buf = [0; HEADER];
        file.read_exact_at(&mut buf, 0)?;
        let info = unsafe { buf.as_ptr().add(16).cast::<Info>().read_unaligned() };
        if word(&buf) != MAGIC
            || info.version != INFO_VERSION
            || info.pid == 0
            || info.pid > i32::MAX as u32
            || !name.starts_with(&format!("{}-", info.pid))
            || info.api != bytes("Vulkan")
            || info.software > 1
            || info.executable.contains(&b'/')
        {
            return Err(invalid.into());
        }
        Ok(Self {
            file,
            info,
            lost: 0,
            gap: false,
            cursor: 0,
            stalled: None,
        })
    }
    pub fn active(&self) -> bool {
        let fd = self.file.as_raw_fd();
        if unsafe { libc::flock(fd, libc::LOCK_SH | libc::LOCK_NB) } == 0 {
            unsafe {
                libc::flock(fd, libc::LOCK_UN);
            }
            false
        } else {
            io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock
        }
    }
    fn head(&self) -> io::Result<u64> {
        let mut b = [0; 8];
        self.file.read_exact_at(&mut b, 8)?;
        let n = word(&b);
        if n >= BUSY || n < self.cursor {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(n)
    }
    pub fn skip(&mut self) -> io::Result<()> {
        self.cursor = self.head()?;
        Ok(())
    }
    pub fn drain(&mut self, final_read: bool, out: &mut Vec<Record>) -> io::Result<()> {
        let end = self.head()?;
        let skip = (end - self.cursor).saturating_sub(CAP as u64);
        self.lost += skip;
        self.cursor += skip;
        self.gap |= skip > 0;
        // pread avoids SIGBUS if an untrusted producer truncates its file.
        let mut first = [0; 8192];
        let mut last = [0; 8192];
        while self.cursor < end {
            let index = self.cursor as usize % CAP;
            let n = ((end - self.cursor) as usize)
                .min(CAP - index)
                .min(first.len() / 32);
            let pos = (HEADER + index * 32) as u64;
            self.file.read_exact_at(&mut first[..n * 32], pos)?;
            self.file.read_exact_at(&mut last[..n * 32], pos)?;
            for i in 0..n {
                let a = &first[i * 32..][..32];
                let b = &last[i * 32..][..32];
                let seq = self.cursor + 1;
                if word(a) == seq && a == b {
                    let stats = word(&a[16..]);
                    out.push(Record {
                        time: word(&a[8..]),
                        call: stats as u32,
                        flags: (stats >> 32) as u32 | u32::from(std::mem::take(&mut self.gap)),
                        swap: word(&a[24..]),
                    });
                } else if !final_read && self.stalled != Some(seq) {
                    self.stalled = Some(seq);
                    return Ok(());
                } else {
                    self.lost += 1;
                    self.gap = true
                }
                self.cursor += 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> (Writer, Reader) {
        use std::os::unix::fs::DirBuilderExt;
        let d = std::env::temp_dir().join(format!("ring-{}-{}", std::process::id(), now()));
        std::fs::DirBuilder::new().mode(0o700).create(&d).unwrap();
        let w = Writer::create(&d, Info::default()).unwrap();
        let r = Reader::open(&directory(&d).unwrap(), &w.name).unwrap();
        std::fs::remove_file(d.join(&w.name)).unwrap();
        std::fs::remove_dir(d).unwrap();
        (w, r)
    }
    #[test]
    fn wrap_and_loss() {
        let (w, mut r) = pair();
        for i in 0..CAP + 31 {
            w.record(i as _, 1, 2, 3)
        }
        let mut rows = vec![];
        r.drain(false, &mut rows).unwrap();
        assert_eq!(
            (
                r.lost,
                rows.len(),
                rows[0].time,
                rows[0].flags,
                rows[1].flags
            ),
            (31, CAP, 31, 3, 2)
        );
        assert!(r.active());
        drop(w);
        assert!(!r.active())
    }
    #[test]
    fn torn() {
        let (w, mut r) = pair();
        w.record(1, 2, 3, 4);
        w.ring.slots[0].seq.store(BUSY | 1, Release);
        let mut rows = vec![];
        r.drain(false, &mut rows).unwrap();
        assert_eq!(r.lost, 0);
        r.drain(true, &mut rows).unwrap();
        assert_eq!(r.lost, 1);
        assert!(rows.is_empty())
    }
    #[test]
    fn invalid_head_and_truncated_backing_file() {
        let (w, mut r) = pair();
        w.ring.header.head.store(u64::MAX, Release);
        assert!(r.drain(true, &mut vec![]).is_err());
        w.ring.header.head.store(1, Release);
        w._file.set_len(HEADER as u64).unwrap();
        assert_eq!(
            r.drain(true, &mut vec![]).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
    #[test]
    fn producers() {
        let (w, mut r) = pair();
        std::thread::scope(|s| {
            for i in 0..4 {
                let w = &w;
                s.spawn(move || {
                    for j in 0..4000 {
                        let k = i * 4000 + j;
                        w.record(k, k as _, 0, k)
                    }
                });
            }
        });
        let mut rows = vec![];
        r.drain(true, &mut rows).unwrap();
        rows.sort_by_key(|x| x.time);
        assert_eq!(rows.len(), 16000);
        for (i, x) in rows.iter().enumerate() {
            assert_eq!((x.time, x.call, x.swap), (i as _, i as _, i as _))
        }
    }
}

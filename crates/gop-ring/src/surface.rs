use crate::{directory, open};
use std::{
    fs::File,
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt},
    },
    path::Path,
    sync::atomic::{AtomicU32, AtomicU64, Ordering::*},
};

pub const SLOTS: usize = 3;
pub const SLOT_BYTES: usize = 4 << 20;
pub const MAX_SIDE: u32 = 4096;
const HEADER: usize = 4096;
const SIZE: u64 = (HEADER + SLOTS * SLOT_BYTES) as u64;
const MAGIC: u64 = u64::from_le_bytes(*b"GOPHUD02");

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(u32)]
pub enum Status {
    #[default]
    Waiting = 0,
    Drawing = 1,
    NoGraphicsQueue = 2,
    UnsupportedFormat = 3,
    Failed = 4,
}

#[repr(C)]
pub struct Header {
    magic: AtomicU64,
    published: AtomicU64,
    slots: [[AtomicU32; 4]; SLOTS],
    pub width: AtomicU32,
    pub height: AtomicU32,
    pub format: AtomicU32,
    pub color_space: AtomicU32,
    pub status: AtomicU32,
    pub visible: AtomicU32,
    pub draws: AtomicU64,
    pub uploads: AtomicU64,
    pub cpu_ns: AtomicU64,
    pub gpu_ns: AtomicU64,
    pub gpu_samples: AtomicU64,
    pub heartbeat_ns: AtomicU64,
}
const _: () = assert!(size_of::<Header>() <= HEADER);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Image {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
impl Image {
    pub fn bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
    fn valid(&self) -> bool {
        self.width.min(self.height) > 0
            && self.width.max(self.height) <= MAX_SIDE
            && self.bytes() <= SLOT_BYTES
    }
}

pub struct Surface {
    file: File,
    header: &'static Header,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(std::ptr::from_ref(self.header).cast_mut().cast(), HEADER);
        }
    }
}
impl Surface {
    fn map(file: File) -> io::Result<Self> {
        unsafe {
            let p = libc::mmap(
                std::ptr::null_mut(),
                HEADER,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            );
            if p == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                file,
                header: &*p.cast(),
            })
        }
    }
    /// Game side. name is the ring name with .hud in place of .ring.
    pub fn create(path: &Path, name: &str) -> io::Result<Self> {
        let file = open(
            &directory(path)?,
            name,
            libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
        )?;
        file.set_len(SIZE)?;
        file.write_all_at(&[0; HEADER], 0)?;
        let s = Self::map(file)?;
        s.header.visible.store(1, Relaxed);
        s.header.magic.store(MAGIC, Release);
        Ok(s)
    }
    /// Collector side.
    pub fn open(dir: &File, name: &str) -> io::Result<Self> {
        let file = open(dir, name, libc::O_RDWR)?;
        let m = file.metadata()?;
        if !m.is_file()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o7777 != 0o600
            || m.len() != SIZE
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let s = Self::map(file)?;
        if s.header.magic.load(Acquire) != MAGIC {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(s)
    }
    pub fn header(&self) -> &Header {
        self.header
    }
    /// pixels are tightly packed premultiplied RGBA8, sRGB encoded.
    pub fn publish(&self, image: Image, pixels: &[u8]) -> io::Result<()> {
        if !image.valid() || pixels.len() != image.bytes() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let generation = self.header.published.load(Relaxed) + 1;
        let slot = (generation % SLOTS as u64) as usize;
        self.file
            .write_all_at(pixels, (HEADER + slot * SLOT_BYTES) as u64)?;
        let words = [image.x as u32, image.y as u32, image.width, image.height];
        for (to, v) in self.header.slots[slot].iter().zip(words) {
            to.store(v, Relaxed)
        }
        self.header.published.store(generation, Release);
        Ok(())
    }
    /// Zero until the first image. One atomic load, cheap enough for every present.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.header.published.load(Acquire)
    }
    pub fn image(&self, generation: u64) -> Option<Image> {
        let [x, y, width, height] = self.header.slots[(generation % SLOTS as u64) as usize]
            .each_ref()
            .map(|v| v.load(Relaxed));
        let image = Image {
            x: x as i32,
            y: y as i32,
            width,
            height,
        };
        (generation > 0 && image.valid()).then_some(image)
    }
    /// Copies with pread, so a truncated file is an error and never SIGBUS in the game.
    /// False means the slot was reused meanwhile, keep the previous texture.
    pub fn read(&self, generation: u64, image: Image, out: &mut [u8]) -> io::Result<bool> {
        let slot = (generation % SLOTS as u64) as usize;
        self.file.read_exact_at(
            &mut out[..image.bytes()],
            (HEADER + slot * SLOT_BYTES) as u64,
        )?;
        std::sync::atomic::fence(SeqCst);
        Ok(
            self.generation().wrapping_sub(generation) < SLOTS as u64 - 1
                && self.image(generation) == Some(image),
        )
    }
}

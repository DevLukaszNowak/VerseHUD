use super::{json, Values};
use crate::sensors::Gpu;
use libc::{c_char, c_void};
use std::cell::Cell;
use std::ffi::{CStr, CString};

type Device = *mut c_void;
type Init = unsafe extern "C" fn() -> i32;
type Lookup = unsafe extern "C" fn(*const c_char, *mut Device) -> i32;
type Query<T> = unsafe extern "C" fn(Device, *mut T) -> i32;
type Sensor = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;

#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: u32,
    memory: u32,
}
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

struct Library(*mut c_void);
impl Library {
    unsafe fn symbol<T: Copy>(&self, name: &CStr) -> Option<T> {
        let p = libc::dlsym(self.0, name.as_ptr());
        (!p.is_null()).then(|| std::mem::transmute_copy(&p))
    }
}
impl Drop for Library {
    fn drop(&mut self) {
        unsafe { libc::dlclose(self.0) };
    }
}

pub(super) struct Nvidia {
    lib: Library,
    shutdown: Init,
    device: Device,
    lost: Cell<bool>,
}
impl Drop for Nvidia {
    fn drop(&mut self) {
        unsafe { (self.shutdown)() };
    }
}
impl Nvidia {
    pub(super) fn for_game(gpu: &Gpu) -> Option<Self> {
        if gpu.vendor != 0x10de || !gpu.active() || gpu.nouveau() {
            return None;
        }
        let pci = CString::new(gpu.pci.as_deref()?).ok()?;
        unsafe {
            let handle = libc::dlopen(
                c"libnvidia-ml.so.1".as_ptr(),
                libc::RTLD_LOCAL | libc::RTLD_NOW,
            );
            if handle.is_null() {
                return None;
            }
            let lib = Library(handle);
            let shutdown = lib.symbol(c"nvmlShutdown")?;
            let lookup: Lookup = lib.symbol(c"nvmlDeviceGetHandleByPciBusId_v2")?;
            if lib.symbol::<Init>(c"nvmlInit_v2")?() != 0 {
                return None;
            }
            let mut nv = Self {
                lib,
                shutdown,
                device: std::ptr::null_mut(),
                lost: Cell::new(false),
            };
            (lookup(pci.as_ptr(), &mut nv.device) == 0 && !nv.device.is_null()).then_some(nv)
        }
    }

    pub(super) fn lost(&self) -> bool {
        self.lost.get()
    }

    fn success(&self, status: i32) -> bool {
        const GPU_IS_LOST: i32 = 15;
        if status == GPU_IS_LOST {
            self.lost.set(true);
        }
        status == 0
    }

    unsafe fn query<T: Default>(&self, name: &CStr) -> Option<T> {
        if self.lost.get() {
            return None;
        }
        let mut value = T::default();
        self.success(self.lib.symbol::<Query<T>>(name)?(self.device, &mut value))
            .then_some(value)
    }

    pub(super) fn sample(&self, gpu: &Gpu, out: &mut Values) {
        if self.lost.get() || !gpu.active() {
            return;
        }
        let mut values = Values::new();
        unsafe {
            if let Some(u) = self.query::<Utilization>(c"nvmlDeviceGetUtilizationRates") {
                for (key, n) in [("gpu.load", u.gpu), ("gpu.memory_load", u.memory)] {
                    if n <= 100 {
                        values.insert(key.into(), json!(n));
                    }
                }
            }
            if let Some(m) = self.query::<Memory>(c"nvmlDeviceGetMemoryInfo") {
                if m.total > 0 && m.total != u64::MAX && m.used.checked_add(m.free) == Some(m.total)
                {
                    values.insert("gpu.vram_used_bytes".into(), json!(m.used));
                    values.insert("gpu.vram_total_bytes".into(), json!(m.total));
                }
            }
            for (name, key) in [
                (c"nvmlDeviceGetPowerUsage", "gpu.power_w"),
                (c"nvmlDeviceGetEnforcedPowerLimit", "gpu.power_limit_w"),
            ] {
                if let Some(mw) = self.query::<u32>(name).filter(|v| valid(*v)) {
                    values.insert(key.into(), json!(mw as f64 / 1000.));
                }
            }
            if let Some(why) = self
                .query::<u64>(c"nvmlDeviceGetCurrentClocksEventReasons")
                .or_else(|| self.query(c"nvmlDeviceGetCurrentClocksThrottleReasons"))
                .filter(|&v| v != u64::MAX)
            {
                let name = match why {
                    w if w & 0x60 != 0 => "Temperature",
                    w if w & 0x84 != 0 => "Power",
                    w if w & 0x08 != 0 => "Other",
                    0 | 1 => "OK",
                    _ => "Clock limit",
                };
                values.insert("gpu.limit".into(), json!(name));
            }
            if let Some(fan) = self
                .query::<u32>(c"nvmlDeviceGetFanSpeed")
                .filter(|&v| v < 65535)
            {
                values.insert("gpu.fan_percent".into(), json!(fan));
            }
            for (name, kind, key) in [
                (c"nvmlDeviceGetTemperature", 0, "gpu.temperature_c"),
                (c"nvmlDeviceGetClockInfo", 0, "gpu.mhz"),
                (c"nvmlDeviceGetClockInfo", 2, "gpu.memory_mhz"),
            ] {
                if self.lost.get() {
                    return;
                }
                if let Some(get) = self.lib.symbol::<Sensor>(name) {
                    let mut value = 0;
                    if self.success(get(self.device, kind, &mut value))
                        && valid(value)
                        && value < 65535
                        && (key != "gpu.temperature_c" || value < 256)
                    {
                        values.insert(key.into(), json!(value));
                    }
                }
            }
        }
        if !self.lost.get() {
            out.extend(values);
        }
    }
}

fn valid(n: u32) -> bool {
    n > 0 && n != 65535 && n < i32::MAX as u32
}

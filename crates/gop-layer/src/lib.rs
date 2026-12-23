#![allow(non_snake_case)]
use ash::vk::{
    self, Handle, PFN_vkGetDeviceProcAddr as Gdpa, PFN_vkGetInstanceProcAddr as Gipa,
    PFN_vkVoidFunction as Proc,
};
use gop_ring::{bytes, now, Info, Writer};
use std::{
    ffi::{c_char, c_void, CStr},
    ptr,
    sync::{
        atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering::*},
        Mutex, OnceLock,
    },
};
type Result = vk::Result;
type Alloc = *const vk::AllocationCallbacks<'static>;
type Phys = unsafe extern "system" fn(vk::Instance, *const c_char) -> Proc;

#[repr(C)]
struct Negotiation {
    kind: u32,
    next: *mut c_void,
    version: u32,
    gipa: Option<Gipa>,
    gdpa: Option<Gdpa>,
    phys: Option<Phys>,
}
#[repr(C)]
struct Link {
    next: *mut Link,
    gipa: Gipa,
    last: Proc,
}
#[repr(C)]
struct Chain {
    kind: vk::StructureType,
    next: *const Chain,
    function: u32,
    link: *mut Link,
}

unsafe fn advance(p: *const c_void, kind: vk::StructureType) -> Option<&'static Link> {
    let mut node = p.cast::<Chain>();
    while !node.is_null() {
        if (*node).kind == kind && (*node).function == 0 {
            let link = (*node).link.as_ref()?;
            (*node.cast_mut()).link = link.next;
            return Some(link);
        }
        node = (*node).next;
    }
    None
}
#[no_mangle]
unsafe extern "system" fn vkNegotiateLoaderLayerInterfaceVersion(n: *mut Negotiation) -> Result {
    let Some(n) = n.as_mut() else {
        return Result::ERROR_INITIALIZATION_FAILED;
    };
    if n.version < 2 {
        return Result::ERROR_INITIALIZATION_FAILED;
    }
    n.version = 2;
    n.gipa = Some(vkGetInstanceProcAddr);
    n.gdpa = Some(vkGetDeviceProcAddr);
    n.phys = Some(physical_proc);
    Result::SUCCESS
}
#[derive(Clone, Copy)]
struct Instance {
    handle: vk::Instance,
    gipa: Gipa,
    phys: Option<Phys>,
    api: u32,
    engine: [u8; 64],
}
static INSTANCES: Mutex<Vec<(usize, Instance)>> = Mutex::new(Vec::new());
unsafe fn key(h: impl Handle + Copy) -> usize {
    *(h.as_raw() as *const usize)
}
unsafe fn instance(h: impl Handle + Copy) -> Option<Instance> {
    if h.as_raw() == 0 {
        return None;
    }
    let k = key(h);
    INSTANCES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|x| x.0 == k)
        .map(|x| x.1)
}
unsafe extern "system" fn physical_proc(h: vk::Instance, name: *const c_char) -> Proc {
    (instance(h)?.phys?)(h, name)
}
struct Device {
    hud: Option<Box<overlay::Overlay>>,
    gdpa: Gdpa,
    present: Option<vk::PFN_vkQueuePresentKHR>,
    info: Option<Info>,
    ring: OnceLock<Option<Writer>>,
    swaps: Mutex<()>,
    first: AtomicPtr<Swap>,
}
struct Swap {
    handle: AtomicU64,
    id: AtomicU64,
    next: *mut Swap,
}

struct Node {
    key: AtomicUsize,
    data: AtomicPtr<Device>,
    next: *mut Node,
}
static FIRST: AtomicPtr<Node> = AtomicPtr::new(ptr::null_mut());
static DEVICES: Mutex<()> = Mutex::new(());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
// loader dispatch keys are shared by all queues of a device.
unsafe fn node(k: usize) -> Option<&'static Node> {
    let mut p = FIRST.load(Acquire);
    while let Some(n) = p.as_ref() {
        if n.key.load(Acquire) == k {
            return Some(n);
        }
        p = n.next
    }
    None
}
unsafe fn device(h: impl Handle + Copy) -> Option<&'static Device> {
    if h.as_raw() == 0 {
        return None;
    }
    node(key(h))?.data.load(Acquire).as_ref()
}
unsafe fn insert(k: usize, d: Device) {
    let _guard = DEVICES.lock().unwrap_or_else(|e| e.into_inner());
    let data = Box::into_raw(Box::new(d));
    if let Some(n) = node(0) {
        n.data.store(data, Relaxed);
        n.key.store(k, Release)
    } else {
        FIRST.store(
            Box::into_raw(Box::new(Node {
                key: AtomicUsize::new(k),
                data: AtomicPtr::new(data),
                next: FIRST.load(Relaxed),
            })),
            Release,
        )
    }
}
impl Device {
    fn register(&self, handle: u64) {
        let _guard = self.swaps.lock().unwrap_or_else(|e| e.into_inner());
        let s = self.swap(0).unwrap_or_else(|| {
            let item = Box::into_raw(Box::new(Swap {
                handle: AtomicU64::new(0),
                id: AtomicU64::new(0),
                next: self.first.load(Relaxed),
            }));
            self.first.store(item, Release);
            unsafe { &*item }
        });
        s.id.store(NEXT_ID.fetch_add(1, Relaxed), Relaxed);
        s.handle.store(handle, Release)
    }
    fn swap(&self, handle: u64) -> Option<&Swap> {
        let mut p = self.first.load(Acquire);
        while let Some(s) = unsafe { p.as_ref() } {
            if s.handle.load(Acquire) == handle {
                return Some(s);
            }
            p = s.next
        }
        None
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        let mut p = *self.first.get_mut();
        while !p.is_null() {
            let entry = unsafe { Box::from_raw(p) };
            p = entry.next;
        }
    }
}

macro_rules! proc_addr {
    ($f:ident) => {
        Some(std::mem::transmute::<*const (), unsafe extern "system" fn()>($f as *const ()))
    };
}
macro_rules! load {
    ($f:expr,$ty:ty) => {
        std::mem::transmute::<Proc, Option<$ty>>($f)
    };
}
mod overlay;
unsafe fn device_hook(name: &[u8]) -> Proc {
    match name {
        b"vkGetDeviceProcAddr" => proc_addr!(vkGetDeviceProcAddr),
        b"vkDestroyDevice" => proc_addr!(destroy_device),
        b"vkGetDeviceQueue" => proc_addr!(get_queue),
        b"vkGetDeviceQueue2" => proc_addr!(get_queue2),
        b"vkCreateSwapchainKHR" => proc_addr!(create_swap),
        b"vkDestroySwapchainKHR" => proc_addr!(destroy_swap),
        b"vkQueuePresentKHR" => proc_addr!(present),
        _ => None,
    }
}
unsafe extern "system" fn vkGetInstanceProcAddr(h: vk::Instance, n: *const c_char) -> Proc {
    if n.is_null() {
        return None;
    }
    let name = CStr::from_ptr(n).to_bytes();
    match name {
        b"vkGetInstanceProcAddr" => proc_addr!(vkGetInstanceProcAddr),
        b"vkCreateInstance" => proc_addr!(create_instance),
        b"vkDestroyInstance" => proc_addr!(destroy_instance),
        b"vkCreateDevice" => proc_addr!(create_device),
        b"vkGetDeviceProcAddr" => proc_addr!(vkGetDeviceProcAddr),
        _ => {
            let next = (instance(h)?.gipa)(h, n)?;
            device_hook(name).or(Some(next))
        }
    }
}
unsafe extern "system" fn vkGetDeviceProcAddr(h: vk::Device, n: *const c_char) -> Proc {
    if n.is_null() {
        return None;
    }
    let next = (device(h)?.gdpa)(h, n)?;
    device_hook(CStr::from_ptr(n).to_bytes()).or(Some(next))
}
unsafe fn engine_name(ptr: *const c_char) -> [u8; 64] {
    let mut name = [0; 64];
    if !ptr.is_null() {
        for (i, byte) in name.iter_mut().enumerate() {
            *byte = *ptr.add(i) as u8;
            if *byte == 0 {
                break;
            }
        }
        if let Err(e) = std::str::from_utf8(&name) {
            if e.error_len().is_none() {
                name[e.valid_up_to()..].fill(0);
            }
        }
    }
    name
}
unsafe extern "system" fn create_instance(
    ci: *const vk::InstanceCreateInfo,
    a: Alloc,
    out: *mut vk::Instance,
) -> Result {
    let Some(link) = advance((*ci).p_next, vk::StructureType::LOADER_INSTANCE_CREATE_INFO) else {
        return Result::ERROR_INITIALIZATION_FAILED;
    };
    let gipa = link.gipa;
    let phys = load!(link.last, Phys);
    let Some(f) = load!(
        gipa(vk::Instance::null(), c"vkCreateInstance".as_ptr()),
        vk::PFN_vkCreateInstance
    ) else {
        return Result::ERROR_INITIALIZATION_FAILED;
    };
    let r = f(ci, a, out);
    if r == Result::SUCCESS {
        let app = (*ci).p_application_info.as_ref();
        INSTANCES.lock().unwrap_or_else(|e| e.into_inner()).push((
            key(*out),
            Instance {
                handle: *out,
                gipa,
                phys,
                api: app.map_or(0, |p| p.api_version),
                engine: app.map_or([0; 64], |p| engine_name(p.p_engine_name)),
            },
        ));
    }
    r
}
unsafe extern "system" fn destroy_instance(h: vk::Instance, a: Alloc) {
    if let Some(i) = instance(h) {
        let k = key(h);
        let f = load!(
            (i.gipa)(h, c"vkDestroyInstance".as_ptr()),
            vk::PFN_vkDestroyInstance
        );
        INSTANCES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|x| x.0 != k);
        if let Some(f) = f {
            f(h, a)
        }
    }
}
unsafe fn properties(i: Instance, h: vk::PhysicalDevice) -> Option<Info> {
    let path = std::env::var_os("GAMEOPT_PERF_DIR")?;
    gop_ring::directory(path.as_ref()).ok()?;
    let props = load!(
        (i.gipa)(i.handle, c"vkGetPhysicalDeviceProperties".as_ptr()),
        vk::PFN_vkGetPhysicalDeviceProperties
    )?;
    let mut p = vk::PhysicalDeviceProperties::default();
    props(h, &mut p);
    let mut info = Info {
        device: p
            .device_name_as_c_str()
            .map_or([0; 256], |name| bytes(&name.to_string_lossy())),
        vendor_id: p.vendor_id,
        device_id: p.device_id,
        driver_version: p.driver_version,
        engine: i.engine,
        software: u32::from(p.device_type == vk::PhysicalDeviceType::CPU),
        ..Info::default()
    };
    if i.api >= vk::API_VERSION_1_1 && p.api_version >= vk::API_VERSION_1_2 {
        if let Some(get) = load!(
            (i.gipa)(i.handle, c"vkGetPhysicalDeviceProperties2".as_ptr()),
            vk::PFN_vkGetPhysicalDeviceProperties2
        ) {
            let mut driver = vk::PhysicalDeviceDriverProperties::default();
            get(
                h,
                &mut vk::PhysicalDeviceProperties2::default().push_next(&mut driver),
            );
            if let Ok(name) = driver.driver_name_as_c_str() {
                info.driver = bytes(&name.to_string_lossy());
            }
        }
    }
    if info.driver[0] == 0 && info.device.starts_with(b"llvmpipe (") {
        info.driver = bytes("llvmpipe");
    }
    Some(info)
}
unsafe extern "system" fn create_device(
    h: vk::PhysicalDevice,
    ci: *const vk::DeviceCreateInfo,
    a: Alloc,
    out: *mut vk::Device,
) -> Result {
    let Some(i) = instance(h) else {
        return Result::ERROR_INITIALIZATION_FAILED;
    };
    let Some(link) = advance((*ci).p_next, vk::StructureType::LOADER_DEVICE_CREATE_INFO) else {
        return Result::ERROR_INITIALIZATION_FAILED;
    };
    let Some(gdpa) = load!(link.last, Gdpa) else {
        return Result::ERROR_INITIALIZATION_FAILED;
    };
    let Some(f) = load!(
        (link.gipa)(i.handle, c"vkCreateDevice".as_ptr()),
        vk::PFN_vkCreateDevice
    ) else {
        return Result::ERROR_INITIALIZATION_FAILED;
    };
    let hud = std::env::var_os("GAMEOPT_HUD").is_some_and(|v| v == "1");
    let cb = hud.then(|| overlay::callback((*ci).p_next)).flatten();
    let r = f(h, ci, a, out);
    if r == Result::SUCCESS {
        let info = std::panic::catch_unwind(|| properties(i, h)).ok().flatten();
        let present = load!(
            gdpa(*out, c"vkQueuePresentKHR".as_ptr()),
            vk::PFN_vkQueuePresentKHR
        );
        insert(
            key(*out),
            Device {
                hud: (hud && info.is_some() && present.is_some())
                    .then(|| Box::new(overlay::Overlay::new(i, h, *out, gdpa, cb))),
                gdpa,
                present,
                info,
                ring: OnceLock::new(),
                swaps: Mutex::new(()),
                first: AtomicPtr::new(ptr::null_mut()),
            },
        )
    }
    r
}
unsafe extern "system" fn destroy_device(h: vk::Device, a: Alloc) {
    if h == vk::Device::null() {
        return;
    }
    if let Some(n) = node(key(h)) {
        let d = Box::from_raw(n.data.load(Acquire));
        let f = load!(
            (d.gdpa)(h, c"vkDestroyDevice".as_ptr()),
            vk::PFN_vkDestroyDevice
        );
        drop(d);
        n.key.store(0, Release);
        if let Some(f) = f {
            f(h, a)
        }
    }
}
unsafe extern "system" fn get_queue(h: vk::Device, family: u32, index: u32, q: *mut vk::Queue) {
    if let Some(d) = device(h) {
        if let Some(f) = load!(
            (d.gdpa)(h, c"vkGetDeviceQueue".as_ptr()),
            vk::PFN_vkGetDeviceQueue
        ) {
            f(h, family, index, q);
            if let Some(hud) = &d.hud {
                hud.queue(*q, family)
            }
        }
    }
}
unsafe extern "system" fn get_queue2(
    h: vk::Device,
    ci: *const vk::DeviceQueueInfo2,
    q: *mut vk::Queue,
) {
    if let Some(d) = device(h) {
        if let Some(f) = load!(
            (d.gdpa)(h, c"vkGetDeviceQueue2".as_ptr()),
            vk::PFN_vkGetDeviceQueue2
        ) {
            f(h, ci, q);
            if let Some(hud) = &d.hud {
                hud.queue(*q, (*ci).queue_family_index)
            }
        }
    }
}
unsafe extern "system" fn create_swap(
    h: vk::Device,
    ci: *const vk::SwapchainCreateInfoKHR,
    a: Alloc,
    out: *mut vk::SwapchainKHR,
) -> Result {
    let Some(d) = device(h) else {
        return Result::ERROR_INITIALIZATION_FAILED;
    };
    let Some(f) = load!(
        (d.gdpa)(h, c"vkCreateSwapchainKHR".as_ptr()),
        vk::PFN_vkCreateSwapchainKHR
    ) else {
        return Result::ERROR_EXTENSION_NOT_PRESENT;
    };
    let init = || {
        d.ring
            .get_or_init(|| {
                let mut info = d.info?;
                let path = std::env::var_os("GAMEOPT_PERF_DIR")?;
                info.width = (*ci).image_extent.width;
                info.height = (*ci).image_extent.height;
                let w = Writer::create(path.as_ref(), info).ok()?;
                if let Some(hud) = &d.hud {
                    hud.surface.get_or_init(|| {
                        gop_ring::surface::Surface::create(
                            path.as_ref(),
                            &w.name.replace(".ring", ".hud"),
                        )
                        .ok()
                    });
                }
                Some(w)
            })
            .is_some()
    };
    let mut adjusted = *ci;
    let mode = d.hud.as_ref().and_then(|hud| {
        if init() {
            hud.prepare(&mut adjusted)
        } else {
            None
        }
    });
    let changed = adjusted.image_usage != (*ci).image_usage;
    let mut r = f(h, if changed { &adjusted } else { ci }, a, out);
    if changed && r != Result::SUCCESS {
        if let Some(hud) = &d.hud {
            hud.fail()
        }
        let mut retry = *ci;
        // even a failed create retires oldSwapchain.
        retry.old_swapchain = vk::SwapchainKHR::null();
        r = f(h, &retry, a, out);
    }
    if r == Result::SUCCESS && d.info.is_some() {
        let _ = std::panic::catch_unwind(|| {
            if init() {
                d.register((*out).as_raw());
                if let Some(hud) = &d.hud {
                    hud.register(*out, &*ci, mode)
                }
            }
        });
    }
    r
}
unsafe extern "system" fn destroy_swap(h: vk::Device, s: vk::SwapchainKHR, a: Alloc) {
    if let Some(d) = device(h) {
        if let Some(f) = load!(
            (d.gdpa)(h, c"vkDestroySwapchainKHR".as_ptr()),
            vk::PFN_vkDestroySwapchainKHR
        ) {
            if let Some(hud) = &d.hud {
                hud.remove(s)
            }
            if let Some(x) = d.swap(s.as_raw()) {
                x.handle.store(0, Release)
            }
            f(h, s, a)
        }
    }
}
unsafe extern "system" fn present(q: vk::Queue, p: *const vk::PresentInfoKHR) -> Result {
    let Some(d) = device(q) else {
        return Result::ERROR_DEVICE_LOST;
    };
    let Some(f) = d.present else {
        return Result::ERROR_EXTENSION_NOT_PRESENT;
    };
    let Some(Some(w)) = d.ring.get() else {
        return f(q, p);
    };
    let waits;
    let mut adjusted;
    let info = if let Some(hud) = &d.hud {
        waits = match hud.present(q, &*p) {
            Ok(w) => w,
            Err(e) => {
                if !(*p).p_results.is_null() {
                    for j in 0..(*p).swapchain_count as usize {
                        *(*p).p_results.add(j) = e;
                    }
                }
                return e;
            }
        };
        if waits.slice().is_empty() {
            p
        } else {
            adjusted = *p;
            adjusted.wait_semaphore_count = waits.slice().len() as u32;
            adjusted.p_wait_semaphores = waits.slice().as_ptr();
            &adjusted
        }
    } else {
        p
    };
    let start = now();
    let r = f(q, info);
    let call = now().saturating_sub(start).min(u32::MAX as u64) as u32;
    for j in 0..(*p).swapchain_count as usize {
        let s = (*(*p).p_swapchains.add(j)).as_raw();
        let id = d.swap(s).map_or(s, |x| x.id.load(Relaxed));
        let result = if (*p).p_results.is_null() {
            r
        } else {
            *(*p).p_results.add(j)
        };
        let bad = result != Result::SUCCESS && result != Result::SUBOPTIMAL_KHR;
        w.record(start, call, u32::from(bad) << 1, id)
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::DirBuilderExt};

    unsafe extern "system" fn gdpa(_: vk::Device, _: *const c_char) -> Proc {
        None
    }

    unsafe extern "system" fn next(_: vk::Queue, p: *const vk::PresentInfoKHR) -> Result {
        *(*p).p_results = Result::SUBOPTIMAL_KHR;
        *(*p).p_results.add(1) = Result::ERROR_OUT_OF_DATE_KHR;
        Result::ERROR_OUT_OF_DATE_KHR
    }

    #[test]
    fn one_present_two_swapchains() {
        let path = std::env::temp_dir().join(format!("present-{}-{}", std::process::id(), now()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let writer = Writer::create(&path, Info::default()).unwrap();
        let dir = gop_ring::directory(&path).unwrap();
        let mut reader = gop_ring::Reader::open(&dir, &writer.name).unwrap();
        fs::remove_file(path.join(&writer.name)).unwrap();
        fs::remove_dir(path).unwrap();
        let device = Device {
            hud: None,
            gdpa,
            present: Some(next),
            info: None,
            ring: OnceLock::from(Some(writer)),
            swaps: Mutex::new(()),
            first: AtomicPtr::new(ptr::null_mut()),
        };
        device.register(7);
        device.register(8);
        let swaps = [vk::SwapchainKHR::from_raw(7), vk::SwapchainKHR::from_raw(8)];
        let mut results = [Result::SUCCESS; 2];
        let info = vk::PresentInfoKHR::default()
            .swapchains(&swaps)
            .results(&mut results);
        let dispatch = 123usize;
        let handle = ptr::from_ref(&dispatch) as u64;
        unsafe {
            insert(dispatch, device);
            let result = present(vk::Queue::from_raw(handle), &info);
            destroy_device(vk::Device::from_raw(handle), ptr::null());
            assert!(result == Result::ERROR_OUT_OF_DATE_KHR);
        }
        let mut rows = vec![];
        reader.drain(true, &mut rows).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].time, rows[1].time);
        assert_eq!(rows[0].call, rows[1].call);
        assert_ne!(rows[0].swap, rows[1].swap);
        assert_eq!((rows[0].flags, rows[1].flags), (0, 2));
    }
}

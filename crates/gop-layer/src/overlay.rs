mod render;
mod texture;
use super::{Chain, Gdpa, Instance, Proc};
use ash::{
    prelude::VkResult,
    vk::{self, Handle},
};
use gop_ring::{
    now,
    surface::{Header, Image, Status, Surface},
};
use render::{Bindings, Target};
use std::{
    collections::HashMap,
    ffi::c_void,
    ptr,
    sync::{atomic::Ordering::*, Arc, Mutex, OnceLock},
};
use texture::{Staging, Texture};

type Callback = unsafe extern "system" fn(vk::Device, *mut c_void) -> vk::Result;
const FAIL: vk::Result = vk::Result::ERROR_INITIALIZATION_FAILED;
pub unsafe fn callback(p: *const c_void) -> Option<Callback> {
    let mut node = p.cast::<Chain>();
    while !node.is_null() {
        if (*node).kind == vk::StructureType::LOADER_DEVICE_CREATE_INFO && (*node).function == 1 {
            return std::mem::transmute::<*mut super::Link, Option<Callback>>((*node).link);
        }
        node = (*node).next;
    }
    None
}

struct Gpu {
    d: Arc<ash::Device>,
    physical: vk::PhysicalDevice,
    callback: Callback,
    caps: vk::PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR,
    formats: vk::PFN_vkGetPhysicalDeviceFormatProperties,
    images: vk::PFN_vkGetSwapchainImagesKHR,
    families: Vec<vk::QueueFamilyProperties>,
    memory: vk::PhysicalDeviceMemoryProperties,
    period: f32,
}
impl Gpu {
    unsafe fn new(
        i: Instance,
        h: vk::PhysicalDevice,
        d: vk::Device,
        gdpa: Gdpa,
        cb: Option<Callback>,
    ) -> Option<Self> {
        let callback = cb?;
        let get = |name: &std::ffi::CStr| (i.gipa)(i.handle, name.as_ptr());
        let caps = load!(
            get(c"vkGetPhysicalDeviceSurfaceCapabilitiesKHR"),
            vk::PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR
        )?;
        let formats = load!(
            get(c"vkGetPhysicalDeviceFormatProperties"),
            vk::PFN_vkGetPhysicalDeviceFormatProperties
        )?;
        let images = load!(
            gdpa(d, c"vkGetSwapchainImagesKHR".as_ptr()),
            vk::PFN_vkGetSwapchainImagesKHR
        )?;
        let queues = load!(
            get(c"vkGetPhysicalDeviceQueueFamilyProperties"),
            vk::PFN_vkGetPhysicalDeviceQueueFamilyProperties
        )?;
        let props = load!(
            get(c"vkGetPhysicalDeviceProperties"),
            vk::PFN_vkGetPhysicalDeviceProperties
        )?;
        let mem = load!(
            get(c"vkGetPhysicalDeviceMemoryProperties"),
            vk::PFN_vkGetPhysicalDeviceMemoryProperties
        )?;
        let mut count = 0;
        queues(h, &mut count, ptr::null_mut());
        let mut families = vec![vk::QueueFamilyProperties::default(); count as usize];
        queues(h, &mut count, families.as_mut_ptr());
        let mut memory = vk::PhysicalDeviceMemoryProperties::default();
        mem(h, &mut memory);
        let mut p = vk::PhysicalDeviceProperties::default();
        props(h, &mut p);
        let device = ash::Device::load_with(
            |n| gdpa(d, n.as_ptr()).map_or(ptr::null(), |f| f as *const c_void),
            d,
        );
        Some(Self {
            d: Arc::new(device),
            physical: h,
            callback,
            caps,
            formats,
            images,
            families,
            memory,
            period: p.limits.timestamp_period,
        })
    }
}

struct Swapchain {
    size: vk::Extent2D,
    format: vk::Format,
    space: vk::ColorSpaceKHR,
    mode: Option<i32>,
    target: Option<Target>,
}
impl Swapchain {
    fn report(&self, h: &Header) {
        h.width.store(self.size.width, Relaxed);
        h.height.store(self.size.height, Relaxed);
        h.format.store(self.format.as_raw() as u32, Relaxed);
        h.color_space.store(self.space.as_raw() as u32, Relaxed);
    }
}

struct Frame {
    d: Arc<ash::Device>,
    pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
    queries: vk::QueryPool,
    staging: Option<Staging>,
    texture: Option<Arc<Texture>>,
    pending: Vec<vk::SwapchainKHR>,
}
impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            if !self.pending.is_empty() {
                let _ = self.d.wait_for_fences(&[self.fence], true, u64::MAX);
            }
            self.d.destroy_command_pool(self.pool, None);
            self.d.destroy_query_pool(self.queries, None);
            self.d.destroy_fence(self.fence, None);
        }
    }
}
fn heartbeat_fresh(heartbeat: u64, now: u64) -> bool {
    heartbeat != 0 && now.saturating_sub(heartbeat) < 3_000_000_000
}

fn elapsed(begin: u64, end: u64, bits: u32, period: f32) -> u64 {
    let mask = u64::MAX
        .checked_shr(64u32.saturating_sub(bits))
        .unwrap_or(0);
    ((end.wrapping_sub(begin) & mask) as f64 * period as f64).round() as u64
}
impl Frame {
    unsafe fn new(g: &Gpu, family: u32, bits: u32) -> VkResult<Self> {
        let d = &g.d;
        let pool = d.create_command_pool(
            &vk::CommandPoolCreateInfo::default().queue_family_index(family),
            None,
        )?;
        let mut f = Self {
            d: d.clone(),
            pool,
            cmd: Default::default(),
            fence: Default::default(),
            queries: Default::default(),
            staging: None,
            texture: None,
            pending: vec![],
        };
        f.cmd = d.allocate_command_buffers(
            &vk::CommandBufferAllocateInfo::default()
                .command_pool(pool)
                .command_buffer_count(1),
        )?[0];
        (g.callback)(d.handle(), f.cmd.as_raw() as *mut c_void).result()?;
        f.fence = d.create_fence(&vk::FenceCreateInfo::default(), None)?;
        if bits > 0 {
            f.queries = d.create_query_pool(
                &vk::QueryPoolCreateInfo::default()
                    .query_type(vk::QueryType::TIMESTAMP)
                    .query_count(2),
                None,
            )?;
        }
        Ok(f)
    }
    unsafe fn available(&mut self, h: &Header, bits: u32, period: f32) -> VkResult<bool> {
        if self.pending.is_empty() {
            return Ok(true);
        }
        if !self.d.get_fence_status(self.fence)? {
            return Ok(false);
        }
        self.pending.clear();
        self.texture = None;
        if bits > 0 {
            let mut values = [0u64; 2];
            match self.d.get_query_pool_results(
                self.queries,
                0,
                &mut values,
                vk::QueryResultFlags::TYPE_64,
            ) {
                Ok(()) => {
                    h.gpu_ns
                        .fetch_add(elapsed(values[0], values[1], bits, period), Relaxed);
                    h.gpu_samples.fetch_add(1, Relaxed);
                }
                Err(vk::Result::NOT_READY) => (),
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }
}
#[derive(Default)]
struct Queue {
    family: u32,
    frames: Vec<Frame>,
    generation: u64,
    image: Image,
    texture: Option<Arc<Texture>>,
    stages: Vec<vk::PipelineStageFlags>,
}
#[derive(Default)]
struct State {
    queues: HashMap<vk::Queue, Queue>,
    swaps: HashMap<vk::SwapchainKHR, Swapchain>,
    bindings: Option<Bindings>,
    failed: bool,
}
pub struct Overlay {
    gpu: Option<Gpu>,
    pub surface: OnceLock<Option<Surface>>,
    state: Mutex<State>,
}

#[derive(Default)]
pub struct Wait {
    first: vk::Semaphore,
    many: Vec<vk::Semaphore>,
}
impl Wait {
    fn add(&mut self, s: vk::Semaphore) {
        if self.first == vk::Semaphore::null() {
            self.first = s
        } else {
            if self.many.is_empty() {
                self.many.push(self.first)
            }
            self.many.push(s)
        }
    }
    pub fn slice(&self) -> &[vk::Semaphore] {
        if !self.many.is_empty() {
            &self.many
        } else if self.first != vk::Semaphore::null() {
            std::slice::from_ref(&self.first)
        } else {
            &[]
        }
    }
}
impl Overlay {
    pub unsafe fn new(
        i: Instance,
        h: vk::PhysicalDevice,
        d: vk::Device,
        gdpa: Gdpa,
        cb: Option<Callback>,
    ) -> Self {
        Self {
            gpu: Gpu::new(i, h, d, gdpa, cb),
            surface: OnceLock::new(),
            state: Mutex::default(),
        }
    }
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn queue(&self, q: vk::Queue, family: u32) {
        self.state().queues.entry(q).or_insert_with(|| Queue {
            family,
            ..Default::default()
        });
    }
    pub fn fail(&self) {
        self.state().failed = true;
        if let Some(Some(s)) = self.surface.get() {
            s.header().status.store(Status::Failed as u32, Release)
        }
    }
    pub unsafe fn prepare(&self, ci: &mut vk::SwapchainCreateInfoKHR) -> Option<i32> {
        let s = self.surface.get()?.as_ref()?;
        let Some(g) = self.gpu.as_ref() else {
            self.fail();
            return None;
        };
        if self.state().failed {
            return None;
        }
        s.header()
            .status
            .store(Status::UnsupportedFormat as u32, Release);
        let mode = render::mode(ci.image_format, ci.image_color_space)?;
        if ci.image_array_layers != 1
            || ci.flags.contains(vk::SwapchainCreateFlagsKHR::PROTECTED)
            || matches!(
                ci.present_mode,
                vk::PresentModeKHR::SHARED_DEMAND_REFRESH
                    | vk::PresentModeKHR::SHARED_CONTINUOUS_REFRESH
            )
        {
            return None;
        }
        let mut props = vk::FormatProperties::default();
        (g.formats)(g.physical, ci.image_format, &mut props);
        if !props
            .optimal_tiling_features
            .contains(vk::FormatFeatureFlags::COLOR_ATTACHMENT_BLEND)
        {
            return None;
        }
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT;
        if !ci.image_usage.contains(usage) {
            let mut caps = vk::SurfaceCapabilitiesKHR::default();
            if (g.caps)(g.physical, ci.surface, &mut caps) != vk::Result::SUCCESS {
                self.fail();
                return None;
            }
            if !caps.supported_usage_flags.contains(usage) {
                return None;
            }
            ci.image_usage |= usage;
        }
        s.header().status.store(Status::Waiting as u32, Release);
        Some(mode)
    }
    pub fn register(
        &self,
        swap: vk::SwapchainKHR,
        ci: &vk::SwapchainCreateInfoKHR,
        mode: Option<i32>,
    ) {
        let s = Swapchain {
            size: ci.image_extent,
            format: ci.image_format,
            space: ci.image_color_space,
            mode,
            target: None,
        };
        if let Some(Some(surface)) = self.surface.get() {
            s.report(surface.header())
        }
        self.state().swaps.insert(swap, s);
    }
    pub fn remove(&self, swap: vk::SwapchainKHR) {
        let mut state = self.state();
        for queue in state.queues.values_mut() {
            queue.frames.retain(|f| !f.pending.contains(&swap));
        }
        state.swaps.remove(&swap);
        if state.swaps.is_empty() {
            for q in state.queues.values_mut() {
                q.frames.clear();
                q.texture = None;
                q.generation = 0;
            }
        }
    }
    pub unsafe fn present(&self, q: vk::Queue, p: &vk::PresentInfoKHR) -> VkResult<Wait> {
        let Some(Some(surface)) = self.surface.get() else {
            return Ok(Wait::default());
        };
        let h = surface.header();
        let generation = surface.generation();
        if p.swapchain_count == 0 || generation == 0 || h.visible.load(Acquire) == 0 {
            return Ok(Wait::default());
        }
        let start = now();
        if !heartbeat_fresh(h.heartbeat_ns.load(Relaxed), start) {
            return Ok(Wait::default());
        }
        let mut wait = Wait::default();
        let Ok(mut state) = self.state.try_lock() else {
            return Ok(wait);
        };
        if state.failed {
            return Ok(wait);
        }
        let Some(gpu) = &self.gpu else {
            return Ok(wait);
        };
        let result = state.draw(gpu, surface, generation, q, p, &mut wait);
        h.cpu_ns.fetch_add(now().saturating_sub(start), Relaxed);
        match result {
            Ok(Some(status)) => {
                h.status.store(status as u32, Release);
                Ok(wait)
            }
            Ok(None) => Ok(Wait::default()),
            Err(e) => {
                state.failed = true;
                h.status.store(Status::Failed as u32, Release);
                if e == vk::Result::ERROR_DEVICE_LOST {
                    Err(e)
                } else {
                    Ok(Wait::default())
                }
            }
        }
    }
}
impl State {
    unsafe fn draw(
        &mut self,
        g: &Gpu,
        surface: &Surface,
        generation: u64,
        q: vk::Queue,
        p: &vk::PresentInfoKHR,
        wait: &mut Wait,
    ) -> VkResult<Option<Status>> {
        let h = surface.header();
        let Some(queue) = self.queues.get_mut(&q) else {
            return Ok(Some(Status::NoGraphicsQueue));
        };
        let Some(family) = g
            .families
            .get(queue.family as usize)
            .filter(|f| f.queue_flags.contains(vk::QueueFlags::GRAPHICS))
        else {
            return Ok(Some(Status::NoGraphicsQueue));
        };
        let upload = generation != queue.generation;
        let image = if upload {
            let Some(image) = surface.image(generation) else {
                return Ok(None);
            };
            image
        } else {
            queue.image
        };
        let swaps = std::slice::from_raw_parts(p.p_swapchains, p.swapchain_count as usize);
        let indices = std::slice::from_raw_parts(p.p_image_indices, swaps.len());
        let Some(first) = swaps
            .iter()
            .filter_map(|s| self.swaps.get(s))
            .find(|s| s.mode.is_some() && render::clip(image, s.size).is_some())
        else {
            if swaps
                .iter()
                .any(|s| self.swaps.get(s).is_some_and(|s| s.mode.is_some()))
            {
                return Ok(None);
            }
            return Ok(Some(Status::UnsupportedFormat));
        };
        first.report(h);
        let bits = family.timestamp_valid_bits;
        let mut free = None;
        for (i, f) in queue.frames.iter_mut().enumerate() {
            if f.available(h, bits, g.period)? && free.is_none() {
                free = Some(i)
            }
        }
        let frame = match free {
            Some(i) => &mut queue.frames[i],
            None if queue.frames.len() < 8 => {
                queue.frames.push(Frame::new(g, queue.family, bits)?);
                queue.frames.last_mut().ok_or(FAIL)?
            }
            None => return Ok(None),
        };
        if self.bindings.is_none() {
            self.bindings = Some(Bindings::new(&g.d)?)
        }
        let b = self.bindings.as_ref().ok_or(FAIL)?;
        let d = &g.d;
        let cmd = frame.cmd;
        if upload {
            if frame.staging.is_none() {
                frame.staging = Some(Staging::new(g, image.bytes())?)
            }
            if !frame
                .staging
                .as_mut()
                .ok_or(FAIL)?
                .read(g, surface, generation, image)?
            {
                return Ok(None);
            }
            let extent = vk::Extent3D {
                width: image.width,
                height: image.height,
                depth: 1,
            };
            if queue.texture.as_ref().is_none_or(|t| t.extent != extent) {
                queue.texture = Some(Arc::new(Texture::new(g, b, extent)?));
            }
        }
        let texture = queue.texture.as_ref().ok_or(FAIL)?;
        d.reset_command_pool(frame.pool, Default::default())?;
        d.begin_command_buffer(
            cmd,
            &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )?;
        if bits > 0 {
            d.cmd_reset_query_pool(cmd, frame.queries, 0, 2);
            // bottom of pipe, so the tail of the game's own work is not counted
            d.cmd_write_timestamp(
                cmd,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                frame.queries,
                0,
            );
        }
        if upload {
            texture.upload(cmd, frame.staging.as_ref().ok_or(FAIL)?)
        }
        for (&swap, &index) in swaps.iter().zip(indices) {
            let Some(s) = self.swaps.get_mut(&swap) else {
                continue;
            };
            let Some(mode) = s.mode else { continue };
            if s.target.is_none() {
                s.target = Some(Target::new(g, b, swap, s, mode)?)
            }
            if let Some(sem) =
                s.target
                    .as_mut()
                    .ok_or(FAIL)?
                    .draw(cmd, b, texture.set, image, s.size, index)?
            {
                wait.add(sem);
            }
        }
        if bits > 0 {
            d.cmd_write_timestamp(
                cmd,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                frame.queries,
                1,
            )
        }
        d.end_command_buffer(cmd)?;
        let waits = if p.wait_semaphore_count == 0 {
            &[][..]
        } else {
            std::slice::from_raw_parts(p.p_wait_semaphores, p.wait_semaphore_count as usize)
        };
        queue
            .stages
            .resize(waits.len(), vk::PipelineStageFlags::ALL_COMMANDS);
        let commands = [cmd];
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(waits)
            .wait_dst_stage_mask(&queue.stages)
            .command_buffers(&commands)
            .signal_semaphores(wait.slice());
        frame.pending.reserve(swaps.len());
        d.reset_fences(&[frame.fence])?;
        d.queue_submit(q, &[submit], frame.fence)?;
        frame.pending.extend_from_slice(swaps);
        frame.texture = Some(texture.clone());
        queue.generation = generation;
        queue.image = image;
        h.draws.fetch_add(wait.slice().len() as u64, Relaxed);
        if upload {
            h.uploads.fetch_add(1, Relaxed);
        }
        Ok(Some(Status::Drawing))
    }
}

#[cfg(test)]
#[test]
fn wrapped_timestamps() {
    assert_eq!(elapsed(0xffff_fffe, 3, 32, 1.5), 8);
    assert_eq!(elapsed(u64::MAX, 0, 64, 2.), 2);
    assert_eq!(elapsed(1, 2, 0, 2.), 0);
}

#[cfg(test)]
#[test]
fn heartbeat_timeout() {
    let beat = 10_000_000_000;
    assert!(!heartbeat_fresh(0, 1));
    assert!(heartbeat_fresh(beat, beat - 1));
    assert!(heartbeat_fresh(beat, beat + 2_999_999_999));
    assert!(!heartbeat_fresh(beat, beat + 3_000_000_000));
    let resumed = beat + 10_000_000_000;
    assert!(heartbeat_fresh(resumed, resumed + 1));
}

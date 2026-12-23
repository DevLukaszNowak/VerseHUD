use super::*;
use ash::vk::{
    AccessFlags as Access, ImageLayout as Layout, MemoryPropertyFlags as Memory,
    PipelineStageFlags as Stage,
};

impl Gpu {
    unsafe fn allocate(
        &self,
        req: vk::MemoryRequirements,
        flags: Memory,
    ) -> VkResult<vk::DeviceMemory> {
        let index = (0..self.memory.memory_type_count)
            .find(|&i| {
                req.memory_type_bits & (1 << i) != 0
                    && self.memory.memory_types[i as usize]
                        .property_flags
                        .contains(flags)
            })
            .ok_or(FAIL)?;
        self.d.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(req.size)
                .memory_type_index(index),
            None,
        )
    }
}

pub(super) struct Staging {
    d: Arc<ash::Device>,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    bytes: usize,
    mapped: *mut u8,
}
impl Drop for Staging {
    fn drop(&mut self) {
        unsafe {
            if !self.mapped.is_null() {
                self.d.unmap_memory(self.memory)
            }
            self.d.destroy_buffer(self.buffer, None);
            self.d.free_memory(self.memory, None);
        }
    }
}
impl Staging {
    pub unsafe fn new(g: &Gpu, bytes: usize) -> VkResult<Self> {
        let d = &g.d;
        let buffer = d.create_buffer(
            &vk::BufferCreateInfo::default()
                .size(bytes as u64)
                .usage(vk::BufferUsageFlags::TRANSFER_SRC),
            None,
        )?;
        let mut s = Self {
            d: d.clone(),
            buffer,
            memory: Default::default(),
            bytes,
            mapped: ptr::null_mut(),
        };
        s.memory = g.allocate(
            d.get_buffer_memory_requirements(buffer),
            Memory::HOST_VISIBLE | Memory::HOST_COHERENT,
        )?;
        d.bind_buffer_memory(buffer, s.memory, 0)?;
        s.mapped = d
            .map_memory(s.memory, 0, bytes as u64, vk::MemoryMapFlags::empty())?
            .cast();
        s.mapped.write_bytes(0, bytes);
        Ok(s)
    }

    pub unsafe fn read(
        &mut self,
        g: &Gpu,
        surface: &Surface,
        generation: u64,
        image: Image,
    ) -> VkResult<bool> {
        if self.bytes != image.bytes() {
            *self = Self::new(g, image.bytes())?;
        }
        let dst = std::slice::from_raw_parts_mut(self.mapped, self.bytes);
        let copied = surface.read(generation, image, dst);
        copied.map_err(|_| FAIL)
    }
}

pub(super) struct Texture {
    d: Arc<ash::Device>,
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
    pool: vk::DescriptorPool,
    pub set: vk::DescriptorSet,
    pub extent: vk::Extent3D,
}
impl Drop for Texture {
    fn drop(&mut self) {
        unsafe {
            self.d.destroy_descriptor_pool(self.pool, None);
            self.d.destroy_image_view(self.view, None);
            self.d.destroy_image(self.image, None);
            self.d.free_memory(self.memory, None);
        }
    }
}
impl Texture {
    pub unsafe fn new(g: &Gpu, b: &Bindings, extent: vk::Extent3D) -> VkResult<Self> {
        let d = &g.d;
        let format = vk::Format::R8G8B8A8_UNORM;
        let image = d.create_image(
            &vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(format)
                .extent(extent)
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED),
            None,
        )?;
        let mut t = Self {
            d: d.clone(),
            image,
            memory: Default::default(),
            view: Default::default(),
            pool: Default::default(),
            set: Default::default(),
            extent,
        };
        t.memory = g.allocate(d.get_image_memory_requirements(image), Memory::DEVICE_LOCAL)?;
        d.bind_image_memory(image, t.memory, 0)?;
        t.view = render::view(d, image, format)?;
        let ty = vk::DescriptorType::COMBINED_IMAGE_SAMPLER;
        let size = vk::DescriptorPoolSize::default().ty(ty).descriptor_count(1);
        t.pool = d.create_descriptor_pool(
            &vk::DescriptorPoolCreateInfo::default()
                .pool_sizes(&[size])
                .max_sets(1),
            None,
        )?;
        t.set = d.allocate_descriptor_sets(
            &vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(t.pool)
                .set_layouts(&[b.set]),
        )?[0];
        let desc = vk::DescriptorImageInfo::default()
            .sampler(b.sampler)
            .image_view(t.view)
            .image_layout(Layout::SHADER_READ_ONLY_OPTIMAL);
        d.update_descriptor_sets(
            &[vk::WriteDescriptorSet::default()
                .dst_set(t.set)
                .descriptor_type(ty)
                .image_info(&[desc])],
            &[],
        );
        Ok(t)
    }
    pub unsafe fn upload(&self, cmd: vk::CommandBuffer, stage: &Staging) {
        let barrier = vk::ImageMemoryBarrier::default()
            .image(self.image)
            .subresource_range(render::range())
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        let dst = Layout::TRANSFER_DST_OPTIMAL;
        self.d.cmd_pipeline_barrier(
            cmd,
            Stage::FRAGMENT_SHADER | Stage::TRANSFER,
            Stage::TRANSFER,
            Default::default(),
            &[],
            &[],
            &[barrier
                .old_layout(Layout::UNDEFINED)
                .new_layout(dst)
                .src_access_mask(Access::SHADER_READ | Access::TRANSFER_WRITE)
                .dst_access_mask(Access::TRANSFER_WRITE)],
        );
        let layers = vk::ImageSubresourceLayers::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .layer_count(1);
        self.d.cmd_copy_buffer_to_image(
            cmd,
            stage.buffer,
            self.image,
            dst,
            &[vk::BufferImageCopy::default()
                .image_subresource(layers)
                .image_extent(self.extent)],
        );
        self.d.cmd_pipeline_barrier(
            cmd,
            Stage::TRANSFER,
            Stage::FRAGMENT_SHADER,
            Default::default(),
            &[],
            &[],
            &[barrier
                .old_layout(dst)
                .new_layout(Layout::SHADER_READ_ONLY_OPTIMAL)
                .src_access_mask(Access::TRANSFER_WRITE)
                .dst_access_mask(Access::SHADER_READ)],
        );
    }
}

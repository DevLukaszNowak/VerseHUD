use super::*;
use ash::vk::{AccessFlags as Access, ImageLayout as Layout, PipelineStageFlags as Stage};

pub(super) fn mode(f: vk::Format, space: vk::ColorSpaceKHR) -> Option<i32> {
    use vk::{ColorSpaceKHR as C, Format as F};
    match (f, space) {
        (
            F::R8G8B8A8_UNORM
            | F::B8G8R8A8_UNORM
            | F::A8B8G8R8_UNORM_PACK32
            | F::A2B10G10R10_UNORM_PACK32
            | F::A2R10G10B10_UNORM_PACK32,
            C::SRGB_NONLINEAR,
        ) => Some(0),
        (F::R8G8B8A8_SRGB | F::B8G8R8A8_SRGB | F::A8B8G8R8_SRGB_PACK32, C::SRGB_NONLINEAR) => {
            Some(1)
        }
        (F::R16G16B16A16_SFLOAT, C::EXTENDED_SRGB_LINEAR_EXT) => Some(2),
        (F::A2B10G10R10_UNORM_PACK32 | F::A2R10G10B10_UNORM_PACK32, C::HDR10_ST2084_EXT) => Some(3),
        _ => None,
    }
}

pub(super) fn clip(i: Image, size: vk::Extent2D) -> Option<vk::Rect2D> {
    let x = i.x.max(0);
    let y = i.y.max(0);
    let right = i.x.saturating_add(i.width as i32).min(size.width as i32);
    let bottom = i.y.saturating_add(i.height as i32).min(size.height as i32);
    (x < right && y < bottom).then(|| vk::Rect2D {
        offset: vk::Offset2D { x, y },
        extent: vk::Extent2D {
            width: (right - x) as u32,
            height: (bottom - y) as u32,
        },
    })
}

pub(super) fn range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1)
}
pub(super) unsafe fn view(
    d: &ash::Device,
    image: vk::Image,
    format: vk::Format,
) -> VkResult<vk::ImageView> {
    d.create_image_view(
        &vk::ImageViewCreateInfo::default()
            .image(image)
            .format(format)
            .view_type(vk::ImageViewType::TYPE_2D)
            .subresource_range(range()),
        None,
    )
}

pub(super) struct Bindings {
    d: Arc<ash::Device>,
    pub set: vk::DescriptorSetLayout,
    pub sampler: vk::Sampler,
    layout: vk::PipelineLayout,
}
impl Bindings {
    pub unsafe fn new(d: &Arc<ash::Device>) -> VkResult<Self> {
        let mut b = Self {
            d: d.clone(),
            set: Default::default(),
            sampler: Default::default(),
            layout: Default::default(),
        };
        let binding = vk::DescriptorSetLayoutBinding::default()
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT);
        b.set = d.create_descriptor_set_layout(
            &vk::DescriptorSetLayoutCreateInfo::default().bindings(&[binding]),
            None,
        )?;
        let push = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)
            .size(12);
        b.layout = d.create_pipeline_layout(
            &vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&[b.set])
                .push_constant_ranges(&[push]),
            None,
        )?;
        b.sampler = d.create_sampler(&vk::SamplerCreateInfo::default(), None)?;
        Ok(b)
    }
}
impl Drop for Bindings {
    fn drop(&mut self) {
        unsafe {
            self.d.destroy_sampler(self.sampler, None);
            self.d.destroy_pipeline_layout(self.layout, None);
            self.d.destroy_descriptor_set_layout(self.set, None);
        }
    }
}

#[derive(Default)]
struct Output {
    image: vk::Image,
    view: vk::ImageView,
    fb: vk::Framebuffer,
    ready: vk::Semaphore,
}
pub(super) struct Target {
    d: Arc<ash::Device>,
    pass: vk::RenderPass,
    pipeline: vk::Pipeline,
    images: Vec<Output>,
    format: vk::Format,
    mode: i32,
}
impl Drop for Target {
    fn drop(&mut self) {
        unsafe {
            for o in &self.images {
                self.d.destroy_framebuffer(o.fb, None);
                self.d.destroy_image_view(o.view, None);
                self.d.destroy_semaphore(o.ready, None);
            }
            self.d.destroy_pipeline(self.pipeline, None);
            self.d.destroy_render_pass(self.pass, None);
        }
    }
}
impl Target {
    pub unsafe fn new(
        g: &Gpu,
        b: &Bindings,
        swap: vk::SwapchainKHR,
        s: &Swapchain,
        mode: i32,
    ) -> VkResult<Self> {
        let d = &g.d;
        let mut t = Self {
            d: d.clone(),
            pass: Default::default(),
            pipeline: Default::default(),
            images: vec![],
            format: s.format,
            mode,
        };
        let attachment = vk::AttachmentDescription::default()
            .format(s.format)
            .samples(vk::SampleCountFlags::TYPE_1)
            .load_op(vk::AttachmentLoadOp::LOAD)
            .store_op(vk::AttachmentStoreOp::STORE)
            .initial_layout(Layout::PRESENT_SRC_KHR)
            .final_layout(Layout::PRESENT_SRC_KHR);
        let colors = [vk::AttachmentReference::default().layout(Layout::COLOR_ATTACHMENT_OPTIMAL)];
        let sub = vk::SubpassDescription::default().color_attachments(&colors);
        let dep = vk::SubpassDependency::default()
            .src_subpass(vk::SUBPASS_EXTERNAL)
            .src_stage_mask(Stage::ALL_COMMANDS)
            .dst_stage_mask(Stage::COLOR_ATTACHMENT_OUTPUT)
            .src_access_mask(Access::MEMORY_WRITE)
            .dst_access_mask(Access::COLOR_ATTACHMENT_READ | Access::COLOR_ATTACHMENT_WRITE);
        t.pass = d.create_render_pass(
            &vk::RenderPassCreateInfo::default()
                .attachments(&[attachment])
                .subpasses(&[sub])
                .dependencies(&[dep]),
            None,
        )?;
        t.pipeline = pipeline(d, t.pass, b.layout)?;
        let mut count = 0;
        (g.images)(d.handle(), swap, &mut count, ptr::null_mut()).result()?;
        let mut images = vec![vk::Image::null(); count as usize];
        (g.images)(d.handle(), swap, &mut count, images.as_mut_ptr()).result()?;
        t.images = images
            .into_iter()
            .take(count as usize)
            .map(|image| Output {
                image,
                ..Default::default()
            })
            .collect();
        Ok(t)
    }
    pub unsafe fn draw(
        &mut self,
        cmd: vk::CommandBuffer,
        b: &Bindings,
        set: vk::DescriptorSet,
        image: Image,
        size: vk::Extent2D,
        index: u32,
    ) -> VkResult<Option<vk::Semaphore>> {
        let Some(rect) = clip(image, size) else {
            return Ok(None);
        };
        let d = &self.d;
        let o = self.images.get_mut(index as usize).ok_or(FAIL)?;
        // swapchain memory may be deferred until the first acquire.
        if o.view == vk::ImageView::null() {
            o.view = view(d, o.image, self.format)?;
            o.fb = d.create_framebuffer(
                &vk::FramebufferCreateInfo::default()
                    .render_pass(self.pass)
                    .attachments(&[o.view])
                    .width(size.width)
                    .height(size.height)
                    .layers(1),
                None,
            )?;
            o.ready = d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
        }
        d.cmd_begin_render_pass(
            cmd,
            &vk::RenderPassBeginInfo::default()
                .render_pass(self.pass)
                .framebuffer(o.fb)
                .render_area(rect),
            vk::SubpassContents::INLINE,
        );
        let vp = vk::Viewport::default()
            .x(rect.offset.x as f32)
            .y(rect.offset.y as f32)
            .width(rect.extent.width as f32)
            .height(rect.extent.height as f32)
            .max_depth(1.);
        d.cmd_set_viewport(cmd, 0, &[vp]);
        d.cmd_set_scissor(cmd, 0, &[rect]);
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, self.pipeline);
        d.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::GRAPHICS,
            b.layout,
            0,
            &[set],
            &[],
        );
        let params = [image.x, image.y, self.mode];
        d.cmd_push_constants(
            cmd,
            b.layout,
            vk::ShaderStageFlags::FRAGMENT,
            0,
            std::slice::from_raw_parts(params.as_ptr().cast(), 12),
        );
        d.cmd_draw(cmd, 4, 1, 0, 0);
        d.cmd_end_render_pass(cmd);
        Ok(Some(o.ready))
    }
}
unsafe fn pipeline(
    d: &ash::Device,
    pass: vk::RenderPass,
    layout: vk::PipelineLayout,
) -> VkResult<vk::Pipeline> {
    let module = |bytes: &[u8]| {
        let words: Vec<_> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect();
        d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
    };
    let vert = module(include_bytes!("hud.vert.spv"))?;
    let result = module(include_bytes!("hud.frag.spv")).and_then(|frag| {
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vert)
                .name(c"main"),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(frag)
                .name(c"main"),
        ];
        let blend = [vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::ONE)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let dynamic = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let result = d.create_graphics_pipelines(
            vk::PipelineCache::null(),
            &[vk::GraphicsPipelineCreateInfo::default()
                .stages(&stages)
                .layout(layout)
                .render_pass(pass)
                .vertex_input_state(&vk::PipelineVertexInputStateCreateInfo::default())
                .input_assembly_state(
                    &vk::PipelineInputAssemblyStateCreateInfo::default()
                        .topology(vk::PrimitiveTopology::TRIANGLE_STRIP),
                )
                .rasterization_state(
                    &vk::PipelineRasterizationStateCreateInfo::default().line_width(1.),
                )
                .multisample_state(
                    &vk::PipelineMultisampleStateCreateInfo::default()
                        .rasterization_samples(vk::SampleCountFlags::TYPE_1),
                )
                .viewport_state(
                    &vk::PipelineViewportStateCreateInfo::default()
                        .viewport_count(1)
                        .scissor_count(1),
                )
                .dynamic_state(
                    &vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic),
                )
                .color_blend_state(
                    &vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend),
                )],
            None,
        );
        d.destroy_shader_module(frag, None);
        result.map(|v| v[0]).map_err(|(v, e)| {
            for p in v {
                d.destroy_pipeline(p, None)
            }
            e
        })
    });
    d.destroy_shader_module(vert, None);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clips_to_swapchain() {
        let size = vk::Extent2D {
            width: 100,
            height: 100,
        };
        let image = Image {
            x: -4,
            y: 97,
            width: 16,
            height: 8,
        };
        let rect = clip(image, size).unwrap();
        assert_eq!(
            (
                rect.offset.x,
                rect.offset.y,
                rect.extent.width,
                rect.extent.height
            ),
            (0, 97, 12, 3)
        );
        for x in [i32::MIN, -16, 100, i32::MAX] {
            assert!(clip(Image { x, ..image }, size).is_none());
        }
    }
    #[test]
    fn color_spaces() {
        use vk::{ColorSpaceKHR as C, Format as F};
        let ten = F::A2B10G10R10_UNORM_PACK32;
        assert_eq!(mode(ten, C::SRGB_NONLINEAR), Some(0));
        assert_eq!(mode(F::B8G8R8A8_SRGB, C::SRGB_NONLINEAR), Some(1));
        assert_eq!(
            mode(F::R16G16B16A16_SFLOAT, C::EXTENDED_SRGB_LINEAR_EXT),
            Some(2)
        );
        assert_eq!(mode(ten, C::HDR10_ST2084_EXT), Some(3));
        assert_eq!(mode(ten, C::DISPLAY_P3_NONLINEAR_EXT), None);
        assert_eq!(mode(F::UNDEFINED, C::SRGB_NONLINEAR), None);
    }
}

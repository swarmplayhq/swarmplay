//! Making the frames in between, on the graphics card: the pyramids, the motion search and the new
//! frame (shaders/, docs/FRAMEGEN.md). It only records commands into a buffer it's given: when they
//! run, and what becomes of the result, is the caller's (src/lib.rs, or examples/offline.rs).

use ash::vk;

/// How a swapchain's pixels are packed, as shaders/interp.wgsl knows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pixels {
    /// The format its bytes are read as: never an sRGB one, so nothing is converted on the way.
    pub view: vk::Format,
    mode: u32,
}

/// The formats frames can be made for: 8-bit and 10-bit colour, 32 bits a pixel.
pub fn pixels(format: vk::Format) -> Option<Pixels> {
    Some(match format {
        vk::Format::R8G8B8A8_UNORM | vk::Format::R8G8B8A8_SRGB => Pixels { view: vk::Format::R8G8B8A8_UNORM, mode: 0 },
        vk::Format::B8G8R8A8_UNORM | vk::Format::B8G8R8A8_SRGB => Pixels { view: vk::Format::B8G8R8A8_UNORM, mode: 1 },
        vk::Format::A2B10G10R10_UNORM_PACK32 => Pixels { view: format, mode: 2 },
        vk::Format::A2R10G10B10_UNORM_PACK32 => Pixels { view: format, mode: 3 },
        _ => return None,
    })
}

/// The pyramid's levels: 1/2 of the frame down to 1/64.
const LEVELS: usize = 6;

#[repr(C)]
#[derive(Clone, Copy)]
struct Params { size: [f32; 2], texel: f32, t: f32, mode: u32, w: u32, h: u32, pad: u32 }

struct Img { image: vk::Image, memory: vk::DeviceMemory, view: vk::ImageView, w: u32, h: u32 }

struct Pipe { layout: vk::PipelineLayout, set_layout: vk::DescriptorSetLayout, pipeline: vk::Pipeline }

#[derive(Clone, Copy)]
enum Bind { Tex(vk::ImageView), Smp, Store(vk::ImageView), Buf(vk::Buffer) }

const T: vk::DescriptorType = vk::DescriptorType::SAMPLED_IMAGE;
const S: vk::DescriptorType = vk::DescriptorType::SAMPLER;
const I: vk::DescriptorType = vk::DescriptorType::STORAGE_IMAGE;
const B: vk::DescriptorType = vk::DescriptorType::STORAGE_BUFFER;

macro_rules! spv { ($n:literal) => { include_bytes!(concat!(env!("OUT_DIR"), "/", $n, ".spv")) } }

pub struct Engine {
    device: ash::Device,
    memory: vk::PhysicalDeviceMemoryProperties,
    pub w: u32,
    pub h: u32,
    pixels: Pixels,
    /// The finest level motion is searched at: 1 (cells of 8 pixels) or 2 (16, about a third of the work).
    finest: usize,
    sampler: vk::Sampler,
    pool: vk::DescriptorPool,
    down: Option<Pipe>,
    flow: Option<Pipe>,
    smooth: Option<Pipe>,
    cut: Option<Pipe>,
    interp: Option<Pipe>,
    /// The last two frames, and their pyramids; `newest` says which is which.
    frames: Vec<Img>,
    pyramids: [Vec<Img>; 2],
    rough: Vec<Img>,
    motion: Vec<Img>,
    /// The new frame's pixels, and what the cut test found.
    out: (vk::Buffer, vk::DeviceMemory),
    stats: (vk::Buffer, vk::DeviceMemory),
    /// Descriptor sets, by which of the two frames is the newest.
    down_sets: [Vec<vk::DescriptorSet>; 2],
    flow_sets: [Vec<vk::DescriptorSet>; 2],
    smooth_sets: Vec<vk::DescriptorSet>,
    cut_set: vk::DescriptorSet,
    interp_sets: [vk::DescriptorSet; 2],
    newest: usize,
    /// How many frames it has seen since it was made (two are needed).
    seen: u32,
    fresh: bool,
}

type Res<T> = Result<T, vk::Result>;

impl Engine {
    /// `quality`: true searches motion twice as finely.
    pub fn new(device: ash::Device, memory: vk::PhysicalDeviceMemoryProperties, w: u32, h: u32, pixels: Pixels, quality: bool) -> Res<Engine> {
        let none = (vk::Buffer::null(), vk::DeviceMemory::null());
        // Made whole first, then filled: whatever fails, Drop frees what there is.
        let mut e = Engine {
            device, memory, w, h, pixels, finest: if quality { 1 } else { 2 }, sampler: vk::Sampler::null(), pool: vk::DescriptorPool::null(),
            down: None, flow: None, smooth: None, cut: None, interp: None, frames: vec![], pyramids: [vec![], vec![]], rough: vec![], motion: vec![],
            out: none, stats: none, down_sets: [vec![], vec![]], flow_sets: [vec![], vec![]], smooth_sets: vec![], cut_set: vk::DescriptorSet::null(),
            interp_sets: [vk::DescriptorSet::null(); 2], newest: 0, seen: 0, fresh: true,
        };
        unsafe { e.fill()? };
        Ok(e)
    }

    unsafe fn fill(&mut self) -> Res<()> {
        let d = self.device.clone();
        self.sampler = d.create_sampler(&vk::SamplerCreateInfo::default().mag_filter(vk::Filter::LINEAR).min_filter(vk::Filter::LINEAR)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE).address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE), None)?;
        let sizes = [T, S, I, B].map(|ty| vk::DescriptorPoolSize { ty, descriptor_count: 128 });
        self.pool = d.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(64).pool_sizes(&sizes), None)?;

        self.down = Some(self.pipe(spv!("down"), &[T, S, I])?);
        self.flow = Some(self.pipe(spv!("flow"), &[T, T, S, T, I])?);
        self.smooth = Some(self.pipe(spv!("smooth"), &[T, I])?);
        self.cut = Some(self.pipe(spv!("cut"), &[T, B])?);
        self.interp = Some(self.pipe(spv!("interp"), &[T, T, T, T, S, T, B, B])?);

        let stored = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::STORAGE;
        for k in 0..2 {
            let f = self.image(self.w, self.h, self.pixels.view, vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST)?;
            self.frames.push(f);
            for l in 1..=LEVELS {
                let i = self.image((self.w >> l).max(1), (self.h >> l).max(1), vk::Format::R8G8B8A8_UNORM, stored)?;
                self.pyramids[k].push(i);
            }
        }
        for l in 0..LEVELS {
            let (w, h) = (self.pyramids[0][l].w.div_ceil(4), self.pyramids[0][l].h.div_ceil(4));
            let i = self.image(w, h, vk::Format::R16G16B16A16_SFLOAT, stored)?;
            self.rough.push(i);
            let i = self.image(w, h, vk::Format::R16G16B16A16_SFLOAT, stored)?;
            self.motion.push(i);
        }
        self.out = self.buffer(self.w as u64 * self.h as u64 * 4, vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_SRC)?;
        self.stats = self.buffer(16, vk::BufferUsageFlags::STORAGE_BUFFER)?;

        let top = LEVELS - 1;
        for new in 0..2 {
            let old = 1 - new;
            for l in 0..LEVELS {
                let above = if l == 0 { self.frames[new].view } else { self.pyramids[new][l - 1].view };
                let s = self.set(self.down.as_ref().unwrap().set_layout, &[Bind::Tex(above), Bind::Smp, Bind::Store(self.pyramids[new][l].view)])?;
                self.down_sets[new].push(s);
                // The coarsest has nothing coarser: it's given its own size's, and doesn't read it.
                let coarse = self.motion[(l + 1).min(top)].view;
                let coarse = if l == top { self.pyramids[new][l].view } else { coarse };
                let s = self.set(self.flow.as_ref().unwrap().set_layout, &[Bind::Tex(self.pyramids[old][l].view), Bind::Tex(self.pyramids[new][l].view),
                    Bind::Smp, Bind::Tex(coarse), Bind::Store(self.rough[l].view)])?;
                self.flow_sets[new].push(s);
            }
            let f = self.finest - 1;
            self.interp_sets[new] = self.set(self.interp.as_ref().unwrap().set_layout, &[Bind::Tex(self.frames[old].view), Bind::Tex(self.frames[new].view),
                Bind::Tex(self.pyramids[old][0].view), Bind::Tex(self.pyramids[new][0].view), Bind::Smp, Bind::Tex(self.motion[f].view),
                Bind::Buf(self.stats.0), Bind::Buf(self.out.0)])?;
        }
        for l in 0..LEVELS {
            let s = self.set(self.smooth.as_ref().unwrap().set_layout, &[Bind::Tex(self.rough[l].view), Bind::Store(self.motion[l].view)])?;
            self.smooth_sets.push(s);
        }
        // The cut is told at a sixteenth: a few hundred cells, past small motions, before big ones are lost.
        self.cut_set = self.set(self.cut.as_ref().unwrap().set_layout, &[Bind::Tex(self.motion[3].view), Bind::Buf(self.stats.0)])?;
        Ok(())
    }

    unsafe fn pipe(&self, code: &[u8], kinds: &[vk::DescriptorType]) -> Res<Pipe> {
        let d = &self.device;
        let words: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let bindings: Vec<_> = kinds.iter().enumerate().map(|(i, k)| vk::DescriptorSetLayoutBinding::default().binding(i as u32).descriptor_type(*k)
            .descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE)).collect();
        let set_layout = d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None)?;
        let range = [vk::PushConstantRange { stage_flags: vk::ShaderStageFlags::COMPUTE, offset: 0, size: size_of::<Params>() as u32 }];
        let layouts = [set_layout];
        let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts).push_constant_ranges(&range), None)
            .inspect_err(|_| d.destroy_descriptor_set_layout(set_layout, None))?;
        let undo = || { d.destroy_pipeline_layout(layout, None); d.destroy_descriptor_set_layout(set_layout, None); };
        let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None).inspect_err(|_| undo())?;
        let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
        let made = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None);
        d.destroy_shader_module(module, None);
        match made {
            Ok(p) => Ok(Pipe { layout, set_layout, pipeline: p[0] }),
            Err((_, e)) => { undo(); Err(e) }
        }
    }

    unsafe fn allocate(&self, need: vk::MemoryRequirements) -> Res<vk::DeviceMemory> {
        let fits = |flags: vk::MemoryPropertyFlags| (0..self.memory.memory_type_count).find(|i| need.memory_type_bits & (1 << i) != 0
            && self.memory.memory_types[*i as usize].property_flags.contains(flags));
        let kind = fits(vk::MemoryPropertyFlags::DEVICE_LOCAL).or_else(|| fits(vk::MemoryPropertyFlags::empty())).ok_or(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)?;
        self.device.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(need.size).memory_type_index(kind), None)
    }

    unsafe fn image(&self, w: u32, h: u32, format: vk::Format, usage: vk::ImageUsageFlags) -> Res<Img> {
        let d = &self.device;
        let image = d.create_image(&vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(format)
            .extent(vk::Extent3D { width: w, height: h, depth: 1 }).mip_levels(1).array_layers(1).samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL).usage(usage), None)?;
        let memory = self.allocate(d.get_image_memory_requirements(image)).inspect_err(|_| d.destroy_image(image, None))?;
        let undo = || { d.destroy_image(image, None); d.free_memory(memory, None); };
        d.bind_image_memory(image, memory, 0).inspect_err(|_| undo())?;
        let view = d.create_image_view(&vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(format)
            .subresource_range(COLOR), None).inspect_err(|_| undo())?;
        Ok(Img { image, memory, view, w, h })
    }

    unsafe fn buffer(&self, size: u64, usage: vk::BufferUsageFlags) -> Res<(vk::Buffer, vk::DeviceMemory)> {
        let d = &self.device;
        let buffer = d.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(usage), None)?;
        let memory = self.allocate(d.get_buffer_memory_requirements(buffer)).inspect_err(|_| d.destroy_buffer(buffer, None))?;
        d.bind_buffer_memory(buffer, memory, 0).inspect_err(|_| { d.destroy_buffer(buffer, None); d.free_memory(memory, None); })?;
        Ok((buffer, memory))
    }

    unsafe fn set(&self, layout: vk::DescriptorSetLayout, binds: &[Bind]) -> Res<vk::DescriptorSet> {
        let layouts = [layout];
        let set = self.device.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(self.pool).set_layouts(&layouts))?[0];
        for (i, b) in binds.iter().enumerate() {
            let image = |view| [vk::DescriptorImageInfo { sampler: self.sampler, image_view: view, image_layout: vk::ImageLayout::GENERAL }];
            let write = vk::WriteDescriptorSet::default().dst_set(set).dst_binding(i as u32);
            match *b {
                Bind::Tex(v) => self.device.update_descriptor_sets(&[write.descriptor_type(T).image_info(&image(v))], &[]),
                Bind::Smp => self.device.update_descriptor_sets(&[write.descriptor_type(S).image_info(&image(vk::ImageView::null()))], &[]),
                Bind::Store(v) => self.device.update_descriptor_sets(&[write.descriptor_type(I).image_info(&image(v))], &[]),
                Bind::Buf(buffer) => self.device.update_descriptor_sets(&[write.descriptor_type(B)
                    .buffer_info(&[vk::DescriptorBufferInfo { buffer, offset: 0, range: vk::WHOLE_SIZE }])], &[]),
            }
        }
        Ok(set)
    }

    /// There are two frames to work between.
    pub fn ready(&self) -> bool {
        self.seen >= 2
    }

    /// Frames taken in so far.
    pub fn seen(&self) -> u32 {
        self.seen
    }

    /// The next frame follows none of these: some went by without being taken in.
    pub fn forget(&mut self) {
        self.seen = 0;
    }

    unsafe fn run(&self, cmd: vk::CommandBuffer, pipe: &Option<Pipe>, set: vk::DescriptorSet, params: Params, groups: (u32, u32)) {
        let (d, pipe) = (&self.device, pipe.as_ref().unwrap());
        d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipe.pipeline);
        d.cmd_bind_descriptor_sets(cmd, vk::PipelineBindPoint::COMPUTE, pipe.layout, 0, &[set], &[]);
        let bytes = std::slice::from_raw_parts(&params as *const Params as *const u8, size_of::<Params>());
        d.cmd_push_constants(cmd, pipe.layout, vk::ShaderStageFlags::COMPUTE, 0, bytes);
        d.cmd_dispatch(cmd, groups.0, groups.1, 1);
    }

    /// What was written before is there for what comes after.
    unsafe fn settle(&self, cmd: vk::CommandBuffer, from: vk::PipelineStageFlags, to: vk::PipelineStageFlags) {
        let b = vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::MEMORY_WRITE).dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE);
        self.device.cmd_pipeline_barrier(cmd, from, to, vk::DependencyFlags::empty(), &[b], &[], &[]);
    }

    /// Take in the game's newest frame, `image` (in `layout`, and left in it), and find the motion
    /// from the one before.
    ///
    /// # Safety
    /// `cmd` is being recorded for a queue with compute, and runs after every earlier one of this engine's.
    pub unsafe fn take(&mut self, cmd: vk::CommandBuffer, image: vk::Image, layout: vk::ImageLayout) {
        const ALL: vk::PipelineStageFlags = vk::PipelineStageFlags::ALL_COMMANDS;
        const COMPUTE: vk::PipelineStageFlags = vk::PipelineStageFlags::COMPUTE_SHADER;
        const COPY: vk::PipelineStageFlags = vk::PipelineStageFlags::TRANSFER;
        let d = self.device.clone();
        let every = vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE;
        if self.fresh {
            self.fresh = false;
            let first: Vec<_> = self.frames.iter().chain(&self.pyramids[0]).chain(&self.pyramids[1]).chain(&self.rough).chain(&self.motion)
                .map(|i| turn(i.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::GENERAL, vk::AccessFlags::empty(), every)).collect();
            d.cmd_pipeline_barrier(cmd, ALL, ALL, vk::DependencyFlags::empty(), &[], &[], &first);
        }
        self.newest = 1 - self.newest;
        self.seen = self.seen.saturating_add(1);
        let new = self.newest;
        self.settle(cmd, ALL, ALL);
        d.cmd_pipeline_barrier(cmd, ALL, COPY, vk::DependencyFlags::empty(), &[], &[],
            &[turn(image, layout, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, vk::AccessFlags::MEMORY_WRITE, vk::AccessFlags::TRANSFER_READ)]);
        d.cmd_copy_image(cmd, image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, self.frames[new].image, vk::ImageLayout::GENERAL,
            &[vk::ImageCopy::default().src_subresource(LAYER).dst_subresource(LAYER).extent(vk::Extent3D { width: self.w, height: self.h, depth: 1 })]);
        d.cmd_pipeline_barrier(cmd, COPY, ALL, vk::DependencyFlags::empty(), &[], &[],
            &[turn(image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, layout, vk::AccessFlags::TRANSFER_READ, every)]);
        self.settle(cmd, COPY, COMPUTE);

        for l in 0..LEVELS {
            let i = &self.pyramids[new][l];
            self.run(cmd, &self.down, self.down_sets[new][l], self.params(l, (l == 0) as u32, i.w, i.h, 0.0), groups(i.w, i.h));
            self.settle(cmd, COMPUTE, COMPUTE);
        }
        if !self.ready() { return; }
        for l in (self.finest - 1..LEVELS).rev() {
            let i = &self.rough[l];
            self.run(cmd, &self.flow, self.flow_sets[new][l], self.params(l, (l == LEVELS - 1) as u32, i.w, i.h, 0.0), groups(i.w, i.h));
            self.settle(cmd, COMPUTE, COMPUTE);
            self.run(cmd, &self.smooth, self.smooth_sets[l], self.params(l, 0, i.w, i.h, 0.0), groups(i.w, i.h));
            self.settle(cmd, COMPUTE, COMPUTE);
        }
        let i = &self.motion[3];
        self.run(cmd, &self.cut, self.cut_set, self.params(3, 0, i.w, i.h, 0.0), (1, 1));
        self.settle(cmd, COMPUTE, COMPUTE);
    }

    /// Level `l` of the pyramid (0: half the frame), as the shaders are told of it.
    fn params(&self, l: usize, mode: u32, w: u32, h: u32, t: f32) -> Params {
        Params { size: [self.w as f32, self.h as f32], texel: (2u32 << l) as f32, t, mode, w, h, pad: 0 }
    }

    /// Make the frame at `t` (between 0, the last one, and 1, the newest) and put it on `image`,
    /// whatever it held, left in `layout`.
    ///
    /// # Safety
    /// After `take` in the same buffer or an earlier one on the queue, once `ready`.
    pub unsafe fn make(&self, cmd: vk::CommandBuffer, t: f32, image: vk::Image, layout: vk::ImageLayout) {
        let d = &self.device;
        let p = self.params(self.finest - 1, self.pixels.mode, self.w, self.h, t);
        self.run(cmd, &self.interp, self.interp_sets[self.newest], p, groups(self.w, self.h));
        self.settle(cmd, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::TRANSFER);
        d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::ALL_COMMANDS, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &[],
            &[turn(image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE)]);
        d.cmd_copy_buffer_to_image(cmd, self.out.0, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[vk::BufferImageCopy::default().image_subresource(LAYER).image_extent(vk::Extent3D { width: self.w, height: self.h, depth: 1 })]);
        d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::ALL_COMMANDS, vk::DependencyFlags::empty(), &[], &[],
            &[turn(image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, layout, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::MEMORY_READ)]);
        self.settle(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::COMPUTE_SHADER);
    }
}

fn groups(w: u32, h: u32) -> (u32, u32) {
    (w.div_ceil(8), h.div_ceil(8))
}

const COLOR: vk::ImageSubresourceRange = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
const LAYER: vk::ImageSubresourceLayers = vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 };

fn turn(image: vk::Image, from: vk::ImageLayout, to: vk::ImageLayout, src: vk::AccessFlags, dst: vk::AccessFlags) -> vk::ImageMemoryBarrier<'static> {
    vk::ImageMemoryBarrier::default().image(image).old_layout(from).new_layout(to).src_access_mask(src).dst_access_mask(dst)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED).subresource_range(COLOR)
}

impl Drop for Engine {
    /// The caller has waited for everything it recorded.
    fn drop(&mut self) {
        let d = &self.device;
        unsafe {
            for i in self.frames.iter().chain(&self.pyramids[0]).chain(&self.pyramids[1]).chain(&self.rough).chain(&self.motion) {
                d.destroy_image_view(i.view, None);
                d.destroy_image(i.image, None);
                d.free_memory(i.memory, None);
            }
            for (b, m) in [self.out, self.stats] { d.destroy_buffer(b, None); d.free_memory(m, None); }
            for p in [&self.down, &self.flow, &self.smooth, &self.cut, &self.interp].into_iter().flatten() {
                d.destroy_pipeline(p.pipeline, None);
                d.destroy_pipeline_layout(p.layout, None);
                d.destroy_descriptor_set_layout(p.set_layout, None);
            }
            d.destroy_descriptor_pool(self.pool, None);
            d.destroy_sampler(self.sampler, None);
        }
    }
}

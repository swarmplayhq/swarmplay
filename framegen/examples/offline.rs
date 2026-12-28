//! The frames in between, without a game: `offline A.png B.png OUT.png [t] [performance|quality]`
//! makes the one between two pictures; `offline --bench [WxH]` says what it costs on this graphics
//! card and how close it comes to the true frame, on a made-up scene that moves by known amounts.
use ash::vk;
use image::{Rgba, RgbaImage};
use swarmplay_framegen::engine::{pixels, Engine};

struct Gpu { _entry: ash::Entry, instance: ash::Instance, physical: vk::PhysicalDevice, device: ash::Device, queue: vk::Queue, pool: vk::CommandPool, query: vk::QueryPool, tick: f32 }

impl Gpu {
    unsafe fn new() -> Gpu {
        let entry = ash::Entry::load().expect("Vulkan");
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let layers: Vec<_> = std::env::var_os("VALIDATE").map(|_| c"VK_LAYER_KHRONOS_validation".as_ptr()).into_iter().collect();
        let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app).enabled_layer_names(&layers), None).expect("instance");
        let physical = instance.enumerate_physical_devices().unwrap()[0];
        let props = instance.get_physical_device_properties(physical);
        eprintln!("{}", props.device_name_as_c_str().unwrap().to_string_lossy());
        let family = instance.get_physical_device_queue_family_properties(physical).iter().position(|f| f.queue_flags.contains(vk::QueueFlags::GRAPHICS)).unwrap() as u32;
        let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&[1.0])];
        let device = instance.create_device(physical, &vk::DeviceCreateInfo::default().queue_create_infos(&queues), None).expect("device");
        let queue = device.get_device_queue(family, 0);
        let pool = device.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family), None).unwrap();
        let query = device.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(3), None).unwrap();
        Gpu { _entry: entry, instance, physical, device, queue, pool, query, tick: props.limits.timestamp_period }
    }

    unsafe fn once(&self, f: impl FnOnce(vk::CommandBuffer)) {
        let d = &self.device;
        let cmd = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(self.pool).command_buffer_count(1)).unwrap();
        d.begin_command_buffer(cmd[0], &vk::CommandBufferBeginInfo::default()).unwrap();
        f(cmd[0]);
        d.end_command_buffer(cmd[0]).unwrap();
        d.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&cmd)], vk::Fence::null()).unwrap();
        d.queue_wait_idle(self.queue).unwrap();
        d.free_command_buffers(self.pool, &cmd);
    }

    /// A picture both sides can touch: linear, host-visible.
    unsafe fn picture(&self, w: u32, h: u32) -> (vk::Image, vk::DeviceMemory, u64) {
        let d = &self.device;
        let image = d.create_image(&vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(vk::Format::R8G8B8A8_UNORM)
            .extent(vk::Extent3D { width: w, height: h, depth: 1 }).mip_levels(1).array_layers(1).samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::LINEAR).usage(vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST), None).unwrap();
        let need = d.get_image_memory_requirements(image);
        let mem = self.instance.get_physical_device_memory_properties(self.physical);
        let want = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let kind = (0..mem.memory_type_count).find(|i| need.memory_type_bits & (1 << i) != 0 && mem.memory_types[*i as usize].property_flags.contains(want)).unwrap();
        let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(need.size).memory_type_index(kind), None).unwrap();
        d.bind_image_memory(image, memory, 0).unwrap();
        self.once(|c| d.cmd_pipeline_barrier(c, vk::PipelineStageFlags::ALL_COMMANDS, vk::PipelineStageFlags::ALL_COMMANDS, vk::DependencyFlags::empty(), &[], &[],
            &[vk::ImageMemoryBarrier::default().image(image).old_layout(vk::ImageLayout::UNDEFINED).new_layout(vk::ImageLayout::GENERAL)
                .dst_access_mask(vk::AccessFlags::MEMORY_WRITE)
                .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 })]));
        let row = d.get_image_subresource_layout(image, vk::ImageSubresource { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, array_layer: 0 }).row_pitch;
        (image, memory, row)
    }

    unsafe fn put(&self, p: &(vk::Image, vk::DeviceMemory, u64), from: &RgbaImage) {
        let at = self.device.map_memory(p.1, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).unwrap() as *mut u8;
        let row = from.width() as usize * 4;
        for (y, line) in from.as_raw().chunks_exact(row).enumerate() { std::ptr::copy_nonoverlapping(line.as_ptr(), at.add(y * p.2 as usize), row); }
        self.device.unmap_memory(p.1);
    }

    unsafe fn get(&self, p: &(vk::Image, vk::DeviceMemory, u64), w: u32, h: u32) -> RgbaImage {
        let at = self.device.map_memory(p.1, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).unwrap() as *const u8;
        let mut out = RgbaImage::new(w, h);
        for (y, line) in out.chunks_exact_mut(w as usize * 4).enumerate() { std::ptr::copy_nonoverlapping(at.add(y * p.2 as usize), line.as_mut_ptr(), line.len()); }
        self.device.unmap_memory(p.1);
        out
    }

    /// The frame at `t` between two, and what finding the motion and making it took, in ms.
    unsafe fn between(&self, a: &RgbaImage, b: &RgbaImage, t: f32, quality: bool) -> (RgbaImage, f32, f32) {
        let (w, h) = a.dimensions();
        let d = &self.device;
        let mem = self.instance.get_physical_device_memory_properties(self.physical);
        let mut e = Engine::new(d.clone(), mem, w, h, pixels(vk::Format::R8G8B8A8_UNORM).unwrap(), quality).expect("engine");
        let (pa, pb, out) = (self.picture(w, h), self.picture(w, h), self.picture(w, h));
        self.put(&pa, a);
        self.put(&pb, b);
        let g = vk::ImageLayout::GENERAL;
        let mut ms = [f32::MAX; 2];
        self.once(|c| e.take(c, pa.0, g));
        // Several rounds, the pair in its order each time: the best is the card awake.
        for round in 0..12 {
            if round > 0 { self.once(|c| e.take(c, pa.0, g)); }
            self.once(|c| {
                d.cmd_reset_query_pool(c, self.query, 0, 3);
                d.cmd_write_timestamp(c, vk::PipelineStageFlags::BOTTOM_OF_PIPE, self.query, 0);
                e.take(c, pb.0, g);
                d.cmd_write_timestamp(c, vk::PipelineStageFlags::BOTTOM_OF_PIPE, self.query, 1);
                e.make(c, t, out.0, g);
                d.cmd_write_timestamp(c, vk::PipelineStageFlags::BOTTOM_OF_PIPE, self.query, 2);
            });
            let mut at = [0u64; 3];
            d.get_query_pool_results(self.query, 0, &mut at, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT).unwrap();
            for i in 0..2 { ms[i] = ms[i].min((at[i + 1] - at[i]) as f32 * self.tick / 1e6); }
        }
        let made = self.get(&out, w, h);
        for p in [pa, pb, out] { d.destroy_image(p.0, None); d.free_memory(p.1, None); }
        (made, ms[0], ms[1])
    }
}

fn noise(x: i32, y: i32, seed: u32) -> f32 {
    let mut n = (x as u32).wrapping_mul(374761393) ^ (y as u32).wrapping_mul(668265263) ^ seed.wrapping_mul(2246822519);
    n = (n ^ (n >> 13)).wrapping_mul(1274126177);
    ((n ^ (n >> 16)) & 0xffff) as f32 / 65535.0
}

/// Smooth noise at several sizes: a texture with detail everywhere, defined at any point.
fn texture(x: f32, y: f32, seed: u32) -> f32 {
    [(96.0, 0.45), (24.0, 0.3), (7.0, 0.25)].iter().enumerate().map(|(i, (size, k))| {
        let (u, v) = (x / size, y / size);
        let (i0, j0) = (u.floor(), v.floor());
        let s = |t: f32| t * t * (3.0 - 2.0 * t);
        let (fu, fv) = (s(u - i0), s(v - j0));
        let n = |a, b| noise(i0 as i32 + a, j0 as i32 + b, seed + i as u32);
        k * ((n(0, 0) * (1.0 - fu) + n(1, 0) * fu) * (1.0 - fv) + (n(0, 1) * (1.0 - fu) + n(1, 1) * fu) * fv)
    }).sum()
}

/// A scene at time t: a background that pans, two "characters" crossing it, a still HUD.
fn scene(w: u32, h: u32, t: f32, pan: f32) -> RgbaImage {
    let k = w as f32 / 1920.0;
    let discs = [(700.0 + 60.0 * t, 560.0 - 20.0 * t, 170.0, 40u32), (1300.0 - 80.0 * t, 620.0, 120.0, 80)];
    RgbaImage::from_fn(w, h, |x, y| {
        let (px, py) = (x as f32 / k, y as f32 / k);
        // The HUD: a bar and "letters" that never move.
        if (60.0..560.0).contains(&px) && (50.0..80.0).contains(&py) { return Rgba([230, 190, 40, 255]); }
        if (60.0..560.0).contains(&px) && (100.0..124.0).contains(&py) && noise((px / 4.0) as i32, (py / 4.0) as i32, 9) > 0.5 { return Rgba([255, 255, 255, 255]); }
        for (cx, cy, r, seed) in discs {
            if (px - cx).hypot(py - cy) < r {
                let v = texture(px - cx, py - cy, seed);
                return Rgba([(80.0 + 170.0 * v) as u8, (140.0 * v) as u8, (40.0 + 60.0 * v) as u8, 255]);
            }
        }
        let v = texture(px + pan * t, py + pan * 0.25 * t, 1);
        Rgba([(200.0 * v) as u8, (60.0 + 150.0 * v) as u8, (90.0 + 160.0 * v) as u8, 255])
    })
}

/// Peak signal to noise, in dB: 30 is hard to tell from the true frame in motion, 40 is the same.
fn psnr(a: &RgbaImage, b: &RgbaImage) -> f32 {
    let sum: f64 = a.pixels().zip(b.pixels()).map(|(p, q)| (0..3).map(|i| (p[i] as f64 - q[i] as f64).powi(2)).sum::<f64>()).sum();
    let mse = sum / (a.width() as f64 * a.height() as f64 * 3.0);
    if mse == 0.0 { 99.0 } else { (10.0 * (255.0f64 * 255.0 / mse).log10()) as f32 }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let gpu = unsafe { Gpu::new() };
    if args.first().map(String::as_str) == Some("--bench") {
        let (w, h) = args.get(1).and_then(|s| s.split_once('x')).map_or((1920, 1080), |(w, h)| (w.parse().unwrap(), h.parse().unwrap()));
        println!("{w}x{h}  (blend: what mixing the two frames would give)");
        for pan in [0.0, 8.0, 40.0, 120.0] {
            let (a, b, truth) = (scene(w, h, 0.0, pan), scene(w, h, 1.0, pan), scene(w, h, 0.5, pan));
            let mix = RgbaImage::from_fn(w, h, |x, y| { let (p, q) = (a.get_pixel(x, y), b.get_pixel(x, y)); Rgba(std::array::from_fn(|i| ((p[i] as u16 + q[i] as u16) / 2) as u8)) });
            for quality in [false, true] {
                let (made, motion, frame) = unsafe { gpu.between(&a, &b, 0.5, quality) };
                println!("pan {pan:>4} px  {:<11}  {:.1} dB (blend {:.1})  motion {motion:.2} ms + frame {frame:.2} ms", if quality { "quality" } else { "performance" }, psnr(&made, &truth), psnr(&mix, &truth));
                if let Some(dir) = args.get(2) { made.save(format!("{dir}/pan{pan}-{quality}.png")).unwrap(); }
            }
        }
        return;
    }
    let [a, b, out, rest @ ..] = &args[..] else { panic!("offline A.png B.png OUT.png [t] [performance|quality]") };
    let open = |p: &String| image::open(p).unwrap_or_else(|e| panic!("{p}: {e}")).to_rgba8();
    let t = rest.first().map_or(0.5, |t| t.parse().unwrap());
    let (made, motion, frame) = unsafe { gpu.between(&open(a), &open(b), t, rest.get(1).map(String::as_str) != Some("performance")) };
    made.save(out).unwrap();
    println!("motion {motion:.2} ms + frame {frame:.2} ms");
}

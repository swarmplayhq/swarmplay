//! A game's swapchain with frames made in between: created with room for them, and presented in turn.
//!
//! Everything happens in the game's own call to vkQueuePresentKHR, on its own queue: the only
//! moment both the queue and the swapchain are ours to use. V-Sync (FIFO) spaces the frames: each
//! waits its turn on the screen. So only as many are made as the screen has room for (src/pace.rs),
//! or the game would wait too; unless the player wants even steps, always the same number, and the
//! game slowed to the pace the screen can show them at.

use crate::conf::{Choice, Meter};
use crate::engine::{pixels, Engine, Pixels};
use crate::pace::Pace;
use crate::{lock, say, Dev};
use ash::vk::{self, Handle};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Frames being worked on at once, at most.
const SLOTS: usize = 4;
/// As long as a wait may take (ns) before the frame goes on without us.
const PATIENCE: u64 = 200_000_000;

struct Slot { cmd: vk::CommandBuffer, fence: vk::Fence, got: [vk::Semaphore; 3], timed: bool }

pub struct Swap {
    d: Arc<DevFns>,
    images: Vec<vk::Image>,
    size: (u32, u32),
    format: vk::Format,
    /// What it was made for, and what was last asked of the game (to make it again).
    made_for: u32,
    asked: u32,
    /// Frames can be made in it: it was created with the room, in a format we know.
    able: Option<Pixels>,
    /// Something failed: the game's frames alone from now on.
    dead: bool,
    work: Option<Work>,
    meter: Meter,
    pace: Pace,
    /// When the game brought its last frame, and how long we've waited on the screen since.
    came: Option<Instant>,
    held: Duration,
}

/// What of the device a swapchain keeps (not the device's entry itself, which holds the swapchains).
struct DevFns { fns: ash::Device, spent: Arc<Mutex<Vec<vk::Semaphore>>> }

struct Work { engine: Engine, quality: bool, pool: vk::CommandPool, query: vk::QueryPool, slots: Vec<Slot>, at: usize, ready: Vec<vk::Semaphore>, family: u32 }

/// The structure of type `kind` in a chain.
unsafe fn find<T>(mut p: *const std::ffi::c_void, kind: vk::StructureType) -> Option<*mut T> {
    while !p.is_null() {
        let b = p as *const vk::BaseInStructure;
        if (*b).s_type == kind { return Some(p as *mut T); }
        p = (*b).p_next as *const _;
    }
    None
}

pub unsafe fn create(d: &Arc<Dev>, info: &vk::SwapchainCreateInfoKHR, alloc: *const vk::AllocationCallbacks, out: *mut vk::SwapchainKHR) -> vk::Result {
    let Some(fns) = &d.swap else { return vk::Result::ERROR_EXTENSION_NOT_PRESENT };
    let want = lock(&d.watch).now();
    // The one it replaces is done making frames: its memory first.
    let old = lock(&d.swaps).get(&info.old_swapchain).cloned();
    if let Some(old) = old { let mut old = lock(&old); old.close(); old.dead = true; }

    let able = if want.frames > 1 { room(d, info) } else { None };
    let mut mine = *info;
    let mode = [vk::PresentModeKHR::FIFO];
    let mut undo = None;
    if let Some((_, most)) = able {
        mine.image_usage |= vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST;
        mine.min_image_count = (info.min_image_count + want.frames - 1).min(most);
        mine.present_mode = vk::PresentModeKHR::FIFO;
        // The modes the game means to switch between (swapchain_maintenance1) must hold the one used.
        if let Some(modes) = find::<vk::SwapchainPresentModesCreateInfoEXT>(info.p_next, vk::StructureType::SWAPCHAIN_PRESENT_MODES_CREATE_INFO_EXT) {
            undo = Some((modes, (*modes).present_mode_count, (*modes).p_present_modes));
            ((*modes).present_mode_count, (*modes).p_present_modes) = (1, mode.as_ptr());
        }
    }
    let r = (fns.create_swapchain_khr)(d.handle, &mine, alloc, out);
    if let Some((modes, n, p)) = undo { ((*modes).present_mode_count, (*modes).p_present_modes) = (n, p); }
    if r != vk::Result::SUCCESS { return r; }

    let mut n = 0;
    let mut images = vec![];
    if (fns.get_swapchain_images_khr)(d.handle, *out, &mut n, std::ptr::null_mut()) == vk::Result::SUCCESS {
        images = vec![vk::Image::null(); n as usize];
        if (fns.get_swapchain_images_khr)(d.handle, *out, &mut n, images.as_mut_ptr()) != vk::Result::SUCCESS { images.clear(); }
    }
    let size = (info.image_extent.width, info.image_extent.height);
    say!("swapchain {}x{} {:?} {:?}, {} images: {}", size.0, size.1, info.image_format, mine.present_mode, images.len(),
        if able.is_some() { format!("{}x frames", want.frames) } else if want.frames > 1 { "can't make frames for it".into() } else { "off".into() });
    let s = Swap {
        d: Arc::new(DevFns { fns: d.fns.clone(), spent: d.spent.clone() }), size, format: info.image_format, made_for: want.frames, asked: want.frames,
        dead: images.is_empty(), able: able.map(|a| a.0), images, work: None, meter: Meter::new(), pace: Pace::new(), came: None, held: Duration::ZERO,
    };
    lock(&d.swaps).insert(*out, Arc::new(Mutex::new(s)));
    r
}

/// Whether frames can be made in the swapchain the game asks for, and the most images it may have.
unsafe fn room(d: &Dev, info: &vk::SwapchainCreateInfoKHR) -> Option<(Pixels, u32)> {
    let p = pixels(info.image_format)?;
    // Stereo, protected or shared-with-the-screen images are something else altogether.
    if info.image_array_layers != 1 || info.flags.contains(vk::SwapchainCreateFlagsKHR::PROTECTED) || info.image_extent.width < 64 || info.image_extent.height < 64
        || [vk::PresentModeKHR::SHARED_DEMAND_REFRESH, vk::PresentModeKHR::SHARED_CONTINUOUS_REFRESH].contains(&info.present_mode) { return None; }
    let mut caps = vk::SurfaceCapabilitiesKHR::default();
    let surface = d.inst.surface.as_ref()?;
    if (surface.get_physical_device_surface_capabilities_khr)(d.physical, info.surface, &mut caps) != vk::Result::SUCCESS { return None; }
    if !caps.supported_usage_flags.contains(vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST) { return None; }
    let most = if caps.max_image_count == 0 { u32::MAX } else { caps.max_image_count };
    // At least one more than the game asked for, or it could wait for an image we hold.
    (most > info.min_image_count).then_some((p, most))
}

pub unsafe fn present(d: &Arc<Dev>, queue: vk::Queue, info: &vk::PresentInfoKHR) -> vk::Result {
    let Some(fns) = &d.swap else { return vk::Result::ERROR_EXTENSION_NOT_PRESENT };
    let plain = || (fns.queue_present_khr)(queue, info);
    if info.swapchain_count != 1 { return plain(); }
    let Some(s) = lock(&d.swaps).get(&*info.p_swapchains).cloned() else { return plain() };
    let mut s = lock(&s);
    let want = lock(&d.watch).now();

    let mut made = 0;
    let mut ms = None;
    let making = s.able.is_some() && !s.dead && want.frames > 1 && s.made_for > 1;
    // The moments to show; none: the game fills the screen by itself, and is let be.
    let plan = if !making || want.even { None } else {
        let now = Instant::now();
        let interval = s.came.replace(now).map_or(0.0, |t| (now - t).as_secs_f64());
        let blocked = std::mem::take(&mut s.held).as_secs_f64() + d.waited.swap(0, Ordering::Relaxed) as f64 / 1e9;
        let most = want.frames.min(s.made_for);
        Some(s.pace.frame(interval, blocked, want.hz as f64, most))
    };
    let mut r = if plan.as_ref().is_some_and(|p| p.is_empty()) {
        if let Some(w) = &mut s.work { w.engine.forget(); }
        let start = Instant::now();
        let r = s.as_fifo(info, plain);
        s.held += start.elapsed();
        r
    } else if making {
        match s.between(d, queue, info, want, plan.as_deref()) {
            Ok((r, n, t)) => { made = n; ms = t; r }
            Err(Failed::Before(e)) => { say!("{e}: the game's own frames from now on"); s.close(); s.dead = true; plain() }
            Err(Failed::After(e)) => { say!("{e}: the game's own frames from now on"); s.dead = true; e }
        }
    } else {
        // The mode the game picks for this frame must be one the swapchain was made with.
        s.as_fifo(info, plain)
    };
    let state = if s.dead { "failed" } else if s.made_for == 1 { "off" } else if s.able.is_none() { "unsupported" } else { "on" };
    let size = s.size;
    s.meter.frame(made, ms, size, state);
    // Another choice needs a swapchain made for it: the game is told, once, that this one is out of
    // date, as when its window changes, and makes a new one.
    if want.frames != s.asked && (r == vk::Result::SUCCESS || r == vk::Result::SUBOPTIMAL_KHR) {
        s.asked = want.frames;
        if want.frames != s.made_for {
            say!("{} frames: asking the game for a new swapchain", want.frames);
            r = vk::Result::ERROR_OUT_OF_DATE_KHR;
            if !info.p_results.is_null() { *info.p_results = r; }
        }
    }
    r
}

enum Failed {
    /// Nothing was handed over yet: the game's frame can still go as it came.
    Before(vk::Result),
    /// The game's semaphores are used up: its frame went with ours, or not at all.
    After(vk::Result),
}

fn before(e: vk::Result) -> Failed { Failed::Before(e) }

impl Swap {
    /// Present with FIFO as the frame's mode, when this swapchain was made with it alone.
    unsafe fn as_fifo(&self, info: &vk::PresentInfoKHR, f: impl FnOnce() -> vk::Result) -> vk::Result {
        let mode = [vk::PresentModeKHR::FIFO];
        let asked = self.able.and_then(|_| find::<vk::SwapchainPresentModeInfoEXT>(info.p_next, vk::StructureType::SWAPCHAIN_PRESENT_MODE_INFO_EXT));
        let Some(m) = asked else { return f() };
        let was = (*m).p_present_modes;
        (*m).p_present_modes = mode.as_ptr();
        let r = f();
        (*m).p_present_modes = was;
        r
    }

    /// The frames in between, then the game's: at the moments of `plan`, the last of which goes on
    /// the game's own image (as it is, at 1), or evenly spread without one. Says how it went, how
    /// many were added, and what the last measured ones cost.
    unsafe fn between(&mut self, d: &Dev, queue: vk::Queue, info: &vk::PresentInfoKHR, want: Choice, plan: Option<&[f32]>) -> Result<(vk::Result, u32, Option<f32>), Failed> {
        let fns = d.swap.as_ref().unwrap();
        let v = &d.fns;
        let swapchain = *info.p_swapchains;
        let real = *info.p_image_indices as usize;
        let family = *lock(&d.queues).get(&queue).ok_or(Failed::Before(vk::Result::ERROR_UNKNOWN))?;
        if self.work.as_ref().is_some_and(|w| w.quality != want.quality || w.family != family) { self.close(); }
        if self.work.is_none() { self.work = Some(self.open(d, family, want.quality).map_err(before)?); }
        let pixels_out = vk::ImageLayout::PRESENT_SRC_KHR;
        let (images, w) = (&self.images, self.work.as_mut().unwrap());
        w.at = (w.at + 1) % SLOTS;
        let at = w.at;
        let slot = &mut w.slots[at];
        v.wait_for_fences(&[slot.fence], true, PATIENCE * 10).map_err(before)?;

        // What this slot's last frames cost.
        let mut ms = None;
        if std::mem::take(&mut slot.timed) {
            let mut t = [0u64; 2];
            if v.get_query_pool_results(w.query, at as u32 * 2, &mut t, vk::QueryResultFlags::TYPE_64).is_ok() { ms = Some(t[1].wrapping_sub(t[0]) as f32 * d.tick / 1e6); }
        }

        // An image of the swapchain for each new frame, once there's a frame before this one.
        let mut got = vec![];
        let more = plan.map_or(self.made_for as usize, |p| p.len()) - 1;
        let start = Instant::now();
        if w.engine.seen() >= 1 {
            for k in 0..more {
                let mut i = 0;
                let r = (fns.acquire_next_image_khr)(d.handle, swapchain, PATIENCE, slot.got[k], vk::Fence::null(), &mut i);
                // None free, or the window changed: as many as there are. The game's present says the rest.
                if r != vk::Result::SUCCESS && r != vk::Result::SUBOPTIMAL_KHR { break; }
                got.push((i as usize, slot.got[k]));
            }
        }
        self.held += start.elapsed();
        // Fewer images than moments: evenly over what there is.
        let n = got.len() + 1;
        let moments: Vec<f32> = match plan { Some(p) if p.len() == n => p.to_vec(), _ => (1..=n).map(|k| k as f32 / n as f32).collect() };

        // From here on images are held. Should recording fail they stay held, and frames are made no
        // more: they're the ones asked for on top of the game's own, so it never runs short.
        let mut record = || -> Result<(), vk::Result> {
            v.reset_command_buffer(slot.cmd, vk::CommandBufferResetFlags::empty())?;
            v.begin_command_buffer(slot.cmd, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            // The game's own image holds a moment before its frame, once there's a frame before it.
            let last = moments.last().copied().filter(|t| *t < 0.999 && w.engine.seen() >= 1);
            let clock = d.families[family as usize].timestamp_valid_bits > 0 && (!got.is_empty() || last.is_some());
            if clock {
                v.cmd_reset_query_pool(slot.cmd, w.query, at as u32 * 2, 2);
                v.cmd_write_timestamp(slot.cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, w.query, at as u32 * 2);
            }
            w.engine.take(slot.cmd, images[real], pixels_out);
            for ((i, _), t) in got.iter().zip(&moments) { w.engine.make(slot.cmd, *t, images[*i], pixels_out); }
            if let Some(t) = last { w.engine.make(slot.cmd, t, images[real], pixels_out); }
            if clock { v.cmd_write_timestamp(slot.cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, w.query, at as u32 * 2 + 1); }
            v.end_command_buffer(slot.cmd)?;
            slot.timed = clock;
            v.reset_fences(&[slot.fence])
        };
        record().map_err(before)?;

        let given = if info.wait_semaphore_count == 0 { &[] } else { std::slice::from_raw_parts(info.p_wait_semaphores, info.wait_semaphore_count as usize) };
        let waits: Vec<_> = given.iter().copied().chain(got.iter().map(|g| g.1)).collect();
        let stages = vec![vk::PipelineStageFlags::ALL_COMMANDS; waits.len()];
        let done: Vec<_> = got.iter().map(|g| w.ready[g.0]).chain([w.ready[real]]).collect();
        let cmds = [slot.cmd];
        let submit = vk::SubmitInfo::default().wait_semaphores(&waits).wait_dst_stage_mask(&stages).command_buffers(&cmds).signal_semaphores(&done);
        if let Err(e) = v.queue_submit(queue, &[submit], slot.fence) { return Err(Failed::After(e)); }

        let start = Instant::now();
        let mut worst = vk::Result::SUCCESS;
        for (i, _) in &got {
            let (wait, chain, index) = ([w.ready[*i]], [swapchain], [*i as u32]);
            let r = (fns.queue_present_khr)(queue, &vk::PresentInfoKHR::default().wait_semaphores(&wait).swapchains(&chain).image_indices(&index));
            if r != vk::Result::SUCCESS { worst = r; }
        }
        // The game's own last, with whatever it hung on it (its fence, its number).
        let mut mine = *info;
        let wait = [w.ready[real]];
        (mine.wait_semaphore_count, mine.p_wait_semaphores) = (1, wait.as_ptr());
        let n = got.len() as u32;
        let r = self.as_fifo(info, || (fns.queue_present_khr)(queue, &mine));
        self.held += start.elapsed();
        Ok((if r == vk::Result::SUCCESS { worst } else { r }, n, ms))
    }

    unsafe fn open(&self, d: &Dev, family: u32, quality: bool) -> Result<Work, vk::Result> {
        let v = &d.fns;
        let flags = d.families.get(family as usize).map_or(vk::QueueFlags::empty(), |f| f.queue_flags);
        let (Some(pixels), true) = (self.able, flags.contains(vk::QueueFlags::COMPUTE)) else { return Err(vk::Result::ERROR_FEATURE_NOT_PRESENT) };
        let engine = Engine::new(v.clone(), d.memory, self.size.0, self.size.1, pixels, quality)?;
        // Filled bit by bit, so that what fails half way is freed by Drop.
        let mut w = Holding(Some(Work { engine, quality, pool: vk::CommandPool::null(), query: vk::QueryPool::null(), slots: vec![], at: 0, ready: vec![], family }), &self.d);
        let k = w.0.as_mut().unwrap();
        k.pool = v.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)?;
        k.query = v.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(SLOTS as u32 * 2), None)?;
        let semaphore = || v.create_semaphore(&vk::SemaphoreCreateInfo::default(), None);
        for cmd in v.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(k.pool).command_buffer_count(SLOTS as u32))? {
            // A layer's own buffers aren't given the loader's table: the layers below look for it.
            *(cmd.as_raw() as usize as *mut usize) = *(d.handle.as_raw() as usize as *const usize);
            let fence = v.create_fence(&vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None)?;
            k.slots.push(Slot { cmd, fence, got: [vk::Semaphore::null(); 3], timed: false });
            for i in 0..3 { let s = semaphore()?; k.slots.last_mut().unwrap().got[i] = s; }
        }
        for _ in &self.images { let s = semaphore()?; k.ready.push(s); }
        say!("making frames for {}x{} {:?} ({})", self.size.0, self.size.1, self.format, if quality { "quality" } else { "performance" });
        Ok(w.0.take().unwrap())
    }

    /// Stop making frames, and free what it took once the card is done with it.
    pub fn close(&mut self) {
        if let Some(w) = self.work.take() { drop(Holding(Some(w), &self.d)); }
    }
}

impl Drop for Swap {
    fn drop(&mut self) {
        self.close();
    }
}

struct Holding<'a>(Option<Work>, &'a DevFns);

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        let Some(w) = self.0.take() else { return };
        let v = &self.1.fns;
        unsafe {
            let fences: Vec<_> = w.slots.iter().map(|s| s.fence).collect();
            if !fences.is_empty() { let _ = v.wait_for_fences(&fences, true, PATIENCE * 10); }
            // The screen may still be waiting on these: freed with the device (Dev::spent).
            lock(&self.1.spent).extend(w.ready.iter().chain(w.slots.iter().flat_map(|s| &s.got)).copied());
            for f in fences { v.destroy_fence(f, None); }
            v.destroy_query_pool(w.query, None);
            v.destroy_command_pool(w.pool, None);
        }
    }
}

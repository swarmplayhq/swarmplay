//! SwarmPlay's frame generation, as a Vulkan layer (docs/FRAMEGEN.md): it sits between a game and
//! the driver, and when the game presents a frame, presents the ones in between first. Off, it
//! hands every call on as it came.
//!
//! It's in someone else's program: nothing here may panic out, block for good, or fail a call that
//! would have worked without it. Whenever something isn't as expected, the game's frame goes on alone.
#![allow(clippy::missing_safety_doc)]

pub mod conf;
pub mod engine;
pub mod pace;
mod swap;

use ash::vk::{self, Handle};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A line in the game's log.
macro_rules! say { ($($t:tt)*) => { { use std::io::Write; let _ = writeln!(std::io::stderr(), "swarmplay framegen: {}", format_args!($($t)*)); } } }
pub(crate) use say;

// ------------------------------------------------------------------ vk_layer.h, what's needed of it

#[repr(C)]
struct InstanceLink { next: *mut InstanceLink, get: vk::PFN_vkGetInstanceProcAddr, _physical: *const c_void }
#[repr(C)]
struct DeviceLink { next: *mut DeviceLink, get_instance: vk::PFN_vkGetInstanceProcAddr, get_device: vk::PFN_vkGetDeviceProcAddr }
/// VkLayerInstanceCreateInfo and VkLayerDeviceCreateInfo: the same shape.
#[repr(C)]
struct LayerInfo<L> { s_type: vk::StructureType, p_next: *const c_void, function: i32, link: *mut L }
#[repr(C)]
pub struct Negotiate {
    s_type: i32, p_next: *mut c_void, version: u32,
    instance: Option<vk::PFN_vkGetInstanceProcAddr>, device: Option<vk::PFN_vkGetDeviceProcAddr>, physical: *const c_void,
}
const LOADER_INSTANCE: i32 = 47;
const LOADER_DEVICE: i32 = 48;

/// This layer's place in the loader's chain, moved on to the next layer's.
unsafe fn link<L>(mut p: *const c_void, kind: i32) -> Option<*mut LayerInfo<L>> {
    while !p.is_null() {
        let i = p as *mut LayerInfo<L>;
        if (*i).s_type.as_raw() == kind && (*i).function == 0 && !(*i).link.is_null() { return Some(i); }
        p = (*i).p_next;
    }
    None
}

// ------------------------------------------------------------------ what's known of the game's Vulkan

pub(crate) struct Inst { pub handle: vk::Instance, get: vk::PFN_vkGetInstanceProcAddr, pub fns: ash::Instance, pub surface: Option<ash::khr::surface::InstanceFn> }

pub(crate) struct Dev {
    pub handle: vk::Device,
    get: vk::PFN_vkGetDeviceProcAddr,
    pub physical: vk::PhysicalDevice,
    pub inst: Arc<Inst>,
    pub fns: ash::Device,
    pub swap: Option<ash::khr::swapchain::DeviceFn>,
    pub memory: vk::PhysicalDeviceMemoryProperties,
    pub families: Vec<vk::QueueFamilyProperties>,
    pub tick: f32,
    pub queues: Mutex<HashMap<vk::Queue, u32>>,
    pub swaps: Mutex<HashMap<vk::SwapchainKHR, Arc<Mutex<swap::Swap>>>>,
    pub watch: Mutex<conf::Watch>,
    /// How long the game waited for an image to draw on since its last frame (ns): the screen's doing, not its own.
    pub waited: AtomicU64,
    /// Semaphores a presentation may still be waiting on: freed with the device.
    pub spent: Arc<Mutex<Vec<vk::Semaphore>>>,
}

/// Every dispatchable handle starts with its loader's table: the same for a device and its queues.
unsafe fn key(handle: u64) -> usize {
    *(handle as usize as *const usize)
}

static INSTANCES: LazyLock<Mutex<HashMap<usize, Arc<Inst>>>> = LazyLock::new(Default::default);
static DEVICES: LazyLock<Mutex<HashMap<usize, Arc<Dev>>>> = LazyLock::new(Default::default);

unsafe fn dev(handle: u64) -> Option<Arc<Dev>> {
    lock(&DEVICES).get(&key(handle)).cloned()
}

/// `f`, or `other` when it panicked.
fn guard<T>(other: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(other)
}

const BAD: vk::Result = vk::Result::ERROR_INITIALIZATION_FAILED;

// ------------------------------------------------------------------ instances and devices

unsafe extern "system" fn create_instance(info: *const vk::InstanceCreateInfo, alloc: *const vk::AllocationCallbacks, out: *mut vk::Instance) -> vk::Result {
    guard(BAD, || {
        let Some(l) = link::<InstanceLink>((*info).p_next, LOADER_INSTANCE) else { return BAD };
        let get = (*(*l).link).get;
        (*l).link = (*(*l).link).next;
        let Some(create) = get(vk::Instance::null(), c"vkCreateInstance".as_ptr()) else { return BAD };
        let create: vk::PFN_vkCreateInstance = std::mem::transmute(create);
        let r = create(info, alloc, out);
        if r != vk::Result::SUCCESS { return r; }
        let handle = *out;
        let find = |n: &CStr| get(handle, n.as_ptr()).map_or(std::ptr::null(), |f| f as *const c_void);
        let fns = ash::Instance::load_with(find, handle);
        // Without the surface extension there's nothing to present to, nor these functions.
        let surface = get(handle, c"vkGetPhysicalDeviceSurfaceCapabilitiesKHR".as_ptr()).map(|_| ash::khr::surface::InstanceFn::load(find));
        lock(&INSTANCES).insert(key(handle.as_raw()), Arc::new(Inst { handle, get, fns, surface }));
        r
    })
}

unsafe extern "system" fn destroy_instance(handle: vk::Instance, alloc: *const vk::AllocationCallbacks) {
    if handle == vk::Instance::null() { return; }
    let Some(i) = lock(&INSTANCES).remove(&key(handle.as_raw())) else { return };
    (i.fns.fp_v1_0().destroy_instance)(handle, alloc);
}

unsafe extern "system" fn create_device(physical: vk::PhysicalDevice, info: *const vk::DeviceCreateInfo, alloc: *const vk::AllocationCallbacks, out: *mut vk::Device) -> vk::Result {
    guard(BAD, || {
        let Some(inst) = lock(&INSTANCES).get(&key(physical.as_raw())).cloned() else { return BAD };
        let Some(l) = link::<DeviceLink>((*info).p_next, LOADER_DEVICE) else { return BAD };
        let (get_instance, get) = ((*(*l).link).get_instance, (*(*l).link).get_device);
        (*l).link = (*(*l).link).next;
        let Some(create) = get_instance(inst.handle, c"vkCreateDevice".as_ptr()) else { return BAD };
        let create: vk::PFN_vkCreateDevice = std::mem::transmute(create);
        let r = create(physical, info, alloc, out);
        if r != vk::Result::SUCCESS { return r; }
        let handle = *out;
        let find = |n: &CStr| get(handle, n.as_ptr()).map_or(std::ptr::null(), |f| f as *const c_void);
        let fns = ash::Device::load_with(find, handle);
        let swap = get(handle, c"vkCreateSwapchainKHR".as_ptr()).map(|_| ash::khr::swapchain::DeviceFn::load(find));
        let d = Dev {
            handle, get, physical, fns, swap,
            memory: inst.fns.get_physical_device_memory_properties(physical),
            families: inst.fns.get_physical_device_queue_family_properties(physical),
            tick: inst.fns.get_physical_device_properties(physical).limits.timestamp_period,
            inst, queues: Default::default(), swaps: Default::default(), watch: Mutex::new(conf::Watch::new()), waited: AtomicU64::new(0), spent: Default::default(),
        };
        lock(&DEVICES).insert(key(handle.as_raw()), Arc::new(d));
        r
    })
}

unsafe extern "system" fn destroy_device(handle: vk::Device, alloc: *const vk::AllocationCallbacks) {
    if handle == vk::Device::null() { return; }
    let Some(d) = lock(&DEVICES).remove(&key(handle.as_raw())) else { return };
    guard((), || {
        // The game has nothing running any more (it may not call this otherwise), so nor have we.
        let _ = d.fns.device_wait_idle();
        lock(&d.swaps).clear();
        for s in lock(&d.spent).drain(..) { d.fns.destroy_semaphore(s, None); }
    });
    (d.fns.fp_v1_0().destroy_device)(handle, alloc);
}

unsafe extern "system" fn get_queue(device: vk::Device, family: u32, index: u32, out: *mut vk::Queue) {
    let Some(d) = dev(device.as_raw()) else { return };
    (d.fns.fp_v1_0().get_device_queue)(device, family, index, out);
    lock(&d.queues).insert(*out, family);
}

unsafe extern "system" fn get_queue2(device: vk::Device, info: *const vk::DeviceQueueInfo2, out: *mut vk::Queue) {
    let Some(d) = dev(device.as_raw()) else { return };
    (d.fns.fp_v1_1().get_device_queue2)(device, info, out);
    if *out != vk::Queue::null() { lock(&d.queues).insert(*out, (*info).queue_family_index); }
}

// ------------------------------------------------------------------ swapchains (src/swap.rs)

unsafe extern "system" fn create_swapchain(device: vk::Device, info: *const vk::SwapchainCreateInfoKHR, alloc: *const vk::AllocationCallbacks, out: *mut vk::SwapchainKHR) -> vk::Result {
    let Some(d) = dev(device.as_raw()) else { return BAD };
    guard(BAD, || swap::create(&d, &*info, alloc, out))
}

unsafe extern "system" fn destroy_swapchain(device: vk::Device, swapchain: vk::SwapchainKHR, alloc: *const vk::AllocationCallbacks) {
    let Some(d) = dev(device.as_raw()) else { return };
    guard((), || { let gone = lock(&d.swaps).remove(&swapchain); drop(gone); });
    if let Some(s) = &d.swap { (s.destroy_swapchain_khr)(device, swapchain, alloc); }
}

unsafe extern "system" fn acquire(device: vk::Device, swapchain: vk::SwapchainKHR, timeout: u64, semaphore: vk::Semaphore, fence: vk::Fence, index: *mut u32) -> vk::Result {
    let Some(d) = dev(device.as_raw()) else { return BAD };
    let Some(s) = &d.swap else { return BAD };
    timed(&d, || (s.acquire_next_image_khr)(device, swapchain, timeout, semaphore, fence, index))
}

unsafe extern "system" fn acquire2(device: vk::Device, info: *const vk::AcquireNextImageInfoKHR, index: *mut u32) -> vk::Result {
    let Some(d) = dev(device.as_raw()) else { return BAD };
    let Some(s) = &d.swap else { return BAD };
    timed(&d, || (s.acquire_next_image2_khr)(device, info, index))
}

fn timed(d: &Dev, f: impl FnOnce() -> vk::Result) -> vk::Result {
    let start = std::time::Instant::now();
    let r = f();
    d.waited.fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
    r
}

unsafe extern "system" fn queue_present(queue: vk::Queue, info: *const vk::PresentInfoKHR) -> vk::Result {
    let Some(d) = dev(queue.as_raw()) else { return BAD };
    guard(BAD, || swap::present(&d, queue, &*info))
}

// ------------------------------------------------------------------ the loader's way in

fn ours(name: &CStr) -> vk::PFN_vkVoidFunction {
    macro_rules! f { ($f:expr, $t:ty) => { Some(unsafe { std::mem::transmute::<$t, unsafe extern "system" fn()>($f) }) } }
    match name.to_bytes() {
        b"vkGetInstanceProcAddr" => f!(get_instance_proc, vk::PFN_vkGetInstanceProcAddr),
        b"vkGetDeviceProcAddr" => f!(get_device_proc, vk::PFN_vkGetDeviceProcAddr),
        b"vkCreateInstance" => f!(create_instance, vk::PFN_vkCreateInstance),
        b"vkDestroyInstance" => f!(destroy_instance, vk::PFN_vkDestroyInstance),
        b"vkCreateDevice" => f!(create_device, vk::PFN_vkCreateDevice),
        b"vkDestroyDevice" => f!(destroy_device, vk::PFN_vkDestroyDevice),
        b"vkGetDeviceQueue" => f!(get_queue, vk::PFN_vkGetDeviceQueue),
        b"vkGetDeviceQueue2" => f!(get_queue2, vk::PFN_vkGetDeviceQueue2),
        b"vkCreateSwapchainKHR" => f!(create_swapchain, vk::PFN_vkCreateSwapchainKHR),
        b"vkDestroySwapchainKHR" => f!(destroy_swapchain, vk::PFN_vkDestroySwapchainKHR),
        b"vkAcquireNextImageKHR" => f!(acquire, vk::PFN_vkAcquireNextImageKHR),
        b"vkAcquireNextImage2KHR" => f!(acquire2, vk::PFN_vkAcquireNextImage2KHR),
        b"vkQueuePresentKHR" => f!(queue_present, vk::PFN_vkQueuePresentKHR),
        _ => None,
    }
}

unsafe extern "system" fn get_instance_proc(instance: vk::Instance, name: *const c_char) -> vk::PFN_vkVoidFunction {
    let name = CStr::from_ptr(name);
    let mine = ours(name);
    if instance == vk::Instance::null() { return mine; }
    // One being made: the loader asks the first layer for vkCreateInstance with the handle it's to have.
    let Some(i) = lock(&INSTANCES).get(&key(instance.as_raw())).cloned() else { return mine };
    // What the driver doesn't have (an extension the game didn't ask for), the layer doesn't either.
    let next = (i.get)(instance, name.as_ptr());
    if next.is_some() && mine.is_some() { mine } else { next }
}

unsafe extern "system" fn get_device_proc(device: vk::Device, name: *const c_char) -> vk::PFN_vkVoidFunction {
    let d = dev(device.as_raw())?;
    let next = (d.get)(device, name);
    let name = CStr::from_ptr(name);
    if next.is_some() { ours(name).or(next) } else { next }
}

/// The one name the loader looks for.
#[no_mangle]
pub unsafe extern "system" fn vkNegotiateLoaderLayerInterfaceVersion(n: *mut Negotiate) -> vk::Result {
    if n.is_null() || (*n).version < 2 { return BAD; }
    (*n).version = 2;
    (*n).instance = Some(get_instance_proc);
    (*n).device = Some(get_device_proc);
    (*n).physical = std::ptr::null();
    vk::Result::SUCCESS
}

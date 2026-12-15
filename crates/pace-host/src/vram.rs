//! How full the graphics card's memory is, for the words of a GPU step
//! that failed: a GPU short of memory refuses or stalls in ways its own
//! error codes do not say (CUDA answers "resource already acquired"), and
//! what the owner can do about it (close a game) is only clear from this.
//!
//! NVIDIA's management library (NVML, which `nvidia-smi` reads; it makes
//! no context and takes no video memory) on Linux and Windows, and the
//! kernel's own count for AMD's cards on Linux. A Mac's GPU shares the
//! computer's memory, so it is not asked.

/// Used share at or above which a card is called nearly out of memory: a
/// card at nine tenths was seen to refuse CUDA a context.
const NEARLY_FULL_PERCENT: u64 = 85;

/// The card's memory in use and in all, in MB: the fullest card's, where
/// there are several. `None` where it cannot be read.
pub fn in_use() -> Option<(u64, u64)> {
    let cards = nvidia();
    #[cfg(target_os = "linux")]
    let cards = [cards, amd()].concat();
    cards
        .into_iter()
        .filter(|&(_, total)| total > 0)
        .max_by_key(|&(used, total)| used * 1000 / total)
}

/// Words for a failure on a card that is nearly out of memory: "the
/// graphics card is nearly out of memory (7383 of 8192 MB in use): closing
/// a game or another program that uses it frees some". `None` while it
/// has room, or cannot be read.
pub fn nearly_full() -> Option<String> {
    let (used, total) = in_use()?;
    (used * 100 >= total * NEARLY_FULL_PERCENT).then(|| {
        format!(
            "the graphics card is nearly out of memory ({used} of {total} MB in use): closing a \
             game or another program that uses it frees some"
        )
    })
}

/// The bytes NVML says of a card, laid out as `nvmlMemory_t`.
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

type Init = unsafe extern "C" fn() -> i32;
type Count = unsafe extern "C" fn(*mut u32) -> i32;
type Handle = unsafe extern "C" fn(u32, *mut *mut std::ffi::c_void) -> i32;
type MemoryInfo = unsafe extern "C" fn(*mut std::ffi::c_void, *mut Memory) -> i32;
type Shutdown = unsafe extern "C" fn() -> i32;

/// Each NVIDIA card's (used, total) in MB, through NVML.
fn nvidia() -> Vec<(u64, u64)> {
    let Some(find) = nvml() else {
        return Vec::new();
    };
    let (Some(init), Some(count), Some(handle), Some(memory), Some(shutdown)) = (
        find("nvmlInit_v2"),
        find("nvmlDeviceGetCount_v2"),
        find("nvmlDeviceGetHandleByIndex_v2"),
        find("nvmlDeviceGetMemoryInfo"),
        find("nvmlShutdown"),
    ) else {
        return Vec::new();
    };
    // SAFETY: each address is NVML's function of that name, whose
    // signature has been this one since NVML's first versions (nvml.h).
    let (init, count, handle, memory, shutdown) = unsafe {
        (
            std::mem::transmute::<*mut std::ffi::c_void, Init>(init),
            std::mem::transmute::<*mut std::ffi::c_void, Count>(count),
            std::mem::transmute::<*mut std::ffi::c_void, Handle>(handle),
            std::mem::transmute::<*mut std::ffi::c_void, MemoryInfo>(memory),
            std::mem::transmute::<*mut std::ffi::c_void, Shutdown>(shutdown),
        )
    };
    let mut cards = Vec::new();
    // SAFETY: NVML's calls with out-parameters that are locals; a handle
    // is used only between its init and shutdown.
    unsafe {
        if init() != 0 {
            return cards;
        }
        let mut n = 0u32;
        if count(&mut n) == 0 {
            for i in 0..n.min(16) {
                let mut device = std::ptr::null_mut();
                let mut m = Memory::default();
                if handle(i, &mut device) == 0 && memory(device, &mut m) == 0 {
                    cards.push((m.used >> 20, m.total >> 20));
                }
            }
        }
        shutdown();
    }
    cards
}

/// NVML's functions by name, where its library is installed. The library
/// stays loaded.
#[cfg(unix)]
fn nvml() -> Option<impl Fn(&str) -> Option<*mut std::ffi::c_void>> {
    // SAFETY: dlopen takes a NUL-terminated name and returns a handle or
    // null, which is checked.
    let lib = unsafe { libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_NOW) };
    (!lib.is_null()).then_some(move |name: &str| {
        let name = std::ffi::CString::new(name).ok()?;
        // SAFETY: a live handle and a NUL-terminated name.
        let at = unsafe { libc::dlsym(lib, name.as_ptr()) };
        (!at.is_null()).then_some(at)
    })
}

#[cfg(windows)]
fn nvml() -> Option<impl Fn(&str) -> Option<*mut std::ffi::c_void>> {
    use windows::{
        Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        },
        core::{PCSTR, w},
    };
    // SAFETY: a constant library name, searched for in System32 only,
    // where NVIDIA's driver puts it.
    let lib = unsafe { LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    Some(move |name: &str| {
        let name = std::ffi::CString::new(name).ok()?;
        // SAFETY: a live module and a NUL-terminated name.
        unsafe { GetProcAddress(lib, PCSTR(name.as_ptr().cast())) }.map(|f| f as *mut _)
    })
}

/// Each AMD card's (used, total) in MB, as its kernel driver counts them.
#[cfg(target_os = "linux")]
fn amd() -> Vec<(u64, u64)> {
    let read = |path: std::path::PathBuf| -> Option<u64> {
        std::fs::read_to_string(path).ok()?.trim().parse().ok()
    };
    std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|card| {
            let device = card.path().join("device");
            let used = read(device.join("mem_info_vram_used"))?;
            let total = read(device.join("mem_info_vram_total"))?;
            Some((used >> 20, total >> 20))
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

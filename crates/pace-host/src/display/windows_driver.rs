//! Asking Pace Remote's own display driver for a monitor
//! (`packaging/windows/driver/`). The monitor lasts as long as the handle:
//! closing it, or this process ending in any way, takes the monitor away.

use anyhow::{Context, Result, bail};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
                CM_Get_Device_Interface_ListW, CR_SUCCESS,
            },
            Display::{
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO,
                DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
                DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
                QueryDisplayConfig, SDC_APPLY, SDC_TOPOLOGY_EXTEND, SetDisplayConfig,
            },
        },
        Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, LUID, WIN32_ERROR},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            OPEN_EXISTING,
        },
        System::IO::DeviceIoControl,
    },
    core::{GUID, PCWSTR},
};

/// The driver's device interface (`PACE_DISPLAY_INTERFACE` in its source).
const INTERFACE: GUID = GUID::from_u128(0x738dc6f9_827d_4a8f_9e4e_f3cfca23ebfc);
/// `CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800, METHOD_BUFFERED, FILE_WRITE_ACCESS)`.
const IOCTL_ADD: u32 = (0x22 << 16) | (2 << 14) | (0x800 << 2);
/// How long Windows may take to put a new monitor on the desktop.
const ATTACH: Duration = Duration::from_secs(4);

#[repr(C)]
struct Ask {
    width: u32,
    height: u32,
    refresh_hz: u32,
}

#[repr(C)]
#[derive(Default)]
struct Given {
    luid_low: u32,
    luid_high: i32,
    target: u32,
}

/// The driver's device path, when it is installed and running.
fn device_path() -> Option<Vec<u16>> {
    let mut size = 0u32;
    // SAFETY: `size` is live, and the interface id is a constant.
    let asked = unsafe {
        CM_Get_Device_Interface_List_SizeW(
            &mut size,
            &INTERFACE,
            PCWSTR::null(),
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    if asked != CR_SUCCESS || size < 2 {
        return None;
    }
    let mut list = vec![0u16; size as usize];
    // SAFETY: the buffer's length goes with it.
    let read = unsafe {
        CM_Get_Device_Interface_ListW(
            &INTERFACE,
            PCWSTR::null(),
            &mut list,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    if read != CR_SUCCESS {
        return None;
    }
    let end = list.iter().position(|&c| c == 0)?;
    if end == 0 {
        return None;
    }
    list.truncate(end + 1);
    Some(list)
}

/// Whether the driver is here and running.
pub fn present() -> bool {
    device_path().is_some()
}

/// A monitor of the driver, until dropped.
pub struct Monitor {
    handle: HANDLE,
    /// Its device name (`\\.\DISPLAY3`), as the capture lists monitors.
    pub device: String,
}

// SAFETY: the handle is a kernel handle, usable from any thread, and only
// `Drop` closes it.
unsafe impl Send for Monitor {}

impl Monitor {
    pub fn add(width: u32, height: u32, refresh_hz: u32) -> Result<Self> {
        let path = device_path().context("Pace Remote's display driver is not running")?;
        // SAFETY: `path` is NUL-terminated; the handle is closed by `Drop`,
        // or below.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .context("couldn't open Pace Remote's display driver")?;
        // From here the handle has an owner, whatever goes wrong.
        let mut monitor = Self {
            handle,
            device: String::new(),
        };
        let ask = Ask {
            width,
            height,
            refresh_hz,
        };
        let mut given = Given::default();
        let mut returned = 0u32;
        // SAFETY: the buffers are live, `repr(C)`, and sized as passed.
        unsafe {
            DeviceIoControl(
                handle,
                IOCTL_ADD,
                Some((&raw const ask).cast()),
                size_of::<Ask>() as u32,
                Some((&raw mut given).cast()),
                size_of::<Given>() as u32,
                Some(&mut returned),
                None,
            )
        }
        .with_context(|| format!("the display driver would not add a {width}x{height} monitor"))?;
        if returned as usize != size_of::<Given>() {
            bail!("the display driver gave an answer of the wrong size");
        }
        let adapter = LUID {
            LowPart: given.luid_low,
            HighPart: given.luid_high,
        };
        monitor.device = attached(adapter, given.target)?;
        tracing::info!(
            "added a {width}x{height} monitor with Pace Remote's display driver: {}",
            monitor.device
        );
        Ok(monitor)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: opened by `add`, closed once. The driver takes the
        // monitor away when its handle closes.
        let _ = unsafe { CloseHandle(self.handle) };
        tracing::info!("the monitor made for the viewer is gone");
    }
}

/// Waits for the monitor to be part of the desktop and returns its device
/// name. Windows extends the desktop onto a new monitor by itself; if the
/// computer's layout keeps it off, this asks for the extended layout once.
fn attached(adapter: LUID, target: u32) -> Result<String> {
    let started = Instant::now();
    let mut extended = false;
    loop {
        if let Some(name) = source_name(adapter, target)? {
            return Ok(name);
        }
        if started.elapsed() >= ATTACH * if extended { 2 } else { 1 } {
            if extended {
                bail!("Windows did not put the new monitor on the desktop");
            }
            extended = true;
            // SAFETY: no paths or modes are passed, which this flag pair
            // documents as the way to apply a topology.
            let code = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
            if code != 0 {
                tracing::warn!("Windows would not extend the desktop (code {code})");
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The GDI name of the active path to `target`, if it has one.
fn source_name(adapter: LUID, target: u32) -> Result<Option<String>> {
    let (mut paths, mut modes) = (0u32, 0u32);
    // SAFETY: both out-values are live.
    WIN32_ERROR(
        unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) }.0,
    )
    .ok()
    .context("Windows would not say how its displays are arranged")?;
    let mut path_list = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut mode_list = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    // SAFETY: the buffers have the lengths passed with them.
    let read = unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            path_list.as_mut_ptr(),
            &mut modes,
            mode_list.as_mut_ptr(),
            None,
        )
    };
    // The layout changed between the two calls: asked again next time.
    if WIN32_ERROR(read.0).ok().is_err() {
        return Ok(None);
    }
    path_list.truncate(paths as usize);
    for path in &path_list {
        let same = path.targetInfo.id == target
            && path.targetInfo.adapterId.LowPart == adapter.LowPart
            && path.targetInfo.adapterId.HighPart == adapter.HighPart;
        if !same {
            continue;
        }
        let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        name.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        name.header.adapterId = path.sourceInfo.adapterId;
        name.header.id = path.sourceInfo.id;
        // SAFETY: the header says what `name` is and how large.
        if unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } != 0 {
            return Ok(None);
        }
        let end = name
            .viewGdiDeviceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(name.viewGdiDeviceName.len());
        return Ok(Some(String::from_utf16_lossy(
            &name.viewGdiDeviceName[..end],
        )));
    }
    Ok(None)
}

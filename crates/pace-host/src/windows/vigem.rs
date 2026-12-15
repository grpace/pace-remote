//! Speaking to ViGEmBus directly: plugging a controller in, waiting until
//! Windows has it, and unplugging it. The `vigem-client` crate connects to
//! the driver and gives the report types, but keeps each controller's
//! serial number to itself, and every request after the first needs it;
//! so do the marks below. The requests are few and the driver's own
//! headers (`BusShared.h`) fix their layouts.
//!
//! Each controller plugged in here is marked from just before it appears
//! until it is unplugged: named objects a viewer on this machine looks for
//! (`pace_protocol::gamepad::windows_mark`), so it is not taken for a
//! controller of the person's and sent back to a host. Another program's
//! ViGEmBus controller carries no mark, and is still the person's.

use anyhow::{Context, anyhow};
use pace_protocol::gamepad::windows_mark;
use std::{ffi::c_void, os::windows::io::AsRawHandle};
use vigem_client::Client;
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_IO_PENDING, HANDLE},
        System::{
            IO::{DeviceIoControl, GetOverlappedResult, OVERLAPPED},
            Threading::CreateEventW,
        },
    },
    core::{HSTRING, PCWSTR},
};

// The driver's requests: CTL_CODE of the bus extender device type, base
// 0x801. Its DS4 notification takes write access alone, unlike the Xbox
// one (checked against driver 1.21).
pub const IOCTL_PLUGIN_TARGET: u32 = 0x2A_A004;
pub const IOCTL_UNPLUG_TARGET: u32 = 0x2A_A008;
pub const IOCTL_WAIT_DEVICE_READY: u32 = 0x2A_A010;

/// The kinds of controller the driver makes.
#[derive(Clone, Copy)]
pub enum Kind {
    Xbox360 = 0,
    DualShock4 = 2,
}

#[repr(C)]
struct Plugin {
    size: u32,
    serial: u32,
    target: i32,
    vendor: u16,
    product: u16,
}

/// `VIGEM_UNPLUG_TARGET` and `VIGEM_WAIT_DEVICE_READY`.
#[repr(C)]
struct BySerial {
    size: u32,
    serial: u32,
}

/// An event for one thread's overlapped requests.
pub struct Event(HANDLE);

// SAFETY: an event handle may be waited on and signaled from any thread;
// each `Event` is used by the one thread that owns it.
unsafe impl Send for Event {}

impl Event {
    pub fn new() -> anyhow::Result<Self> {
        // SAFETY: no security attributes and no name; the handle is owned
        // by the value returned.
        let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .context("making an event for the controller driver")?;
        Ok(Self(handle))
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is this value's and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Makes one request and waits for it. `request` is both what is sent and,
/// when `reply`, where the driver writes its answer.
pub fn call<T>(
    client: &Client,
    event: &Event,
    code: u32,
    request: &mut T,
    reply: bool,
) -> windows::core::Result<()> {
    let device = HANDLE(client.as_raw_handle().cast());
    let size = size_of::<T>() as u32;
    let at = std::ptr::from_mut(request).cast::<c_void>();
    let mut overlapped = OVERLAPPED {
        hEvent: event.0,
        ..Default::default()
    };
    // SAFETY: `request` and `overlapped` outlive the request, because
    // GetOverlappedResult below waits for it before they go out of scope;
    // when it fails to start nothing is pending. The sizes are `T`'s.
    let started = unsafe {
        DeviceIoControl(
            device,
            code,
            Some(at.cast_const()),
            size,
            reply.then_some(at),
            if reply { size } else { 0 },
            None,
            Some(&mut overlapped),
        )
    };
    if let Err(e) = started
        && e.code() != ERROR_IO_PENDING.to_hresult()
    {
        return Err(e);
    }
    let mut done = 0;
    // SAFETY: the same `overlapped`, waited on to completion.
    unsafe { GetOverlappedResult(device, &overlapped, &mut done, true) }
}

/// A mark of a controller plugged in here: a named event, held open.
pub struct Mark(HANDLE);

// SAFETY: the handle is only closed, once, by whichever thread drops it.
unsafe impl Send for Mark {}

impl Mark {
    /// In the machine's namespace when this process may make objects there
    /// (a service may), else in its session's, where its own person's
    /// viewers look too.
    pub fn new(name: &str) -> Option<Self> {
        for space in ["Global", "Local"] {
            let full = HSTRING::from(format!("{space}\\{name}"));
            // SAFETY: the name is a live wide string; the handle is owned
            // by the value returned.
            match unsafe { CreateEventW(None, true, false, &full) } {
                Ok(handle) => return Some(Self(handle)),
                Err(e) => tracing::debug!("no mark {space}\\{name}: {e}"),
            }
        }
        tracing::warn!(
            "{name} could not be made: a viewer on this computer may take this host's controller \
             for a real one"
        );
        None
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        // SAFETY: the handle is this value's and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// One controller plugged in, by its serial number on the bus. Dropping it
/// unplugs it, then lets go of its mark.
pub struct Plugged {
    client: std::sync::Arc<Client>,
    event: Event,
    pub serial: u32,
    unplugged: bool,
    _mark: Option<Mark>,
}

impl Plugged {
    /// Plugs one in: the driver takes the first serial number nobody has,
    /// and refuses the others. Each is marked before it is tried.
    pub fn plug(
        client: std::sync::Arc<Client>,
        kind: Kind,
        vendor: u16,
        product: u16,
    ) -> anyhow::Result<Self> {
        let event = Event::new()?;
        for serial in 1..u16::MAX as u32 {
            let mark = Mark::new(&windows_mark::vigem(serial));
            let mut plugin = Plugin {
                size: size_of::<Plugin>() as u32,
                serial,
                target: kind as i32,
                vendor,
                product,
            };
            if call(&client, &event, IOCTL_PLUGIN_TARGET, &mut plugin, false).is_ok() {
                let plugged = Self {
                    client,
                    event,
                    serial,
                    unplugged: false,
                    _mark: mark,
                };
                plugged.wait_ready();
                return Ok(plugged);
            }
        }
        Err(anyhow!("ViGEmBus has no free controller place"))
    }

    /// Waits until Windows has the controller. A driver before 1.17 has no
    /// such request, and is ready at once.
    fn wait_ready(&self) {
        let mut ready = BySerial {
            size: size_of::<BySerial>() as u32,
            serial: self.serial,
        };
        let _ = call(
            &self.client,
            &self.event,
            IOCTL_WAIT_DEVICE_READY,
            &mut ready,
            false,
        );
    }

    /// Makes a request about this controller, on this thread's event.
    pub fn call<T>(&self, code: u32, request: &mut T) -> windows::core::Result<()> {
        call(&self.client, &self.event, code, request, false)
    }

    /// Makes a request the driver answers in place.
    pub fn ask<T>(&self, code: u32, request: &mut T) -> windows::core::Result<()> {
        call(&self.client, &self.event, code, request, true)
    }
}

impl Drop for Plugged {
    fn drop(&mut self) {
        self.unplug();
    }
}

impl Plugged {
    /// Unplugs it, which also ends any request waiting on it. Once.
    pub fn unplug(&mut self) {
        if std::mem::replace(&mut self.unplugged, true) {
            return;
        }
        let mut unplug = BySerial {
            size: size_of::<BySerial>() as u32,
            serial: self.serial,
        };
        let _ = call(
            &self.client,
            &self.event,
            IOCTL_UNPLUG_TARGET,
            &mut unplug,
            false,
        );
    }
}

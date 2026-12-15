//! Whether a controller SDL lists is one a host on this machine made for a
//! viewer elsewhere. Such a controller must not go back to a host as this
//! device's own: on a computer that is a host and also opens another (or
//! itself), it would be sent round in a loop, and fill the host's slots.
//!
//! Each host marks what it makes in the way its system allows, and only
//! its own: a virtual controller another program made (a remapper's, say)
//! is still the person's controller.
//!
//! - Linux: the device's physical location (`phys`) is
//!   [`pace_protocol::gamepad::LINUX_VIRTUAL_PHYS`].
//! - Windows: for each ViGEmBus controller it plugs in, the host holds
//!   named objects ([`pace_protocol::gamepad::windows_mark`]) until it is
//!   unplugged. SDL names an Xbox controller by its XInput slot, which has
//!   a mark of its own; a controller SDL opens as a device (a DualShock 4)
//!   is followed up the device tree to the ViGEmBus child it belongs to,
//!   whose serial number names its mark.
//! - macOS: the virtual HID device carries the property
//!   [`pace_protocol::gamepad::MAC_VIRTUAL_PROPERTY`].
//!
//! The phones and tablets are never hosts, so nothing there is made by one.

/// Whether the controller at `path` (what SDL gives as its path) is one a
/// host made on this machine.
pub fn made_by_a_host(path: &str) -> bool {
    imp::made_by_a_host(path)
}

#[cfg(target_os = "linux")]
mod imp {
    use pace_protocol::gamepad::LINUX_VIRTUAL_PHYS;
    use std::path::Path;

    /// `path` is an evdev node, or the `hidraw` node SDL's own drivers
    /// open. A uinput device carries the mark itself; one the kernel's
    /// driver made through uhid has it on the HID device above it.
    pub fn made_by_a_host(path: &str) -> bool {
        let Some(node) = Path::new(path).file_name() else {
            return false;
        };
        let hid_marked = |uevent: std::path::PathBuf| {
            let wanted = format!("HID_PHYS={LINUX_VIRTUAL_PHYS}");
            std::fs::read_to_string(uevent)
                .is_ok_and(|text| text.lines().any(|line| line == wanted))
        };
        if node.to_string_lossy().starts_with("hidraw") {
            return hid_marked(
                Path::new("/sys/class/hidraw")
                    .join(node)
                    .join("device/uevent"),
            );
        }
        let input = Path::new("/sys/class/input").join(node).join("device");
        std::fs::read_to_string(input.join("phys")).is_ok_and(|p| p.trim() == LINUX_VIRTUAL_PHYS)
            || hid_marked(input.join("device/uevent"))
    }
}

#[cfg(windows)]
mod imp {
    use pace_protocol::gamepad::windows_mark;
    use windows::{
        Win32::{
            Devices::{
                DeviceAndDriverInstallation::{
                    CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_PropertyW, CM_Get_Parent,
                    CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
                },
                Properties::{DEVPKEY_Device_InstanceId, DEVPKEY_Device_Service, DEVPROPTYPE},
            },
            Foundation::{CloseHandle, DEVPROPKEY, ERROR_ACCESS_DENIED},
            System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE},
        },
        core::{HSTRING, PCWSTR},
    };

    /// How far up the device tree the ViGEmBus child may be: a DualShock 4
    /// is its HID device's parent, an Xbox 360 controller its grandparent's.
    const DEPTH: usize = 6;

    /// How long a new XInput controller may wait for a host that is
    /// plugging one in to mark its slot.
    const COMING_WITHIN: std::time::Duration = std::time::Duration::from_millis(2500);

    /// `path` is an XInput slot (`XInput#N`), or a device interface (a HID
    /// collection, as SDL's HIDAPI and raw input drivers open).
    pub fn made_by_a_host(path: &str) -> bool {
        if let Some(slot) = path.strip_prefix("XInput#").and_then(|n| n.parse().ok()) {
            return xinput_marked(slot);
        }
        let Some(serial) = vigem_serial(path) else {
            return false;
        };
        let marked = marked(&windows_mark::vigem(serial));
        tracing::debug!("controller {path}: ViGEmBus serial {serial}, a host's: {marked}");
        marked
    }

    /// Whether a host marked this XInput slot as its controller's. A host
    /// learns the slot only once Windows has given it, which may be just
    /// after SDL saw it: while one says a controller is coming, its mark is
    /// waited for.
    fn xinput_marked(slot: u32) -> bool {
        let name = windows_mark::xinput(slot);
        let until = std::time::Instant::now() + COMING_WITHIN;
        loop {
            if marked(&name) {
                return true;
            }
            if !marked(windows_mark::XINPUT_COMING) || std::time::Instant::now() >= until {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// The serial number of the ViGEmBus controller this interface belongs
    /// to, if it is one.
    fn vigem_serial(path: &str) -> Option<u32> {
        let path = HSTRING::from(path);
        let id = string(|ty, buf, len| {
            // SAFETY: the interface path is a live wide string; the buffer
            // and its length are `string`'s and agree.
            unsafe {
                CM_Get_Device_Interface_PropertyW(
                    &path,
                    &DEVPKEY_Device_InstanceId,
                    ty,
                    buf,
                    len,
                    0,
                )
            }
        })?;
        let mut node = 0u32;
        let id = HSTRING::from(id);
        // SAFETY: `node` is written once; the id is a live wide string.
        if unsafe { CM_Locate_DevNodeW(&mut node, &id, CM_LOCATE_DEVNODE_NORMAL) } != CR_SUCCESS {
            return None;
        }
        for _ in 0..DEPTH {
            let mut parent = 0u32;
            // SAFETY: `parent` is written once.
            if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS {
                return None;
            }
            let service = property(parent, &DEVPKEY_Device_Service).unwrap_or_default();
            if service.eq_ignore_ascii_case("ViGEmBus") {
                // The bus names each child after its serial number: the
                // instance id ends in it (`USB\VID_045E&PID_028E\01`,
                // `USB\VID_054C&PID_05C4&REV_0100\1&79F5D87&0&01`).
                let id = property(node, &DEVPKEY_Device_InstanceId)?;
                let tail = id.rsplit('\\').next()?;
                return tail.rsplit('&').next()?.parse().ok();
            }
            node = parent;
        }
        None
    }

    fn property(node: u32, key: &DEVPROPKEY) -> Option<String> {
        string(|ty, buf, len| {
            // SAFETY: the buffer and its length are `string`'s and agree.
            unsafe { CM_Get_DevNode_PropertyW(node, key, ty, buf, len, 0) }
        })
    }

    /// A string property, read with `get` (the type, the buffer and its
    /// length in bytes).
    fn string(
        get: impl Fn(
            *mut DEVPROPTYPE,
            Option<*mut u8>,
            *mut u32,
        ) -> windows::Win32::Devices::DeviceAndDriverInstallation::CONFIGRET,
    ) -> Option<String> {
        let mut buf = [0u16; 512];
        let mut len = (buf.len() * 2) as u32;
        let mut ty = DEVPROPTYPE::default();
        if get(&mut ty, Some(buf.as_mut_ptr().cast()), &mut len) != CR_SUCCESS {
            return None;
        }
        let wide = &buf[..(len as usize / 2).min(buf.len())];
        let end = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
        Some(String::from_utf16_lossy(&wide[..end]))
    }

    /// Whether a host holds this mark, in the machine's namespace (a
    /// service's) or this session's.
    fn marked(name: &str) -> bool {
        ["Global", "Local"].into_iter().any(|space| {
            let name = HSTRING::from(format!("{space}\\{name}"));
            // SAFETY: the name is a live wide string; a handle opened is
            // closed at once.
            match unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) } {
                Ok(handle) => {
                    // SAFETY: the handle was just opened here.
                    let _ = unsafe { CloseHandle(handle) };
                    true
                }
                // A service's mark is there for anyone to see, if not to open.
                Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
            }
        })
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use pace_protocol::gamepad::MAC_VIRTUAL_PROPERTY;
    use std::ffi::{CString, c_char, c_void};

    type CFTypeRef = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            alloc: CFTypeRef,
            text: *const c_char,
            encoding: u32,
        ) -> CFTypeRef;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IORegistryEntryIDMatching(id: u64) -> CFTypeRef;
        fn IOServiceGetMatchingService(main_port: u32, matching: CFTypeRef) -> u32;
        fn IORegistryEntrySearchCFProperty(
            entry: u32,
            plane: *const c_char,
            key: CFTypeRef,
            alloc: CFTypeRef,
            options: u32,
        ) -> CFTypeRef;
        fn IOObjectRelease(object: u32) -> i32;
    }

    const UTF8: u32 = 0x0800_0100;
    const RECURSIVELY: u32 = 1;
    const PARENTS: u32 = 2;

    /// `path` is the registry entry SDL's HIDAPI drivers open
    /// (`DevSrvsID:<entry id>`), which a DualShock 4 goes through. The mark
    /// is on the virtual HID device the host made, which is that entry or
    /// one above it.
    pub fn made_by_a_host(path: &str) -> bool {
        let Some(id) = path
            .strip_prefix("DevSrvsID:")
            .and_then(|id| id.parse::<u64>().ok())
        else {
            return false;
        };
        let (Ok(key), Ok(plane)) = (
            CString::new(MAC_VIRTUAL_PROPERTY),
            CString::new("IOService"),
        ) else {
            return false;
        };
        // SAFETY: each object made here is released here, once: the
        // matching dictionary is consumed by IOServiceGetMatchingService.
        unsafe {
            let entry = IOServiceGetMatchingService(0, IORegistryEntryIDMatching(id));
            if entry == 0 {
                return false;
            }
            let name = CFStringCreateWithCString(std::ptr::null(), key.as_ptr(), UTF8);
            let found = if name.is_null() {
                std::ptr::null()
            } else {
                let found = IORegistryEntrySearchCFProperty(
                    entry,
                    plane.as_ptr(),
                    name,
                    std::ptr::null(),
                    RECURSIVELY | PARENTS,
                );
                CFRelease(name);
                found
            };
            IOObjectRelease(entry);
            if found.is_null() {
                return false;
            }
            CFRelease(found);
            true
        }
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod imp {
    pub fn made_by_a_host(_: &str) -> bool {
        false
    }
}

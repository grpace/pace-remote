//! The monitors as Windows lists them: their places, names and the primary.

use super::*;

/// The virtual screen (every monitor) on the desktop, made even-sized.
pub(super) fn virtual_screen() -> DesktopArea {
    // SAFETY: plain metrics queries.
    let (x, y, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    DesktopArea {
        left: x,
        top: y,
        width: w.max(0) as u32 & !1,
        height: h.max(0) as u32 & !1,
    }
}

/// Where a monitor sits on the desktop.
pub(super) fn area_of(m: &Monitor) -> DesktopArea {
    DesktopArea {
        left: m.x,
        top: m.y,
        width: m.width,
        height: m.height,
    }
}

/// A UTF-16 name from a fixed buffer, up to its first NUL.
fn wide(name: &[u16]) -> String {
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end])
}

/// Every output DXGI shows on the desktop, on every adapter, with its
/// monitor: the device name (`\\.\DISPLAY1`) as its ID, the monitor's
/// own name where Windows knows it, its place in physical pixels (the
/// process is per-monitor DPI aware) and whether it is the primary one
/// (the one at the desktop's origin).
pub(super) fn outputs() -> anyhow::Result<Vec<(IDXGIAdapter1, IDXGIOutput1, Monitor)>> {
    let names = friendly_names();
    let mut out = Vec::new();
    // SAFETY: plain COM enumeration; every result is checked.
    unsafe {
        let factory: IDXGIFactory1 =
            CreateDXGIFactory1().context("cannot start DXGI (no display driver?)")?;
        for a in 0.. {
            let adapter = match factory.EnumAdapters1(a) {
                Ok(adapter) => adapter,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e).context("cannot list display adapters"),
            };
            for o in 0.. {
                let Ok(output) = adapter.EnumOutputs(o) else {
                    break;
                };
                let desc = output.GetDesc()?;
                let r = desc.DesktopCoordinates;
                if !desc.AttachedToDesktop.as_bool() || r.right <= r.left || r.bottom <= r.top {
                    continue;
                }
                let Ok(output) = output.cast::<IDXGIOutput1>() else {
                    continue;
                };
                let id = wide(&desc.DeviceName);
                let name = names
                    .iter()
                    .find(|(device, _)| *device == id)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| id.trim_start_matches(r"\.").to_owned());
                let monitor = Monitor {
                    name,
                    id,
                    x: r.left,
                    y: r.top,
                    width: (r.right - r.left) as u32,
                    height: (r.bottom - r.top) as u32,
                    primary: r.left <= 0 && r.top <= 0 && r.right > 0 && r.bottom > 0,
                    arranged: None,
                };
                out.push((adapter.clone(), output, monitor));
            }
        }
    }
    Ok(out)
}

/// The monitors, without their outputs.
pub(super) fn list_monitors() -> anyhow::Result<Vec<Monitor>> {
    Ok(outputs()?.into_iter().map(|(_, _, m)| m).collect())
}

/// The adapter and output with this device name.
pub(super) fn find_output(device: &str) -> anyhow::Result<(IDXGIAdapter1, IDXGIOutput1)> {
    outputs()?
        .into_iter()
        .find(|(_, _, m)| m.id == device)
        .map(|(a, o, _)| (a, o))
        .with_context(|| format!("the monitor {device} is no longer on the desktop"))
}

/// The monitors' own names ("DELL U2720Q"), by the device name of the
/// desktop source that shows each, as Settings shows them. Empty when
/// Windows will not say; the device name stands in then.
fn friendly_names() -> Vec<(String, String)> {
    let mut out = Vec::new();
    // SAFETY: the buffers are sized from GetDisplayConfigBufferSizes and
    // passed with their lengths; each request packet is a local whose
    // header gives its own size.
    unsafe {
        let (mut paths, mut modes) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes)
            != ERROR_SUCCESS
        {
            return out;
        }
        let mut path_info = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode_info = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            path_info.as_mut_ptr(),
            &mut modes,
            mode_info.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            return out;
        }
        path_info.truncate(paths as usize);
        for path in &path_info {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            source.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            source.header.adapterId = path.sourceInfo.adapterId;
            source.header.id = path.sourceInfo.id;
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            target.header.adapterId = path.targetInfo.adapterId;
            target.header.id = path.targetInfo.id;
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0
                || DisplayConfigGetDeviceInfo(&mut target.header) != 0
            {
                continue;
            }
            let name = wide(&target.monitorFriendlyDeviceName);
            if !name.is_empty() {
                out.push((wide(&source.viewGdiDeviceName), name));
            }
        }
    }
    out
}

/// The adapter and output showing the primary monitor (the one at the
/// desktop's origin).
pub(super) fn primary_output() -> anyhow::Result<(IDXGIAdapter1, IDXGIOutput1)> {
    // SAFETY: plain COM enumeration; every result is checked.
    unsafe {
        let factory: IDXGIFactory1 =
            CreateDXGIFactory1().context("cannot start DXGI (no display driver?)")?;
        let mut seen = Vec::new();
        for a in 0.. {
            let adapter = match factory.EnumAdapters1(a) {
                Ok(adapter) => adapter,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e).context("cannot list display adapters"),
            };
            let name = adapter
                .GetDesc1()
                .map(|d| {
                    String::from_utf16_lossy(&d.Description)
                        .trim_end_matches('\0')
                        .to_owned()
                })
                .unwrap_or_default();
            for o in 0.. {
                let output = match adapter.EnumOutputs(o) {
                    Ok(output) => output,
                    Err(_) => break,
                };
                let desc = output.GetDesc()?;
                let r = desc.DesktopCoordinates;
                if desc.AttachedToDesktop.as_bool()
                    && r.left <= 0
                    && r.top <= 0
                    && r.right > 0
                    && r.bottom > 0
                {
                    let output: IDXGIOutput1 = output
                        .cast()
                        .context("this Windows is too old for Desktop Duplication")?;
                    return Ok((adapter, output));
                }
            }
            seen.push(name);
        }
        bail!(
            "no display adapter shows the primary monitor to DXGI (adapters: {})",
            if seen.is_empty() {
                "none".to_owned()
            } else {
                seen.join(", ")
            }
        )
    }
}

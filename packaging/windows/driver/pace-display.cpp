// The Pace Remote display driver: a Windows indirect display driver (IddCx,
// user mode, UMDF 2). It does one thing: adds a monitor of a given size and
// refresh for as long as the program that asked keeps its handle open.
//
// It holds no policy and sends no pictures anywhere. Windows composes the
// monitor's desktop, the host captures it the way it captures any monitor,
// and this driver only accepts each finished frame so Windows keeps drawing.
//
// The interface, used by crates/pace-host/src/display/windows_driver.rs:
//
//   Open the device interface PACE_DISPLAY_INTERFACE.
//   IOCTL_PACE_DISPLAY_ADD  in: MonitorAsk  out: MonitorGiven
//   Close the handle: the monitor goes. A program that dies closes it too,
//   so a crashed host never leaves a monitor behind.
//
// One handle holds one monitor. See packaging/windows/driver/README.md.

#include <windows.h>
#include <wudfwdm.h>
#include <wdf.h>
#include <IddCx.h>
#include <avrt.h>
#include <d3d11.h>
#include <dxgi1_2.h>

// {738DC6F9-827D-4A8F-9E4E-F3CFCA23EBFC}
static const GUID PACE_DISPLAY_INTERFACE = {
    0x738dc6f9, 0x827d, 0x4a8f, {0x9e, 0x4e, 0xf3, 0xcf, 0xca, 0x23, 0xeb, 0xfc}};

#define IOCTL_PACE_DISPLAY_ADD \
    CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800, METHOD_BUFFERED, FILE_WRITE_ACCESS)

struct MonitorAsk {
    UINT32 width;
    UINT32 height;
    UINT32 refresh_hz;
};

struct MonitorGiven {
    UINT32 adapter_luid_low;
    INT32 adapter_luid_high;
    UINT32 target_id;
};

static const UINT SLOT_COUNT = 8;
static const UINT MIN_SIDE = 320;
static const UINT MAX_SIDE = 8192;
static const UINT EDID_SIZE = 128;

// One frame's worth of work: take the next surface and hand it straight back.
struct Chain {
    IDDCX_SWAPCHAIN swap;
    HANDLE ready;
    HANDLE stop;
    HANDLE thread;
    LUID luid;
};

struct Slot {
    bool used;
    UINT width;
    UINT height;
    UINT hz;
    IDDCX_MONITOR monitor;
    WDFFILEOBJECT owner;
    Chain* chain;
    BYTE edid[EDID_SIZE];
};

// One device, so one table. Windows calls the parsing callback with only the
// monitor's description, which is why a monitor is found by its EDID serial.
static SRWLOCK g_lock = SRWLOCK_INIT;
static Slot g_slots[SLOT_COUNT];
static IDDCX_ADAPTER g_adapter = nullptr;
static bool g_ready = false;

// ---- The monitor's description ---------------------------------------------

static void make_edid(BYTE* e, UINT serial, UINT width, UINT height, UINT hz) {
    ZeroMemory(e, EDID_SIZE);
    static const BYTE header[8] = {0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00};
    CopyMemory(e, header, 8);
    // Manufacturer "PRD", five bits a letter, big-endian.
    const UINT id = (('P' - '@') << 10) | (('R' - '@') << 5) | ('D' - '@');
    e[8] = BYTE(id >> 8);
    e[9] = BYTE(id);
    e[10] = 0x01;  // product
    e[12] = BYTE(serial);
    e[13] = BYTE(serial >> 8);
    e[16] = 1;     // week
    e[17] = 36;    // 2026
    e[18] = 1;     // EDID 1.4
    e[19] = 4;
    e[20] = 0xa5;  // digital, 8 bits, DisplayPort
    e[23] = 120;   // gamma 2.2
    e[24] = 0x06;  // sRGB, preferred timing first
    // The sRGB primaries and white point.
    static const BYTE color[10] = {0xee, 0x91, 0xa3, 0x54, 0x4c, 0x99, 0x26, 0x0f, 0x50, 0x54};
    CopyMemory(e + 25, color, 10);
    for (UINT i = 38; i < 54; i++) e[i] = 0x01;  // no standard timings

    // The preferred timing. Its fields hold 12 bits and a 16-bit clock, so a
    // larger mode is described clamped: the real list comes from this driver.
    const UINT w = min(width, 4095u), h = min(height, 4095u);
    const UINT hblank = 160, vblank = 40;
    const UINT64 clock = UINT64(w + hblank) * (h + vblank) * hz / 10000;
    const UINT pclk = UINT(min(clock, UINT64(65535)));
    BYTE* d = e + 54;
    d[0] = BYTE(pclk);
    d[1] = BYTE(pclk >> 8);
    d[2] = BYTE(w);
    d[3] = BYTE(hblank);
    d[4] = BYTE(((w >> 8) << 4) | (hblank >> 8));
    d[5] = BYTE(h);
    d[6] = BYTE(vblank);
    d[7] = BYTE(((h >> 8) << 4) | (vblank >> 8));
    d[8] = 48;
    d[9] = 32;
    d[10] = (3 << 4) | 5;
    d[17] = 0x1e;  // digital separate sync

    // The name Windows shows in its display settings.
    static const char name[13] = {'P', 'a', 'c', 'e', ' ', 'R', 'e', 'm', 'o', 't', 'e', '\n', ' '};
    BYTE* n = e + 72;
    n[3] = 0xfc;
    CopyMemory(n + 5, name, 13);
    // The two descriptors left: unused.
    e[90 + 3] = 0x10;
    e[108 + 3] = 0x10;

    BYTE sum = 0;
    for (UINT i = 0; i < EDID_SIZE - 1; i++) sum += e[i];
    e[EDID_SIZE - 1] = BYTE(0x100 - sum);
}

static void signal(DISPLAYCONFIG_VIDEO_SIGNAL_INFO& s, UINT w, UINT h, UINT hz, UINT divider) {
    s = {};
    s.pixelRate = UINT64(w) * h * hz;
    s.hSyncFreq.Numerator = h * hz;
    s.hSyncFreq.Denominator = 1;
    s.vSyncFreq.Numerator = hz;
    s.vSyncFreq.Denominator = 1;
    s.activeSize.cx = w;
    s.activeSize.cy = h;
    s.totalSize.cx = w;
    s.totalSize.cy = h;
    s.AdditionalSignalInfo.videoStandard = 255;
    s.AdditionalSignalInfo.vSyncFreqDivider = divider;
    s.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
}

// The slot whose EDID this is, with the lock held.
static Slot* slot_of_edid(const void* data, UINT size) {
    if (!data || size < EDID_SIZE) return nullptr;
    const BYTE* e = static_cast<const BYTE*>(data);
    const UINT serial = e[12] | (UINT(e[13]) << 8);
    if (serial == 0 || serial > SLOT_COUNT) return nullptr;
    Slot* s = &g_slots[serial - 1];
    return s->used ? s : nullptr;
}

static Slot* slot_of_monitor(IDDCX_MONITOR monitor) {
    for (Slot& s : g_slots) {
        if (s.used && s.monitor == monitor) return &s;
    }
    return nullptr;
}

// ---- Accepting frames --------------------------------------------------------

static bool make_device(LUID luid, ID3D11Device** device) {
    IDXGIFactory2* factory = nullptr;
    if (FAILED(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory)))) return false;
    IDXGIAdapter1* found = nullptr;
    IDXGIAdapter1* adapter = nullptr;
    for (UINT i = 0; factory->EnumAdapters1(i, &adapter) != DXGI_ERROR_NOT_FOUND; i++) {
        DXGI_ADAPTER_DESC1 desc{};
        if (SUCCEEDED(adapter->GetDesc1(&desc)) && desc.AdapterLuid.LowPart == luid.LowPart &&
            desc.AdapterLuid.HighPart == luid.HighPart) {
            found = adapter;
            break;
        }
        adapter->Release();
    }
    factory->Release();
    if (!found) return false;
    const HRESULT hr = D3D11CreateDevice(found, D3D_DRIVER_TYPE_UNKNOWN, nullptr,
                                         D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0,
                                         D3D11_SDK_VERSION, device, nullptr, nullptr);
    found->Release();
    return SUCCEEDED(hr);
}

static DWORD WINAPI chain_main(void* arg) {
    Chain* c = static_cast<Chain*>(arg);
    DWORD task = 0;
    HANDLE mm = AvSetMmThreadCharacteristicsW(L"Distribution", &task);

    ID3D11Device* device = nullptr;
    IDXGIDevice* dxgi = nullptr;
    if (make_device(c->luid, &device) &&
        SUCCEEDED(device->QueryInterface(IID_PPV_ARGS(&dxgi)))) {
        IDARG_IN_SWAPCHAINSETDEVICE in{};
        in.pDevice = dxgi;
        if (SUCCEEDED(IddCxSwapChainSetDevice(c->swap, &in))) {
            for (;;) {
                IDARG_OUT_RELEASEANDACQUIREBUFFER buffer{};
                HRESULT hr = IddCxSwapChainReleaseAndAcquireBuffer(c->swap, &buffer);
                if (hr == E_PENDING) {
                    HANDLE both[2] = {c->ready, c->stop};
                    const DWORD woke = WaitForMultipleObjects(2, both, FALSE, 100);
                    if (woke == WAIT_OBJECT_0 || woke == WAIT_TIMEOUT) continue;
                    break;
                }
                if (FAILED(hr)) break;
                if (buffer.MetaData.pSurface) buffer.MetaData.pSurface->Release();
                if (FAILED(IddCxSwapChainFinishedProcessingFrame(c->swap))) break;
                if (WaitForSingleObject(c->stop, 0) == WAIT_OBJECT_0) break;
            }
        }
    }
    if (dxgi) dxgi->Release();
    if (device) device->Release();
    if (mm) AvRevertMmThreadCharacteristics(mm);
    // Tells Windows this swap chain is finished with; it makes a new one if
    // the monitor is still there.
    WdfObjectDelete(c->swap);
    return 0;
}

static void chain_stop(Chain* c) {
    if (!c) return;
    SetEvent(c->stop);
    WaitForSingleObject(c->thread, INFINITE);
    CloseHandle(c->thread);
    CloseHandle(c->stop);
    HeapFree(GetProcessHeap(), 0, c);
}

// ---- IddCx callbacks ---------------------------------------------------------

static NTSTATUS adapter_init_finished(IDDCX_ADAPTER, const IDARG_IN_ADAPTER_INIT_FINISHED* in) {
    if (NT_SUCCESS(in->AdapterInitStatus)) {
        AcquireSRWLockExclusive(&g_lock);
        g_ready = true;
        ReleaseSRWLockExclusive(&g_lock);
    }
    return STATUS_SUCCESS;
}

static NTSTATUS adapter_commit_modes(IDDCX_ADAPTER, const IDARG_IN_COMMITMODES*) {
    return STATUS_SUCCESS;
}

static NTSTATUS parse_description(const IDARG_IN_PARSEMONITORDESCRIPTION* in,
                                  IDARG_OUT_PARSEMONITORDESCRIPTION* out) {
    out->MonitorModeBufferOutputCount = 1;
    if (in->MonitorModeBufferInputCount == 0) return STATUS_SUCCESS;
    AcquireSRWLockShared(&g_lock);
    const Slot* s = slot_of_edid(in->MonitorDescription.pData, in->MonitorDescription.DataSize);
    NTSTATUS status = STATUS_INVALID_PARAMETER;
    if (s) {
        IDDCX_MONITOR_MODE& mode = in->pMonitorModes[0];
        mode.Size = sizeof(mode);
        mode.Origin = IDDCX_MONITOR_MODE_ORIGIN_MONITORDESCRIPTOR;
        signal(mode.MonitorVideoSignalInfo, s->width, s->height, s->hz, 0);
        out->PreferredMonitorModeIdx = 0;
        status = STATUS_SUCCESS;
    }
    ReleaseSRWLockShared(&g_lock);
    return status;
}

static NTSTATUS default_modes(IDDCX_MONITOR monitor, const IDARG_IN_GETDEFAULTDESCRIPTIONMODES* in,
                              IDARG_OUT_GETDEFAULTDESCRIPTIONMODES* out) {
    out->DefaultMonitorModeBufferOutputCount = 1;
    if (in->DefaultMonitorModeBufferInputCount == 0) return STATUS_SUCCESS;
    AcquireSRWLockShared(&g_lock);
    const Slot* s = slot_of_monitor(monitor);
    NTSTATUS status = STATUS_INVALID_PARAMETER;
    if (s) {
        IDDCX_MONITOR_MODE& mode = in->pDefaultMonitorModes[0];
        mode.Size = sizeof(mode);
        mode.Origin = IDDCX_MONITOR_MODE_ORIGIN_DRIVER;
        signal(mode.MonitorVideoSignalInfo, s->width, s->height, s->hz, 0);
        out->PreferredMonitorModeIdx = 0;
        status = STATUS_SUCCESS;
    }
    ReleaseSRWLockShared(&g_lock);
    return status;
}

static NTSTATUS query_target_modes(IDDCX_MONITOR monitor, const IDARG_IN_QUERYTARGETMODES* in,
                                   IDARG_OUT_QUERYTARGETMODES* out) {
    out->TargetModeBufferOutputCount = 1;
    if (in->TargetModeBufferInputCount == 0) return STATUS_SUCCESS;
    AcquireSRWLockShared(&g_lock);
    const Slot* s = slot_of_monitor(monitor);
    NTSTATUS status = STATUS_INVALID_PARAMETER;
    if (s) {
        IDDCX_TARGET_MODE& mode = in->pTargetModes[0];
        mode.Size = sizeof(mode);
        signal(mode.TargetVideoSignalInfo.targetVideoSignalInfo, s->width, s->height, s->hz, 1);
        status = STATUS_SUCCESS;
    }
    ReleaseSRWLockShared(&g_lock);
    return status;
}

static NTSTATUS assign_swapchain(IDDCX_MONITOR monitor, const IDARG_IN_SETSWAPCHAIN* in) {
    Chain* c = static_cast<Chain*>(HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, sizeof(Chain)));
    if (!c) return STATUS_NO_MEMORY;
    c->swap = in->hSwapChain;
    c->ready = in->hNextSurfaceAvailable;
    c->luid = in->RenderAdapterLuid;
    c->stop = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    c->thread = c->stop ? CreateThread(nullptr, 0, chain_main, c, 0, nullptr) : nullptr;
    if (!c->thread) {
        if (c->stop) CloseHandle(c->stop);
        HeapFree(GetProcessHeap(), 0, c);
        return STATUS_NO_MEMORY;
    }
    AcquireSRWLockExclusive(&g_lock);
    Slot* s = slot_of_monitor(monitor);
    Chain* old = nullptr;
    if (s) {
        old = s->chain;
        s->chain = c;
    } else {
        old = c;
    }
    ReleaseSRWLockExclusive(&g_lock);
    chain_stop(old);
    return STATUS_SUCCESS;
}

static NTSTATUS unassign_swapchain(IDDCX_MONITOR monitor) {
    AcquireSRWLockExclusive(&g_lock);
    Slot* s = slot_of_monitor(monitor);
    Chain* c = nullptr;
    if (s) {
        c = s->chain;
        s->chain = nullptr;
    }
    ReleaseSRWLockExclusive(&g_lock);
    chain_stop(c);
    return STATUS_SUCCESS;
}

// ---- Asking for a monitor -----------------------------------------------------

static NTSTATUS add_monitor(WDFFILEOBJECT owner, const MonitorAsk& ask, MonitorGiven* answer) {
    const UINT hz = ask.refresh_hz ? ask.refresh_hz : 60;
    if (ask.width < MIN_SIDE || ask.width > MAX_SIDE || ask.height < MIN_SIDE ||
        ask.height > MAX_SIDE || hz < 24 || hz > 240) {
        return STATUS_INVALID_PARAMETER;
    }

    AcquireSRWLockExclusive(&g_lock);
    if (!g_ready) {
        ReleaseSRWLockExclusive(&g_lock);
        return STATUS_DEVICE_NOT_READY;
    }
    UINT index = SLOT_COUNT;
    for (UINT i = 0; i < SLOT_COUNT; i++) {
        if (g_slots[i].used && g_slots[i].owner == owner) {
            ReleaseSRWLockExclusive(&g_lock);
            return STATUS_DEVICE_BUSY;  // one handle, one monitor
        }
        if (!g_slots[i].used && index == SLOT_COUNT) index = i;
    }
    if (index == SLOT_COUNT) {
        ReleaseSRWLockExclusive(&g_lock);
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    Slot& slot = g_slots[index];
    ZeroMemory(&slot, sizeof(slot));
    slot.used = true;
    slot.width = ask.width;
    slot.height = ask.height;
    slot.hz = hz;
    slot.owner = owner;
    make_edid(slot.edid, index + 1, ask.width, ask.height, hz);
    const IDDCX_ADAPTER adapter = g_adapter;
    ReleaseSRWLockExclusive(&g_lock);

    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);

    IDDCX_MONITOR_INFO info{};
    info.Size = sizeof(info);
    info.MonitorType = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL;
    info.ConnectorIndex = index;
    info.MonitorDescription.Size = sizeof(info.MonitorDescription);
    info.MonitorDescription.Type = IDDCX_MONITOR_DESCRIPTION_TYPE_EDID;
    info.MonitorDescription.DataSize = EDID_SIZE;
    info.MonitorDescription.pData = slot.edid;
    info.MonitorContainerId = PACE_DISPLAY_INTERFACE;
    info.MonitorContainerId.Data4[7] = BYTE(0x10 + index);

    IDARG_IN_MONITORCREATE create{};
    create.ObjectAttributes = &attributes;
    create.pMonitorInfo = &info;
    IDARG_OUT_MONITORCREATE created{};
    NTSTATUS status = IddCxMonitorCreate(adapter, &create, &created);
    if (NT_SUCCESS(status)) {
        // Before arrival, because Windows asks for the modes during it.
        AcquireSRWLockExclusive(&g_lock);
        slot.monitor = created.MonitorObject;
        ReleaseSRWLockExclusive(&g_lock);
        IDARG_OUT_MONITORARRIVAL arrival{};
        status = IddCxMonitorArrival(created.MonitorObject, &arrival);
        if (NT_SUCCESS(status)) {
            answer->adapter_luid_low = arrival.OsAdapterLuid.LowPart;
            answer->adapter_luid_high = arrival.OsAdapterLuid.HighPart;
            answer->target_id = arrival.OsTargetId;
            return STATUS_SUCCESS;
        }
        WdfObjectDelete(created.MonitorObject);
    }
    AcquireSRWLockExclusive(&g_lock);
    ZeroMemory(&slot, sizeof(slot));
    ReleaseSRWLockExclusive(&g_lock);
    return status;
}

static void io_control(WDFDEVICE, WDFREQUEST request, size_t out_size, size_t in_size, ULONG code) {
    NTSTATUS status = STATUS_INVALID_DEVICE_REQUEST;
    ULONG_PTR written = 0;
    if (code == IOCTL_PACE_DISPLAY_ADD) {
        MonitorAsk* ask = nullptr;
        MonitorGiven* answer = nullptr;
        status = in_size < sizeof(MonitorAsk) || out_size < sizeof(MonitorGiven)
                     ? STATUS_BUFFER_TOO_SMALL
                     : WdfRequestRetrieveInputBuffer(request, sizeof(MonitorAsk),
                                                     reinterpret_cast<PVOID*>(&ask), nullptr);
        if (NT_SUCCESS(status)) {
            status = WdfRequestRetrieveOutputBuffer(request, sizeof(MonitorGiven),
                                                    reinterpret_cast<PVOID*>(&answer), nullptr);
        }
        if (NT_SUCCESS(status)) {
            // Copied first: input and output share one buffer here.
            const MonitorAsk copy = *ask;
            MonitorGiven result{};
            status = add_monitor(WdfRequestGetFileObject(request), copy, &result);
            if (NT_SUCCESS(status)) {
                *answer = result;
                written = sizeof(MonitorGiven);
            }
        }
    }
    WdfRequestCompleteWithInformation(request, status, written);
}

// The handle closed, however its program ended: the monitor goes.
static void file_cleanup(WDFFILEOBJECT file) {
    AcquireSRWLockExclusive(&g_lock);
    Slot* found = nullptr;
    for (Slot& s : g_slots) {
        if (s.used && s.owner == file) found = &s;
    }
    IDDCX_MONITOR monitor = found ? found->monitor : nullptr;
    ReleaseSRWLockExclusive(&g_lock);
    if (!found) return;
    if (monitor) {
        // Windows unassigns the swap chain as part of this.
        (void)IddCxMonitorDeparture(monitor);
    }
    AcquireSRWLockExclusive(&g_lock);
    Chain* left = found->chain;
    ZeroMemory(found, sizeof(*found));
    ReleaseSRWLockExclusive(&g_lock);
    chain_stop(left);
}

// ---- The device ----------------------------------------------------------------

static NTSTATUS d0_entry(WDFDEVICE device, WDF_POWER_DEVICE_STATE) {
    if (g_adapter) return STATUS_SUCCESS;

    IDDCX_ENDPOINT_VERSION version{};
    version.Size = sizeof(version);
    version.MajorVer = 1;

    IDDCX_ADAPTER_CAPS caps{};
    caps.Size = sizeof(caps);
    caps.MaxMonitorsSupported = SLOT_COUNT;
    caps.EndPointDiagnostics.Size = sizeof(caps.EndPointDiagnostics);
    caps.EndPointDiagnostics.GammaSupport = IDDCX_FEATURE_IMPLEMENTATION_NONE;
    caps.EndPointDiagnostics.TransmissionType = IDDCX_TRANSMISSION_TYPE_WIRED_OTHER;
    caps.EndPointDiagnostics.pEndPointFriendlyName = L"Pace Remote Display";
    caps.EndPointDiagnostics.pEndPointManufacturerName = L"Pace Remote";
    caps.EndPointDiagnostics.pEndPointModelName = L"Virtual Monitor";
    caps.EndPointDiagnostics.pHardwareVersion = &version;
    caps.EndPointDiagnostics.pFirmwareVersion = &version;

    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);

    IDARG_IN_ADAPTER_INIT init{};
    init.WdfDevice = device;
    init.pCaps = &caps;
    init.ObjectAttributes = &attributes;
    IDARG_OUT_ADAPTER_INIT out{};
    const NTSTATUS status = IddCxAdapterInitAsync(&init, &out);
    if (NT_SUCCESS(status)) g_adapter = out.AdapterObject;
    return status;
}

static NTSTATUS device_add(WDFDRIVER, PWDFDEVICE_INIT init) {
    WDF_PNPPOWER_EVENT_CALLBACKS power;
    WDF_PNPPOWER_EVENT_CALLBACKS_INIT(&power);
    power.EvtDeviceD0Entry = d0_entry;
    WdfDeviceInitSetPnpPowerEventCallbacks(init, &power);

    WDF_FILEOBJECT_CONFIG file;
    WDF_FILEOBJECT_CONFIG_INIT(&file, WDF_NO_EVENT_CALLBACK, WDF_NO_EVENT_CALLBACK, file_cleanup);
    WdfDeviceInitSetFileObjectConfig(init, &file, WDF_NO_OBJECT_ATTRIBUTES);

    IDD_CX_CLIENT_CONFIG config;
    IDD_CX_CLIENT_CONFIG_INIT(&config);
    config.EvtIddCxDeviceIoControl = io_control;
    config.EvtIddCxAdapterInitFinished = adapter_init_finished;
    config.EvtIddCxAdapterCommitModes = adapter_commit_modes;
    config.EvtIddCxParseMonitorDescription = parse_description;
    config.EvtIddCxMonitorGetDefaultDescriptionModes = default_modes;
    config.EvtIddCxMonitorQueryTargetModes = query_target_modes;
    config.EvtIddCxMonitorAssignSwapChain = assign_swapchain;
    config.EvtIddCxMonitorUnassignSwapChain = unassign_swapchain;
    NTSTATUS status = IddCxDeviceInitConfig(init, &config);
    if (!NT_SUCCESS(status)) return status;

    WDFDEVICE device;
    status = WdfDeviceCreate(&init, WDF_NO_OBJECT_ATTRIBUTES, &device);
    if (!NT_SUCCESS(status)) return status;
    status = WdfDeviceCreateDeviceInterface(device, &PACE_DISPLAY_INTERFACE, nullptr);
    if (!NT_SUCCESS(status)) return status;
    return IddCxDeviceInitialize(device);
}

extern "C" NTSTATUS DriverEntry(PDRIVER_OBJECT driver, PUNICODE_STRING path) {
    WDF_DRIVER_CONFIG config;
    WDF_DRIVER_CONFIG_INIT(&config, device_add);
    return WdfDriverCreate(driver, path, WDF_NO_OBJECT_ATTRIBUTES, &config, WDF_NO_HANDLE);
}

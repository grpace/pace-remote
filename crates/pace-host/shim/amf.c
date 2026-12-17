// Thin wrapper over AMD's Advanced Media Framework (AMF) for low-latency
// H.264, HEVC and AV1 on an AMD GPU on Windows. It holds no policy beyond the
// settings every encoder here shares (docs/architecture.md, "Host: Capture
// and Encode"): the caller picks codec, size, rate, level and when to
// force a keyframe, and hands over each picture as an NV12 Direct3D 11
// texture it converted itself (src/encode/d3d.rs).
//
// AMF's runtime (amfrt64.dll) comes with AMD's graphics driver and is
// opened at run time, so this builds and links on machines without it and
// fails cleanly in pace_amf_open(). Only its headers (MIT,
// third_party/amf) are compiled in, through their C interface.
//
// Written from AMD's headers and documentation and cross-compiled. It has
// not run on an AMD GPU (docs/verification.md).

#define WIN32_LEAN_AND_MEAN
#include <windows.h>

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "components/VideoEncoderAV1.h"
#include "components/VideoEncoderHEVC.h"
#include "components/VideoEncoderVCE.h"
#include "core/Factory.h"

// Long-term reference slots asked for (pace_amf_encode's `mark`).
#define PACE_AMF_LTR_SLOTS 4 // ltr.rs MOST

// How many textures the caller takes turns with, at most.
#define SLOTS 8

struct pace_amf {
    HMODULE lib;
    AMFFactory *factory;
    AMFContext *context;
    AMFComponent *encoder;
    int hevc;
    int av1;
    int fps;
    // Whether the runtime waits for a frame inside QueryOutput. Older ones
    // return at once, and this file waits between tries.
    int waits;
    HANDLE timer; // a high-resolution timer for that wait, when Windows has one
    uint64_t runtime_version;
    uint64_t frames;
    // Long-term references are on: frames can be marked as one and a
    // frame told to refer to them alone (pace_amf_encode), for recovery.
    int ltr;
    // Bitmask of optional latency properties the runtime refused at open.
    // Bit 0: low-latency mode; bit 1: pre-analysis off; bit 2: skip-frame off.
    uint32_t refused;
    uint8_t *out;
    size_t out_cap;
    // The textures the caller converts into take turns (src/encode/d3d.rs,
    // `Nv12`): each is wrapped for AMF once, the first time it comes, and
    // the wrapper is handed in again after. Kept per slot, with the texture
    // it wraps.
    AMFSurface *surfaces[SLOTS];
    void *wrapped[SLOTS];
};

static void set_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || errlen == 0) return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(err, errlen, fmt, ap);
    va_end(ap);
}

static AMF_RESULT set_int(AMFComponent *c, const wchar_t *name, amf_int64 value) {
    AMFVariantStruct v;
    AMFVariantInit(&v);
    AMFVariantAssignInt64(&v, value);
    return c->pVtbl->SetProperty(c, name, v);
}

static AMF_RESULT set_bool(AMFComponent *c, const wchar_t *name, int value) {
    AMFVariantStruct v;
    AMFVariantInit(&v);
    AMFVariantAssignBool(&v, value ? 1 : 0);
    return c->pVtbl->SetProperty(c, name, v);
}

static AMF_RESULT surface_int(AMFSurface *s, const wchar_t *name, amf_int64 value) {
    AMFVariantStruct v;
    AMFVariantInit(&v);
    AMFVariantAssignInt64(&v, value);
    return s->pVtbl->SetProperty(s, name, v);
}

static AMF_RESULT surface_bool(AMFSurface *s, const wchar_t *name, int value) {
    AMFVariantStruct v;
    AMFVariantInit(&v);
    AMFVariantAssignBool(&v, value ? 1 : 0);
    return s->pVtbl->SetProperty(s, name, v);
}

void pace_amf_close(struct pace_amf *e) {
    if (!e) return;
    // The wrappers go before the encoder that may still hold them.
    for (int i = 0; i < SLOTS; i++)
        if (e->surfaces[i]) e->surfaces[i]->pVtbl->Release(e->surfaces[i]);
    if (e->encoder) {
        e->encoder->pVtbl->Terminate(e->encoder);
        e->encoder->pVtbl->Release(e->encoder);
    }
    if (e->context) {
        e->context->pVtbl->Terminate(e->context);
        e->context->pVtbl->Release(e->context);
    }
    if (e->timer) CloseHandle(e->timer);
    // The runtime stays loaded: unloading it while the driver still holds
    // threads of its own is not something its documentation promises.
    free(e->out);
    free(e);
}

// The runtime's version, as AMF packs it (major, minor, release, build in
// 16 bits each), or 0.
uint64_t pace_amf_version(const struct pace_amf *e) { return e->runtime_version; }

// Sets the rate: constant bitrate with a buffer of one frame, so no frame
// is much larger than its share.
static AMF_RESULT set_rate(struct pace_amf *e, int bitrate_kbps) {
    amf_int64 bps = (amf_int64)(bitrate_kbps > 1 ? bitrate_kbps : 1) * 1000;
    amf_int64 one_frame = bps / (e->fps > 0 ? e->fps : 60);
    AMFComponent *c = e->encoder;
    AMF_RESULT r;
    if (e->av1) {
        r = set_int(c, AMF_VIDEO_ENCODER_AV1_TARGET_BITRATE, bps);
        set_int(c, AMF_VIDEO_ENCODER_AV1_PEAK_BITRATE, bps);
        set_int(c, AMF_VIDEO_ENCODER_AV1_VBV_BUFFER_SIZE, one_frame);
    } else if (e->hevc) {
        r = set_int(c, AMF_VIDEO_ENCODER_HEVC_TARGET_BITRATE, bps);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_PEAK_BITRATE, bps);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_VBV_BUFFER_SIZE, one_frame);
    } else {
        r = set_int(c, AMF_VIDEO_ENCODER_TARGET_BITRATE, bps);
        set_int(c, AMF_VIDEO_ENCODER_PEAK_BITRATE, bps);
        set_int(c, AMF_VIDEO_ENCODER_VBV_BUFFER_SIZE, one_frame);
    }
    return r;
}

// Opens an encoder on `device` (an ID3D11Device on the AMD GPU). `codec`
// is 0 for H.264 High, 1 for HEVC Main, 2 for AV1 Main; `level` is the
// level the caller worked out for the size and rate (H.264's level_idc, or
// HEVC's general_level_idc, which are AMF's own numbers; AV1 leaves it to
// the encoder).
struct pace_amf *pace_amf_open(void *device, int codec, int width, int height, int fps,
                                 int bitrate_kbps, int level, int preset, int h264_baseline,
                                 char *err, size_t errlen) {
    int hevc = codec == 1, av1 = codec == 2;
    struct pace_amf *e = calloc(1, sizeof *e);
    if (!e) {
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    e->hevc = hevc;
    e->av1 = av1;
    e->fps = fps;
    // The driver installs it in System32, and nowhere else is searched.
    e->lib = LoadLibraryExW(AMF_DLL_NAME, NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!e->lib) {
        set_err(err, errlen, "AMD's encoder runtime (amfrt64.dll) is not installed");
        goto fail;
    }
    // A function pointer travels as a data pointer here; Windows and every
    // compiler targeting it give both the same size and representation.
    FARPROC init_proc = GetProcAddress(e->lib, AMF_INIT_FUNCTION_NAME);
    FARPROC version_proc = GetProcAddress(e->lib, AMF_QUERY_VERSION_FUNCTION_NAME);
    if (!init_proc || !version_proc) {
        set_err(err, errlen, "AMD's encoder runtime is missing expected functions");
        goto fail;
    }
    AMFInit_Fn init;
    AMFQueryVersion_Fn query_version;
    memcpy(&init, &init_proc, sizeof init);
    memcpy(&query_version, &version_proc, sizeof query_version);

    amf_uint64 runtime = 0;
    AMF_RESULT r = query_version(&runtime);
    if (r != AMF_OK) {
        set_err(err, errlen, "AMD's encoder runtime would not say its version (AMF result %d)", r);
        goto fail;
    }
    e->runtime_version = runtime;
    // The runtime is asked for no newer an interface than it has: one
    // older than these headers still serves everything used here.
    amf_uint64 asked = runtime < AMF_FULL_VERSION ? runtime : AMF_FULL_VERSION;
    r = init(asked, &e->factory);
    if (r != AMF_OK || !e->factory) {
        e->factory = NULL;
        set_err(err, errlen, "AMF %u.%u.%u would not start (AMF result %d)",
                (unsigned)AMF_GET_MAJOR_VERSION(runtime), (unsigned)AMF_GET_MINOR_VERSION(runtime),
                (unsigned)AMF_GET_SUBMINOR_VERSION(runtime), r);
        goto fail;
    }
    r = e->factory->pVtbl->CreateContext(e->factory, &e->context);
    if (r != AMF_OK || !e->context) {
        e->context = NULL;
        set_err(err, errlen, "AMF would not make a context (AMF result %d)", r);
        goto fail;
    }
    r = e->context->pVtbl->InitDX11(e->context, device, AMF_DX11_0);
    if (r != AMF_OK) {
        set_err(err, errlen, "AMF would not use this GPU's Direct3D 11 device (AMF result %d)", r);
        goto fail;
    }
    r = e->factory->pVtbl->CreateComponent(e->factory, e->context,
                                           av1    ? AMFVideoEncoder_AV1
                                           : hevc ? AMFVideoEncoder_HEVC
                                                  : AMFVideoEncoderVCE_AVC,
                                           &e->encoder);
    if (r != AMF_OK || !e->encoder) {
        e->encoder = NULL;
        set_err(err, errlen, "this GPU has no %s encoder AMF can use (AMF result %d)",
                av1 ? "AV1" : hevc ? "HEVC" : "H.264", r);
        goto fail;
    }

    AMFComponent *c = e->encoder;
    AMFVariantStruct v;
    AMFSize size = AMFConstructSize(width, height);
    AMFRate rate = AMFConstructRate((amf_uint32)fps, 1);
    // The usage comes first: it sets every other property to its own
    // defaults, which the ones below then replace.
    if (av1) {
        r = set_int(c, AMF_VIDEO_ENCODER_AV1_USAGE, AMF_VIDEO_ENCODER_AV1_USAGE_ULTRA_LOW_LATENCY);
        AMFVariantInit(&v);
        AMFVariantAssignSize(&v, &size);
        if (r == AMF_OK) r = c->pVtbl->SetProperty(c, AMF_VIDEO_ENCODER_AV1_FRAMESIZE, v);
        AMFVariantInit(&v);
        AMFVariantAssignRate(&v, &rate);
        if (r == AMF_OK) r = c->pVtbl->SetProperty(c, AMF_VIDEO_ENCODER_AV1_FRAMERATE, v);
        // The picture's exact size. A GPU that can only code in blocks of
        // 64 by 16 refuses this, and the session takes HEVC instead of a
        // picture with a strip added at the bottom.
        if (r == AMF_OK)
            r = set_int(c, AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE,
                        AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_NO_RESTRICTIONS);
        if (r == AMF_OK)
            r = set_int(c, AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD,
                        AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_CBR);
        if (r == AMF_OK) r = set_rate(e, bitrate_kbps);
        set_int(c, AMF_VIDEO_ENCODER_AV1_PROFILE, AMF_VIDEO_ENCODER_AV1_PROFILE_MAIN);
        set_int(c, AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET,
                preset == 3   ? AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_QUALITY
                : preset == 2 ? AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_BALANCED
                              : AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_SPEED);
        if (set_int(c, AMF_VIDEO_ENCODER_AV1_ENCODING_LATENCY_MODE,
                    AMF_VIDEO_ENCODER_AV1_ENCODING_LATENCY_MODE_LOWEST_LATENCY) != AMF_OK)
            e->refused |= 1u << 0;
        if (set_bool(c, AMF_VIDEO_ENCODER_AV1_PRE_ANALYSIS_ENABLE, 0) != AMF_OK)
            e->refused |= 1u << 1;
        set_bool(c, AMF_VIDEO_ENCODER_AV1_HIGH_MOTION_QUALITY_BOOST, 0);
        set_int(c, AMF_VIDEO_ENCODER_AV1_MAX_NUM_REFRAMES, 1);
        // Keyframes come only when asked, each with its sequence header.
        set_int(c, AMF_VIDEO_ENCODER_AV1_GOP_SIZE, 0);
        set_int(c, AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE,
                AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE_KEY_FRAME_ALIGNED);
        set_bool(c, AMF_VIDEO_ENCODER_AV1_ENFORCE_HRD, 1);
        set_bool(c, AMF_VIDEO_ENCODER_AV1_FILLER_DATA, 0);
        if (set_bool(c, AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_SKIP_FRAME, 0) != AMF_OK)
            e->refused |= 1u << 2;
        set_int(c, AMF_VIDEO_ENCODER_AV1_INITIAL_VBV_BUFFER_FULLNESS, 64);
        // BT.709, limited range: what the NV12 picture is.
        set_int(c, AMF_VIDEO_ENCODER_AV1_OUTPUT_COLOR_PROFILE,
                AMF_VIDEO_CONVERTER_COLOR_PROFILE_709);
        set_int(c, AMF_VIDEO_ENCODER_AV1_OUTPUT_TRANSFER_CHARACTERISTIC,
                AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709);
        set_int(c, AMF_VIDEO_ENCODER_AV1_OUTPUT_COLOR_PRIMARIES, AMF_COLOR_PRIMARIES_BT709);
        e->waits = set_int(c, AMF_VIDEO_ENCODER_AV1_QUERY_TIMEOUT, 50) == AMF_OK;
    } else if (hevc) {
        r = set_int(c, AMF_VIDEO_ENCODER_HEVC_USAGE, AMF_VIDEO_ENCODER_HEVC_USAGE_ULTRA_LOW_LATENCY);
        AMFVariantInit(&v);
        AMFVariantAssignSize(&v, &size);
        if (r == AMF_OK) r = c->pVtbl->SetProperty(c, AMF_VIDEO_ENCODER_HEVC_FRAMESIZE, v);
        AMFVariantInit(&v);
        AMFVariantAssignRate(&v, &rate);
        if (r == AMF_OK) r = c->pVtbl->SetProperty(c, AMF_VIDEO_ENCODER_HEVC_FRAMERATE, v);
        if (r == AMF_OK)
            r = set_int(c, AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD,
                        AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_CBR);
        if (r == AMF_OK) r = set_rate(e, bitrate_kbps);
        // From here a refusal is not fatal: an older runtime lacks some of
        // these, and the trial after opening checks what matters.
        set_int(c, AMF_VIDEO_ENCODER_HEVC_PROFILE, AMF_VIDEO_ENCODER_HEVC_PROFILE_MAIN);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_TIER, AMF_VIDEO_ENCODER_HEVC_TIER_MAIN);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_PROFILE_LEVEL, level);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET,
                preset == 3   ? AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_QUALITY
                : preset == 2 ? AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_BALANCED
                              : AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_SPEED);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_MAX_NUM_REFRAMES, 1);
        // Keyframes come only when asked, each with its parameter sets.
        set_int(c, AMF_VIDEO_ENCODER_HEVC_GOP_SIZE, 0);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_NUM_GOPS_PER_IDR, 1);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_MODE,
                AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_MODE_IDR_ALIGNED);
        set_bool(c, AMF_VIDEO_ENCODER_HEVC_ENFORCE_HRD, 1);
        set_bool(c, AMF_VIDEO_ENCODER_HEVC_FILLER_DATA_ENABLE, 0);
        if (set_bool(c, AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_SKIP_FRAME_ENABLE, 0) != AMF_OK)
            e->refused |= 1u << 2;
        if (set_bool(c, AMF_VIDEO_ENCODER_HEVC_LOWLATENCY_MODE, 1) != AMF_OK)
            e->refused |= 1u << 0;
        if (set_bool(c, AMF_VIDEO_ENCODER_HEVC_PRE_ANALYSIS_ENABLE, 0) != AMF_OK)
            e->refused |= 1u << 1;
        set_bool(c, AMF_VIDEO_ENCODER_HEVC_ENABLE_VBAQ, 0);
        set_bool(c, AMF_VIDEO_ENCODER_HEVC_HIGH_MOTION_QUALITY_BOOST_ENABLE, 0);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_INITIAL_VBV_BUFFER_FULLNESS, 64);
        // BT.709, limited range: what the NV12 picture is.
        set_int(c, AMF_VIDEO_ENCODER_HEVC_NOMINAL_RANGE,
                AMF_VIDEO_ENCODER_HEVC_NOMINAL_RANGE_STUDIO);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_OUTPUT_COLOR_PROFILE,
                AMF_VIDEO_CONVERTER_COLOR_PROFILE_709);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_OUTPUT_TRANSFER_CHARACTERISTIC,
                AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709);
        set_int(c, AMF_VIDEO_ENCODER_HEVC_OUTPUT_COLOR_PRIMARIES, AMF_COLOR_PRIMARIES_BT709);
        e->waits = set_int(c, AMF_VIDEO_ENCODER_HEVC_QUERY_TIMEOUT, 50) == AMF_OK;
    } else {
        r = set_int(c, AMF_VIDEO_ENCODER_USAGE, AMF_VIDEO_ENCODER_USAGE_ULTRA_LOW_LATENCY);
        AMFVariantInit(&v);
        AMFVariantAssignSize(&v, &size);
        if (r == AMF_OK) r = c->pVtbl->SetProperty(c, AMF_VIDEO_ENCODER_FRAMESIZE, v);
        AMFVariantInit(&v);
        AMFVariantAssignRate(&v, &rate);
        if (r == AMF_OK) r = c->pVtbl->SetProperty(c, AMF_VIDEO_ENCODER_FRAMERATE, v);
        if (r == AMF_OK)
            r = set_int(c, AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD,
                        AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_CBR);
        if (r == AMF_OK) r = set_rate(e, bitrate_kbps);
        set_int(c, AMF_VIDEO_ENCODER_PROFILE,
                h264_baseline ? AMF_VIDEO_ENCODER_PROFILE_CONSTRAINED_BASELINE
                              : AMF_VIDEO_ENCODER_PROFILE_HIGH);
        set_int(c, AMF_VIDEO_ENCODER_PROFILE_LEVEL, level);
        set_int(c, AMF_VIDEO_ENCODER_QUALITY_PRESET,
                preset == 3   ? AMF_VIDEO_ENCODER_QUALITY_PRESET_QUALITY
                : preset == 2 ? AMF_VIDEO_ENCODER_QUALITY_PRESET_BALANCED
                              : AMF_VIDEO_ENCODER_QUALITY_PRESET_SPEED);
        set_int(c, AMF_VIDEO_ENCODER_MAX_NUM_REFRAMES, 1);
        set_int(c, AMF_VIDEO_ENCODER_B_PIC_PATTERN, 0);
        set_int(c, AMF_VIDEO_ENCODER_IDR_PERIOD, 0);
        set_int(c, AMF_VIDEO_ENCODER_HEADER_INSERTION_SPACING, 0);
        set_bool(c, AMF_VIDEO_ENCODER_ENFORCE_HRD, 1);
        set_bool(c, AMF_VIDEO_ENCODER_FILLER_DATA_ENABLE, 0);
        if (set_bool(c, AMF_VIDEO_ENCODER_RATE_CONTROL_SKIP_FRAME_ENABLE, 0) != AMF_OK)
            e->refused |= 1u << 2;
        if (set_bool(c, AMF_VIDEO_ENCODER_LOWLATENCY_MODE, 1) != AMF_OK)
            e->refused |= 1u << 0;
        if (set_bool(c, AMF_VIDEO_ENCODER_PRE_ANALYSIS_ENABLE, 0) != AMF_OK)
            e->refused |= 1u << 1;
        set_bool(c, AMF_VIDEO_ENCODER_ENABLE_VBAQ, 0);
        set_bool(c, AMF_VIDEO_ENCODER_HIGH_MOTION_QUALITY_BOOST_ENABLE, 0);
        set_int(c, AMF_VIDEO_ENCODER_INITIAL_VBV_BUFFER_FULLNESS, 64);
        set_bool(c, AMF_VIDEO_ENCODER_FULL_RANGE_COLOR, 0);
        set_int(c, AMF_VIDEO_ENCODER_OUTPUT_COLOR_PROFILE, AMF_VIDEO_CONVERTER_COLOR_PROFILE_709);
        set_int(c, AMF_VIDEO_ENCODER_OUTPUT_TRANSFER_CHARACTERISTIC,
                AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709);
        set_int(c, AMF_VIDEO_ENCODER_OUTPUT_COLOR_PRIMARIES, AMF_COLOR_PRIMARIES_BT709);
        e->waits = set_int(c, AMF_VIDEO_ENCODER_QUERY_TIMEOUT, 50) == AMF_OK;
    }
    if (r != AMF_OK) {
        set_err(err, errlen,
                "the AMF encoder refused its basic settings (%dx%d, %d fps, constant bitrate; AMF "
                "result %d)",
                width, height, fps, r);
        goto fail;
    }
    // Long-term references, for recovery frames: PACE_AMF_LTR_SLOTS of
    // them, each kept until another frame is marked in its place, whether
    // a frame refers to it or not. A runtime that refuses runs without.
    e->ltr = set_int(c,
                     av1    ? AMF_VIDEO_ENCODER_AV1_MAX_LTR_FRAMES
                     : hevc ? AMF_VIDEO_ENCODER_HEVC_MAX_LTR_FRAMES
                            : AMF_VIDEO_ENCODER_MAX_LTR_FRAMES,
                     PACE_AMF_LTR_SLOTS) == AMF_OK &&
             set_int(c,
                     av1    ? AMF_VIDEO_ENCODER_AV1_LTR_MODE
                     : hevc ? AMF_VIDEO_ENCODER_HEVC_LTR_MODE
                            : AMF_VIDEO_ENCODER_LTR_MODE,
                     av1    ? AMF_VIDEO_ENCODER_AV1_LTR_MODE_KEEP_UNUSED
                     : hevc ? AMF_VIDEO_ENCODER_HEVC_LTR_MODE_KEEP_UNUSED
                            : AMF_VIDEO_ENCODER_LTR_MODE_KEEP_UNUSED) == AMF_OK;
    r = c->pVtbl->Init(c, AMF_SURFACE_NV12, width, height);
    if (r != AMF_OK) {
        set_err(err, errlen, "the AMF encoder would not start at %dx%d (AMF result %d)", width,
                height, r);
        goto fail;
    }
    // CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, Windows 10 1803 and later.
    e->timer = CreateWaitableTimerExW(NULL, NULL, 0x00000002, TIMER_ALL_ACCESS);
    return e;

fail:
    pace_amf_close(e);
    return NULL;
}

// Waits about half a millisecond between asking a runtime that does not
// wait by itself.
static void pause_briefly(struct pace_amf *e) {
    if (e->timer) {
        LARGE_INTEGER due;
        due.QuadPart = -5000; // 100 ns units, relative
        if (SetWaitableTimer(e->timer, &due, 0, NULL, NULL, FALSE)) {
            WaitForSingleObject(e->timer, 10);
            return;
        }
    }
    Sleep(1);
}

// Whether long-term references are on (PACE_AMF_LTR_SLOTS of them), 0 when
// the runtime refused them.
int pace_amf_ltr(const struct pace_amf *e) { return e->ltr ? PACE_AMF_LTR_SLOTS : 0; }

// Bitmask of optional latency properties the runtime refused at open.
uint32_t pace_amf_refused(const struct pace_amf *e) { return e->refused; }

// Encodes `texture` (an ID3D11Texture2D of the device given at open, NV12,
// the size given at open), which must stay untouched until this returns.
// `slot` is its place among the textures the caller takes turns with, so
// its wrapper is made once; -1 wraps it for this frame only. On success
// returns 0; *out points at the coded frame (Annex B, or OBUs for AV1) that
// stays valid until the next call. *qp is the frame's average quantizer
// (AV1's qindex), or -1 when the runtime does not say.
// With long-term references on, `mark` (0 to PACE_AMF_LTR_SLOTS - 1, or
// -1 for none) marks this frame as the long-term reference in that slot,
// and `refer` (a bit per slot, or 0) makes it refer to those alone;
// *marked and *referred are what the encoder says it did, -1 when it does
// not say.
int pace_amf_encode(struct pace_amf *e, int slot, void *texture, int force_key, int mark,
                     int64_t refer, const uint8_t **out, size_t *out_len, int *keyframe, int *qp,
                     int *marked, int64_t *referred, char *err, size_t errlen) {
    // A frame marked or told what to refer to is wrapped for itself: a
    // wrapper handed in again keeps the properties it was given, and there
    // is no taking one back.
    int ltr_frame = e->ltr && (mark >= 0 || (refer && !force_key));
    int kept = slot >= 0 && slot < SLOTS && !ltr_frame;
    AMFSurface *surface = kept && e->wrapped[slot] == texture ? e->surfaces[slot] : NULL;
    AMF_RESULT r = AMF_OK;
    if (!surface) {
        r = e->context->pVtbl->CreateSurfaceFromDX11Native(e->context, texture, &surface, NULL);
        if (r != AMF_OK || !surface) {
            set_err(err, errlen, "AMF would not take the picture's texture (AMF result %d)", r);
            return -1;
        }
        if (kept) {
            if (e->surfaces[slot]) e->surfaces[slot]->pVtbl->Release(e->surfaces[slot]);
            e->surfaces[slot] = surface;
            e->wrapped[slot] = texture;
        }
    }
    // A wrapper handed in again keeps what it was told the last time, so
    // every frame says whether it is a keyframe, either way.
    if (e->av1) {
        surface_int(surface, AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE,
                    force_key ? AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_KEY
                              : AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_NONE);
        surface_bool(surface, AMF_VIDEO_ENCODER_AV1_FORCE_INSERT_SEQUENCE_HEADER, force_key);
    } else if (e->hevc) {
        surface_int(surface, AMF_VIDEO_ENCODER_HEVC_FORCE_PICTURE_TYPE,
                    force_key ? AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_IDR
                              : AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_NONE);
        surface_bool(surface, AMF_VIDEO_ENCODER_HEVC_INSERT_HEADER, force_key);
    } else {
        surface_int(surface, AMF_VIDEO_ENCODER_FORCE_PICTURE_TYPE,
                    force_key ? AMF_VIDEO_ENCODER_PICTURE_TYPE_IDR
                              : AMF_VIDEO_ENCODER_PICTURE_TYPE_NONE);
        surface_bool(surface, AMF_VIDEO_ENCODER_INSERT_SPS, force_key);
        surface_bool(surface, AMF_VIDEO_ENCODER_INSERT_PPS, force_key);
    }
    if (e->ltr && mark >= 0)
        surface_int(surface,
                    e->av1    ? AMF_VIDEO_ENCODER_AV1_MARK_CURRENT_WITH_LTR_INDEX
                    : e->hevc ? AMF_VIDEO_ENCODER_HEVC_MARK_CURRENT_WITH_LTR_INDEX
                              : AMF_VIDEO_ENCODER_MARK_CURRENT_WITH_LTR_INDEX,
                    mark);
    if (e->ltr && refer && !force_key)
        surface_int(surface,
                    e->av1    ? AMF_VIDEO_ENCODER_AV1_FORCE_LTR_REFERENCE_BITFIELD
                    : e->hevc ? AMF_VIDEO_ENCODER_HEVC_FORCE_LTR_REFERENCE_BITFIELD
                              : AMF_VIDEO_ENCODER_FORCE_LTR_REFERENCE_BITFIELD,
                    refer);
    // How coarsely the frame was coded, from runtimes that report it.
    surface_bool(surface,
                 e->av1    ? AMF_VIDEO_ENCODER_AV1_STATISTICS_FEEDBACK
                 : e->hevc ? AMF_VIDEO_ENCODER_HEVC_STATISTICS_FEEDBACK
                           : AMF_VIDEO_ENCODER_STATISTICS_FEEDBACK,
                 1);
    surface->pVtbl->SetPts(surface, (amf_pts)(e->frames++ * 10000000ull /
                                              (uint64_t)(e->fps > 0 ? e->fps : 60)));
    r = e->encoder->pVtbl->SubmitInput(e->encoder, (AMFData *)surface);
    // A wrapper kept for its slot is released at close.
    if (!kept) surface->pVtbl->Release(surface);
    if (r != AMF_OK) {
        set_err(err, errlen, "the AMF encoder would not take a frame (AMF result %d)", r);
        return -1;
    }

    // One frame in, one frame out: the frame just given is waited for.
    AMFData *data = NULL;
    ULONGLONG deadline = GetTickCount64() + 1000;
    for (;;) {
        r = e->encoder->pVtbl->QueryOutput(e->encoder, &data);
        if (r == AMF_OK && data) break;
        if (r != AMF_OK && r != AMF_REPEAT && r != AMF_NEED_MORE_INPUT) {
            set_err(err, errlen, "the AMF encoder failed on a frame (AMF result %d)", r);
            return -1;
        }
        if (GetTickCount64() > deadline) {
            set_err(err, errlen,
                    "the AMF encoder returned nothing for a frame in a second (AMF result %d): "
                    "it is holding frames back",
                    r);
            return -1;
        }
        if (!e->waits) pause_briefly(e);
    }

    AMFBuffer *buffer = NULL;
    AMFGuid iid = IID_AMFBuffer();
    r = data->pVtbl->QueryInterface(data, &iid, (void **)&buffer);
    data->pVtbl->Release(data);
    if (r != AMF_OK || !buffer) {
        set_err(err, errlen, "the AMF encoder's output is not a buffer (AMF result %d)", r);
        return -1;
    }
    size_t n = buffer->pVtbl->GetSize(buffer);
    const void *bytes = buffer->pVtbl->GetNative(buffer);
    if (n > e->out_cap) {
        uint8_t *grown = realloc(e->out, n + n / 2);
        if (!grown) {
            buffer->pVtbl->Release(buffer);
            set_err(err, errlen, "out of memory");
            return -1;
        }
        e->out = grown;
        e->out_cap = n + n / 2;
    }
    if (n && bytes) memcpy(e->out, bytes, n);

    AMFVariantStruct v;
    AMFVariantInit(&v);
    *keyframe = 0;
    if (buffer->pVtbl->GetProperty(buffer,
                                   e->av1    ? AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE
                                   : e->hevc ? AMF_VIDEO_ENCODER_HEVC_OUTPUT_DATA_TYPE
                                             : AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE,
                                   &v) == AMF_OK &&
        v.type == AMF_VARIANT_INT64) {
        *keyframe = e->av1    ? v.int64Value == AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_KEY
                    : e->hevc ? v.int64Value == AMF_VIDEO_ENCODER_HEVC_OUTPUT_DATA_TYPE_IDR
                              : v.int64Value == AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE_IDR;
    }
    AMFVariantInit(&v);
    *qp = -1;
    if (buffer->pVtbl->GetProperty(buffer,
                                   e->av1    ? AMF_VIDEO_ENCODER_AV1_STATISTIC_AVERAGE_Q_INDEX
                                   : e->hevc ? AMF_VIDEO_ENCODER_HEVC_STATISTIC_AVERAGE_QP
                                             : AMF_VIDEO_ENCODER_STATISTIC_AVERAGE_QP,
                                   &v) == AMF_OK &&
        v.type == AMF_VARIANT_INT64) {
        *qp = (int)v.int64Value;
    }
    AMFVariantInit(&v);
    *marked = -1;
    if (buffer->pVtbl->GetProperty(buffer,
                                   e->av1    ? AMF_VIDEO_ENCODER_AV1_OUTPUT_MARKED_LTR_INDEX
                                   : e->hevc ? AMF_VIDEO_ENCODER_HEVC_OUTPUT_MARKED_LTR_INDEX
                                             : AMF_VIDEO_ENCODER_OUTPUT_MARKED_LTR_INDEX,
                                   &v) == AMF_OK &&
        v.type == AMF_VARIANT_INT64) {
        *marked = (int)v.int64Value;
    }
    AMFVariantInit(&v);
    *referred = -1;
    if (buffer->pVtbl->GetProperty(
            buffer,
            e->av1    ? AMF_VIDEO_ENCODER_AV1_OUTPUT_REFERENCED_LTR_INDEX_BITFIELD
            : e->hevc ? AMF_VIDEO_ENCODER_HEVC_OUTPUT_REFERENCED_LTR_INDEX_BITFIELD
                      : AMF_VIDEO_ENCODER_OUTPUT_REFERENCED_LTR_INDEX_BITFIELD,
            &v) == AMF_OK &&
        v.type == AMF_VARIANT_INT64) {
        *referred = v.int64Value;
    }
    buffer->pVtbl->Release(buffer);
    *out = e->out;
    *out_len = n;
    return 0;
}

// Changes the target bitrate without a keyframe: the rate properties are
// ones AMF lets change while it runs.
int pace_amf_set_bitrate(struct pace_amf *e, int bitrate_kbps, char *err, size_t errlen) {
    AMF_RESULT r = set_rate(e, bitrate_kbps);
    if (r != AMF_OK) {
        set_err(err, errlen, "the AMF encoder refused a new bitrate (AMF result %d)", r);
        return -1;
    }
    return 0;
}

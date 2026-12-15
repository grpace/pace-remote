// Thin wrapper over Cisco's OpenH264 encoder for low-latency H.264 in
// software. It holds no policy: the caller picks size, rate, threads and
// when to force a keyframe, and converts pixels to I420 itself.
//
// The library is Cisco's prebuilt binary, opened at run time: that binary
// is what carries Cisco's H.264 patent license, so OpenH264 is never built
// into this program. Which file that is, is not decided here either: the
// caller names one file by its full path, after deciding that Cisco
// distributed it (src/codec.rs), and nothing is ever searched for by name.
//
// Portable C: it builds with GCC, Clang and MSVC. Only library loading
// differs by platform.

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
typedef HMODULE lib_handle;
// `path` is UTF-8. The file itself is the one named; what it depends on is
// looked for in the program's own folder and System32 only, never the
// current directory or PATH.
static lib_handle lib_open(const char *path) {
    wchar_t wide[1024];
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, wide,
                             (int)(sizeof wide / sizeof wide[0])))
        return NULL;
    return LoadLibraryExW(wide, NULL,
                          LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
}
static void *lib_sym(lib_handle lib, const char *name) {
    // A function pointer travels as a data pointer here; Windows and every
    // compiler targeting it give both the same size and representation.
    FARPROC f = GetProcAddress(lib, name);
    void *p;
    memcpy(&p, &f, sizeof p);
    return p;
}
static void lib_close(lib_handle lib) { FreeLibrary(lib); }
#else
#include <dlfcn.h>
typedef void *lib_handle;
// A name with a slash in it is opened as that file and nothing else.
static lib_handle lib_open(const char *path) {
    return strchr(path, '/') ? dlopen(path, RTLD_NOW | RTLD_LOCAL) : NULL;
}
static void *lib_sym(lib_handle lib, const char *name) { return dlsym(lib, name); }
static void lib_close(lib_handle lib) { dlclose(lib); }
#endif

#include "codec_api.h"
#include "codec_ver.h"

// The newest release whose structures are the ones in these headers.
// OpenH264 renames its library when they change (2.6 made it
// libopenh264.so.8), and 2.7 kept the name; both were run. A later one is
// refused until it has been.
#define NEWEST_MINOR 7

typedef int (*create_fn)(ISVCEncoder **);
typedef void (*destroy_fn)(ISVCEncoder *);
typedef void (*version_fn)(OpenH264Version *);

struct pace_oh264 {
    lib_handle lib;
    destroy_fn destroy;
    ISVCEncoder *enc;
    int initialized;
    OpenH264Version version;
    int width, height, fps;
    int bitrate_bps;
    uint64_t frames_in;

    SFrameBSInfo info; // large; kept here rather than on the stack
    uint8_t *out;
    size_t out_cap;
};

// kbit/s to bit/s, worked in 64 bits and held to what an int carries.
static int kbps_to_bps(int kbps) {
    int64_t bps = (int64_t)kbps * 1000;
    if (bps < 1000) return 1000;
    if (bps > INT32_MAX) return INT32_MAX;
    return (int)bps;
}

static void set_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || errlen == 0) return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(err, errlen, fmt, ap);
    va_end(ap);
}

void pace_oh264_close(struct pace_oh264 *e) {
    if (!e) return;
    if (e->enc) {
        if (e->initialized) (*e->enc)->Uninitialize(e->enc);
        e->destroy(e->enc);
    }
    if (e->lib) lib_close(e->lib);
    free(e->out);
    free(e);
}

// Opens the one library the caller named. On failure says what is wrong
// with it; the caller says which file that was.
static int load_library(struct pace_oh264 *e, const char *path, char *err, size_t errlen) {
    lib_handle lib = path ? lib_open(path) : NULL;
    if (!lib) {
        set_err(err, errlen, "it could not be loaded");
        return -1;
    }
    version_fn get_version = (version_fn)lib_sym(lib, "WelsGetCodecVersionEx");
    create_fn create = (create_fn)lib_sym(lib, "WelsCreateSVCEncoder");
    destroy_fn destroy = (destroy_fn)lib_sym(lib, "WelsDestroySVCEncoder");
    if (!get_version || !create || !destroy) {
        set_err(err, errlen, "it is missing expected functions");
        lib_close(lib);
        return -1;
    }
    OpenH264Version v = {0};
    get_version(&v);
    if (v.uMajor != OPENH264_MAJOR || v.uMinor < OPENH264_MINOR || v.uMinor > NEWEST_MINOR) {
        // The structures passed to the encoder change between versions, so
        // one outside the range that was run would be read wrongly.
        set_err(err, errlen, "it is OpenH264 %u.%u.%u, and %d.%d to %d.%d is needed", v.uMajor,
                v.uMinor, v.uRevision, OPENH264_MAJOR, OPENH264_MINOR, OPENH264_MAJOR,
                NEWEST_MINOR);
        lib_close(lib);
        return -1;
    }
    e->lib = lib;
    e->destroy = destroy;
    e->version = v;
    if (create(&e->enc) != 0 || !e->enc) {
        e->enc = NULL;
        set_err(err, errlen, "OpenH264 %u.%u.%u could not create an encoder", v.uMajor, v.uMinor,
                v.uRevision);
        return -1;
    }
    return 0;
}

// `library` is the full path of the OpenH264 library to use, as UTF-8.
// `threads` is how many threads the encoder may use (OpenH264 caps it at
// 4) and `slices` how many slices each picture is cut into, at least
// `threads` so every thread has one to work on.
struct pace_oh264 *pace_oh264_open(const char *library, int width, int height, int fps,
                                     int bitrate_kbps, int threads, int slices, int ltr,
                                     char *err, size_t errlen) {
    struct pace_oh264 *e = calloc(1, sizeof *e);
    if (!e) {
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    e->width = width;
    e->height = height;
    e->fps = fps > 0 ? fps : 60;
    e->bitrate_bps = kbps_to_bps(bitrate_kbps);
    if (load_library(e, library, err, errlen) != 0) goto fail;

    SEncParamExt p;
    memset(&p, 0, sizeof p);
    if ((*e->enc)->GetDefaultParams(e->enc, &p) != cmResultSuccess) {
        set_err(err, errlen, "OpenH264 would not give its default settings");
        goto fail;
    }
    // Real-time camera usage, not screen content. Screen-content mode
    // forces scene-change detection on and turns each detected change
    // into a keyframe nobody asked for, and its analysis of every frame
    // cost 6 ms even with nothing changed at 1080p, 15 to 19 ms with full
    // motion (camera mode: about 1 and 2 to 3 ms). See docs/performance.md.
    p.iUsageType = CAMERA_VIDEO_REAL_TIME;
    p.bEnableSceneChangeDetect = false;
    p.iPicWidth = width;
    p.iPicHeight = height;
    p.iTargetBitrate = e->bitrate_bps;
    p.iMaxBitrate = e->bitrate_bps;
    p.iRCMode = RC_BITRATE_MODE;
    p.fMaxFrameRate = (float)e->fps;
    // A late frame is better than a skipped one: a skipped frame leaves a
    // change off the screen until something else changes.
    p.bEnableFrameSkip = false;
    p.iTemporalLayerNum = 1;
    p.iSpatialLayerNum = 1;
    // No periodic keyframes: only when the viewer asks.
    p.uiIntraPeriod = 0;
    // The same parameter set ids every time, repeated before each keyframe.
    p.eSpsPpsIdStrategy = CONSTANT_ID;
    p.bPrefixNalAddingCtrl = false;
    // Long-term references, for recovery frames: the encoder marks one
    // every quarter of a second or so, uses one only once the caller says
    // every viewer decoded it (pace_oh264_ltr_decoded), and refers back
    // to one when asked (pace_oh264_ltr_recover).
    p.bEnableLongTermReference = ltr ? true : false;
    p.iLTRRefNum = ltr ? 2 : 0;
    p.iLtrMarkPeriod = ltr ? (unsigned)(e->fps / 4 > 4 ? e->fps / 4 : 4) : 30;
    p.bIsLosslessLink = false;
    p.iComplexityMode = LOW_COMPLEXITY;
    p.iMultipleThreadIdc = (unsigned short)(threads > 0 ? threads : 1);
    p.bUseLoadBalancing = true;
    p.iEntropyCodingModeFlag = 0; // CAVLC: cheaper to encode and to decode
    p.bEnableDenoise = false;
    // Pre-analysis for camera video. Measured slower by 0.5 to 1 ms a
    // frame, for nothing a desktop needs.
    p.bEnableAdaptiveQuant = false;
    p.bEnableBackgroundDetection = false;

    SSpatialLayerConfig *layer = &p.sSpatialLayers[0];
    layer->iVideoWidth = width;
    layer->iVideoHeight = height;
    layer->fFrameRate = (float)e->fps;
    layer->iSpatialBitrate = e->bitrate_bps;
    layer->iMaxSpatialBitrate = e->bitrate_bps;
    layer->sSliceArgument.uiSliceMode = slices > 1 ? SM_FIXEDSLCNUM_SLICE : SM_SINGLE_SLICE;
    layer->sSliceArgument.uiSliceNum = (unsigned)(slices > 1 ? slices : 1);
    // Say which RGB-to-YUV matrix was used, so the viewer inverts the same
    // one: BT.709, limited range, as the NVENC path declares.
    layer->bVideoSignalTypePresent = true;
    layer->uiVideoFormat = VF_UNDEF;
    layer->bFullRange = false;
    layer->bColorDescriptionPresent = true;
    layer->uiColorPrimaries = CP_BT709;
    layer->uiTransferCharacteristics = TRC_BT709;
    layer->uiColorMatrix = CM_BT709;

    // Errors only: its warnings would print from inside the frame path,
    // and one of them is about frame skipping being off, which is meant.
    int level = WELS_LOG_ERROR;
    (*e->enc)->SetOption(e->enc, ENCODER_OPTION_TRACE_LEVEL, &level);
    int rc = (*e->enc)->InitializeExt(e->enc, &p);
    if (rc != cmResultSuccess) {
        set_err(err, errlen, "OpenH264 rejected %dx%d at %d fps (error %d)", width, height, e->fps,
                rc);
        goto fail;
    }
    e->initialized = 1;
    int format = videoFormatI420;
    (*e->enc)->SetOption(e->enc, ENCODER_OPTION_DATAFORMAT, &format);
    return e;

fail:
    pace_oh264_close(e);
    return NULL;
}

// The library's version, as found at open.
void pace_oh264_version(const struct pace_oh264 *e, unsigned *major, unsigned *minor,
                         unsigned *revision) {
    *major = e->version.uMajor;
    *minor = e->version.uMinor;
    *revision = e->version.uRevision;
}

// Encodes one I420 picture. On success returns 0; *out points at Annex B
// H.264 that stays valid until the next call on this encoder. *out_len is
// 0 if the encoder skipped the frame.
int pace_oh264_encode(struct pace_oh264 *e, const uint8_t *y, int y_stride, const uint8_t *u,
                       const uint8_t *v, int c_stride, int force_key, const uint8_t **out,
                       size_t *out_len, int *keyframe, char *err, size_t errlen) {
    SSourcePicture pic;
    memset(&pic, 0, sizeof pic);
    pic.iColorFormat = videoFormatI420;
    pic.iPicWidth = e->width;
    pic.iPicHeight = e->height;
    pic.iStride[0] = y_stride;
    pic.iStride[1] = c_stride;
    pic.iStride[2] = c_stride;
    // The encoder reads the planes and never writes them.
    pic.pData[0] = (unsigned char *)(uintptr_t)y;
    pic.pData[1] = (unsigned char *)(uintptr_t)u;
    pic.pData[2] = (unsigned char *)(uintptr_t)v;
    // Timestamps on the nominal cadence: rate control then budgets every
    // frame the same, however irregularly frames arrive.
    pic.uiTimeStamp = (long long)(e->frames_in * 1000u / (uint64_t)e->fps);
    e->frames_in++;

    if (force_key && (*e->enc)->ForceIntraFrame(e->enc, true) != cmResultSuccess) {
        set_err(err, errlen, "OpenH264 would not start a keyframe");
        return -1;
    }
    memset(&e->info, 0, sizeof e->info);
    int rc = (*e->enc)->EncodeFrame(e->enc, &pic, &e->info);
    if (rc != cmResultSuccess) {
        set_err(err, errlen, "OpenH264 encode failed (error %d)", rc);
        return -1;
    }

    size_t n = 0;
    for (int i = 0; i < e->info.iLayerNum; i++) {
        const SLayerBSInfo *layer = &e->info.sLayerInfo[i];
        for (int k = 0; k < layer->iNalCount; k++) n += (size_t)layer->pNalLengthInByte[k];
    }
    if (n > e->out_cap) {
        uint8_t *grown = realloc(e->out, n + n / 2);
        if (!grown) {
            set_err(err, errlen, "out of memory");
            return -1;
        }
        e->out = grown;
        e->out_cap = n + n / 2;
    }
    // Each layer's NAL units sit back to back, with start codes, in its
    // buffer: parameter sets in one layer, the picture in the next.
    size_t at = 0;
    for (int i = 0; i < e->info.iLayerNum; i++) {
        const SLayerBSInfo *layer = &e->info.sLayerInfo[i];
        size_t len = 0;
        for (int k = 0; k < layer->iNalCount; k++) len += (size_t)layer->pNalLengthInByte[k];
        memcpy(e->out + at, layer->pBsBuf, len);
        at += len;
    }
    *out = e->out;
    *out_len = n;
    *keyframe = e->info.eFrameType == videoFrameTypeIDR;
    return 0;
}

// Every viewer decoded the long-term reference marked with frame number
// `frame_num` since the IDR numbered `idr_pic_id`: the encoder may refer
// back to it. Returns OpenH264's answer, 0 when it took it.
int pace_oh264_ltr_decoded(struct pace_oh264 *e, unsigned idr_pic_id, int frame_num) {
    SLTRMarkingFeedback feedback;
    memset(&feedback, 0, sizeof feedback);
    feedback.uiFeedbackType = LTR_MARKING_SUCCESS;
    feedback.uiIDRPicId = idr_pic_id;
    feedback.iLTRFrameNum = frame_num;
    feedback.iLayerId = 0;
    return (*e->enc)->SetOption(e->enc, ENCODER_LTR_MARKING_FEEDBACK, &feedback);
}

// A viewer decoded every frame up to the one numbered `last_correct` and
// none from `current` on: the next frame refers back to a long-term
// reference from before them that every viewer has, or is an IDR. Returns
// OpenH264's answer, 0 when it took it.
int pace_oh264_ltr_recover(struct pace_oh264 *e, unsigned idr_pic_id, int last_correct,
                            int current) {
    SLTRRecoverRequest request;
    memset(&request, 0, sizeof request);
    request.uiFeedbackType = LTR_RECOVERY_REQUEST;
    request.uiIDRPicId = idr_pic_id;
    request.iLastCorrectFrameNum = last_correct;
    request.iCurrentFrameNum = current;
    request.iLayerId = 0;
    return (*e->enc)->SetOption(e->enc, ENCODER_LTR_RECOVERY_REQUEST, &request);
}

static int set_rate(struct pace_oh264 *e, ENCODER_OPTION option, LAYER_NUM layer, int bps) {
    SBitrateInfo info;
    memset(&info, 0, sizeof info);
    info.iLayer = layer;
    info.iBitrate = bps;
    return (*e->enc)->SetOption(e->enc, option, &info);
}

// The ceiling is checked against the one layer's own, so both are set.
static int set_ceiling(struct pace_oh264 *e, int bps) {
    int rc = set_rate(e, ENCODER_OPTION_MAX_BITRATE, SPATIAL_LAYER_0, bps);
    if (rc == cmResultSuccess) rc = set_rate(e, ENCODER_OPTION_MAX_BITRATE, SPATIAL_LAYER_ALL, bps);
    return rc;
}

// Changes the target bitrate without a keyframe. The ceiling moves first
// when raising and last when lowering, so the target never exceeds it.
int pace_oh264_set_bitrate(struct pace_oh264 *e, int bitrate_kbps, char *err, size_t errlen) {
    int bps = kbps_to_bps(bitrate_kbps);
    int rc;
    if (bps > e->bitrate_bps) {
        rc = set_ceiling(e, bps);
        if (rc == cmResultSuccess) rc = set_rate(e, ENCODER_OPTION_BITRATE, SPATIAL_LAYER_ALL, bps);
    } else {
        rc = set_rate(e, ENCODER_OPTION_BITRATE, SPATIAL_LAYER_ALL, bps);
        if (rc == cmResultSuccess) rc = set_ceiling(e, bps);
    }
    if (rc != cmResultSuccess) {
        set_err(err, errlen, "OpenH264 bitrate change failed (error %d)", rc);
        return -1;
    }
    e->bitrate_bps = bps;
    return 0;
}

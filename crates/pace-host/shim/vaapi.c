// Thin wrapper over VA-API (libva) for H.264 and HEVC encoding on AMD and
// Intel GPUs on Linux. It holds no policy: the caller (src/encode/vaapi.rs)
// decides every value of the stream, writes the headers the driver asks
// the application for, and keeps count of frames. This file moves those
// values into libva's structures, keeps the surfaces, and hands back the
// coded bytes.
//
// libva is opened at run time (libva.so.2 and libva-drm.so.2), so this
// builds and links on machines without it and fails cleanly in
// pace_va_open(). Only its headers (MIT, third_party/libva) are compiled
// in.
//
// A screen the capture keeps on the GPU (a DMA-BUF of BGRX or BGRA) is
// taken as it is: imported as a surface of the driver's (cached for the
// stream's set of buffers), and the GPU's video processor converts it to
// NV12, scaled to the picture's size, in the surface the encoder reads
// (pace_va_dmabuf_convert()). Nothing is read back to system memory.

#include <dlfcn.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include <va/va.h>
#include <va/va_drm.h>
#include <va/va_drmcommon.h>
#include <va/va_enc_av1.h>
#include <va/va_vpp.h>

// libva's functions, looked up once per display.
struct va_api {
    void *lib, *lib_drm;
    VADisplay (*GetDisplayDRM)(int);
    VAStatus (*Initialize)(VADisplay, int *, int *);
    VAStatus (*Terminate)(VADisplay);
    const char *(*ErrorStr)(VAStatus);
    const char *(*QueryVendorString)(VADisplay);
    VAMessageCallback (*SetErrorCallback)(VADisplay, VAMessageCallback, void *);
    VAMessageCallback (*SetInfoCallback)(VADisplay, VAMessageCallback, void *);
    int (*MaxNumProfiles)(VADisplay);
    int (*MaxNumEntrypoints)(VADisplay);
    VAStatus (*QueryConfigProfiles)(VADisplay, VAProfile *, int *);
    VAStatus (*QueryConfigEntrypoints)(VADisplay, VAProfile, VAEntrypoint *, int *);
    VAStatus (*GetConfigAttributes)(VADisplay, VAProfile, VAEntrypoint, VAConfigAttrib *, int);
    VAStatus (*CreateConfig)(VADisplay, VAProfile, VAEntrypoint, VAConfigAttrib *, int,
                             VAConfigID *);
    VAStatus (*DestroyConfig)(VADisplay, VAConfigID);
    VAStatus (*CreateSurfaces)(VADisplay, unsigned, unsigned, unsigned, VASurfaceID *, unsigned,
                               VASurfaceAttrib *, unsigned);
    VAStatus (*DestroySurfaces)(VADisplay, VASurfaceID *, int);
    VAStatus (*CreateContext)(VADisplay, VAConfigID, int, int, int, VASurfaceID *, int,
                              VAContextID *);
    VAStatus (*DestroyContext)(VADisplay, VAContextID);
    VAStatus (*CreateBuffer)(VADisplay, VAContextID, VABufferType, unsigned, unsigned, void *,
                             VABufferID *);
    VAStatus (*DestroyBuffer)(VADisplay, VABufferID);
    VAStatus (*MapBuffer)(VADisplay, VABufferID, void **);
    VAStatus (*UnmapBuffer)(VADisplay, VABufferID);
    VAStatus (*BeginPicture)(VADisplay, VAContextID, VASurfaceID);
    VAStatus (*RenderPicture)(VADisplay, VAContextID, VABufferID *, int);
    VAStatus (*EndPicture)(VADisplay, VAContextID);
    VAStatus (*SyncSurface)(VADisplay, VASurfaceID);
    VAStatus (*DeriveImage)(VADisplay, VASurfaceID, VAImage *);
    VAStatus (*CreateImage)(VADisplay, VAImageFormat *, int, int, VAImage *);
    VAStatus (*DestroyImage)(VADisplay, VAImageID);
    VAStatus (*PutImage)(VADisplay, VASurfaceID, VAImageID, int, int, unsigned, unsigned, int,
                         int, unsigned, unsigned);
};

struct pace_va {
    struct va_api va;
    int fd;
    VADisplay dpy;
    int initialized;
    char vendor[160];
    char last_error[200]; // the driver's own last complaint, when it made one
    // What libva said while it looked for a driver: which files it tried.
    // That is the whole explanation when none loads.
    char looked[400];
};

// What a driver says about encoding one codec. Filled by pace_va_caps().
struct pace_va_caps {
    int32_t profile;         // the VAProfile to use
    int32_t entrypoint;      // VAEntrypointEncSliceLP where there is one, else EncSlice
    uint32_t rate_control;   // VA_RC_* bits
    uint32_t packed_headers; // VA_ENC_PACKED_HEADER_* bits the driver takes; 0 for none
    uint32_t max_ref_frames; // list 0, or 0 when the driver does not say
    uint32_t max_width, max_height; // 0 when the driver does not say
    uint32_t quality_range;  // VAConfigAttribEncQualityRange: >1 means configurable speed/quality
    // HEVC only: whether the driver described its hardware's tools and
    // block sizes (VAConfigAttribEncHEVCFeatures and ...BlockSizes), which
    // the headers must repeat exactly.
    uint8_t hevc_described;
    // Each tool: 0 not supported, 1 supported, 2 required.
    uint8_t separate_colour_planes, scaling_lists, amp, sao, pcm, temporal_mvp;
    uint8_t strong_intra_smoothing, dependent_slices, sign_data_hiding;
    uint8_t constrained_intra_pred, transform_skip, cu_qp_delta, weighted_prediction;
    uint8_t transquant_bypass, deblocking_filter_disable;
    // Block sizes, as base-2 logarithms: the coding tree block, the
    // smallest coding block, the largest and smallest transform block.
    uint8_t log2_ctb, log2_min_cb, log2_max_tb, log2_min_tb;
    uint8_t max_th_depth_inter, max_th_depth_intra;
    // AV1: which transform modes (bit 1 largest, bit 2 select), and the bytes
    // of a frame header's obu_size field; 0 where the driver does not say.
    uint8_t av1_tx_modes, av1_obu_size_bytes;
};

static void set_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || errlen == 0) return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(err, errlen, fmt, ap);
    va_end(ap);
}

static void on_error(void *user, const char *message) {
    struct pace_va *v = user;
    snprintf(v->last_error, sizeof v->last_error, "%s", message);
    size_t n = strlen(v->last_error);
    while (n > 0 && (v->last_error[n - 1] == '\n' || v->last_error[n - 1] == ' '))
        v->last_error[--n] = 0;
}

// Keeps what libva says while it starts, one remark after another.
static void on_looking(void *user, const char *message) {
    struct pace_va *v = user;
    size_t used = strlen(v->looked);
    if (used + 3 >= sizeof v->looked) return;
    snprintf(v->looked + used, sizeof v->looked - used, "%s%s", used ? "; " : "", message);
    for (char *c = v->looked + used; *c; c++)
        if (*c == '\n') *c = ' ';
    size_t n = strlen(v->looked);
    while (n > 0 && v->looked[n - 1] == ' ') v->looked[--n] = 0;
}

// "what failed: libva's words (the driver's own complaint)".
static void va_err(struct pace_va *v, char *err, size_t errlen, const char *what, VAStatus st) {
    if (v->last_error[0])
        set_err(err, errlen, "%s: %s (%s)", what, v->va.ErrorStr(st), v->last_error);
    else
        set_err(err, errlen, "%s: %s", what, v->va.ErrorStr(st));
    v->last_error[0] = 0;
}

void pace_va_close(struct pace_va *v) {
    if (!v) return;
    if (v->initialized) v->va.Terminate(v->dpy);
    if (v->fd >= 0) close(v->fd);
    if (v->va.lib_drm) dlclose(v->va.lib_drm);
    if (v->va.lib) dlclose(v->va.lib);
    free(v);
}

#define SYM(field, name)                                                                        \
    do {                                                                                        \
        *(void **)(&v->va.field) = dlsym(v->va.lib, name);                                      \
        if (!v->va.field) missing = name;                                                       \
    } while (0)

// Opens libva on one DRM render node, such as /dev/dri/renderD128. NULL
// with `err` filled when libva is not installed, the node cannot be
// opened, or no VA-API driver starts on it.
struct pace_va *pace_va_open(const char *node, char *err, size_t errlen) {
    struct pace_va *v = calloc(1, sizeof *v);
    if (!v) {
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    v->fd = -1;
    v->va.lib = dlopen("libva.so.2", RTLD_NOW | RTLD_LOCAL);
    v->va.lib_drm = dlopen("libva-drm.so.2", RTLD_NOW | RTLD_LOCAL);
    if (!v->va.lib || !v->va.lib_drm) {
        set_err(err, errlen, "libva is not installed (%s was not found)",
                v->va.lib ? "libva-drm.so.2" : "libva.so.2");
        goto fail;
    }
    const char *missing = NULL;
    *(void **)(&v->va.GetDisplayDRM) = dlsym(v->va.lib_drm, "vaGetDisplayDRM");
    if (!v->va.GetDisplayDRM) missing = "vaGetDisplayDRM";
    SYM(Initialize, "vaInitialize");
    SYM(Terminate, "vaTerminate");
    SYM(ErrorStr, "vaErrorStr");
    SYM(QueryVendorString, "vaQueryVendorString");
    SYM(SetErrorCallback, "vaSetErrorCallback");
    SYM(SetInfoCallback, "vaSetInfoCallback");
    SYM(MaxNumProfiles, "vaMaxNumProfiles");
    SYM(MaxNumEntrypoints, "vaMaxNumEntrypoints");
    SYM(QueryConfigProfiles, "vaQueryConfigProfiles");
    SYM(QueryConfigEntrypoints, "vaQueryConfigEntrypoints");
    SYM(GetConfigAttributes, "vaGetConfigAttributes");
    SYM(CreateConfig, "vaCreateConfig");
    SYM(DestroyConfig, "vaDestroyConfig");
    SYM(CreateSurfaces, "vaCreateSurfaces");
    SYM(DestroySurfaces, "vaDestroySurfaces");
    SYM(CreateContext, "vaCreateContext");
    SYM(DestroyContext, "vaDestroyContext");
    SYM(CreateBuffer, "vaCreateBuffer");
    SYM(DestroyBuffer, "vaDestroyBuffer");
    SYM(MapBuffer, "vaMapBuffer");
    SYM(UnmapBuffer, "vaUnmapBuffer");
    SYM(BeginPicture, "vaBeginPicture");
    SYM(RenderPicture, "vaRenderPicture");
    SYM(EndPicture, "vaEndPicture");
    SYM(SyncSurface, "vaSyncSurface");
    SYM(DeriveImage, "vaDeriveImage");
    SYM(CreateImage, "vaCreateImage");
    SYM(DestroyImage, "vaDestroyImage");
    SYM(PutImage, "vaPutImage");
    if (missing) {
        set_err(err, errlen, "libva is missing %s: it is too old", missing);
        goto fail;
    }

    v->fd = open(node, O_RDWR | O_CLOEXEC);
    if (v->fd < 0) {
        set_err(err, errlen, "cannot open %s (is this user in the render or video group?)", node);
        goto fail;
    }
    v->dpy = v->va.GetDisplayDRM(v->fd);
    if (!v->dpy) {
        set_err(err, errlen, "libva would not use %s", node);
        goto fail;
    }
    // libva prints its progress to standard error unless told otherwise.
    // While it starts, its remarks are kept: they name the driver files it
    // looked for.
    v->va.SetInfoCallback(v->dpy, on_looking, v);
    v->va.SetErrorCallback(v->dpy, on_error, v);
    int major = 0, minor = 0;
    VAStatus st = v->va.Initialize(v->dpy, &major, &minor);
    v->va.SetInfoCallback(v->dpy, NULL, NULL);
    if (st != VA_STATUS_SUCCESS) {
        set_err(err, errlen, "no VA-API driver started for this GPU: %s%s%s%s%s",
                v->va.ErrorStr(st), v->last_error[0] ? " (" : "", v->last_error,
                v->last_error[0] ? ")" : "", v->looked[0] ? ". libva said: " : "");
        size_t used = strlen(err);
        if (v->looked[0] && used < errlen) snprintf(err + used, errlen - used, "%s", v->looked);
        goto fail;
    }
    v->initialized = 1;
    const char *vendor = v->va.QueryVendorString(v->dpy);
    snprintf(v->vendor, sizeof v->vendor, "%s", vendor ? vendor : "unknown driver");
    return v;

fail:
    pace_va_close(v);
    return NULL;
}

// The driver's own description, such as "Mesa Gallium driver 25.1.4 for
// AMD Radeon RX 6600" or "Intel iHD driver for Intel(R) Gen Graphics".
const char *pace_va_vendor(const struct pace_va *v) { return v->vendor; }

static uint32_t attrib(struct pace_va *v, VAProfile profile, VAEntrypoint entry,
                       VAConfigAttribType type) {
    VAConfigAttrib a = {.type = type, .value = VA_ATTRIB_NOT_SUPPORTED};
    if (v->va.GetConfigAttributes(v->dpy, profile, entry, &a, 1) != VA_STATUS_SUCCESS)
        return VA_ATTRIB_NOT_SUPPORTED;
    return a.value;
}

// Looks for an encoder of `profile`: the low-power entrypoint first (the
// only one newer Intel GPUs have), then the ordinary one.
static int find_encoder(struct pace_va *v, VAProfile profile, VAEntrypoint *entry) {
    int n = v->va.MaxNumEntrypoints(v->dpy);
    if (n <= 0) return 0;
    VAEntrypoint *list = calloc((size_t)n, sizeof *list);
    if (!list) return 0;
    int count = 0, found = 0;
    if (v->va.QueryConfigEntrypoints(v->dpy, profile, list, &count) == VA_STATUS_SUCCESS) {
        for (int i = 0; i < count && i < n; i++) {
            if (list[i] == VAEntrypointEncSliceLP) {
                *entry = list[i];
                found = 1;
                break;
            }
            if (list[i] == VAEntrypointEncSlice && !found) {
                *entry = list[i];
                found = 1;
            }
        }
    }
    free(list);
    return found;
}

// What the driver encodes for `codec`: 0 H.264, 1 HEVC Main, 2 AV1 Main,
// 3 HEVC Main 4:4:4 (8-bit; Intel's from Ice Lake on). Returns 0 with
// `out` filled, or -1 when it has no encoder for it.
int pace_va_caps(struct pace_va *v, int codec, struct pace_va_caps *out) {
    static const VAProfile h264[] = {VAProfileH264High, VAProfileH264Main,
                                     VAProfileH264ConstrainedBaseline};
    static const VAProfile h265[] = {VAProfileHEVCMain};
    static const VAProfile av1[] = {VAProfileAV1Profile0};
    static const VAProfile h265_444[] = {VAProfileHEVCMain444};
    int hevc = codec == 1 || codec == 3;
    const VAProfile *wanted = codec == 3 ? h265_444 : codec == 2 ? av1 : hevc ? h265 : h264;
    uint32_t chroma = codec == 3 ? VA_RT_FORMAT_YUV444 : VA_RT_FORMAT_YUV420;
    int wanted_n = codec == 0 ? 3 : 1;
    v->last_error[0] = 0;
    for (int i = 0; i < wanted_n; i++) {
        VAEntrypoint entry;
        if (!find_encoder(v, wanted[i], &entry)) continue;
        uint32_t rt = attrib(v, wanted[i], entry, VAConfigAttribRTFormat);
        if (rt == VA_ATTRIB_NOT_SUPPORTED || !(rt & chroma)) continue;
        memset(out, 0, sizeof *out);
        out->profile = wanted[i];
        out->entrypoint = (int32_t)entry;
        uint32_t rc = attrib(v, wanted[i], entry, VAConfigAttribRateControl);
        out->rate_control = rc == VA_ATTRIB_NOT_SUPPORTED ? 0 : rc;
        uint32_t packed = attrib(v, wanted[i], entry, VAConfigAttribEncPackedHeaders);
        out->packed_headers = packed == VA_ATTRIB_NOT_SUPPORTED ? 0 : packed;
        uint32_t refs = attrib(v, wanted[i], entry, VAConfigAttribEncMaxRefFrames);
        out->max_ref_frames = refs == VA_ATTRIB_NOT_SUPPORTED ? 0 : (refs & 0xffff);
        uint32_t tools = attrib(v, wanted[i], entry, VAConfigAttribEncHEVCFeatures);
        uint32_t sizes = attrib(v, wanted[i], entry, VAConfigAttribEncHEVCBlockSizes);
        if (hevc && tools != VA_ATTRIB_NOT_SUPPORTED && sizes != VA_ATTRIB_NOT_SUPPORTED) {
            VAConfigAttribValEncHEVCFeatures t = {.value = tools};
            VAConfigAttribValEncHEVCBlockSizes b = {.value = sizes};
            out->hevc_described = 1;
            out->separate_colour_planes = t.bits.separate_colour_planes;
            out->scaling_lists = t.bits.scaling_lists;
            out->amp = t.bits.amp;
            out->sao = t.bits.sao;
            out->pcm = t.bits.pcm;
            out->temporal_mvp = t.bits.temporal_mvp;
            out->strong_intra_smoothing = t.bits.strong_intra_smoothing;
            out->dependent_slices = t.bits.dependent_slices;
            out->sign_data_hiding = t.bits.sign_data_hiding;
            out->constrained_intra_pred = t.bits.constrained_intra_pred;
            out->transform_skip = t.bits.transform_skip;
            out->cu_qp_delta = t.bits.cu_qp_delta;
            out->weighted_prediction = t.bits.weighted_prediction;
            out->transquant_bypass = t.bits.transquant_bypass;
            out->deblocking_filter_disable = t.bits.deblocking_filter_disable;
            out->log2_ctb = (uint8_t)(b.bits.log2_max_coding_tree_block_size_minus3 + 3);
            out->log2_min_cb = (uint8_t)(b.bits.log2_min_luma_coding_block_size_minus3 + 3);
            out->log2_max_tb = (uint8_t)(b.bits.log2_max_luma_transform_block_size_minus2 + 2);
            out->log2_min_tb = (uint8_t)(b.bits.log2_min_luma_transform_block_size_minus2 + 2);
            out->max_th_depth_inter = b.bits.max_max_transform_hierarchy_depth_inter;
            out->max_th_depth_intra = b.bits.max_max_transform_hierarchy_depth_intra;
        }
        if (codec == 2) {
            uint32_t ext = attrib(v, wanted[i], entry, VAConfigAttribEncAV1Ext2);
            if (ext != VA_ATTRIB_NOT_SUPPORTED) {
                VAConfigAttribValEncAV1Ext2 x = {.value = ext};
                out->av1_tx_modes = (uint8_t)x.bits.tx_mode_support;
                out->av1_obu_size_bytes = (uint8_t)(x.bits.obu_size_bytes_minus1 + 1);
            }
        }
        uint32_t w = attrib(v, wanted[i], entry, VAConfigAttribMaxPictureWidth);
        uint32_t h = attrib(v, wanted[i], entry, VAConfigAttribMaxPictureHeight);
        out->max_width = w == VA_ATTRIB_NOT_SUPPORTED ? 0 : w;
        out->max_height = h == VA_ATTRIB_NOT_SUPPORTED ? 0 : h;
        uint32_t qr = attrib(v, wanted[i], entry, VAConfigAttribEncQualityRange);
        out->quality_range = qr == VA_ATTRIB_NOT_SUPPORTED ? 0 : qr;
        return 0;
    }
    return -1;
}

// Maximum reconstructed surfaces kept in the DPB ring (up to 8 references + 1 current).
#define PACE_VA_MAX_RECON 9

// An encoder: its configuration, its surfaces (the picture to encode,
// and `recon_count` reconstructed surfaces in a DPB ring for prediction
// and reference-frame loss recovery), and the buffer coded frames come
// back in.
struct pace_va_enc {
    struct pace_va *v;
    VAConfigID config;
    VAContextID context;
    VASurfaceID input, recon[PACE_VA_MAX_RECON];
    int recon_count; // 2..=PACE_VA_MAX_RECON
    int surfaces;    // 1 + recon_count when allocated
    int current;     // AV1 2-slot toggle
    VABufferID coded;
    int width, height; // the coded size: what the surfaces are
    // 4:4:4 (HEVC Main 4:4:4): the surfaces are packed AYUV instead of
    // NV12, and the stream says chroma_format_idc 3.
    int chroma444;
    uint32_t fourcc;
    uint32_t packed;   // the packed headers this encoder was opened to be given
    // The input surface as system memory, when the driver cannot map the
    // surface itself: written by the caller, then copied in with vaPutImage.
    VAImage image;
    int image_kept, derived;
    uint8_t *out;
    size_t out_cap;
    // A larger picture the caller writes instead, which the video
    // processor scales into `input` (pace_va_scaler()).
    VAConfigID vpp_config;
    VAContextID vpp_context;
    VASurfaceID source;
    int source_width, source_height;
    // The capture's DMA-BUFs imported as surfaces, for its current set of
    // buffers (`serial`): PipeWire and the console's canvas reuse a few.
    struct imported {
        dev_t dev;
        ino_t ino;
        VASurfaceID surface;
    } imports[8];
    int n_imports;
    uint32_t imports_serial;
    int quality_refused;
};

static void drop_imports(struct pace_va_enc *e) {
    for (int i = 0; i < e->n_imports; i++)
        e->v->va.DestroySurfaces(e->v->dpy, &e->imports[i].surface, 1);
    e->n_imports = 0;
}

void pace_va_enc_close(struct pace_va_enc *e) {
    if (!e) return;
    struct pace_va *v = e->v;
    drop_imports(e);
    if (e->image_kept) v->va.DestroyImage(v->dpy, e->image.image_id);
    if (e->vpp_context != VA_INVALID_ID) v->va.DestroyContext(v->dpy, e->vpp_context);
    if (e->vpp_config != VA_INVALID_ID) v->va.DestroyConfig(v->dpy, e->vpp_config);
    if (e->source != VA_INVALID_SURFACE) v->va.DestroySurfaces(v->dpy, &e->source, 1);
    if (e->coded != VA_INVALID_ID) v->va.DestroyBuffer(v->dpy, e->coded);
    if (e->context != VA_INVALID_ID) v->va.DestroyContext(v->dpy, e->context);
    if (e->surfaces) {
        VASurfaceID all[1 + PACE_VA_MAX_RECON];
        all[0] = e->input;
        for (int i = 0; i < e->recon_count; i++) all[1 + i] = e->recon[i];
        v->va.DestroySurfaces(v->dpy, all, e->surfaces);
    }
    if (e->config != VA_INVALID_ID) v->va.DestroyConfig(v->dpy, e->config);
    free(e->out);
    free(e);
}

// Opens an encoder for pictures of `width` by `height` (the coded size,
// already rounded up to whole blocks by the caller), with rate control
// `rc_mode` (one VA_RC_* bit), `packed` (the VA_ENC_PACKED_HEADER_*
// bits the caller will supply with each frame), and `recon_count`
// reconstructed surfaces (2..=PACE_VA_MAX_RECON; falls back to 2 if the
// driver refuses a larger DPB pool).
struct pace_va_enc *pace_va_enc_open(struct pace_va *v, const struct pace_va_caps *caps,
                                       int width, int height, uint32_t rc_mode, uint32_t packed,
                                       int recon_count, char *err, size_t errlen) {
    struct pace_va_enc *e = calloc(1, sizeof *e);
    if (!e) {
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    e->v = v;
    e->config = e->context = e->coded = VA_INVALID_ID;
    e->vpp_config = e->vpp_context = VA_INVALID_ID;
    e->source = VA_INVALID_SURFACE;
    e->width = width;
    e->height = height;
    e->packed = packed;
    e->chroma444 = caps->profile == VAProfileHEVCMain444;
    e->fourcc = e->chroma444 ? VA_FOURCC_AYUV : VA_FOURCC_NV12;
    uint32_t rt = e->chroma444 ? VA_RT_FORMAT_YUV444 : VA_RT_FORMAT_YUV420;
    if (recon_count < 2) recon_count = 2;
    if (recon_count > PACE_VA_MAX_RECON) recon_count = PACE_VA_MAX_RECON;
    v->last_error[0] = 0;

    VAConfigAttrib attribs[3] = {
        {.type = VAConfigAttribRTFormat, .value = rt},
        {.type = VAConfigAttribRateControl, .value = rc_mode},
        {.type = VAConfigAttribEncPackedHeaders, .value = packed},
    };
    // A driver that takes no packed headers does not know the attribute.
    int n = caps->packed_headers ? 3 : 2;
    VAStatus st = v->va.CreateConfig(v->dpy, (VAProfile)caps->profile,
                                     (VAEntrypoint)caps->entrypoint, attribs, n, &e->config);
    if (st != VA_STATUS_SUCCESS) {
        e->config = VA_INVALID_ID;
        va_err(v, err, errlen, "the driver refused the encoder's configuration", st);
        goto fail;
    }

    VASurfaceID all[1 + PACE_VA_MAX_RECON];
    VASurfaceAttrib format = {.type = VASurfaceAttribPixelFormat,
                              .flags = VA_SURFACE_ATTRIB_SETTABLE,
                              .value = {.type = VAGenericValueTypeInteger,
                                        .value = {.i = (int)e->fourcc}}};
    st = v->va.CreateSurfaces(v->dpy, rt, (unsigned)width, (unsigned)height, all,
                              (unsigned)(1 + recon_count), &format, 1);
    if (st != VA_STATUS_SUCCESS && recon_count > 2) {
        recon_count = 2;
        st = v->va.CreateSurfaces(v->dpy, rt, (unsigned)width, (unsigned)height, all, 3, &format,
                                  1);
    }
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen,
               e->chroma444 ? "the driver would not make AYUV surfaces of this size"
                            : "the driver would not make NV12 surfaces of this size",
               st);
        goto fail;
    }
    e->input = all[0];
    e->recon_count = recon_count;
    for (int i = 0; i < recon_count; i++) e->recon[i] = all[1 + i];
    e->surfaces = 1 + recon_count;

    st = v->va.CreateContext(v->dpy, e->config, width, height, VA_PROGRESSIVE, all, e->surfaces,
                             &e->context);
    if (st != VA_STATUS_SUCCESS) {
        e->context = VA_INVALID_ID;
        va_err(v, err, errlen, "the driver would not start an encoder of this size", st);
        goto fail;
    }
    // Room for a frame that would not compress at all, and its headers.
    unsigned coded_size = (unsigned)width * (unsigned)height * 3 / (e->chroma444 ? 1 : 2) + 4096;
    st = v->va.CreateBuffer(v->dpy, e->context, VAEncCodedBufferType, coded_size, 1, NULL,
                            &e->coded);
    if (st != VA_STATUS_SUCCESS) {
        e->coded = VA_INVALID_ID;
        va_err(v, err, errlen, "the driver would not make an output buffer", st);
        goto fail;
    }
    return e;

fail:
    pace_va_enc_close(e);
    return NULL;
}

int pace_va_enc_recon_count(const struct pace_va_enc *e) { return e->recon_count; }

int pace_va_enc_quality_refused(const struct pace_va_enc *e) { return e->quality_refused; }

// Gives the caller the picture to encode as memory to write NV12 into: the
// luma plane and the interleaved chroma plane, each with its pitch. The
// surface itself where the driver can map it; otherwise an image kept
// beside it, which pace_va_unmap_input() copies in. For 4:4:4 the one
// plane is packed AYUV, four bytes a pixel, in `y`; `uv` is NULL.
int pace_va_map_input(struct pace_va_enc *e, uint8_t **y, uint32_t *y_pitch, uint8_t **uv,
                       uint32_t *uv_pitch, char *err, size_t errlen) {
    struct pace_va *v = e->v;
    v->last_error[0] = 0;
    VAStatus st;
    e->derived = 0;
    int scaled = e->source != VA_INVALID_SURFACE;
    VASurfaceID target = scaled ? e->source : e->input;
    if (!e->image_kept) {
        st = v->va.DeriveImage(v->dpy, target, &e->image);
        if (st == VA_STATUS_SUCCESS && e->image.format.fourcc == e->fourcc &&
            e->image.num_planes >= (e->chroma444 ? 1u : 2u)) {
            e->derived = 1;
        } else {
            if (st == VA_STATUS_SUCCESS) v->va.DestroyImage(v->dpy, e->image.image_id);
            VAImageFormat nv12 = {.fourcc = e->fourcc,
                                  .byte_order = VA_LSB_FIRST,
                                  .bits_per_pixel = e->chroma444 ? 32 : 12};
            st = v->va.CreateImage(v->dpy, &nv12, scaled ? e->source_width : e->width,
                                   scaled ? e->source_height : e->height, &e->image);
            if (st != VA_STATUS_SUCCESS) {
                va_err(v, err, errlen, "the driver gives no way to write the picture", st);
                return -1;
            }
            e->image_kept = 1;
        }
    }
    void *base = NULL;
    st = v->va.MapBuffer(v->dpy, e->image.buf, &base);
    if (st != VA_STATUS_SUCCESS || !base) {
        va_err(v, err, errlen, "cannot map the picture to write it", st);
        if (e->derived) v->va.DestroyImage(v->dpy, e->image.image_id);
        return -1;
    }
    *y = (uint8_t *)base + e->image.offsets[0];
    *y_pitch = e->image.pitches[0];
    *uv = e->chroma444 ? NULL : (uint8_t *)base + e->image.offsets[1];
    *uv_pitch = e->chroma444 ? 0 : e->image.pitches[1];
    return 0;
}

// Ends a write begun with pace_va_map_input(). The rectangle is what was
// written, which is all vaPutImage copies when the surface was not mapped
// directly.
int pace_va_unmap_input(struct pace_va_enc *e, int x, int y, int w, int h, char *err,
                         size_t errlen) {
    struct pace_va *v = e->v;
    v->va.UnmapBuffer(v->dpy, e->image.buf);
    if (e->derived) {
        v->va.DestroyImage(v->dpy, e->image.image_id);
        return 0;
    }
    VASurfaceID target = e->source != VA_INVALID_SURFACE ? e->source : e->input;
    VAStatus st = v->va.PutImage(v->dpy, target, e->image.image_id, x, y, (unsigned)w,
                                 (unsigned)h, x, y, (unsigned)w, (unsigned)h);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "cannot copy the picture to the GPU", st);
        return -1;
    }
    return 0;
}

// Has the caller write a picture of `width` by `height`, larger than the
// one encoded, which pace_va_scale() scales down into it with the GPU's
// video processor. Call before the first pace_va_map_input(). Returns 0,
// or -1 with `err` filled when the driver has no video processor or it
// will not start; the encoder then still takes pictures of its own size.
// Starts the video processor, drawing into the surface the encoder reads.
// 0, or -1 with `err` filled.
static int vpp_start(struct pace_va_enc *e, char *err, size_t errlen) {
    struct pace_va *v = e->v;
    if (e->vpp_context != VA_INVALID_ID) return 0;
    VAStatus st = v->va.CreateConfig(v->dpy, VAProfileNone, VAEntrypointVideoProc, NULL, 0,
                                     &e->vpp_config);
    if (st != VA_STATUS_SUCCESS) {
        e->vpp_config = VA_INVALID_ID;
        va_err(v, err, errlen, "the driver has no video processor", st);
        return -1;
    }
    st = v->va.CreateContext(v->dpy, e->vpp_config, e->width, e->height, VA_PROGRESSIVE,
                             &e->input, 1, &e->vpp_context);
    if (st != VA_STATUS_SUCCESS) {
        e->vpp_context = VA_INVALID_ID;
        v->va.DestroyConfig(v->dpy, e->vpp_config);
        e->vpp_config = VA_INVALID_ID;
        va_err(v, err, errlen, "the driver would not start its video processor", st);
        return -1;
    }
    return 0;
}

// Whether the driver has a video processor at all (VAEntrypointVideoProc),
// which converts a screen's DMA-BUFs for the encoder.
int pace_va_has_vpp(struct pace_va *v) {
    int n = v->va.MaxNumEntrypoints(v->dpy);
    if (n <= 0) return 0;
    VAEntrypoint *list = calloc((size_t)n, sizeof *list);
    if (!list) return 0;
    int count = 0, found = 0;
    if (v->va.QueryConfigEntrypoints(v->dpy, VAProfileNone, list, &count) == VA_STATUS_SUCCESS)
        for (int i = 0; i < count && i < n; i++) found |= list[i] == VAEntrypointVideoProc;
    free(list);
    return found;
}

int pace_va_scaler(struct pace_va_enc *e, int width, int height, char *err, size_t errlen) {
    struct pace_va *v = e->v;
    v->last_error[0] = 0;
    if (e->chroma444) {
        // The video processor is asked for NV12 alone here.
        set_err(err, errlen, "4:4:4 pictures are scaled on the CPU");
        return -1;
    }
    if (vpp_start(e, err, errlen) != 0) return -1;
    VAStatus st;
    VASurfaceAttrib format = {.type = VASurfaceAttribPixelFormat,
                              .flags = VA_SURFACE_ATTRIB_SETTABLE,
                              .value = {.type = VAGenericValueTypeInteger,
                                        .value = {.i = VA_FOURCC_NV12}}};
    VASurfaceID source;
    st = v->va.CreateSurfaces(v->dpy, VA_RT_FORMAT_YUV420, (unsigned)width, (unsigned)height,
                              &source, 1, &format, 1);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "the driver would not make an NV12 surface to scale from", st);
        goto fail;
    }
    e->source = source;
    e->source_width = width;
    e->source_height = height;
    return 0;

fail:
    v->va.DestroyContext(v->dpy, e->vpp_context);
    v->va.DestroyConfig(v->dpy, e->vpp_config);
    e->vpp_context = e->vpp_config = VA_INVALID_ID;
    return -1;
}

// Runs the video processor once: `src` (`from` of it) into the surface
// the encoder reads (`to` of it), and waits for it. `rgb`: the source is
// a screen's BGRX or BGRA, full range, converted to BT.709 limited range
// as the stream's headers say (bits.rs); otherwise NV12 to NV12, BT.709
// both, so no color changes.
static int vpp_run(struct pace_va_enc *e, VASurfaceID src, VARectangle from, VARectangle to,
                   int rgb, char *err, size_t errlen) {
    struct pace_va *v = e->v;
    VAProcPipelineParameterBuffer p = {0};
    p.surface = src;
    p.surface_region = &from;
    p.surface_color_standard = VAProcColorStandardBT709;
    p.output_region = &to;
    p.output_background_color = 0xff000000;
    p.output_color_standard = VAProcColorStandardBT709;
    int scaled = from.width != to.width || from.height != to.height;
    p.filter_flags = scaled ? VA_FILTER_SCALING_HQ : VA_FILTER_SCALING_DEFAULT;
    if (rgb) {
        p.input_color_properties.color_range = VA_SOURCE_RANGE_FULL;
        p.output_color_properties.color_range = VA_SOURCE_RANGE_REDUCED;
    }
    VABufferID buf = VA_INVALID_ID;
    VAStatus st = v->va.CreateBuffer(v->dpy, e->vpp_context, VAProcPipelineParameterBufferType,
                                     sizeof p, 1, &p, &buf);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "the video processor would not take the picture", st);
        return -1;
    }
    int rc = -1;
    st = v->va.BeginPicture(v->dpy, e->vpp_context, e->input);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "the video processor would not begin", st);
        goto done;
    }
    st = v->va.RenderPicture(v->dpy, e->vpp_context, &buf, 1);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen,
               rgb ? "the video processor would not convert the screen's picture"
                   : "the video processor refused the scaling",
               st);
        v->va.EndPicture(v->dpy, e->vpp_context);
        goto done;
    }
    st = v->va.EndPicture(v->dpy, e->vpp_context);
    if (st == VA_STATUS_SUCCESS) st = v->va.SyncSurface(v->dpy, e->input);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "the video processor failed to draw the picture", st);
        goto done;
    }
    rc = 0;

done:
    v->va.DestroyBuffer(v->dpy, buf);
    return rc;
}

// Scales the larger picture (`src_w` by `src_h` of it) into the one
// encoded (`dst_w` by `dst_h` of it), and waits for it.
int pace_va_scale(struct pace_va_enc *e, int src_w, int src_h, int dst_w, int dst_h,
                   char *err, size_t errlen) {
    e->v->last_error[0] = 0;
    VARectangle from = {.x = 0, .y = 0, .width = (uint16_t)src_w, .height = (uint16_t)src_h};
    VARectangle to = {.x = 0, .y = 0, .width = (uint16_t)dst_w, .height = (uint16_t)dst_h};
    return vpp_run(e, e->source, from, to, 0, err, errlen);
}

// The VA fourcc of a screen's DRM format: XR24 and AR24, blue first in
// memory, are VA's BGRX and BGRA. 0 for any other.
static uint32_t va_fourcc_of(uint32_t drm) {
    switch (drm) {
    case 0x34325258: return VA_FOURCC_BGRX; // XR24
    case 0x34325241: return VA_FOURCC_BGRA; // AR24
    default: return 0;
    }
}

// Converts the capture's newest picture, a DMA-BUF of `width` by
// `height` (DRM format `fourcc`, layout `modifier`, one plane at `offset`,
// `pitch` bytes a row), into the picture encoded (`dst_w` by `dst_h`,
// scaled down to it when smaller), on the GPU, and waits for it.
// `serial` names the capture's set of buffers: a new one drops the
// surfaces imported from the old. The descriptor need only be open for the
// call: an imported surface holds the memory itself. 0, or -1 with `err`
// filled (the driver would not import the buffer, or convert it), after
// which the caller has the capture send pixels instead.
int pace_va_dmabuf_convert(struct pace_va_enc *e, int fd, uint32_t fourcc, uint64_t modifier,
                            uint32_t offset, uint32_t pitch, int width, int height,
                            uint32_t serial, int dst_w, int dst_h, char *err, size_t errlen) {
    struct pace_va *v = e->v;
    v->last_error[0] = 0;
    uint32_t va_fourcc = va_fourcc_of(fourcc);
    if (e->chroma444 || !va_fourcc) {
        set_err(err, errlen, "the video processor here converts BGRX and BGRA to NV12 alone");
        return -1;
    }
    if (width <= 0 || height <= 0 || width > 16384 || height > 16384 || dst_w <= 0 ||
        dst_h <= 0 || dst_w > e->width || dst_h > e->height || dst_w > width ||
        dst_h > height) {
        set_err(err, errlen, "a %dx%d DMA-BUF cannot become the %dx%d picture", width, height,
                dst_w, dst_h);
        return -1;
    }
    struct stat st_buf;
    if (fstat(fd, &st_buf) != 0) {
        set_err(err, errlen, "the DMA-BUF is gone");
        return -1;
    }
    if (vpp_start(e, err, errlen) != 0) return -1;
    if (e->n_imports && e->imports_serial != serial) drop_imports(e);
    e->imports_serial = serial;
    struct imported *im = NULL;
    for (int i = 0; i < e->n_imports && !im; i++)
        if (e->imports[i].dev == st_buf.st_dev && e->imports[i].ino == st_buf.st_ino)
            im = &e->imports[i];
    if (!im) {
        if (e->n_imports == (int)(sizeof e->imports / sizeof e->imports[0])) drop_imports(e);
        off_t size = lseek(fd, 0, SEEK_END);
        if (size <= 0 || (uint64_t)size < (uint64_t)offset + (uint64_t)pitch * (uint64_t)height) {
            set_err(err, errlen, "the DMA-BUF is smaller than its picture");
            return -1;
        }
        VADRMPRIMESurfaceDescriptor desc = {0};
        desc.fourcc = va_fourcc;
        desc.width = (uint32_t)width;
        desc.height = (uint32_t)height;
        desc.num_objects = 1;
        desc.objects[0].fd = fd;
        desc.objects[0].size = (uint32_t)size;
        desc.objects[0].drm_format_modifier = modifier;
        desc.num_layers = 1;
        desc.layers[0].drm_format = fourcc;
        desc.layers[0].num_planes = 1;
        desc.layers[0].object_index[0] = 0;
        desc.layers[0].offset[0] = offset;
        desc.layers[0].pitch[0] = pitch;
        VASurfaceAttrib attribs[3] = {
            {.type = VASurfaceAttribMemoryType,
             .flags = VA_SURFACE_ATTRIB_SETTABLE,
             .value = {.type = VAGenericValueTypeInteger,
                       .value = {.i = VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2}}},
            {.type = VASurfaceAttribExternalBufferDescriptor,
             .flags = VA_SURFACE_ATTRIB_SETTABLE,
             .value = {.type = VAGenericValueTypePointer, .value = {.p = &desc}}},
            {.type = VASurfaceAttribUsageHint,
             .flags = VA_SURFACE_ATTRIB_SETTABLE,
             .value = {.type = VAGenericValueTypeInteger,
                       .value = {.i = VA_SURFACE_ATTRIB_USAGE_HINT_VPP_READ}}},
        };
        VASurfaceID surface = VA_INVALID_SURFACE;
        VAStatus st = v->va.CreateSurfaces(v->dpy, VA_RT_FORMAT_RGB32, (unsigned)width,
                                           (unsigned)height, &surface, 1, attribs, 3);
        if (st != VA_STATUS_SUCCESS) {
            va_err(v, err, errlen, "the driver would not take the screen's DMA-BUF", st);
            return -1;
        }
        im = &e->imports[e->n_imports++];
        im->dev = st_buf.st_dev;
        im->ino = st_buf.st_ino;
        im->surface = surface;
    }
    VARectangle from = {.x = 0, .y = 0, .width = (uint16_t)width, .height = (uint16_t)height};
    VARectangle to = {.x = 0, .y = 0, .width = (uint16_t)dst_w, .height = (uint16_t)dst_h};
    return vpp_run(e, im->surface, from, to, 1, err, errlen);
}

// Rate control for the frames from this one on. `window_ms` and the two
// buffer sizes are in the units libva names.
struct pace_va_rate {
    uint32_t bits_per_second;
    uint32_t fps;
    uint32_t hrd_buffer_bits, hrd_initial_bits;
    uint32_t window_ms;
    uint32_t cbr; // constant bitrate, else variable up to bits_per_second
    // Speed/quality trade-off (VAEncMiscParameterTypeQualityLevel): 0 leaves
    // the driver default; 1 is highest quality; quality_range is fastest.
    uint32_t quality_level;
};

// A parameter buffer, or VA_INVALID_ID with `failed` set.
static VABufferID param(struct pace_va_enc *e, VABufferType type, unsigned size, void *data,
                        int *failed) {
    VABufferID id = VA_INVALID_ID;
    if (e->v->va.CreateBuffer(e->v->dpy, e->context, type, size, 1, data, &id) !=
        VA_STATUS_SUCCESS) {
        *failed = 1;
        return VA_INVALID_ID;
    }
    return id;
}

// A miscellaneous parameter buffer: its header, then `size` bytes of `body`.
static VABufferID misc(struct pace_va_enc *e, VAEncMiscParameterType type, const void *body,
                       size_t size, int *failed) {
    struct pace_va *v = e->v;
    VABufferID id = VA_INVALID_ID;
    if (v->va.CreateBuffer(v->dpy, e->context, VAEncMiscParameterBufferType,
                           (unsigned)(sizeof(VAEncMiscParameterBuffer) + size), 1, NULL, &id) !=
        VA_STATUS_SUCCESS) {
        *failed = 1;
        return VA_INVALID_ID;
    }
    void *mapped = NULL;
    if (v->va.MapBuffer(v->dpy, id, &mapped) != VA_STATUS_SUCCESS || !mapped) {
        v->va.DestroyBuffer(v->dpy, id);
        *failed = 1;
        return VA_INVALID_ID;
    }
    VAEncMiscParameterBuffer *m = mapped;
    m->type = type;
    memcpy(m->data, body, size);
    v->va.UnmapBuffer(v->dpy, id);
    return id;
}

// Appends the three rate control buffers to `ids`.
static void rate_buffers(struct pace_va_enc *e, const struct pace_va_rate *r, VABufferID *ids,
                         int *n, int *failed) {
    VAEncMiscParameterRateControl rc = {0};
    rc.bits_per_second = r->bits_per_second;
    rc.target_percentage = r->cbr ? 100 : 90;
    rc.window_size = r->window_ms;
    // Every frame is coded, and none is padded out to the bitrate: an idle
    // screen should cost almost nothing.
    rc.rc_flags.bits.disable_frame_skip = 1;
    rc.rc_flags.bits.disable_bit_stuffing = 1;
    ids[(*n)++] = misc(e, VAEncMiscParameterTypeRateControl, &rc, sizeof rc, failed);

    VAEncMiscParameterHRD hrd = {0};
    hrd.buffer_size = r->hrd_buffer_bits;
    hrd.initial_buffer_fullness = r->hrd_initial_bits;
    ids[(*n)++] = misc(e, VAEncMiscParameterTypeHRD, &hrd, sizeof hrd, failed);

    VAEncMiscParameterFrameRate fr = {0};
    fr.framerate = r->fps;
    ids[(*n)++] = misc(e, VAEncMiscParameterTypeFrameRate, &fr, sizeof fr, failed);

    // Quality level is optional: if a driver refuses the buffer, keep encoding
    // with the driver default instead of failing the frame.
    if (r->quality_level > 0 && !e->quality_refused) {
        VAEncMiscParameterBufferQualityLevel ql = {0};
        ql.quality_level = r->quality_level;
        int ql_failed = 0;
        VABufferID id = misc(e, VAEncMiscParameterTypeQualityLevel, &ql, sizeof ql, &ql_failed);
        if (!ql_failed && id != VA_INVALID_ID)
            ids[(*n)++] = id;
        else
            e->quality_refused = 1;
    }
}

// Appends a packed header (its description, then its bytes) to `ids`.
// `data` already has its emulation prevention bytes.
static void packed_header(struct pace_va_enc *e, uint32_t type, const uint8_t *data,
                          uint32_t bits, VABufferID *ids, int *n, int *failed) {
    VAEncPackedHeaderParameterBuffer p = {0};
    p.type = type;
    p.bit_length = bits;
    p.has_emulation_bytes = 1;
    ids[(*n)++] = param(e, VAEncPackedHeaderParameterBufferType, sizeof p, &p, failed);
    ids[(*n)++] =
        param(e, VAEncPackedHeaderDataBufferType, (bits + 7) / 8, (void *)(uintptr_t)data, failed);
}

// Sends the buffers of one frame through the encoder and copies out what
// it coded. The buffers are destroyed here whatever happens.
static int run(struct pace_va_enc *e, VABufferID *ids, int n, int failed, const uint8_t **out,
               size_t *out_len, uint32_t *status, char *err, size_t errlen) {
    struct pace_va *v = e->v;
    int rc = -1;
    VAStatus st;
    if (failed) {
        set_err(err, errlen, "the driver would not take a parameter buffer%s%s",
                v->last_error[0] ? ": " : "", v->last_error);
        v->last_error[0] = 0;
        goto done;
    }
    v->last_error[0] = 0;
    st = v->va.BeginPicture(v->dpy, e->context, e->input);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "the encoder would not begin a picture", st);
        goto done;
    }
    st = v->va.RenderPicture(v->dpy, e->context, ids, n);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "the encoder refused the picture's parameters", st);
        v->va.EndPicture(v->dpy, e->context);
        goto done;
    }
    st = v->va.EndPicture(v->dpy, e->context);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "the encoder failed to code the picture", st);
        goto done;
    }
    st = v->va.SyncSurface(v->dpy, e->input);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "the encoder did not finish the picture", st);
        goto done;
    }
    VACodedBufferSegment *seg = NULL;
    st = v->va.MapBuffer(v->dpy, e->coded, (void **)&seg);
    if (st != VA_STATUS_SUCCESS) {
        va_err(v, err, errlen, "cannot read the coded picture", st);
        goto done;
    }
    size_t total = 0;
    *status = seg ? seg->status : 0;
    for (VACodedBufferSegment *s = seg; s; s = s->next) total += s->size;
    if (total > e->out_cap) {
        uint8_t *grown = realloc(e->out, total + total / 2);
        if (!grown) {
            v->va.UnmapBuffer(v->dpy, e->coded);
            set_err(err, errlen, "out of memory");
            goto done;
        }
        e->out = grown;
        e->out_cap = total + total / 2;
    }
    size_t at = 0;
    for (VACodedBufferSegment *s = seg; s; s = s->next) {
        memcpy(e->out + at, s->buf, s->size);
        at += s->size;
    }
    v->va.UnmapBuffer(v->dpy, e->coded);
    *out = e->out;
    *out_len = total;
    rc = 0;

done:
    for (int i = 0; i < n; i++)
        if (ids[i] != VA_INVALID_ID) v->va.DestroyBuffer(v->dpy, ids[i]);
    return rc;
}

// One H.264 frame: the values of its sequence, picture and slice, as the
// caller decided them and wrote them into the packed headers.
struct pace_va_h264 {
    // Sequence.
    uint8_t level_idc;
    uint16_t width_in_mbs, height_in_mbs;
    uint8_t log2_max_frame_num_minus4, log2_max_poc_lsb_minus4;
    uint8_t max_num_ref_frames;
    uint8_t cropping;
    uint32_t crop_right, crop_bottom;
    // Picture.
    uint8_t cabac, transform_8x8;
    uint8_t pic_init_qp;
    // This frame.
    uint8_t idr;
    uint16_t frame_num, idr_pic_id;
    int32_t poc; // of this picture
    // DPB references, newest/predicted first (`dpb_slots[0]` is RefPicList0[0]).
    int32_t dpb_pocs[8];
    uint16_t dpb_frame_nums[8];
    uint8_t dpb_slots[8];
    uint8_t dst_slot;
    uint8_t dpb_count;
    uint8_t _pad0;
    uint8_t _pad1;
};

// Encodes the input surface as one H.264 frame: an IDR picture when
// `f->idr`, else a P picture predicted from `dpb_slots[0]`. `seq`
// (SPS and PPS) and `slice` (the slice header) are the packed headers,
// each NULL when the driver writes that header itself. `rate` is given
// when rate control starts or changes, else NULL.
int pace_va_encode_h264(struct pace_va_enc *e, const struct pace_va_h264 *f,
                         const struct pace_va_rate *rate, const uint8_t *seq, uint32_t seq_bits,
                         const uint8_t *slice, uint32_t slice_bits, const uint8_t **out,
                         size_t *out_len, uint32_t *status, char *err, size_t errlen) {
    VABufferID ids[20];
    int n = 0, failed = 0;
    VASurfaceID recon = e->recon[f->dst_slot < (uint8_t)e->recon_count ? f->dst_slot : 0];

    if (f->idr) {
        VAEncSequenceParameterBufferH264 sps = {0};
        sps.seq_parameter_set_id = 0;
        sps.level_idc = f->level_idc;
        // Keyframes come only when asked.
        sps.intra_period = 0;
        sps.intra_idr_period = 0;
        sps.ip_period = 1;
        sps.bits_per_second = rate ? rate->bits_per_second : 0;
        sps.max_num_ref_frames = f->max_num_ref_frames;
        sps.picture_width_in_mbs = f->width_in_mbs;
        sps.picture_height_in_mbs = f->height_in_mbs;
        sps.seq_fields.bits.chroma_format_idc = 1;
        sps.seq_fields.bits.frame_mbs_only_flag = 1;
        sps.seq_fields.bits.direct_8x8_inference_flag = 1;
        sps.seq_fields.bits.log2_max_frame_num_minus4 = f->log2_max_frame_num_minus4;
        sps.seq_fields.bits.pic_order_cnt_type = 0;
        sps.seq_fields.bits.log2_max_pic_order_cnt_lsb_minus4 = f->log2_max_poc_lsb_minus4;
        // gaps_in_frame_num_value_allowed_flag is not exposed in libva's
        // VAEncSequenceParameterBufferH264; it is carried in the packed SPS.
        sps.frame_cropping_flag = f->cropping;
        sps.frame_crop_right_offset = f->crop_right;
        sps.frame_crop_bottom_offset = f->crop_bottom;
        sps.vui_parameters_present_flag = 1;
        sps.vui_fields.bits.bitstream_restriction_flag = 1;
        sps.vui_fields.bits.log2_max_mv_length_horizontal = 15;
        sps.vui_fields.bits.log2_max_mv_length_vertical = 15;
        sps.vui_fields.bits.motion_vectors_over_pic_boundaries_flag = 1;
        ids[n++] = param(e, VAEncSequenceParameterBufferType, sizeof sps, &sps, &failed);
    }
    if (rate) rate_buffers(e, rate, ids, &n, &failed);
    if (f->idr && seq)
        packed_header(e, VAEncPackedHeaderSequence, seq, seq_bits, ids, &n, &failed);

    VAEncPictureParameterBufferH264 pic = {0};
    pic.CurrPic.picture_id = recon;
    pic.CurrPic.frame_idx = f->frame_num;
    pic.CurrPic.TopFieldOrderCnt = f->poc;
    pic.CurrPic.BottomFieldOrderCnt = f->poc;
    for (int i = 0; i < 16; i++) {
        pic.ReferenceFrames[i].picture_id = VA_INVALID_SURFACE;
        pic.ReferenceFrames[i].flags = VA_PICTURE_H264_INVALID;
    }
    if (!f->idr) {
        int count = f->dpb_count < 8 ? (int)f->dpb_count : 8;
        for (int i = 0; i < count; i++) {
            uint8_t slot = f->dpb_slots[i];
            if (slot >= (uint8_t)e->recon_count) continue;
            pic.ReferenceFrames[i].picture_id = e->recon[slot];
            pic.ReferenceFrames[i].frame_idx = f->dpb_frame_nums[i];
            pic.ReferenceFrames[i].flags = VA_PICTURE_H264_SHORT_TERM_REFERENCE;
            pic.ReferenceFrames[i].TopFieldOrderCnt = f->dpb_pocs[i];
            pic.ReferenceFrames[i].BottomFieldOrderCnt = f->dpb_pocs[i];
        }
    }
    pic.coded_buf = e->coded;
    pic.frame_num = f->frame_num;
    pic.pic_init_qp = f->pic_init_qp;
    pic.pic_fields.bits.idr_pic_flag = f->idr;
    pic.pic_fields.bits.reference_pic_flag = 1;
    pic.pic_fields.bits.entropy_coding_mode_flag = f->cabac;
    pic.pic_fields.bits.transform_8x8_mode_flag = f->transform_8x8;
    pic.pic_fields.bits.deblocking_filter_control_present_flag = 1;
    ids[n++] = param(e, VAEncPictureParameterBufferType, sizeof pic, &pic, &failed);

    if (slice) packed_header(e, VAEncPackedHeaderSlice, slice, slice_bits, ids, &n, &failed);

    VAEncSliceParameterBufferH264 sl = {0};
    sl.macroblock_address = 0;
    sl.num_macroblocks = (uint32_t)f->width_in_mbs * f->height_in_mbs;
    sl.macroblock_info = VA_INVALID_ID;
    sl.slice_type = f->idr ? 2 : 0; // I, else P
    sl.idr_pic_id = f->idr_pic_id;
    sl.pic_order_cnt_lsb = (uint16_t)((uint32_t)f->poc &
                                      ((1u << (f->log2_max_poc_lsb_minus4 + 4)) - 1));
    for (int i = 0; i < 32; i++) {
        sl.RefPicList0[i].picture_id = VA_INVALID_SURFACE;
        sl.RefPicList0[i].flags = VA_PICTURE_H264_INVALID;
        sl.RefPicList1[i].picture_id = VA_INVALID_SURFACE;
        sl.RefPicList1[i].flags = VA_PICTURE_H264_INVALID;
    }
    if (!f->idr && f->dpb_count > 0) sl.RefPicList0[0] = pic.ReferenceFrames[0];
    ids[n++] = param(e, VAEncSliceParameterBufferType, sizeof sl, &sl, &failed);

    return run(e, ids, n, failed, out, out_len, status, err, errlen);
}

// One HEVC frame, likewise.
struct pace_va_hevc {
    // Sequence.
    uint8_t level_idc; // general_level_idc: thirty times the level
    uint16_t width, height; // in luma samples, whole minimum coding blocks
    uint8_t log2_min_cb_minus3, log2_diff_max_min_cb;
    uint8_t log2_min_tb_minus2, log2_diff_max_min_tb;
    uint8_t max_th_depth_inter, max_th_depth_intra;
    uint8_t amp, sao, temporal_mvp, strong_intra_smoothing;
    // Picture.
    uint8_t sign_data_hiding, transform_skip, cu_qp_delta, diff_cu_qp_delta_depth;
    uint8_t pic_init_qp;
    uint8_t max_merge_cand;
    // This frame.
    uint8_t idr;
    int32_t poc;
    uint32_t ctus; // coding tree blocks in the picture, all in one slice
    // DPB references, predicted first (`dpb_slots[0]` is RPS_ST_CURR_BEFORE).
    int32_t dpb_pocs[8];
    uint8_t dpb_slots[8];
    uint8_t dst_slot;
    uint8_t dpb_count;
    uint8_t _pad0;
    uint8_t _pad1;
};

int pace_va_encode_hevc(struct pace_va_enc *e, const struct pace_va_hevc *f,
                         const struct pace_va_rate *rate, const uint8_t *seq, uint32_t seq_bits,
                         const uint8_t *slice, uint32_t slice_bits, const uint8_t **out,
                         size_t *out_len, uint32_t *status, char *err, size_t errlen) {
    VABufferID ids[20];
    int n = 0, failed = 0;
    VASurfaceID recon = e->recon[f->dst_slot < (uint8_t)e->recon_count ? f->dst_slot : 0];

    if (f->idr) {
        VAEncSequenceParameterBufferHEVC sps = {0};
        sps.general_profile_idc = e->chroma444 ? 4 : 1; // Format range extensions, or Main
        sps.general_level_idc = f->level_idc;
        sps.general_tier_flag = 0;
        sps.intra_period = 0;
        sps.intra_idr_period = 0;
        sps.ip_period = 1;
        sps.bits_per_second = rate ? rate->bits_per_second : 0;
        sps.pic_width_in_luma_samples = f->width;
        sps.pic_height_in_luma_samples = f->height;
        sps.seq_fields.bits.chroma_format_idc = e->chroma444 ? 3 : 1;
        sps.seq_fields.bits.strong_intra_smoothing_enabled_flag = f->strong_intra_smoothing;
        sps.seq_fields.bits.amp_enabled_flag = f->amp;
        sps.seq_fields.bits.sample_adaptive_offset_enabled_flag = f->sao;
        sps.seq_fields.bits.sps_temporal_mvp_enabled_flag = f->temporal_mvp;
        sps.seq_fields.bits.low_delay_seq = 1;
        sps.log2_min_luma_coding_block_size_minus3 = f->log2_min_cb_minus3;
        sps.log2_diff_max_min_luma_coding_block_size = f->log2_diff_max_min_cb;
        sps.log2_min_transform_block_size_minus2 = f->log2_min_tb_minus2;
        sps.log2_diff_max_min_transform_block_size = f->log2_diff_max_min_tb;
        sps.max_transform_hierarchy_depth_inter = f->max_th_depth_inter;
        sps.max_transform_hierarchy_depth_intra = f->max_th_depth_intra;
        sps.vui_parameters_present_flag = 1;
        sps.vui_fields.bits.bitstream_restriction_flag = 1;
        sps.vui_fields.bits.motion_vectors_over_pic_boundaries_flag = 1;
        sps.vui_fields.bits.restricted_ref_pic_lists_flag = 1;
        sps.vui_fields.bits.log2_max_mv_length_horizontal = 15;
        sps.vui_fields.bits.log2_max_mv_length_vertical = 15;
        ids[n++] = param(e, VAEncSequenceParameterBufferType, sizeof sps, &sps, &failed);
    }
    if (rate) rate_buffers(e, rate, ids, &n, &failed);
    if (f->idr && seq)
        packed_header(e, VAEncPackedHeaderSequence, seq, seq_bits, ids, &n, &failed);

    VAEncPictureParameterBufferHEVC pic = {0};
    pic.decoded_curr_pic.picture_id = recon;
    pic.decoded_curr_pic.pic_order_cnt = f->poc;
    for (int i = 0; i < 15; i++) {
        pic.reference_frames[i].picture_id = VA_INVALID_SURFACE;
        pic.reference_frames[i].flags = VA_PICTURE_HEVC_INVALID;
    }
    if (!f->idr) {
        int count = f->dpb_count < 8 ? (int)f->dpb_count : 8;
        for (int i = 0; i < count; i++) {
            uint8_t slot = f->dpb_slots[i];
            if (slot >= (uint8_t)e->recon_count) continue;
            pic.reference_frames[i].picture_id = e->recon[slot];
            pic.reference_frames[i].pic_order_cnt = f->dpb_pocs[i];
            // Slot 0 is predicted by this picture; older kept slots stay in
            // the DPB unused by this picture (flags = 0 per va.h).
            pic.reference_frames[i].flags = i == 0 ? VA_PICTURE_HEVC_RPS_ST_CURR_BEFORE : 0;
        }
    }
    pic.coded_buf = e->coded;
    pic.collocated_ref_pic_index = (f->temporal_mvp && !f->idr) ? 0 : 0xff;
    pic.pic_init_qp = f->pic_init_qp;
    pic.diff_cu_qp_delta_depth = f->diff_cu_qp_delta_depth;
    pic.nal_unit_type = f->idr ? 19 : 1; // IDR_W_RADL, else TRAIL_R
    pic.pic_fields.bits.idr_pic_flag = f->idr;
    pic.pic_fields.bits.coding_type = f->idr ? 1 : 2; // I, else P
    pic.pic_fields.bits.reference_pic_flag = 1;
    pic.pic_fields.bits.sign_data_hiding_enabled_flag = f->sign_data_hiding;
    pic.pic_fields.bits.transform_skip_enabled_flag = f->transform_skip;
    pic.pic_fields.bits.cu_qp_delta_enabled_flag = f->cu_qp_delta;
    pic.pic_fields.bits.pps_loop_filter_across_slices_enabled_flag = 1;
    ids[n++] = param(e, VAEncPictureParameterBufferType, sizeof pic, &pic, &failed);

    if (slice) packed_header(e, VAEncPackedHeaderSlice, slice, slice_bits, ids, &n, &failed);

    VAEncSliceParameterBufferHEVC sl = {0};
    sl.slice_segment_address = 0;
    sl.num_ctu_in_slice = f->ctus;
    sl.slice_type = f->idr ? 2 : 1; // I, else P
    for (int i = 0; i < 15; i++) {
        sl.ref_pic_list0[i].picture_id = VA_INVALID_SURFACE;
        sl.ref_pic_list0[i].flags = VA_PICTURE_HEVC_INVALID;
        sl.ref_pic_list1[i].picture_id = VA_INVALID_SURFACE;
        sl.ref_pic_list1[i].flags = VA_PICTURE_HEVC_INVALID;
    }
    if (!f->idr && f->dpb_count > 0) sl.ref_pic_list0[0] = pic.reference_frames[0];
    sl.max_num_merge_cand = f->max_merge_cand;
    sl.slice_fields.bits.last_slice_of_pic_flag = 1;
    sl.slice_fields.bits.slice_temporal_mvp_enabled_flag = f->temporal_mvp && !f->idr;
    sl.slice_fields.bits.slice_sao_luma_flag = f->sao;
    sl.slice_fields.bits.slice_sao_chroma_flag = f->sao;
    sl.slice_fields.bits.slice_loop_filter_across_slices_enabled_flag = 1;
    sl.slice_fields.bits.collocated_from_l0_flag = 1;
    ids[n++] = param(e, VAEncSliceParameterBufferType, sizeof sl, &sl, &failed);

    return run(e, ids, n, failed, out, out_len, status, err, errlen);
}

// One AV1 frame, as the caller decided it and wrote it into the packed
// headers: one tile, one reference, and where in the frame header the
// driver's rate control writes what it chooses.
struct pace_va_av1 {
    uint16_t width, height;
    uint16_t sb_cols, sb_rows;
    uint8_t level_idx, key, order_hint, tx_mode;
    uint32_t qindex_bit, loop_filter_bit, cdef_bit, cdef_bits;
    uint32_t obu_size_byte, header_bits;
    uint8_t base_qindex, filter_level;
};

int pace_va_encode_av1(struct pace_va_enc *e, const struct pace_va_av1 *f,
                        const struct pace_va_rate *rate, const uint8_t *seq, uint32_t seq_bits,
                        const uint8_t *header, uint32_t header_bits, const uint8_t **out,
                        size_t *out_len, uint32_t *status, char *err, size_t errlen) {
    VABufferID ids[20];
    int n = 0, failed = 0;
    VASurfaceID recon = e->recon[e->current], ref = e->recon[e->current ^ 1];

    if (f->key) {
        VAEncSequenceParameterBufferAV1 sps = {0};
        sps.seq_profile = 0;
        sps.seq_level_idx = f->level_idx;
        sps.intra_period = 0;
        sps.ip_period = 1;
        sps.bits_per_second = rate ? rate->bits_per_second : 0;
        sps.seq_fields.bits.enable_order_hint = 1;
        sps.seq_fields.bits.enable_cdef = 1;
        sps.seq_fields.bits.subsampling_x = 1;
        sps.seq_fields.bits.subsampling_y = 1;
        sps.order_hint_bits_minus_1 = 7;
        ids[n++] = param(e, VAEncSequenceParameterBufferType, sizeof sps, &sps, &failed);
    }
    if (rate) rate_buffers(e, rate, ids, &n, &failed);
    if (f->key && seq)
        packed_header(e, VAEncPackedHeaderSequence, seq, seq_bits, ids, &n, &failed);

    VAEncPictureParameterBufferAV1 pic = {0};
    pic.frame_width_minus_1 = (uint16_t)(f->width - 1);
    pic.frame_height_minus_1 = (uint16_t)(f->height - 1);
    pic.reconstructed_frame = recon;
    pic.coded_buf = e->coded;
    for (int i = 0; i < 8; i++) pic.reference_frames[i] = f->key ? VA_INVALID_SURFACE : ref;
    pic.primary_ref_frame = 7; // none
    pic.order_hint = f->order_hint;
    pic.refresh_frame_flags = 0xff;
    if (!f->key) pic.ref_frame_ctrl_l0.fields.search_idx0 = 1; // LAST_FRAME
    pic.picture_flags.bits.frame_type = f->key ? 0 : 1;
    pic.picture_flags.bits.disable_frame_end_update_cdf = 1;
    pic.filter_level[0] = pic.filter_level[1] = f->filter_level;
    pic.filter_level_u = pic.filter_level_v = f->filter_level;
    pic.superres_scale_denominator = 8;
    pic.interpolation_filter = 4; // switchable
    pic.base_qindex = f->base_qindex;
    pic.min_base_qindex = 1;
    pic.max_base_qindex = 255;
    pic.mode_control_flags.bits.tx_mode = f->tx_mode;
    pic.tile_cols = 1;
    pic.tile_rows = 1;
    pic.width_in_sbs_minus_1[0] = (uint16_t)(f->sb_cols - 1);
    pic.height_in_sbs_minus_1[0] = (uint16_t)(f->sb_rows - 1);
    pic.bit_offset_qindex = f->qindex_bit;
    pic.bit_offset_loopfilter_params = f->loop_filter_bit;
    pic.bit_offset_cdef_params = f->cdef_bit;
    pic.size_in_bits_cdef_params = f->cdef_bits;
    pic.byte_offset_frame_hdr_obu_size = f->obu_size_byte;
    pic.size_in_bits_frame_hdr_obu = f->header_bits;
    pic.tile_group_obu_hdr_info.bits.obu_has_size_field = 1;
    ids[n++] = param(e, VAEncPictureParameterBufferType, sizeof pic, &pic, &failed);

    packed_header(e, VAEncPackedHeaderPicture, header, header_bits, ids, &n, &failed);

    VAEncTileGroupBufferAV1 tile = {0};
    ids[n++] = param(e, VAEncSliceParameterBufferType, sizeof tile, &tile, &failed);

    int rc = run(e, ids, n, failed, out, out_len, status, err, errlen);
    if (rc == 0) e->current ^= 1;
    return rc;
}

// The structures above cross to Rust by layout (src/encode/vaapi.rs), so
// each side states the size it expects: a field added on one side alone
// fails the build here or there instead of scrambling a stream.
_Static_assert(sizeof(struct pace_va_caps) == 56, "pace_va_caps changed: update vaapi.rs");
_Static_assert(sizeof(struct pace_va_rate) == 28, "pace_va_rate changed: update vaapi.rs");
_Static_assert(sizeof(struct pace_va_h264) == 92, "pace_va_h264 changed: update vaapi.rs");
_Static_assert(sizeof(struct pace_va_hevc) == 76, "pace_va_hevc changed: update vaapi.rs");
_Static_assert(sizeof(struct pace_va_av1) == 40, "pace_va_av1 changed: update vaapi.rs");

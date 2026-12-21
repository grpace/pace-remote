// Thin wrapper over NVIDIA's NVENC for low-latency H.264, HEVC and AV1 (4:2:0,
// and 4:4:4 where the GPU has it). It holds no policy: the caller picks
// codec, size, rate and when to force a keyframe.
//
// The frame to encode lives on the GPU between calls, and encoding reads
// it where it already is, so a small change on screen costs a small copy.
// On Linux the frame is CUDA memory of this shim's own, and the caller
// uploads the rectangle that changed. On Windows it is a Direct3D 11
// texture the caller owns and keeps current (src/encode/d3d.rs), on a
// device the caller made: the picture Desktop Duplication captured can
// stay on that GPU from the screen to the encoder.
//
// NVIDIA's libraries are opened at run time, so this builds and links on
// machines without them and fails cleanly when opened. The settings are
// the same on both systems: one function below makes them.
//
// Once opened they stay loaded until the process ends: closing an encoder
// never lets go of them. On Linux, unloading NVENC's library
// (libnvcuvid, beneath libnvidia-encode) runs its finalizer, which joins
// a worker thread of its own; the same finalizer runs at exit, and waits
// for ever on any thread still in an NVENC call (the host ends without it
// then: src/encode.rs, `nvenc_busy`). Windows keeps its library loaded
// the same way, so no close unloads a driver's DLL either.
//
// On Linux a Wayland screencast can hand its pictures over as DMA-BUFs,
// memory on the GPU: each buffer is imported once, through EGL as an
// OpenGL texture, and the rectangle that changed is copied on the GPU,
// from it into a texture of the encoder's own that CUDA can read (CUDA
// reads neither an EGL image of a DMA-BUF nor a texture made of one on a
// desktop GPU). The encoder then reads that texture where it is, or, when
// the picture is scaled first or NVENC will not take the texture, one more
// copy on the GPU puts it in the frame. The picture never crosses to
// system memory and back (pace_nvenc_dmabuf_copy()).
//
// The OpenGL context stays current on the thread that copies, from one
// frame to the next: making it current and letting it go each frame cost
// more than the copy. pace_nvenc_rest() lets it go, before the encoder is
// handed to another thread.

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <dlfcn.h>
#include <poll.h>
#include <pthread.h>
#include <sys/stat.h>
#include <time.h>
#endif

#include "nvEncodeAPI.h"

#ifndef _WIN32
typedef int CUresult;
typedef int CUdevice;
typedef void *CUcontext;
typedef unsigned long long CUdeviceptr;
typedef void *CUmodule;
typedef void *CUfunction;
typedef void *CUgraphicsResource;

// From CUDA's public ABI (cuda.h, cudaEGL.h).
typedef enum {
    CU_MEMORYTYPE_HOST = 1,
    CU_MEMORYTYPE_DEVICE = 2,
    CU_MEMORYTYPE_ARRAY = 3
} CUmemorytype;
typedef void *CUarray;
typedef struct {
    size_t srcXInBytes, srcY;
    CUmemorytype srcMemoryType;
    const void *srcHost;
    CUdeviceptr srcDevice;
    void *srcArray;
    size_t srcPitch;
    size_t dstXInBytes, dstY;
    CUmemorytype dstMemoryType;
    void *dstHost;
    CUdeviceptr dstDevice;
    void *dstArray;
    size_t dstPitch;
    size_t WidthInBytes, Height;
} CUDA_MEMCPY2D;
#endif

// What pace_nvenc_formats() reports, and pace_nvenc_open() takes.
#define PACE_NVENC_H264 1
#define PACE_NVENC_HEVC 2
#define PACE_NVENC_HEVC_444 4
#define PACE_NVENC_AV1 8

struct pace_nvenc {
#ifdef _WIN32
    HMODULE nvenc_lib;
#else
    void *cuda_lib;
    void *nvenc_lib;
    CUresult (*cuCtxDestroy)(CUcontext);
    CUresult (*cuCtxPushCurrent)(CUcontext);
    CUresult (*cuCtxPopCurrent)(CUcontext *);
    CUresult (*cuMemFree)(CUdeviceptr);
    CUresult (*cuMemcpy2D)(const CUDA_MEMCPY2D *);
    CUresult (*cuMemHostRegister)(void *, size_t, unsigned);
    CUresult (*cuMemHostUnregister)(void *);
    CUresult (*cuMemAllocPitch)(CUdeviceptr *, size_t *, size_t, size_t, unsigned);
    CUresult (*cuModuleLoadData)(CUmodule *, const void *);
    CUresult (*cuModuleUnload)(CUmodule);
    CUresult (*cuModuleGetFunction)(CUfunction *, CUmodule, const char *);
    CUresult (*cuLaunchKernel)(CUfunction, unsigned, unsigned, unsigned, unsigned, unsigned,
                               unsigned, unsigned, void *, void **, void **);
    CUresult (*cuCtxSynchronize)(void);
    CUresult (*cuGraphicsGLRegisterImage)(CUgraphicsResource *, unsigned, unsigned, unsigned);
    CUresult (*cuGraphicsMapResources)(unsigned, CUgraphicsResource *, void *);
    CUresult (*cuGraphicsUnmapResources)(unsigned, CUgraphicsResource *, void *);
    CUresult (*cuGraphicsSubResourceGetMappedArray)(CUarray *, CUgraphicsResource, unsigned,
                                                    unsigned);
    CUresult (*cuGraphicsUnregisterResource)(CUgraphicsResource);
    CUcontext ctx;
    CUdeviceptr frame; // the picture to encode, packed BGRX, on the GPU
    void *pinned;      // host memory page-locked for faster uploads, if any
    // A larger picture uploads go to, scaled down into `frame` before an
    // encode (pace_nvenc_scaler()), with the kernel that does it.
    CUdeviceptr source;
    size_t source_pitch;
    int source_width, source_height;
    CUmodule module;
    CUfunction scale;
    // DMA-BUFs imported so far, each until the stream's buffers change.
    struct imported {
        int fd;
        ino_t ino;
        uint32_t serial;
        void *image;      // EGLImage
        unsigned texture; // the OpenGL texture made of it
    } imports[8];
    int n_imports;
    void *gl; // the OpenGL context (EGLContext) the textures are in
    // The texture the imports are copied into, and CUDA's name for it.
    unsigned staging;
    CUgraphicsResource staged;
    // The same texture as NVENC's input, when it takes it: the encode then
    // reads the texture, and nothing is copied into `frame`. `staged_array`
    // is the CUDA array it was registered as.
    NV_ENC_REGISTERED_PTR staged_input;
    CUarray staged_array;
#endif
    size_t frame_pitch; // of the registered frame; 0 for a texture

    NV_ENCODE_API_FUNCTION_LIST fn;
    void *enc;
    NV_ENC_INITIALIZE_PARAMS init;
    NV_ENC_CONFIG config;
    NV_ENC_REGISTERED_PTR registered;
    NV_ENC_OUTPUT_PTR bitstream;
    int width, height;
    // The frame's bytes are R, G, B, A rather than B, G, R, A: what a
    // DMA-BUF copied through an OpenGL texture of the RGBA8 format holds.
    int rgba;
    uint64_t frames_in;
    // Recovery (pace_nvenc_invalidate()): the reference frames kept, 0
    // when this encoder does not recover, and the timestamp of the last
    // IDR, before which nothing can be referred to.
    int dpb;
    uint64_t last_idr;

    uint8_t *out;
    size_t out_cap;

    // Microseconds the last encode spent copying pixels in, and encoding.
    uint32_t upload_us, encode_us;
    uint32_t avg_qp; // the last frame's average quantizer
};

#ifdef _WIN32
static uint64_t now_us(void) {
    LARGE_INTEGER count, frequency;
    QueryPerformanceCounter(&count);
    QueryPerformanceFrequency(&frequency);
    return (uint64_t)(count.QuadPart / frequency.QuadPart) * 1000000u +
           (uint64_t)(count.QuadPart % frequency.QuadPart) * 1000000u /
               (uint64_t)frequency.QuadPart;
}
#else
static uint64_t now_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000u + (uint64_t)ts.tv_nsec / 1000u;
}
#endif

static void set_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || errlen == 0) return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(err, errlen, fmt, ap);
    va_end(ap);
}

// Why a session would not open, by NVENC's status: the session limit of a
// consumer GPU shows as out of memory or a refused client key, and a driver
// that cannot drive the GPU (one updated but not yet loaded) as no device.
static const char *open_failure(NVENCSTATUS st) {
    switch (st) {
    case NV_ENC_ERR_OUT_OF_MEMORY:
    case NV_ENC_ERR_INCOMPATIBLE_CLIENT_KEY:
        return "consumer GPUs allow a limited number of sessions at once";
    case NV_ENC_ERR_NO_ENCODE_DEVICE:
    case NV_ENC_ERR_UNSUPPORTED_DEVICE:
    case NV_ENC_ERR_INVALID_ENCODERDEVICE:
    case NV_ENC_ERR_INVALID_DEVICE:
    case NV_ENC_ERR_DEVICE_NOT_EXIST:
        return "the driver cannot encode on this GPU";
    case NV_ENC_ERR_INVALID_VERSION:
        return "the driver is older than the NVENC API this build needs";
    default:
        return "the driver refused it";
    }
}

static const char *last_error(struct pace_nvenc *e) {
    if (e->enc && e->fn.nvEncGetLastErrorString) {
        const char *s = e->fn.nvEncGetLastErrorString(e->enc);
        if (s && *s) return s;
    }
    return "no detail";
}

#ifdef _WIN32
void pace_nvenc_close(struct pace_nvenc *e) {
    if (!e) return;
    if (e->enc) {
        if (e->registered) e->fn.nvEncUnregisterResource(e->enc, e->registered);
        if (e->bitstream) e->fn.nvEncDestroyBitstreamBuffer(e->enc, e->bitstream);
        e->fn.nvEncDestroyEncoder(e->enc);
    }
    // NVIDIA's library stays loaded (see the top of this file).
    free(e->out);
    free(e);
}

// Opens NVIDIA's library and an encode session on `device`, an
// ID3D11Device on the NVIDIA GPU. On failure fills `err`;
// pace_nvenc_close() cleans up either way.
static int start_session(struct pace_nvenc *e, void *device, char *err, size_t errlen) {
    // The driver installs it in System32, and nowhere else is searched.
    e->nvenc_lib = LoadLibraryExW(L"nvEncodeAPI64.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!e->nvenc_lib) {
        set_err(err, errlen, "NVIDIA's encoder library (nvEncodeAPI64.dll) is not installed");
        return -1;
    }
    typedef NVENCSTATUS(NVENCAPI * create_fn)(NV_ENCODE_API_FUNCTION_LIST *);
    typedef NVENCSTATUS(NVENCAPI * version_fn)(uint32_t *);
    // A function pointer travels as a data pointer here; Windows and every
    // compiler targeting it give both the same size and representation.
    FARPROC create_proc = GetProcAddress(e->nvenc_lib, "NvEncodeAPICreateInstance");
    FARPROC version_proc = GetProcAddress(e->nvenc_lib, "NvEncodeAPIGetMaxSupportedVersion");
    if (!create_proc || !version_proc) {
        set_err(err, errlen, "NVIDIA's encoder library is missing expected functions");
        return -1;
    }
    create_fn create_instance;
    version_fn max_version;
    memcpy(&create_instance, &create_proc, sizeof create_instance);
    memcpy(&max_version, &version_proc, sizeof max_version);

    uint32_t driver_version = 0;
    max_version(&driver_version);
    uint32_t wanted = (NVENCAPI_MAJOR_VERSION << 4) | NVENCAPI_MINOR_VERSION;
    if (driver_version < wanted) {
        set_err(err, errlen,
                "NVIDIA driver is too old for NVENC API %d.%d: it has %u.%u (needs driver 531.61 "
                "or newer)",
                NVENCAPI_MAJOR_VERSION, NVENCAPI_MINOR_VERSION, driver_version >> 4,
                driver_version & 0xf);
        return -1;
    }

    e->fn.version = NV_ENCODE_API_FUNCTION_LIST_VER;
    NVENCSTATUS st = create_instance(&e->fn);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC is not available (status %d)", st);
        return -1;
    }

    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS open = {0};
    open.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
    open.deviceType = NV_ENC_DEVICE_TYPE_DIRECTX;
    open.device = device;
    open.apiVersion = NVENCAPI_VERSION;
    st = e->fn.nvEncOpenEncodeSessionEx(&open, &e->enc);
    if (st != NV_ENC_SUCCESS) {
        // What it made is still destroyed (pace_nvenc_close()), as NVENC
        // asks of a session that failed to open.
        set_err(err, errlen, "cannot open an NVENC session (status %d): %s", st,
                open_failure(st));
        return -1;
    }
    return 0;
}
#else
// ---------------------------------------------------------------------
// EGL, for importing DMA-BUFs: one display on the NVIDIA GPU for the whole
// process, opened the first time it is needed. libEGL is opened at run
// time; the few names used are declared here.

typedef void *EGLDisplay;
typedef void *EGLImage;
typedef void *EGLDeviceEXT;
typedef int32_t EGLint;
typedef intptr_t EGLAttrib;
typedef unsigned int EGLBoolean;
typedef unsigned int EGLenum;

#define EGL_NONE 0x3038
#define EGL_EXTENSIONS 0x3055
#define EGL_WIDTH 0x3057
#define EGL_HEIGHT 0x3056
#define EGL_PLATFORM_DEVICE_EXT 0x313F
#define EGL_CUDA_DEVICE_NV 0x323A
#define EGL_LINUX_DMA_BUF_EXT 0x3270
#define EGL_LINUX_DRM_FOURCC_EXT 0x3271
#define EGL_DMA_BUF_PLANE0_FD_EXT 0x3272
#define EGL_DMA_BUF_PLANE0_OFFSET_EXT 0x3273
#define EGL_DMA_BUF_PLANE0_PITCH_EXT 0x3274
#define EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT 0x3443
#define EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT 0x3444
#define EGL_OPENGL_API 0x30A2
#define GL_TEXTURE_2D 0x0DE1
#define GL_RGBA8 0x8058
#define GL_TEXTURE_MIN_FILTER 0x2801
#define GL_NEAREST 0x2600

static struct {
    pthread_once_t once;
    int ok;
    char why[200];
    EGLDisplay display;
    EGLImage (*CreateImageKHR)(EGLDisplay, void *, EGLenum, void *, const EGLint *);
    EGLBoolean (*DestroyImageKHR)(EGLDisplay, EGLImage);
    EGLBoolean (*QueryDmaBufModifiersEXT)(EGLDisplay, EGLint, EGLint, uint64_t *, EGLBoolean *,
                                          EGLint *);
    EGLBoolean (*BindAPI)(EGLenum);
    void *(*CreateContext)(EGLDisplay, void *, void *, const EGLint *);
    EGLBoolean (*DestroyContext)(EGLDisplay, void *);
    EGLBoolean (*MakeCurrent)(EGLDisplay, void *, void *, void *);
    void *(*GetCurrentContext)(void);
    void (*GenTextures)(int, unsigned *);
    void (*DeleteTextures)(int, const unsigned *);
    void (*BindTexture)(unsigned, unsigned);
    void (*EGLImageTargetTexture2DOES)(unsigned, void *);
    void (*TexStorage2D)(unsigned, int, unsigned, int, int);
    void (*TexParameteri)(unsigned, unsigned, int);
    void (*CopyImageSubData)(unsigned, unsigned, int, int, int, int, unsigned, unsigned, int, int,
                             int, int, int, int, int);
    unsigned (*GetError)(void);
} egl = {.once = PTHREAD_ONCE_INIT};

static void egl_open(void) {
    void *lib = dlopen("libEGL.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!lib) {
        snprintf(egl.why, sizeof egl.why, "libEGL.so.1 is not installed");
        return;
    }
    void *(*get_proc)(const char *) = dlsym(lib, "eglGetProcAddress");
    EGLBoolean (*initialize)(EGLDisplay, EGLint *, EGLint *) = dlsym(lib, "eglInitialize");
    const char *(*query_string)(EGLDisplay, EGLint) = dlsym(lib, "eglQueryString");
    if (!get_proc || !initialize || !query_string) {
        snprintf(egl.why, sizeof egl.why, "libEGL lacks eglGetProcAddress");
        return;
    }
    EGLBoolean (*query_devices)(EGLint, EGLDeviceEXT *, EGLint *) =
        get_proc("eglQueryDevicesEXT");
    EGLBoolean (*device_attrib)(EGLDeviceEXT, EGLint, EGLAttrib *) =
        get_proc("eglQueryDeviceAttribEXT");
    EGLDisplay (*platform_display)(EGLenum, void *, const EGLint *) =
        get_proc("eglGetPlatformDisplayEXT");
    egl.CreateImageKHR = get_proc("eglCreateImageKHR");
    egl.DestroyImageKHR = get_proc("eglDestroyImageKHR");
    egl.QueryDmaBufModifiersEXT = get_proc("eglQueryDmaBufModifiersEXT");
    egl.BindAPI = dlsym(lib, "eglBindAPI");
    egl.CreateContext = dlsym(lib, "eglCreateContext");
    egl.DestroyContext = dlsym(lib, "eglDestroyContext");
    egl.MakeCurrent = dlsym(lib, "eglMakeCurrent");
    egl.GetCurrentContext = dlsym(lib, "eglGetCurrentContext");
    egl.GenTextures = get_proc("glGenTextures");
    egl.DeleteTextures = get_proc("glDeleteTextures");
    egl.BindTexture = get_proc("glBindTexture");
    egl.EGLImageTargetTexture2DOES = get_proc("glEGLImageTargetTexture2DOES");
    egl.TexStorage2D = get_proc("glTexStorage2D");
    egl.TexParameteri = get_proc("glTexParameteri");
    egl.CopyImageSubData = get_proc("glCopyImageSubData");
    egl.GetError = get_proc("glGetError");
    if (!query_devices || !device_attrib || !platform_display || !egl.CreateImageKHR ||
        !egl.DestroyImageKHR || !egl.QueryDmaBufModifiersEXT || !egl.BindAPI ||
        !egl.CreateContext || !egl.DestroyContext || !egl.MakeCurrent || !egl.GetCurrentContext ||
        !egl.GenTextures ||
        !egl.DeleteTextures || !egl.BindTexture || !egl.EGLImageTargetTexture2DOES ||
        !egl.TexStorage2D || !egl.TexParameteri || !egl.CopyImageSubData || !egl.GetError) {
        snprintf(egl.why, sizeof egl.why, "EGL cannot list GPUs or import DMA-BUFs");
        return;
    }
    // The GPU CUDA calls device 0, which is the one every encoder here
    // opens: the one EGL device that says it is that CUDA device.
    EGLDeviceEXT devices[16];
    EGLint n = 0;
    if (!query_devices(16, devices, &n)) n = 0;
    EGLDeviceEXT device = NULL;
    for (EGLint i = 0; i < n && !device; i++) {
        EGLAttrib cuda = -1;
        if (device_attrib(devices[i], EGL_CUDA_DEVICE_NV, &cuda) && cuda == 0) device = devices[i];
    }
    if (!device) {
        snprintf(egl.why, sizeof egl.why, "EGL lists no NVIDIA GPU");
        return;
    }
    egl.display = platform_display(EGL_PLATFORM_DEVICE_EXT, device, NULL);
    EGLint major, minor;
    if (!egl.display || !initialize(egl.display, &major, &minor)) {
        snprintf(egl.why, sizeof egl.why, "EGL would not open the NVIDIA GPU");
        return;
    }
    const char *ext = query_string(egl.display, EGL_EXTENSIONS);
    if (!ext || !strstr(ext, "EGL_EXT_image_dma_buf_import_modifiers") ||
        !strstr(ext, "EGL_KHR_surfaceless_context") || !strstr(ext, "EGL_KHR_no_config_context")) {
        snprintf(egl.why, sizeof egl.why, "the NVIDIA GPU's EGL imports no DMA-BUFs");
        return;
    }
    egl.ok = 1;
}

// The DMA-BUF layouts (format modifiers) of `fourcc` (a DRM format) that
// this machine's NVIDIA GPU can import, at most `cap` of them into `out`.
// Returns how many, or -1 with `err` filled when it imports none.
int pace_nvenc_dmabuf_modifiers(uint32_t fourcc, uint64_t *out, int cap, char *err,
                                 size_t errlen) {
    pthread_once(&egl.once, egl_open);
    if (!egl.ok) {
        set_err(err, errlen, "%s", egl.why);
        return -1;
    }
    uint64_t found[64];
    EGLBoolean external[64];
    EGLint n = 0;
    if (!egl.QueryDmaBufModifiersEXT(egl.display, (EGLint)fourcc, 64, found, external, &n)) {
        set_err(err, errlen, "EGL would not list DMA-BUF layouts");
        return -1;
    }
    // A layout only the GPU's texture units read (external_only) is left
    // out: CUDA copies from the buffer itself.
    int kept = 0;
    for (EGLint i = 0; i < n && kept < cap; i++)
        if (!external[i]) out[kept++] = found[i];
    return kept;
}

// Makes the encoder's OpenGL context current on this thread, creating it
// the first time; it is left current, so the next frame finds it so and
// pays nothing. Returns 0, or -1 with `err` filled: also when the context
// is still current on another thread, which never let it go.
static int gl_enter(struct pace_nvenc *e, char *err, size_t errlen) {
    if (!e->gl) {
        egl.BindAPI(EGL_OPENGL_API);
        EGLint none[] = {EGL_NONE};
        e->gl = egl.CreateContext(egl.display, NULL /* no config */, NULL, none);
        if (!e->gl) {
            set_err(err, errlen, "EGL would not make an OpenGL context on the NVIDIA GPU");
            return -1;
        }
    }
    if (egl.GetCurrentContext() == e->gl) return 0;
    if (!egl.MakeCurrent(egl.display, NULL, NULL, e->gl)) {
        set_err(err, errlen, "EGL would not make its OpenGL context current");
        return -1;
    }
    return 0;
}

static void gl_leave(void) { egl.MakeCurrent(egl.display, NULL, NULL, NULL); }

// Forgets every imported DMA-BUF. The CUDA context must be current.
static void drop_imports(struct pace_nvenc *e) {
    if (e->n_imports && gl_enter(e, NULL, 0) == 0) {
        for (int i = 0; i < e->n_imports; i++) {
            if (e->imports[i].texture) egl.DeleteTextures(1, &e->imports[i].texture);
            if (e->imports[i].image) egl.DestroyImageKHR(egl.display, e->imports[i].image);
        }
    }
    e->n_imports = 0;
}

// Makes the texture imports are copied into, `width` by `height`, and
// has CUDA know it. The OpenGL context must be current. 0, or a CUDA error.
static CUresult make_staging(struct pace_nvenc *e, int width, int height) {
    egl.GenTextures(1, &e->staging);
    egl.BindTexture(GL_TEXTURE_2D, e->staging);
    egl.TexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, width, height);
    egl.BindTexture(GL_TEXTURE_2D, 0);
    CUresult cr = e->cuGraphicsGLRegisterImage(&e->staged, e->staging, GL_TEXTURE_2D,
                                               1 /* read only */);
    if (cr) {
        egl.DeleteTextures(1, &e->staging);
        e->staging = 0;
        e->staged = NULL;
    }
    return cr;
}

// Has CUDA hold the staging texture as an array, for reading. The OpenGL
// and CUDA contexts must be current. 0, or a CUDA error.
static CUresult map_staged(struct pace_nvenc *e, CUarray *array) {
    CUresult cr = e->cuGraphicsMapResources(1, &e->staged, NULL);
    if (cr) return cr;
    cr = e->cuGraphicsSubResourceGetMappedArray(array, e->staged, 0, 0);
    if (cr) e->cuGraphicsUnmapResources(1, &e->staged, NULL);
    return cr;
}

// Offers NVENC the staging texture's array as its input. Returns whether
// it took it.
static int register_staged(struct pace_nvenc *e, CUarray array) {
    if (e->staged_input) e->fn.nvEncUnregisterResource(e->enc, e->staged_input);
    e->staged_input = NULL;
    NV_ENC_REGISTER_RESOURCE reg = {0};
    reg.version = NV_ENC_REGISTER_RESOURCE_VER;
    reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_CUDAARRAY;
    reg.width = (uint32_t)e->width;
    reg.height = (uint32_t)e->height;
    reg.pitch = (uint32_t)e->width * 4;
    reg.resourceToRegister = array;
    reg.bufferFormat = NV_ENC_BUFFER_FORMAT_ABGR;
    reg.bufferUsage = NV_ENC_INPUT_IMAGE;
    if (e->fn.nvEncRegisterResource(e->enc, &reg) != NV_ENC_SUCCESS) return 0;
    e->staged_input = reg.registeredResource;
    e->staged_array = array;
    return 1;
}

// Lets go of the calling thread: the OpenGL context DMA-BUF copies left
// current on it no longer is, so another thread may copy and encode.
void pace_nvenc_rest(struct pace_nvenc *e) {
    if (e->gl && egl.GetCurrentContext() == e->gl) gl_leave();
}

void pace_nvenc_close(struct pace_nvenc *e) {
    if (!e) return;
    if (e->ctx) e->cuCtxPushCurrent(e->ctx);
    if (e->enc) {
        if (e->registered) e->fn.nvEncUnregisterResource(e->enc, e->registered);
        if (e->staged_input) e->fn.nvEncUnregisterResource(e->enc, e->staged_input);
        if (e->bitstream) e->fn.nvEncDestroyBitstreamBuffer(e->enc, e->bitstream);
        e->fn.nvEncDestroyEncoder(e->enc);
    }
    if (e->ctx) {
        drop_imports(e);
        if (e->staged) e->cuGraphicsUnregisterResource(e->staged);
        if (e->staging && gl_enter(e, NULL, 0) == 0) egl.DeleteTextures(1, &e->staging);
        // Not current on this thread from here on; a context another thread
        // never let go of is destroyed when that thread does, or ends.
        if (e->gl) {
            pace_nvenc_rest(e);
            egl.DestroyContext(egl.display, e->gl);
        }
        if (e->pinned) e->cuMemHostUnregister(e->pinned);
        if (e->frame) e->cuMemFree(e->frame);
        if (e->source) e->cuMemFree(e->source);
        if (e->module) e->cuModuleUnload(e->module);
        CUcontext dummy;
        e->cuCtxPopCurrent(&dummy);
        e->cuCtxDestroy(e->ctx);
    }
    // NVIDIA's libraries stay loaded (see the top of this file).
    free(e->out);
    free(e);
}

// Opens NVIDIA's libraries, a CUDA context and an encode session. On
// success returns 0 with the context current on this thread; the caller
// pops it. On failure fills `err`; pace_nvenc_close() cleans up either way.
static int start_session(struct pace_nvenc *e, char *err, size_t errlen) {
    e->cuda_lib = dlopen("libcuda.so.1", RTLD_NOW | RTLD_LOCAL);
    e->nvenc_lib = dlopen("libnvidia-encode.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!e->cuda_lib || !e->nvenc_lib) {
        set_err(err, errlen, "NVIDIA driver libraries not found (%s)",
                e->cuda_lib ? "libnvidia-encode.so.1" : "libcuda.so.1");
        return -1;
    }

    CUresult (*cuInit)(unsigned) = dlsym(e->cuda_lib, "cuInit");
    CUresult (*cuDeviceGet)(CUdevice *, int) = dlsym(e->cuda_lib, "cuDeviceGet");
    CUresult (*cuCtxCreate)(CUcontext *, unsigned, CUdevice) =
        dlsym(e->cuda_lib, "cuCtxCreate_v2");
    e->cuCtxDestroy = dlsym(e->cuda_lib, "cuCtxDestroy_v2");
    e->cuCtxPushCurrent = dlsym(e->cuda_lib, "cuCtxPushCurrent_v2");
    e->cuCtxPopCurrent = dlsym(e->cuda_lib, "cuCtxPopCurrent_v2");
    e->cuMemFree = dlsym(e->cuda_lib, "cuMemFree_v2");
    e->cuMemcpy2D = dlsym(e->cuda_lib, "cuMemcpy2D_v2");
    e->cuMemHostRegister = dlsym(e->cuda_lib, "cuMemHostRegister_v2");
    e->cuMemHostUnregister = dlsym(e->cuda_lib, "cuMemHostUnregister");
    e->cuMemAllocPitch = dlsym(e->cuda_lib, "cuMemAllocPitch_v2");
    // Only scaling needs these; it checks for them itself.
    e->cuModuleLoadData = dlsym(e->cuda_lib, "cuModuleLoadData");
    e->cuModuleUnload = dlsym(e->cuda_lib, "cuModuleUnload");
    e->cuModuleGetFunction = dlsym(e->cuda_lib, "cuModuleGetFunction");
    e->cuLaunchKernel = dlsym(e->cuda_lib, "cuLaunchKernel");
    e->cuCtxSynchronize = dlsym(e->cuda_lib, "cuCtxSynchronize");
    // Only DMA-BUF import needs these; it checks for them itself.
    e->cuGraphicsGLRegisterImage = dlsym(e->cuda_lib, "cuGraphicsGLRegisterImage");
    e->cuGraphicsMapResources = dlsym(e->cuda_lib, "cuGraphicsMapResources");
    e->cuGraphicsUnmapResources = dlsym(e->cuda_lib, "cuGraphicsUnmapResources");
    e->cuGraphicsSubResourceGetMappedArray =
        dlsym(e->cuda_lib, "cuGraphicsSubResourceGetMappedArray");
    e->cuGraphicsUnregisterResource = dlsym(e->cuda_lib, "cuGraphicsUnregisterResource");
    NVENCSTATUS(NVENCAPI * create_instance)(NV_ENCODE_API_FUNCTION_LIST *) =
        dlsym(e->nvenc_lib, "NvEncodeAPICreateInstance");
    NVENCSTATUS(NVENCAPI * max_version)(uint32_t *) =
        dlsym(e->nvenc_lib, "NvEncodeAPIGetMaxSupportedVersion");
    if (!cuInit || !cuDeviceGet || !cuCtxCreate || !e->cuCtxDestroy || !e->cuCtxPushCurrent ||
        !e->cuCtxPopCurrent || !e->cuMemFree || !e->cuMemcpy2D || !e->cuMemHostRegister ||
        !e->cuMemHostUnregister || !e->cuMemAllocPitch || !create_instance || !max_version) {
        set_err(err, errlen, "NVIDIA driver libraries are missing expected functions");
        return -1;
    }

    uint32_t driver_version = 0;
    max_version(&driver_version);
    uint32_t wanted = (NVENCAPI_MAJOR_VERSION << 4) | NVENCAPI_MINOR_VERSION;
    if (driver_version < wanted) {
        set_err(err, errlen, "NVIDIA driver is too old for NVENC API %d.%d (needs 530 or newer)",
                NVENCAPI_MAJOR_VERSION, NVENCAPI_MINOR_VERSION);
        return -1;
    }

    CUresult cr;
    CUdevice device;
    if ((cr = cuInit(0)) || (cr = cuDeviceGet(&device, 0)) ||
        (cr = cuCtxCreate(&e->ctx, 0, device))) {
        e->ctx = NULL;
        // CUDA's name for it: a GPU out of memory may say "already
        // acquired" (210) rather than "out of memory" (2).
        CUresult (*error_name)(CUresult, const char **) = dlsym(e->cuda_lib, "cuGetErrorName");
        const char *name = NULL;
        if (!error_name || error_name(cr, &name) || !name) name = "an unknown error";
        set_err(err, errlen, "cannot start CUDA on the NVIDIA GPU (error %d, %s)", cr, name);
        return -1;
    }
    // The context stays current on this thread until the caller pops it;
    // later calls push it for themselves, so the encoder may be used from
    // another thread.

    e->fn.version = NV_ENCODE_API_FUNCTION_LIST_VER;
    NVENCSTATUS st = create_instance(&e->fn);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC is not available (status %d)", st);
        return -1;
    }

    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS open = {0};
    open.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
    open.deviceType = NV_ENC_DEVICE_TYPE_CUDA;
    open.device = e->ctx;
    open.apiVersion = NVENCAPI_VERSION;
    st = e->fn.nvEncOpenEncodeSessionEx(&open, &e->enc);
    if (st != NV_ENC_SUCCESS) {
        // What it made is still destroyed (pace_nvenc_close()), as NVENC
        // asks of a session that failed to open.
        set_err(err, errlen, "cannot open an NVENC session (status %d): %s", st,
                open_failure(st));
        return -1;
    }
    return 0;
}

#endif

static int guid_equal(const GUID *a, const GUID *b) { return memcmp(a, b, sizeof *a) == 0; }

// Which formats the GPU encodes, as PACE_NVENC_* bits, or -1 on an API error
// with `err` filled.
static int query_formats(struct pace_nvenc *e, char *err, size_t errlen) {
    uint32_t total = 0;
    NVENCSTATUS st = e->fn.nvEncGetEncodeGUIDCount(e->enc, &total);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC codec count failed (status %d: %s)", st, last_error(e));
        return -1;
    }
    if (total == 0) return 0;
    GUID stack_guids[16];
    GUID *guids = stack_guids;
    if (total > 16) {
        guids = calloc(total, sizeof *guids);
        if (!guids) {
            set_err(err, errlen, "out of memory");
            return -1;
        }
    }
    uint32_t count = 0;
    st = e->fn.nvEncGetEncodeGUIDs(e->enc, guids, total, &count);
    if (st != NV_ENC_SUCCESS) {
        if (guids != stack_guids) free(guids);
        set_err(err, errlen, "NVENC codec list failed (status %d: %s)", st, last_error(e));
        return -1;
    }
    int formats = 0;
    for (uint32_t i = 0; i < count && i < total; i++) {
        if (guid_equal(&guids[i], &NV_ENC_CODEC_H264_GUID)) formats |= PACE_NVENC_H264;
        if (guid_equal(&guids[i], &NV_ENC_CODEC_HEVC_GUID)) formats |= PACE_NVENC_HEVC;
        if (guid_equal(&guids[i], &NV_ENC_CODEC_AV1_GUID)) formats |= PACE_NVENC_AV1;
    }
    if (guids != stack_guids) free(guids);
    if (formats & PACE_NVENC_HEVC) {
        NV_ENC_CAPS_PARAM caps = {0};
        caps.version = NV_ENC_CAPS_PARAM_VER;
        caps.capsToQuery = NV_ENC_CAPS_SUPPORT_YUV444_ENCODE;
        int yes = 0;
        if (e->fn.nvEncGetEncodeCaps(e->enc, NV_ENC_CODEC_HEVC_GUID, &caps, &yes) ==
                NV_ENC_SUCCESS &&
            yes)
            formats |= PACE_NVENC_HEVC_444;
    }
    return formats;
}

// The H.264 level for a picture `width` by `height` at `fps` that keeps
// `*refs` reference frames (ITU-T H.264 Table A-1), at most 5.2, which
// every decoder made for 1080p and up takes: the smallest whose picture
// rate and decoded picture buffer hold them. When 5.2's buffer holds
// fewer, *refs is cut to what it holds; when even 5.2 is too slow for
// the picture, 0 (NVENC chooses) and *refs as the level it chooses
// holds. A level chosen by size and rate alone, as NVENC does, holds 3
// to 4 frames at 1080p, and a decoder that sizes its buffer by the level
// would drop the frame a recovery frame refers back to.
static int h264_level(int width, int height, int fps, int *refs) {
    static const struct {
        int level, max_mbps, max_fs, max_dpb_mbs;
    } table[] = {
        {10, 1485, 99, 396},           {11, 3000, 396, 900},          {12, 6000, 396, 2376},
        {13, 11880, 396, 2376},        {20, 11880, 396, 2376},        {21, 19800, 792, 4752},
        {22, 20250, 1620, 8100},       {30, 40500, 1620, 8100},       {31, 108000, 3600, 18000},
        {32, 216000, 5120, 20480},     {40, 245760, 8192, 32768},     {41, 245760, 8192, 32768},
        {42, 522240, 8704, 34816},     {50, 589824, 22080, 110400},   {51, 983040, 36864, 184320},
        {52, 2073600, 36864, 184320},
    };
    long mbs = (long)((width + 15) / 16) * ((height + 15) / 16);
    long rate = mbs * (fps > 0 ? fps : 60);
    int n = (int)(sizeof table / sizeof table[0]);
    for (int i = 0; i < n; i++) {
        if (mbs > table[i].max_fs || rate > table[i].max_mbps) continue;
        int holds = (int)(table[i].max_dpb_mbs / mbs);
        if (holds >= *refs) return table[i].level;
        if (i == n - 1) {
            *refs = holds > 0 ? holds : 1;
            return table[i].level;
        }
    }
    // Faster than 5.2: level 6 holds 16 frames of up to 43,520
    // macroblocks (8K), which covers every picture this host makes.
    long holds6 = 696320 / mbs;
    if (holds6 < *refs) *refs = holds6 > 0 ? (int)holds6 : 1;
    return 0;
}

// Configures and starts the encoder of an open session: the same settings
// on every system. `codec_bit` is PACE_NVENC_H264, _HEVC or _AV1;
// `chroma444` asks for 4:4:4 (HEVC only), else 4:2:0; `preset_number` is
// NVENC's P1 to P3 as 1 to 3; `full_first_pass` has rate control look at
// each frame at full size first, not at a quarter of it; `h264_baseline`
// makes H.264 in Constrained Baseline, not High. Returns 0, or -1 with
// `err` filled.
// kbit/s to bit/s, worked in 64 bits and held to what NVENC's 32-bit
// settings carry.
static uint32_t kbps_to_bps(int kbps) {
    int64_t bps = (int64_t)kbps * 1000;
    if (bps < 1000) return 1000;
    if (bps > UINT32_MAX) return UINT32_MAX;
    return (uint32_t)bps;
}

static int configure(struct pace_nvenc *e, int width, int height, int fps, int bitrate_kbps,
                     int codec_bit, int chroma444, int preset_number, int full_first_pass,
                     int h264_baseline, char *err, size_t errlen) {
    int hevc = codec_bit == PACE_NVENC_HEVC;
    int av1 = codec_bit == PACE_NVENC_AV1;
    if (chroma444 && !hevc) {
        set_err(err, errlen, "4:4:4 is only built for HEVC");
        return -1;
    }
    int formats = query_formats(e, err, errlen);
    if (formats < 0) return -1;
    if (!(formats & codec_bit) || (chroma444 && !(formats & PACE_NVENC_HEVC_444))) {
        set_err(err, errlen, "this GPU's NVENC cannot encode %s%s",
                av1 ? "AV1" : hevc ? "HEVC" : "H.264", chroma444 ? " 4:4:4" : "");
        return -1;
    }

    GUID codec = av1    ? NV_ENC_CODEC_AV1_GUID
                 : hevc ? NV_ENC_CODEC_HEVC_GUID
                        : NV_ENC_CODEC_H264_GUID;
    // P1 is the fastest; each preset after it spends more GPU time on a
    // frame for a little fewer bits (docs/performance.md has both sides).
    GUID preset = preset_number >= 3   ? NV_ENC_PRESET_P3_GUID
                  : preset_number == 2 ? NV_ENC_PRESET_P2_GUID
                                       : NV_ENC_PRESET_P1_GUID;
    NV_ENC_TUNING_INFO tuning = NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;

    NVENCSTATUS st;
    NV_ENC_PRESET_CONFIG preset_config = {0};
    preset_config.version = NV_ENC_PRESET_CONFIG_VER;
    preset_config.presetCfg.version = NV_ENC_CONFIG_VER;
    st = e->fn.nvEncGetEncodePresetConfigEx(e->enc, codec, preset, tuning, &preset_config);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC preset lookup failed (status %d: %s)", st, last_error(e));
        return -1;
    }

    e->config = preset_config.presetCfg;
    e->config.version = NV_ENC_CONFIG_VER;
    e->config.profileGUID = av1         ? NV_ENC_AV1_PROFILE_MAIN_GUID
                            : !hevc     ? (h264_baseline ? NV_ENC_H264_PROFILE_BASELINE_GUID
                                                         : NV_ENC_H264_PROFILE_HIGH_GUID)
                            : chroma444 ? NV_ENC_HEVC_PROFILE_FREXT_GUID
                                        : NV_ENC_HEVC_PROFILE_MAIN_GUID;
    // No B-frames, and keyframes only when asked: a periodic keyframe is a
    // latency spike the viewer did not need.
    e->config.gopLength = NVENC_INFINITE_GOPLENGTH;
    e->config.frameIntervalP = 1;

    uint32_t bps = kbps_to_bps(bitrate_kbps);
    e->config.rcParams.rateControlMode = NV_ENC_PARAMS_RC_CBR;
    e->config.rcParams.averageBitRate = bps;
    e->config.rcParams.maxBitRate = bps;
    // A VBV of one frame keeps every frame near the same size, so none of
    // them queues behind a large one on the network.
    e->config.rcParams.vbvBufferSize = bps / (uint32_t)fps;
    e->config.rcParams.vbvInitialDelay = e->config.rcParams.vbvBufferSize;
    e->config.rcParams.zeroReorderDelay = 1;
    // What the ultra-low-latency tuning already chooses, said outright, so
    // no driver's preset adds lookahead, an AQ pass or a keyframe twice the
    // size of the frames around it.
    e->config.rcParams.enableLookahead = 0;
    e->config.rcParams.lookaheadDepth = 0;
    e->config.rcParams.enableAQ = 0;
    e->config.rcParams.enableTemporalAQ = 0;
    e->config.rcParams.strictGOPTarget = 0;
    e->config.rcParams.lowDelayKeyFrameScale = 1;
    // The presets used here look at each frame at a quarter of its size
    // before coding it, to learn what it will cost. In 4:4:4 that reading
    // is wrong: on steady motion the quantizer drifts for seconds, frames
    // come out at half their share and then a third over it. The same
    // look at full size holds every frame to its share, for about 1 ms
    // more a frame at 1080p (docs/performance.md, "Findings"). The caller
    // says when that is worth it.
    if (full_first_pass) e->config.rcParams.multiPass = NV_ENC_TWO_PASS_FULL_RESOLUTION;

    // Say which RGB-to-YUV matrix was used, so the viewer inverts the same
    // one: BT.709, limited range. H.264 and HEVC share the VUI layout; AV1
    // says it in its sequence header.
    NV_ENC_CONFIG_H264_VUI_PARAMETERS *vui = NULL;
    if (av1) {
        NV_ENC_CONFIG_AV1 *a = &e->config.encodeCodecConfig.av1Config;
        a->level = NV_ENC_LEVEL_AV1_AUTOSELECT;
        a->tier = NV_ENC_TIER_AV1_0;
        a->idrPeriod = NVENC_INFINITE_GOPLENGTH;
        a->repeatSeqHdr = 1; // a sequence header in front of every keyframe
        a->disableSeqHdr = 0;
        a->outputAnnexBFormat = 0; // low-overhead OBUs, each with its size
        a->chromaFormatIDC = 1;
        a->inputPixelBitDepthMinus8 = 0;
        a->pixelBitDepthMinus8 = 0;
        a->colorPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
        a->transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
        a->matrixCoefficients = NV_ENC_VUI_MATRIX_COEFFS_BT709;
        a->colorRange = 0;
    } else if (hevc) {
        NV_ENC_CONFIG_HEVC *h = &e->config.encodeCodecConfig.hevcConfig;
        h->idrPeriod = NVENC_INFINITE_GOPLENGTH;
        h->repeatSPSPPS = 1; // VPS, SPS and PPS in front of every keyframe
        h->sliceMode = 0;
        h->sliceModeData = 0;
        h->chromaFormatIDC = chroma444 ? 3 : 1;
        h->pixelBitDepthMinus8 = 0;
        // Never pad still frames with filler NALs under CBR.
        h->enableFillerDataInsertion = 0;
        vui = &h->hevcVUIParameters;
    } else {
        NV_ENC_CONFIG_H264 *h = &e->config.encodeCodecConfig.h264Config;
        h->idrPeriod = NVENC_INFINITE_GOPLENGTH;
        h->repeatSPSPPS = 1;
        h->sliceMode = 0;
        h->sliceModeData = 0;
        h->chromaFormatIDC = 1;
        h->enableFillerDataInsertion = 0;
        if (h264_baseline) {
            // What the profile leaves out, said outright.
            h->entropyCodingMode = NV_ENC_H264_ENTROPY_CODING_MODE_CAVLC;
            h->adaptiveTransformMode = NV_ENC_H264_ADAPTIVE_TRANSFORM_DISABLE;
            // No quantizer finer than 12. Below it a still picture's
            // largest coefficients (an intra block's DC) pass what CAVLC
            // may write in this profile (a level_prefix of 15 at most),
            // NVENC writes them anyway, and OpenH264's decoder, for which
            // this profile is asked, rejects the frame. At 12 they fit.
            e->config.rcParams.enableMinQP = 1;
            e->config.rcParams.minQP.qpIntra = 12;
            e->config.rcParams.minQP.qpInterP = 12;
            e->config.rcParams.minQP.qpInterB = 12;
        }
        vui = &h->h264VUIParameters;
    }
    // Recovery from a loss by referring back past it: the GPU must be able
    // to invalidate frames, and then keeps 16 reference frames (14 for
    // HEVC, 8 for AV1, its most) while predicting from one, as before, so
    // a frame lost a quarter of a second ago can still be recovered from
    // at 60 frames a second. In H.264 such a frame skips frame numbers:
    // the caller marks the stream as allowing that (nal.rs,
    // allow_frame_num_gaps), and answers with it only viewers whose
    // decoder takes it.
    //
    // HEVC holds 16 pictures at most, the one being decoded among them, so
    // 16 references made a stream no decoder has to take (NVENC wrote
    // sps_max_dec_pic_buffering_minus1 as 16). 15 is allowed, and still
    // one too many for Vulkan Video through libavcodec: it numbers a
    // picture's slot by its place in its own list, which holds the new
    // picture before it lets the oldest go, so the 17th picture took slot
    // 16 of NVIDIA's 16 and came out black, with every picture after it
    // built on that. 14 keeps every slot under 16.
    e->dpb = 0;
    {
        NV_ENC_CAPS_PARAM caps = {0};
        caps.version = NV_ENC_CAPS_PARAM_VER;
        caps.capsToQuery = NV_ENC_CAPS_SUPPORT_REF_PIC_INVALIDATION;
        int yes = 0;
        if (e->fn.nvEncGetEncodeCaps(e->enc, codec, &caps, &yes) == NV_ENC_SUCCESS && yes) {
            e->dpb = av1 ? 8 : hevc ? 14 : 16;
            if (av1) {
                e->config.encodeCodecConfig.av1Config.maxNumRefFramesInDPB = (uint32_t)e->dpb;
                e->config.encodeCodecConfig.av1Config.numFwdRefs = NV_ENC_NUM_REF_FRAMES_1;
            } else if (hevc) {
                e->config.encodeCodecConfig.hevcConfig.maxNumRefFramesInDPB = (uint32_t)e->dpb;
                e->config.encodeCodecConfig.hevcConfig.numRefL0 = NV_ENC_NUM_REF_FRAMES_1;
            } else {
                NV_ENC_CONFIG_H264 *h = &e->config.encodeCodecConfig.h264Config;
                h->level = (uint32_t)h264_level(width, height, fps, &e->dpb);
                h->maxNumRefFrames = (uint32_t)e->dpb;
                h->numRefL0 = NV_ENC_NUM_REF_FRAMES_1;
            }
        }
    }

    // H.264 says there is no reordering (max_num_reorder_frames 0, which
    // NVENC writes with the restrictions). Without it FFmpeg's decoder
    // guesses from the picture order, and the jump a recovery frame makes
    // over the frames it skips reads as reordering: it then holds every
    // later picture back by one frame for the rest of the stream.
    if (!hevc && !av1) vui->bitstreamRestrictionFlag = 1;
    if (vui) {
        vui->videoSignalTypePresentFlag = 1;
        vui->videoFormat = NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
        vui->videoFullRangeFlag = 0;
        vui->colourDescriptionPresentFlag = 1;
        vui->colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES_BT709;
        vui->transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
        vui->colourMatrix = NV_ENC_VUI_MATRIX_COEFFS_BT709;
    }

    e->init.version = NV_ENC_INITIALIZE_PARAMS_VER;
    e->init.encodeGUID = codec;
    e->init.presetGUID = preset;
    e->init.tuningInfo = tuning;
    e->init.encodeWidth = (uint32_t)width;
    e->init.encodeHeight = (uint32_t)height;
    e->init.darWidth = (uint32_t)width;
    e->init.darHeight = (uint32_t)height;
    e->init.maxEncodeWidth = (uint32_t)width;
    e->init.maxEncodeHeight = (uint32_t)height;
    e->init.frameRateNum = (uint32_t)fps;
    e->init.frameRateDen = 1;
    e->init.enablePTD = 1;
    e->init.encodeConfig = &e->config;
    // splitEncodeMode stays as zeroed, NV_ENC_SPLIT_AUTO_MODE: a GPU with
    // two encoders splits the frames its driver judges worth it. Forcing
    // the split for smaller pictures was never measured: the development
    // machine's GPU has one encoder (docs/performance.md, "Findings").
    st = e->fn.nvEncInitializeEncoder(e->enc, &e->init);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC rejected %dx%d at %d fps (status %d: %s)", width, height, fps,
                st, last_error(e));
        return -1;
    }
    return 0;
}

// Registers the frame NVENC is to read (CUDA memory or a Direct3D
// texture, packed BGRX either way) and makes the buffer coded frames come
// back in. Returns 0, or -1 with `err` filled.
static int register_frame(struct pace_nvenc *e, NV_ENC_INPUT_RESOURCE_TYPE type, void *frame,
                          char *err, size_t errlen) {
    NV_ENC_REGISTER_RESOURCE reg = {0};
    reg.version = NV_ENC_REGISTER_RESOURCE_VER;
    reg.resourceType = type;
    reg.width = (uint32_t)e->width;
    reg.height = (uint32_t)e->height;
    reg.pitch = (uint32_t)e->frame_pitch;
    reg.resourceToRegister = frame;
    reg.bufferFormat = e->rgba ? NV_ENC_BUFFER_FORMAT_ABGR : NV_ENC_BUFFER_FORMAT_ARGB;
    reg.bufferUsage = NV_ENC_INPUT_IMAGE;
    NVENCSTATUS st = e->fn.nvEncRegisterResource(e->enc, &reg);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC would not take the GPU frame (status %d: %s)", st,
                last_error(e));
        return -1;
    }
    e->registered = reg.registeredResource;

    NV_ENC_CREATE_BITSTREAM_BUFFER bs = {0};
    bs.version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER;
    st = e->fn.nvEncCreateBitstreamBuffer(e->enc, &bs);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC output buffer failed (status %d: %s)", st, last_error(e));
        return -1;
    }
    e->bitstream = bs.bitstreamBuffer;
    return 0;
}

// Encodes the registered picture `input`, of `pitch` bytes a row, as it is
// now. On success returns 0; *out points at the coded frame (Annex B for
// H.264 and HEVC, OBUs for AV1) that stays valid until the next call.
static int encode_frame(struct pace_nvenc *e, NV_ENC_REGISTERED_PTR input, uint32_t pitch,
                        int force_key, const uint8_t **out, size_t *out_len, int *keyframe,
                        char *err, size_t errlen) {
    uint64_t t1 = now_us();
    NV_ENC_MAP_INPUT_RESOURCE map = {0};
    map.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
    map.registeredResource = input;
    NVENCSTATUS st = e->fn.nvEncMapInputResource(e->enc, &map);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC could not map the GPU frame (status %d: %s)", st,
                last_error(e));
        return -1;
    }

    NV_ENC_PIC_PARAMS pic = {0};
    pic.version = NV_ENC_PIC_PARAMS_VER;
    pic.inputWidth = (uint32_t)e->width;
    pic.inputHeight = (uint32_t)e->height;
    pic.inputPitch = pitch;
    pic.inputBuffer = map.mappedResource;
    pic.outputBitstream = e->bitstream;
    pic.bufferFmt = map.mappedBufferFmt;
    pic.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
    uint64_t timestamp = e->frames_in++;
    pic.inputTimeStamp = timestamp;
    if (force_key) pic.encodePicFlags = NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS;
    st = e->fn.nvEncEncodePicture(e->enc, &pic);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC encode failed (status %d: %s)", st, last_error(e));
        e->fn.nvEncUnmapInputResource(e->enc, map.mappedResource);
        return -1;
    }

    NV_ENC_LOCK_BITSTREAM lock_out = {0};
    lock_out.version = NV_ENC_LOCK_BITSTREAM_VER;
    lock_out.outputBitstream = e->bitstream;
    st = e->fn.nvEncLockBitstream(e->enc, &lock_out);
    // The output lock waits for the encode to finish, so the frame can be
    // released for the next upload from here on.
    e->fn.nvEncUnmapInputResource(e->enc, map.mappedResource);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC output lock failed (status %d: %s)", st, last_error(e));
        return -1;
    }
    size_t n = lock_out.bitstreamSizeInBytes;
    if (n > e->out_cap) {
        uint8_t *grown = realloc(e->out, n + n / 2);
        if (!grown) {
            e->fn.nvEncUnlockBitstream(e->enc, e->bitstream);
            set_err(err, errlen, "out of memory");
            return -1;
        }
        e->out = grown;
        e->out_cap = n + n / 2;
    }
    memcpy(e->out, lock_out.bitstreamBufferPtr, n);
    *out = e->out;
    *out_len = n;
    *keyframe = lock_out.pictureType == NV_ENC_PIC_TYPE_IDR;
    if (*keyframe) e->last_idr = timestamp;
    e->avg_qp = lock_out.frameAvgQP;
    e->fn.nvEncUnlockBitstream(e->enc, e->bitstream);
    e->encode_us = (uint32_t)(now_us() - t1);
    return 0;
}

// The frames from `from` on (their input timestamps) were lost to a
// viewer: no frame after this refers to any of them. Returns 0, or -1 when
// the encoder cannot recover so (it keeps no frame from before them that
// came after the last IDR): the caller makes a keyframe instead.
static int invalidate(struct pace_nvenc *e, uint64_t from) {
    // The frame the next one refers to, `from - 1`, must still be among
    // the `dpb` newest, and not before the last IDR.
    if (!e->dpb || from <= e->last_idr || from > e->frames_in ||
        e->frames_in - from >= (uint64_t)e->dpb)
        return -1;
    for (uint64_t t = from; t < e->frames_in; t++)
        if (e->fn.nvEncInvalidateRefFrames(e->enc, t) != NV_ENC_SUCCESS) return -1;
    return 0;
}

// Changes the target bitrate without a keyframe.
static int reconfigure_bitrate(struct pace_nvenc *e, int bitrate_kbps, char *err,
                               size_t errlen) {
    uint32_t bps = kbps_to_bps(bitrate_kbps);
    uint32_t fps = e->init.frameRateNum ? e->init.frameRateNum : 60;
    e->config.rcParams.averageBitRate = bps;
    e->config.rcParams.maxBitRate = bps;
    e->config.rcParams.vbvBufferSize = bps / fps;
    e->config.rcParams.vbvInitialDelay = e->config.rcParams.vbvBufferSize;

    NV_ENC_RECONFIGURE_PARAMS re = {0};
    re.version = NV_ENC_RECONFIGURE_PARAMS_VER;
    re.reInitEncodeParams = e->init;
    re.reInitEncodeParams.encodeConfig = &e->config;
    NVENCSTATUS st = e->fn.nvEncReconfigureEncoder(e->enc, &re);
    if (st != NV_ENC_SUCCESS) {
        set_err(err, errlen, "NVENC bitrate change failed (status %d: %s)", st, last_error(e));
        return -1;
    }
    return 0;
}

#ifdef _WIN32

// Opens an encoder on `device` (an ID3D11Device on the NVIDIA GPU) that
// reads `texture` (an ID3D11Texture2D of that device, BGRA, `width` by
// `height`), which the caller keeps alive for as long as the encoder and
// writes between calls. `codec_bit`, `chroma444`, `preset_number`,
// `full_first_pass` and `h264_baseline` are as for configure().
struct pace_nvenc *pace_nvenc_open_d3d11(void *device, void *texture, int width, int height,
                                           int fps, int bitrate_kbps, int codec_bit,
                                           int chroma444, int preset_number, int full_first_pass,
                                           int h264_baseline, char *err, size_t errlen) {
    struct pace_nvenc *e = calloc(1, sizeof *e);
    if (!e) {
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    e->width = width;
    e->height = height;
    if (start_session(e, device, err, errlen) ||
        configure(e, width, height, fps, bitrate_kbps, codec_bit, chroma444, preset_number,
                  full_first_pass, h264_baseline, err, errlen) ||
        register_frame(e, NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX, texture, err, errlen)) {
        pace_nvenc_close(e);
        return NULL;
    }
    return e;
}

int pace_nvenc_encode(struct pace_nvenc *e, int force_key, const uint8_t **out,
                       size_t *out_len, int *keyframe, char *err, size_t errlen) {
    return encode_frame(e, e->registered, (uint32_t)e->frame_pitch, force_key, out, out_len,
                        keyframe, err, errlen);
}

int pace_nvenc_set_bitrate(struct pace_nvenc *e, int bitrate_kbps, char *err, size_t errlen) {
    return reconfigure_bitrate(e, bitrate_kbps, err, errlen);
}

int pace_nvenc_invalidate(struct pace_nvenc *e, uint64_t from) { return invalidate(e, from); }

#else

// Which formats this GPU's NVENC encodes, as PACE_NVENC_* bits, or -1
// with `err` filled when NVENC cannot start at all.
int pace_nvenc_formats(char *err, size_t errlen) {
    struct pace_nvenc *e = calloc(1, sizeof *e);
    if (!e) {
        set_err(err, errlen, "out of memory");
        return -1;
    }
    int formats = start_session(e, err, errlen) == 0 ? query_formats(e, err, errlen) : -1;
    if (e->ctx) {
        CUcontext popped;
        e->cuCtxPopCurrent(&popped);
    }
    pace_nvenc_close(e);
    return formats;
}

// `codec_bit` is PACE_NVENC_H264, _HEVC or _AV1; `chroma444` asks for
// 4:4:4 (HEVC only), else 4:2:0; `preset` is NVENC's P1 to P3 as 1 to 3;
// `full_first_pass` and `h264_baseline` are as for configure().
// `rgba`: the frame is filled from DMA-BUFs (pace_nvenc_dmabuf_copy()),
// whose bytes come R first, rather than uploaded as BGRX.
struct pace_nvenc *pace_nvenc_open(int width, int height, int fps, int bitrate_kbps, int codec_bit,
                                     int chroma444, int preset_number, int full_first_pass,
                                     int h264_baseline, int rgba, char *err, size_t errlen) {
    struct pace_nvenc *e = calloc(1, sizeof *e);
    if (!e) {
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    e->width = width;
    e->height = height;
    e->rgba = rgba;
    if (start_session(e, err, errlen)) goto fail_pop;
    if (configure(e, width, height, fps, bitrate_kbps, codec_bit, chroma444, preset_number,
                  full_first_pass, h264_baseline, err, errlen))
        goto fail_pop;

    CUresult cr =
        e->cuMemAllocPitch(&e->frame, &e->frame_pitch, (size_t)width * 4, (size_t)height, 16);
    if (cr) {
        e->frame = 0;
        set_err(err, errlen, "cannot allocate the frame on the GPU (CUDA error %d)", cr);
        goto fail_pop;
    }
    if (register_frame(e, NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR, (void *)e->frame, err, errlen))
        goto fail_pop;

    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    return e;

fail_pop:;
    CUcontext popped;
    if (e->ctx) e->cuCtxPopCurrent(&popped);
    // pace_nvenc_close() pushes the context itself before tearing down.
    pace_nvenc_close(e);
    return NULL;
}

// Page-locks host memory that uploads will come from, which lets the
// driver copy from it without an intermediate buffer. Optional: uploads
// work from any memory. Returns 0 on success.
int pace_nvenc_pin(struct pace_nvenc *e, void *addr, size_t len) {
    e->cuCtxPushCurrent(e->ctx);
    CUresult cr = e->cuMemHostRegister(addr, len, 0);
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    if (cr == 0) e->pinned = addr;
    return cr;
}

// Lets go of what pace_nvenc_pin() locked, before the memory goes or
// another encoder locks it.
void pace_nvenc_unpin(struct pace_nvenc *e) {
    if (!e->pinned) return;
    e->cuCtxPushCurrent(e->ctx);
    e->cuMemHostUnregister(e->pinned);
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    e->pinned = NULL;
}

// Has uploads go to a picture of `width` by `height`, larger than the one
// encoded, which pace_nvenc_scale() scales down with the kernel `ptx`
// (NUL-terminated PTX text, scale.ptx) names `pace_scale`. Returns 0, or
// -1 with `err` filled; the encoder then still takes pictures of its own
// size.
int pace_nvenc_scaler(struct pace_nvenc *e, int width, int height, const char *ptx, char *err,
                       size_t errlen) {
    if (!e->cuModuleLoadData || !e->cuModuleUnload || !e->cuModuleGetFunction ||
        !e->cuLaunchKernel || !e->cuCtxSynchronize) {
        set_err(err, errlen, "the NVIDIA driver's CUDA library has no way to run a kernel");
        return -1;
    }
    e->cuCtxPushCurrent(e->ctx);
    CUresult cr = e->cuModuleLoadData(&e->module, ptx);
    if (cr) {
        e->module = NULL;
        set_err(err, errlen, "the NVIDIA driver would not compile the scaling kernel (CUDA error %d)",
                cr);
        goto fail;
    }
    cr = e->cuModuleGetFunction(&e->scale, e->module, "pace_scale");
    if (cr) {
        set_err(err, errlen, "the scaling kernel is missing (CUDA error %d)", cr);
        goto fail;
    }
    cr = e->cuMemAllocPitch(&e->source, &e->source_pitch, (size_t)width * 4, (size_t)height, 16);
    if (cr) {
        e->source = 0;
        set_err(err, errlen, "cannot allocate the %dx%d picture on the GPU (CUDA error %d)", width,
                height, cr);
        goto fail;
    }
    e->source_width = width;
    e->source_height = height;
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    return 0;

fail:
    if (e->module) e->cuModuleUnload(e->module);
    e->module = NULL;
    e->scale = NULL;
    CUcontext popped;
    e->cuCtxPopCurrent(&popped);
    return -1;
}

// Scales the picture's pixels x..x+w, y..y+h from the larger picture
// uploads went to, and waits for it, so the encode reads them.
int pace_nvenc_scale(struct pace_nvenc *e, int x, int y, int w, int h, char *err,
                      size_t errlen) {
    if (!e->scale || x < 0 || y < 0 || w <= 0 || h <= 0 || x + w > e->width ||
        y + h > e->height) {
        set_err(err, errlen, "cannot scale %dx%d at %d,%d", w, h, x, y);
        return -1;
    }
    uint64_t t0 = now_us();
    unsigned long long src_pitch = e->source_pitch, dst_pitch = e->frame_pitch;
    unsigned src_w = (unsigned)e->source_width, src_h = (unsigned)e->source_height;
    unsigned dst_w = (unsigned)e->width, dst_h = (unsigned)e->height;
    unsigned x0 = (unsigned)x, y0 = (unsigned)y, uw = (unsigned)w, uh = (unsigned)h;
    void *args[] = {&e->source, &src_pitch, &src_w, &src_h, &e->frame, &dst_pitch,
                    &dst_w,     &dst_h,     &x0,    &y0,    &uw,       &uh};
    e->cuCtxPushCurrent(e->ctx);
    CUresult cr = e->cuLaunchKernel(e->scale, (uw + 15) / 16, (uh + 15) / 16, 1, 16, 16, 1, 0,
                                    NULL, args, NULL);
    if (!cr) cr = e->cuCtxSynchronize();
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    if (cr) {
        set_err(err, errlen, "scaling the picture on the GPU failed (CUDA error %d)", cr);
        return -1;
    }
    e->upload_us += (uint32_t)(now_us() - t0);
    return 0;
}

// Copies a rectangle of packed BGRX (blue first, 4 bytes a pixel) from
// host memory into the GPU frame at (x, y), or into the larger picture
// pace_nvenc_scaler() made. `stride` is the source's bytes per row. The
// rectangle must lie inside that picture.
int pace_nvenc_upload(struct pace_nvenc *e, const uint8_t *bgrx, int stride, int x, int y,
                       int w, int h, char *err, size_t errlen) {
    int width = e->source ? e->source_width : e->width;
    int height = e->source ? e->source_height : e->height;
    if (x < 0 || y < 0 || w <= 0 || h <= 0 || x + w > width || y + h > height) {
        set_err(err, errlen, "upload rectangle %dx%d at %d,%d is outside the frame", w, h, x, y);
        return -1;
    }
    uint64_t t0 = now_us();
    CUDA_MEMCPY2D copy = {0};
    copy.srcMemoryType = CU_MEMORYTYPE_HOST;
    copy.srcHost = bgrx;
    copy.srcPitch = (size_t)stride;
    copy.dstMemoryType = CU_MEMORYTYPE_DEVICE;
    copy.dstDevice = e->source ? e->source : e->frame;
    copy.dstPitch = e->source ? e->source_pitch : e->frame_pitch;
    copy.dstXInBytes = (size_t)x * 4;
    copy.dstY = (size_t)y;
    copy.WidthInBytes = (size_t)w * 4;
    copy.Height = (size_t)h;
    e->cuCtxPushCurrent(e->ctx);
    CUresult cr = e->cuMemcpy2D(&copy);
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    if (cr) {
        set_err(err, errlen, "copying pixels to the GPU failed (CUDA error %d)", cr);
        return -1;
    }
    e->upload_us = (uint32_t)(now_us() - t0);
    return 0;
}

// Encodes the GPU frame as it is now. On success returns 0; *out points
// at Annex B H.264 or HEVC that stays valid until the next call on this encoder.
// Returns 1, with `err` filled and nothing encoded, when the picture is
// read from the DMA-BUFs' texture and CUDA would not hand it over: the
// caller goes back to uploading pixels, with an encoder opened for that.
int pace_nvenc_encode(struct pace_nvenc *e, int force_key, const uint8_t **out,
                       size_t *out_len, int *keyframe, char *err, size_t errlen) {
    e->cuCtxPushCurrent(e->ctx);
    int rc;
    if (e->staged_input) {
        // Mapping the texture for CUDA waits for OpenGL's copies into it.
        CUarray array = NULL;
        CUresult cr = gl_enter(e, err, errlen) ? -1 : map_staged(e, &array);
        if (cr > 0)
            set_err(err, errlen, "CUDA would not map the picture's texture (CUDA error %d)", cr);
        if (!cr && array != e->staged_array && !register_staged(e, array)) {
            set_err(err, errlen, "NVENC would not take the picture's texture again");
            e->cuGraphicsUnmapResources(1, &e->staged, NULL);
            cr = -1;
        }
        if (cr) {
            rc = 1;
        } else {
            rc = encode_frame(e, e->staged_input, (uint32_t)e->width * 4, force_key, out, out_len,
                              keyframe, err, errlen);
            e->cuGraphicsUnmapResources(1, &e->staged, NULL);
        }
    } else {
        rc = encode_frame(e, e->registered, (uint32_t)e->frame_pitch, force_key, out, out_len,
                          keyframe, err, errlen);
    }
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    return rc;
}

// Changes the target bitrate without a keyframe.
int pace_nvenc_set_bitrate(struct pace_nvenc *e, int bitrate_kbps, char *err, size_t errlen) {
    e->cuCtxPushCurrent(e->ctx);
    int rc = reconfigure_bitrate(e, bitrate_kbps, err, errlen);
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    return rc;
}

// The frames from `from` on were lost to a viewer: no frame after this
// refers to them. 0, or -1 when only a keyframe can recover.
int pace_nvenc_invalidate(struct pace_nvenc *e, uint64_t from) {
    e->cuCtxPushCurrent(e->ctx);
    int rc = invalidate(e, from);
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    return rc;
}

// Makes the texture DMA-BUFs of `width` by `height` are copied into and has
// NVENC take it as its input where it can: an encoder opened for a new size
// before the first picture of that size has all of its own ready then. The
// CUDA context must be current. Returns 0, or -1 with `err` filled.
static int staging_ready(struct pace_nvenc *e, int width, int height, char *err, size_t errlen) {
    if (gl_enter(e, err, errlen) != 0) return -1;
    if (e->staged) return 0;
    CUresult cr = make_staging(e, width, height);
    if (cr) {
        set_err(err, errlen, "CUDA would not read an OpenGL texture (CUDA error %d)", cr);
        return -1;
    }
    // A picture encoded at its own size is read from the texture, if NVENC
    // takes it; one scaled first is copied on for the kernel.
    CUarray array = NULL;
    if (!e->source && !map_staged(e, &array)) {
        register_staged(e, array);
        e->cuGraphicsUnmapResources(1, &e->staged, NULL);
    }
    return 0;
}

// Whether this machine's EGL and CUDA read DMA-BUFs: 0, or -1 with `err`
// filled.
static int can_import(struct pace_nvenc *e, char *err, size_t errlen) {
    pthread_once(&egl.once, egl_open);
    if (egl.ok && e->cuGraphicsGLRegisterImage && e->cuGraphicsMapResources &&
        e->cuGraphicsUnmapResources && e->cuGraphicsSubResourceGetMappedArray &&
        e->cuGraphicsUnregisterResource)
        return 0;
    set_err(err, errlen, "%s", egl.ok ? "CUDA cannot read OpenGL textures" : egl.why);
    return -1;
}

// Gets the encoder ready for its first DMA-BUF, before there is one of its
// size: what pace_nvenc_dmabuf_copy() makes once. Leaves the OpenGL context
// current on this thread (pace_nvenc_rest()). Returns 0, or -1 with `err`
// filled.
int pace_nvenc_dmabuf_ready(struct pace_nvenc *e, char *err, size_t errlen) {
    if (can_import(e, err, errlen)) return -1;
    e->cuCtxPushCurrent(e->ctx);
    int rc = staging_ready(e, e->source ? e->source_width : e->width,
                           e->source ? e->source_height : e->height, err, errlen);
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    return rc;
}

// Imports the DMA-BUF `fd` (one plane of packed 4-byte pixels, `fourcc` a
// DRM format, laid out as `modifier` says, `width` by `height`, `stride`
// bytes a row from `offset`) once, and copies its pixels x..x+w, y..y+h on
// the GPU into the picture the next encode reads, at the same place (the
// encoder's texture where NVENC reads that, else the frame, or the larger
// picture pace_nvenc_scaler() made), as R, G, B, A: the encoder must have
// been opened with `rgba`. Leaves the OpenGL context current on this
// thread (pace_nvenc_rest()). `serial` names the stream's set of buffers:
// a new one forgets the imports of the last. Waits first for whatever was
// still drawing into the buffer, when its driver says so. Returns 0, or
// -1 with `err` filled.
int pace_nvenc_dmabuf_copy(struct pace_nvenc *e, int fd, uint32_t fourcc, uint64_t modifier,
                            uint32_t offset, uint32_t stride, int width, int height,
                            uint32_t serial, int x, int y, int w, int h, char *err,
                            size_t errlen) {
    int target_w = e->source ? e->source_width : e->width;
    int target_h = e->source ? e->source_height : e->height;
    if (width != target_w || height != target_h || x < 0 || y < 0 || w <= 0 || h <= 0 ||
        x + w > width || y + h > height) {
        set_err(err, errlen, "a %dx%d DMA-BUF does not fit the %dx%d picture", width, height,
                target_w, target_h);
        return -1;
    }
    if (can_import(e, err, errlen)) return -1;
    struct stat st;
    if (fstat(fd, &st) != 0) {
        set_err(err, errlen, "the DMA-BUF is gone");
        return -1;
    }
    uint64_t t0 = now_us();
    e->cuCtxPushCurrent(e->ctx);
    if (e->n_imports && e->imports[0].serial != serial) drop_imports(e);
    if (staging_ready(e, width, height, err, errlen)) goto fail;
    struct imported *im = NULL;
    for (int i = 0; i < e->n_imports && !im; i++)
        if (e->imports[i].fd == fd && e->imports[i].ino == st.st_ino) im = &e->imports[i];
    int fresh = !im;
    if (!im) {
        if (e->n_imports == (int)(sizeof e->imports / sizeof e->imports[0])) drop_imports(e);
        im = &e->imports[e->n_imports];
        memset(im, 0, sizeof *im);
        // BGRx is imported as BGRA, the same bytes: a texture of three
        // channels, which BGRx would make, is one CUDA cannot read.
        uint32_t import_fourcc = fourcc == 0x34325258 /* XR24 */ ? 0x34325241 /* AR24 */ : fourcc;
        EGLint attrs[] = {EGL_WIDTH,
                          width,
                          EGL_HEIGHT,
                          height,
                          EGL_LINUX_DRM_FOURCC_EXT,
                          (EGLint)import_fourcc,
                          EGL_DMA_BUF_PLANE0_FD_EXT,
                          fd,
                          EGL_DMA_BUF_PLANE0_OFFSET_EXT,
                          (EGLint)offset,
                          EGL_DMA_BUF_PLANE0_PITCH_EXT,
                          (EGLint)stride,
                          EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                          (EGLint)(modifier & 0xffffffffu),
                          EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
                          (EGLint)(modifier >> 32),
                          EGL_NONE};
        im->image = egl.CreateImageKHR(egl.display, NULL, EGL_LINUX_DMA_BUF_EXT, NULL, attrs);
        if (!im->image) {
            set_err(err, errlen, "EGL would not import the DMA-BUF (layout %llx)",
                    (unsigned long long)modifier);
            goto fail;
        }
        egl.GetError();
        egl.GenTextures(1, &im->texture);
        egl.BindTexture(GL_TEXTURE_2D, im->texture);
        egl.EGLImageTargetTexture2DOES(GL_TEXTURE_2D, im->image);
        // One level, no mipmaps: complete, so it can be copied from.
        egl.TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        egl.BindTexture(GL_TEXTURE_2D, 0);
        unsigned gl_error = egl.GetError();
        if (gl_error) {
            set_err(err, errlen, "OpenGL would not take the imported DMA-BUF (error %#x)",
                    gl_error);
            egl.DeleteTextures(1, &im->texture);
            egl.DestroyImageKHR(egl.display, im->image);
            goto fail;
        }
        im->fd = fd;
        im->ino = st.st_ino;
        im->serial = serial;
        e->n_imports++;
    }
    // A reader waits for the buffer's writers this way (dma-buf's
    // implicit fences); a driver that sets none returns at once.
    struct pollfd ready = {fd, POLLIN, 0};
    poll(&ready, 1, 50);

    // Into the staging texture on the GPU, which the encode reads, or from
    // there into the frame: mapping the texture for CUDA waits for
    // OpenGL's copy. Only query glGetError when a buffer is freshly imported
    // so steady-state frames avoid forcing an OpenGL pipeline sync.
    if (fresh) egl.GetError();
    egl.CopyImageSubData(im->texture, GL_TEXTURE_2D, 0, x, y, 0, e->staging, GL_TEXTURE_2D, 0, x,
                         y, 0, w, h, 1);
    if (fresh) {
        unsigned gl_error = egl.GetError();
        if (gl_error) {
            set_err(err, errlen, "OpenGL would not copy the DMA-BUF (error %#x)", gl_error);
            goto fail;
        }
    }
    if (e->staged_input) {
        CUcontext popped;
        e->cuCtxPopCurrent(&popped);
        e->upload_us = (uint32_t)(now_us() - t0);
        return 0;
    }
    CUarray array = NULL;
    CUresult cr = map_staged(e, &array);
    if (cr) {
        set_err(err, errlen, "CUDA would not map the imported DMA-BUF (CUDA error %d)", cr);
        goto fail;
    }
    CUDA_MEMCPY2D copy = {0};
    copy.srcMemoryType = CU_MEMORYTYPE_ARRAY;
    copy.srcArray = array;
    copy.srcXInBytes = (size_t)x * 4;
    copy.srcY = (size_t)y;
    copy.dstMemoryType = CU_MEMORYTYPE_DEVICE;
    copy.dstDevice = e->source ? e->source : e->frame;
    copy.dstPitch = e->source ? e->source_pitch : e->frame_pitch;
    copy.dstXInBytes = (size_t)x * 4;
    copy.dstY = (size_t)y;
    copy.WidthInBytes = (size_t)w * 4;
    copy.Height = (size_t)h;
    cr = e->cuMemcpy2D(&copy);
    e->cuGraphicsUnmapResources(1, &e->staged, NULL);
    CUcontext dummy;
    e->cuCtxPopCurrent(&dummy);
    if (cr) {
        set_err(err, errlen, "copying the DMA-BUF on the GPU failed (CUDA error %d)", cr);
        return -1;
    }
    e->upload_us = (uint32_t)(now_us() - t0);
    return 0;

fail:;
    CUcontext popped;
    e->cuCtxPopCurrent(&popped);
    return -1;
}

#endif

// The last encoded frame's average quantizer (0 to 51, for AV1 its qindex, 0
// to 255): how coarsely it was coded, so how far a still picture is from as sharp as it gets.
int pace_nvenc_avg_qp(const struct pace_nvenc *e) { return (int)e->avg_qp; }

// Frames handed to the encoder so far: the last one's input timestamp is
// one less.
uint64_t pace_nvenc_frames(const struct pace_nvenc *e) { return e->frames_in; }

// Microseconds the last upload and the last encode took.
void pace_nvenc_timings(const struct pace_nvenc *e, uint32_t *upload_us, uint32_t *encode_us) {
    *upload_us = e->upload_us;
    *encode_us = e->encode_us;
}

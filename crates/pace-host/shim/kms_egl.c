// Reads a framebuffer the display is showing when its memory is in the
// graphics driver's own layout (tiled, compressed), which is how a GPU
// keeps every desktop's picture: the driver is asked to read it, through
// EGL and OpenGL ES, and the pixels come back as plain RGBA. Thin by
// design: open a display on the card, import one buffer, read it. Which
// buffer, when, and what to do with the pixels is decided in Rust
// (src/system/kms.rs).
//
// libEGL, libGLESv2 and libgbm are opened with dlopen the first time a
// framebuffer needs them, not linked, so a computer whose screens are
// plain memory (a virtual machine, a server's management chip) never
// loads a graphics driver into the host. The few names used are declared
// here, so no header of theirs is needed to build.
//
// Runs in the service's own account, never as root: the files it is given
// are opened to read, and the render node it opens is one every account
// may open.

#include <dlfcn.h>
#include <fcntl.h>
#include <poll.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

typedef void *EGLDisplay;
typedef void *EGLContext;
typedef void *EGLImage;
typedef void *EGLConfig;
typedef void *EGLSurface;
typedef int32_t EGLint;
typedef unsigned int EGLBoolean;
typedef unsigned int EGLenum;
typedef unsigned int GLenum;
typedef unsigned int GLuint;
typedef int GLint;
typedef int GLsizei;

#define EGL_NONE 0x3038
#define EGL_EXTENSIONS 0x3055
#define EGL_OPENGL_ES_API 0x30A0
#define EGL_CONTEXT_CLIENT_VERSION 0x3098
#define EGL_CONTEXT_PRIORITY_LEVEL_IMG 0x3100
#define EGL_CONTEXT_PRIORITY_HIGH_IMG 0x3101
#define EGL_PLATFORM_GBM_KHR 0x31D7
#define EGL_LINUX_DMA_BUF_EXT 0x3270
#define EGL_WIDTH 0x3057
#define EGL_HEIGHT 0x3056
#define EGL_LINUX_DRM_FOURCC_EXT 0x3271
#define EGL_DMA_BUF_PLANE0_FD_EXT 0x3272
#define EGL_DMA_BUF_PLANE0_OFFSET_EXT 0x3273
#define EGL_DMA_BUF_PLANE0_PITCH_EXT 0x3274
#define EGL_DMA_BUF_PLANE1_FD_EXT 0x3275
#define EGL_DMA_BUF_PLANE2_FD_EXT 0x3278
#define EGL_DMA_BUF_PLANE3_FD_EXT 0x3440
#define EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT 0x3443
#define EGL_DMA_BUF_PLANE3_MODIFIER_LO_EXT 0x3449

#define GL_TEXTURE_2D 0x0DE1
#define GL_TEXTURE_MIN_FILTER 0x2801
#define GL_TEXTURE_MAG_FILTER 0x2800
#define GL_NEAREST 0x2600
#define GL_FRAMEBUFFER 0x8D40
#define GL_COLOR_ATTACHMENT0 0x8CE0
#define GL_FRAMEBUFFER_COMPLETE 0x8CD5
#define GL_RGBA 0x1908
#define GL_PACK_ALIGNMENT 0x0D05
#define GL_NO_ERROR 0

typedef struct {
    void *egl_lib, *gl_lib, *gbm_lib;
    int node;
    void *gbm;
    EGLDisplay display;
    EGLContext context;

    void *(*GetProcAddress)(const char *);
    EGLDisplay (*GetPlatformDisplay)(EGLenum, void *, const intptr_t *);
    EGLBoolean (*Initialize)(EGLDisplay, EGLint *, EGLint *);
    EGLBoolean (*Terminate)(EGLDisplay);
    EGLBoolean (*BindAPI)(EGLenum);
    const char *(*QueryString)(EGLDisplay, EGLint);
    EGLBoolean (*ChooseConfig)(EGLDisplay, const EGLint *, EGLConfig *, EGLint,
                               EGLint *);
    EGLContext (*CreateContext)(EGLDisplay, EGLConfig, EGLContext,
                                const EGLint *);
    EGLBoolean (*DestroyContext)(EGLDisplay, EGLContext);
    EGLBoolean (*MakeCurrent)(EGLDisplay, EGLSurface, EGLSurface, EGLContext);
    EGLContext (*GetCurrentContext)(void);
    EGLImage (*CreateImageKHR)(EGLDisplay, EGLContext, EGLenum, void *,
                               const EGLint *);
    EGLBoolean (*DestroyImageKHR)(EGLDisplay, EGLImage);
    EGLint (*GetError)(void);

    void (*GenTextures)(GLsizei, GLuint *);
    void (*DeleteTextures)(GLsizei, const GLuint *);
    void (*BindTexture)(GLenum, GLuint);
    void (*TexParameteri)(GLenum, GLenum, GLint);
    void (*EGLImageTargetTexture2DOES)(GLenum, void *);
    void (*GenFramebuffers)(GLsizei, GLuint *);
    void (*DeleteFramebuffers)(GLsizei, const GLuint *);
    void (*BindFramebuffer)(GLenum, GLuint);
    void (*FramebufferTexture2D)(GLenum, GLenum, GLenum, GLuint, GLint);
    GLenum (*CheckFramebufferStatus)(GLenum);
    void (*PixelStorei)(GLenum, GLint);
    void (*ReadPixels)(GLint, GLint, GLsizei, GLsizei, GLenum, GLenum, void *);
    GLenum (*glGetError)(void);
    void (*Finish)(void);

    void *(*gbm_create_device)(int);
    void (*gbm_device_destroy)(void *);
} pace_kms_egl;

static void say(char *err, size_t len, const char *format, ...) {
    if (!err || !len) return;
    va_list args;
    va_start(args, format);
    vsnprintf(err, len, format, args);
    va_end(args);
}

void pace_kms_egl_close(pace_kms_egl *e) {
    if (!e) return;
    if (e->display) {
        if (e->MakeCurrent) e->MakeCurrent(e->display, NULL, NULL, NULL);
        if (e->context && e->DestroyContext)
            e->DestroyContext(e->display, e->context);
        if (e->Terminate) e->Terminate(e->display);
    }
    if (e->gbm && e->gbm_device_destroy) e->gbm_device_destroy(e->gbm);
    if (e->node >= 0) close(e->node);
    // The libraries stay loaded: a graphics driver does not take kindly to
    // being unloaded.
    free(e);
}

static pace_kms_egl *open_display(const char *render_node, int es, int high,
                                   char *err, size_t err_len);

#define LOAD(lib, field, name)                                                 \
    do {                                                                       \
        *(void **)(&e->field) = dlsym(lib, name);                              \
        if (!e->field) {                                                       \
            say(err, err_len, "the graphics library has no %s", name);         \
            pace_kms_egl_close(e);                                            \
            return NULL;                                                       \
        }                                                                      \
    } while (0)

// Opens the graphics driver on `render_node` (a card's render node, which
// every account may open). NULL with the reason in `err` when this
// computer cannot.
pace_kms_egl *pace_kms_egl_open(const char *render_node, char *err,
                                  size_t err_len) {
    return open_display(render_node, 2, 0, err, err_len);
}

// The driver on `render_node`, with an OpenGL ES `es` context, at a high
// priority when `high` asks and the driver gives one.
static pace_kms_egl *open_display(const char *render_node, int es, int high,
                                   char *err, size_t err_len) {
    pace_kms_egl *e = calloc(1, sizeof(*e));
    if (!e) return NULL;
    e->node = -1;
    e->egl_lib = dlopen("libEGL.so.1", RTLD_NOW | RTLD_GLOBAL);
    e->gl_lib = dlopen("libGLESv2.so.2", RTLD_NOW | RTLD_GLOBAL);
    e->gbm_lib = dlopen("libgbm.so.1", RTLD_NOW | RTLD_GLOBAL);
    if (!e->egl_lib || !e->gl_lib || !e->gbm_lib) {
        say(err, err_len, "%s is not installed",
            !e->egl_lib ? "libEGL.so.1"
                        : !e->gl_lib ? "libGLESv2.so.2" : "libgbm.so.1");
        pace_kms_egl_close(e);
        return NULL;
    }
    LOAD(e->egl_lib, GetProcAddress, "eglGetProcAddress");
    LOAD(e->egl_lib, GetPlatformDisplay, "eglGetPlatformDisplay");
    LOAD(e->egl_lib, Initialize, "eglInitialize");
    LOAD(e->egl_lib, Terminate, "eglTerminate");
    LOAD(e->egl_lib, BindAPI, "eglBindAPI");
    LOAD(e->egl_lib, QueryString, "eglQueryString");
    LOAD(e->egl_lib, ChooseConfig, "eglChooseConfig");
    LOAD(e->egl_lib, CreateContext, "eglCreateContext");
    LOAD(e->egl_lib, DestroyContext, "eglDestroyContext");
    LOAD(e->egl_lib, MakeCurrent, "eglMakeCurrent");
    LOAD(e->egl_lib, GetCurrentContext, "eglGetCurrentContext");
    LOAD(e->egl_lib, GetError, "eglGetError");
    LOAD(e->gl_lib, GenTextures, "glGenTextures");
    LOAD(e->gl_lib, DeleteTextures, "glDeleteTextures");
    LOAD(e->gl_lib, BindTexture, "glBindTexture");
    LOAD(e->gl_lib, TexParameteri, "glTexParameteri");
    LOAD(e->gl_lib, GenFramebuffers, "glGenFramebuffers");
    LOAD(e->gl_lib, DeleteFramebuffers, "glDeleteFramebuffers");
    LOAD(e->gl_lib, BindFramebuffer, "glBindFramebuffer");
    LOAD(e->gl_lib, FramebufferTexture2D, "glFramebufferTexture2D");
    LOAD(e->gl_lib, CheckFramebufferStatus, "glCheckFramebufferStatus");
    LOAD(e->gl_lib, PixelStorei, "glPixelStorei");
    LOAD(e->gl_lib, ReadPixels, "glReadPixels");
    LOAD(e->gl_lib, glGetError, "glGetError");
    LOAD(e->gl_lib, Finish, "glFinish");
    LOAD(e->gbm_lib, gbm_create_device, "gbm_create_device");
    LOAD(e->gbm_lib, gbm_device_destroy, "gbm_device_destroy");

    e->node = open(render_node, O_RDWR | O_CLOEXEC);
    if (e->node < 0) {
        say(err, err_len, "cannot open %s", render_node);
        pace_kms_egl_close(e);
        return NULL;
    }
    e->gbm = e->gbm_create_device(e->node);
    if (!e->gbm) {
        say(err, err_len, "the graphics driver has no buffer manager for %s",
            render_node);
        pace_kms_egl_close(e);
        return NULL;
    }
    e->display = e->GetPlatformDisplay(EGL_PLATFORM_GBM_KHR, e->gbm, NULL);
    EGLint major = 0, minor = 0;
    if (!e->display || !e->Initialize(e->display, &major, &minor)) {
        say(err, err_len, "the graphics driver would not start (EGL error 0x%x)",
            e->GetError());
        e->display = NULL;
        pace_kms_egl_close(e);
        return NULL;
    }
    const char *extensions = e->QueryString(e->display, EGL_EXTENSIONS);
    if (!extensions || !strstr(extensions, "EGL_EXT_image_dma_buf_import") ||
        !strstr(extensions, "EGL_KHR_surfaceless_context")) {
        say(err, err_len,
            "the graphics driver cannot read another program's framebuffer "
            "(no EGL_EXT_image_dma_buf_import, or no surfaceless context)");
        pace_kms_egl_close(e);
        return NULL;
    }
    // An extension's functions are not names in the library: EGL hands
    // them out, once a display has started.
    *(void **)(&e->CreateImageKHR) = e->GetProcAddress("eglCreateImageKHR");
    *(void **)(&e->DestroyImageKHR) = e->GetProcAddress("eglDestroyImageKHR");
    *(void **)(&e->EGLImageTargetTexture2DOES) =
        e->GetProcAddress("glEGLImageTargetTexture2DOES");
    if (!e->CreateImageKHR || !e->DestroyImageKHR ||
        !e->EGLImageTargetTexture2DOES) {
        say(err, err_len,
            "the graphics driver has no way to take another program's "
            "framebuffer as a picture (EGL images)");
        pace_kms_egl_close(e);
        return NULL;
    }
    e->BindAPI(EGL_OPENGL_ES_API);
    // No surface is ever drawn on, so any configuration will do; a driver
    // that has none to offer takes a context without one.
    EGLConfig config = NULL;
    EGLint found = 0;
    const EGLint any[] = {EGL_NONE};
    if (!e->ChooseConfig(e->display, any, &config, 1, &found) || found < 1)
        config = NULL;
    // A high priority where the driver has them and gives one to this
    // account; the usual one otherwise.
    if (high && strstr(extensions, "EGL_IMG_context_priority")) {
        const EGLint first[] = {EGL_CONTEXT_CLIENT_VERSION, es,
                                EGL_CONTEXT_PRIORITY_LEVEL_IMG,
                                EGL_CONTEXT_PRIORITY_HIGH_IMG, EGL_NONE};
        e->context = e->CreateContext(e->display, config, NULL, first);
    }
    const EGLint version[] = {EGL_CONTEXT_CLIENT_VERSION, es, EGL_NONE};
    if (!e->context)
        e->context = e->CreateContext(e->display, config, NULL, version);
    if (!e->context) {
        say(err, err_len,
            "the graphics driver gave no OpenGL ES context (EGL error 0x%x)",
            e->GetError());
        pace_kms_egl_close(e);
        return NULL;
    }
    return e;
}

// Reads the rectangle (x, y, w, h) of a framebuffer into `out`: w * h
// pixels of RGBA, the top row first, each channel of OpenGL type `type`
// (GL_UNSIGNED_BYTE, or a float type for a framebuffer of floats, which
// OpenGL reads only as floats). `fds`, `offsets` and `pitches` name its
// `layers` layers of memory. Returns 0, or -1 with the reason in `err`.
int pace_kms_egl_read(pace_kms_egl *e, uint32_t width, uint32_t height,
                       uint32_t fourcc, int has_modifier, uint64_t modifier,
                       int layers, const int *fds, const uint32_t *offsets,
                       const uint32_t *pitches, uint32_t x, uint32_t y,
                       uint32_t w, uint32_t h, uint32_t type, uint8_t *out,
                       char *err, size_t err_len) {
    if (layers < 1 || layers > 4) {
        say(err, err_len, "a framebuffer of %d layers", layers);
        return -1;
    }
    // The context belongs to whichever thread is reading, for the length
    // of the read.
    if (!e->MakeCurrent(e->display, NULL, NULL, e->context)) {
        say(err, err_len, "the graphics context cannot be used (EGL error 0x%x)",
            e->GetError());
        return -1;
    }
    static const EGLint fd_names[4] = {
        EGL_DMA_BUF_PLANE0_FD_EXT, EGL_DMA_BUF_PLANE1_FD_EXT,
        EGL_DMA_BUF_PLANE2_FD_EXT, EGL_DMA_BUF_PLANE3_FD_EXT};
    EGLint attrs[64];
    int n = 0;
    attrs[n++] = EGL_WIDTH;
    attrs[n++] = (EGLint)width;
    attrs[n++] = EGL_HEIGHT;
    attrs[n++] = (EGLint)height;
    attrs[n++] = EGL_LINUX_DRM_FOURCC_EXT;
    attrs[n++] = (EGLint)fourcc;
    for (int i = 0; i < layers; i++) {
        // Plane 3's names are not in line with the others'.
        EGLint offset_name = i < 3 ? EGL_DMA_BUF_PLANE0_OFFSET_EXT + 3 * i
                                   : EGL_DMA_BUF_PLANE3_FD_EXT + 1;
        EGLint pitch_name = i < 3 ? EGL_DMA_BUF_PLANE0_PITCH_EXT + 3 * i
                                  : EGL_DMA_BUF_PLANE3_FD_EXT + 2;
        attrs[n++] = fd_names[i];
        attrs[n++] = fds[i];
        attrs[n++] = offset_name;
        attrs[n++] = (EGLint)offsets[i];
        attrs[n++] = pitch_name;
        attrs[n++] = (EGLint)pitches[i];
        if (has_modifier) {
            EGLint lo = i < 3 ? EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT + 2 * i
                              : EGL_DMA_BUF_PLANE3_MODIFIER_LO_EXT;
            attrs[n++] = lo;
            attrs[n++] = (EGLint)(modifier & 0xffffffffu);
            attrs[n++] = lo + 1;
            attrs[n++] = (EGLint)(modifier >> 32);
        }
    }
    attrs[n] = EGL_NONE;

    int result = -1;
    GLuint texture = 0, target = 0;
    EGLImage image = e->CreateImageKHR(e->display, NULL, EGL_LINUX_DMA_BUF_EXT,
                                       NULL, attrs);
    if (!image) {
        say(err, err_len,
            "the graphics driver would not take the framebuffer (EGL error 0x%x)",
            e->GetError());
        goto done;
    }
    while (e->glGetError() != GL_NO_ERROR) {
    }
    e->GenTextures(1, &texture);
    e->BindTexture(GL_TEXTURE_2D, texture);
    e->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    e->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    e->EGLImageTargetTexture2DOES(GL_TEXTURE_2D, image);
    e->GenFramebuffers(1, &target);
    e->BindFramebuffer(GL_FRAMEBUFFER, target);
    e->FramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
                            texture, 0);
    if (e->CheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) {
        say(err, err_len,
            "the graphics driver cannot read the framebuffer back (GL error 0x%x)",
            e->glGetError());
        goto done;
    }
    e->PixelStorei(GL_PACK_ALIGNMENT, 1);
    e->ReadPixels((GLint)x, (GLint)y, (GLsizei)w, (GLsizei)h, GL_RGBA,
                  (GLenum)type, out);
    GLenum failed = e->glGetError();
    if (failed != GL_NO_ERROR) {
        say(err, err_len, "reading the framebuffer failed (GL error 0x%x)",
            failed);
        goto done;
    }
    result = 0;
done:
    e->BindFramebuffer(GL_FRAMEBUFFER, 0);
    if (target) e->DeleteFramebuffers(1, &target);
    e->BindTexture(GL_TEXTURE_2D, 0);
    if (texture) e->DeleteTextures(1, &texture);
    if (image) e->DestroyImageKHR(e->display, image);
    e->MakeCurrent(e->display, NULL, NULL, NULL);
    return result;
}

// ---------------------------------------------------------------------------
// The GPU compositor: the screens drawn into one picture on the GPU, so a
// framebuffer never crosses to system memory. Each framebuffer is imported
// once (the import is kept while the screen shows it), and drawn into the
// canvas with OpenGL ES 3: scaled down with a box-like filter, turned
// upright, decoded from PQ where the monitor is sent HDR, from any format
// the driver can sample. The canvas is a buffer of the GPU's own (GBM)
// that an encoder on the same GPU imports as a DMA-BUF and reads where it
// is; an encoder that cannot is handed the canvas read back, at the size
// it is sent at rather than the monitor's.
//
// A framebuffer says nothing of what changed in it. A screen that flipped
// to another framebuffer changed where it is drawn; one that did not is
// drawn into a scratch picture and compared with the canvas there, in
// tiles, and only the tiles that differ are copied in and said to have
// changed: a few hundred bytes come back to system memory, not a picture.
//
// What to draw where, and when, is decided in Rust (src/system/gpu.rs).

#define GL_TEXTURE_EXTERNAL_OES 0x8D65
#define GL_LINEAR 0x2601
#define GL_TEXTURE_WRAP_S 0x2802
#define GL_TEXTURE_WRAP_T 0x2803
#define GL_CLAMP_TO_EDGE 0x812F
#define GL_VERTEX_SHADER 0x8B31
#define GL_FRAGMENT_SHADER 0x8B30
#define GL_COMPILE_STATUS 0x8B81
#define GL_LINK_STATUS 0x8B82
#define GL_FLOAT_TYPE 0x1406
#define GL_UNSIGNED_BYTE_TYPE 0x1401
#define GL_TRIANGLE_STRIP 0x0005
#define GL_TEXTURE0 0x84C0
#define GL_RGBA8 0x8058
#define GL_READ_FRAMEBUFFER 0x8CA8
#define GL_DRAW_FRAMEBUFFER 0x8CA9
#define GL_COLOR_BUFFER_BIT 0x4000
#define GL_BGRA_EXT 0x80E1
#define GL_EXTENSIONS_NAME 0x1F03
#define GL_BLEND 0x0BE2
#define GL_ONE 1
#define GL_ONE_MINUS_SRC_ALPHA 0x0303
#define GL_SCISSOR_TEST 0x0C11
#define GL_PACK_ROW_LENGTH 0x0D02
#define GL_ARRAY_BUFFER 0x8892
#define GBM_FORMAT_ARGB8888 0x34325241u
#define GBM_BO_USE_SCANOUT 1u
#define GBM_BO_USE_RENDERING 4u
#define MOD_INVALID 0x00ffffffffffffffull

// Framebuffers kept imported: the desktop's few buffers a monitor, a game
// shown straight on the screen, and a monitor or two more.
#define IMPORTS 16
// An import not drawn from in this long belongs to a buffer the desktop
// let go of; keeping it would keep the buffer's memory.
#define IMPORT_KEPT_NS 2000000000ll
// The compare's tile, in canvas pixels each way.
#define TILE 16
// Painted test pictures (the bench's stand-in for a desktop), and one
// for its pointer.
#define TEST_BUFFERS 5

typedef struct {
    uint64_t ino;
    uint32_t fourcc, width, height, offset, pitch;
    uint64_t modifier;
    EGLImage image;
    GLuint texture;
    long long used; // monotonic nanoseconds
} gpu_import;

// One framebuffer to draw, named as pace_kms_egl_read() takes it, with the
// rectangle `src` of it drawn into the canvas's rectangle `dst`. Unused
// layers' descriptors are -1.
typedef struct {
    uint32_t width, height, fourcc;
    int has_modifier;
    uint64_t modifier;
    int layers;
    int fds[4];
    uint32_t offsets[4], pitches[4];
    uint32_t src[4], dst[4];
} pace_kms_gpu_layer;

typedef struct {
    void *bo;
    EGLImage image;
    GLuint texture, fbo;
} gpu_target;

typedef struct {
    pace_kms_egl *e;
    // What is not in pace_kms_egl, which reads framebuffers on an ES 2
    // context and needs none of it.
    GLuint (*CreateShader)(GLenum);
    void (*ShaderSource)(GLuint, GLsizei, const char *const *, const GLint *);
    void (*CompileShader)(GLuint);
    void (*GetShaderiv)(GLuint, GLenum, GLint *);
    void (*GetShaderInfoLog)(GLuint, GLsizei, GLsizei *, char *);
    void (*DeleteShader)(GLuint);
    GLuint (*CreateProgram)(void);
    void (*AttachShader)(GLuint, GLuint);
    void (*BindAttribLocation)(GLuint, GLuint, const char *);
    void (*LinkProgram)(GLuint);
    void (*GetProgramiv)(GLuint, GLenum, GLint *);
    void (*DeleteProgram)(GLuint);
    void (*UseProgram)(GLuint);
    GLint (*GetUniformLocation)(GLuint, const char *);
    void (*Uniform1i)(GLint, GLint);
    void (*Uniform1f)(GLint, float);
    void (*Uniform2f)(GLint, float, float);
    void (*Uniform4f)(GLint, float, float, float, float);
    void (*VertexAttribPointer)(GLuint, GLint, GLenum, unsigned char, GLsizei, const void *);
    void (*EnableVertexAttribArray)(GLuint);
    void (*BindBuffer)(GLenum, GLuint);
    void (*DrawArrays)(GLenum, GLint, GLsizei);
    void (*Viewport)(GLint, GLint, GLsizei, GLsizei);
    void (*ActiveTexture)(GLenum);
    void (*Disable)(GLenum);
    void (*Enable)(GLenum);
    void (*BlendFunc)(GLenum, GLenum);
    void (*ClearColor)(float, float, float, float);
    void (*Clear)(unsigned);
    void (*TexStorage2D)(GLenum, GLsizei, GLenum, GLsizei, GLsizei);
    void (*BlitFramebuffer)(GLint, GLint, GLint, GLint, GLint, GLint, GLint, GLint, unsigned,
                            GLenum);
    const unsigned char *(*GetString)(GLenum);
    EGLBoolean (*QueryDmaBufModifiersEXT)(EGLDisplay, EGLint, EGLint, uint64_t *, EGLBoolean *,
                                          EGLint *);
    void *(*bo_create)(void *, uint32_t, uint32_t, uint32_t, uint32_t);
    void *(*bo_create_with_modifiers)(void *, uint32_t, uint32_t, uint32_t, const uint64_t *,
                                      unsigned);
    // Newer buffer managers take the use with the layouts; older ones
    // take it for showing and drawing both.
    void *(*bo_create_with_modifiers2)(void *, uint32_t, uint32_t, uint32_t,
                                       const uint64_t *, unsigned, uint32_t);
    void (*bo_destroy)(void *);
    int (*bo_get_fd)(void *);
    uint32_t (*bo_get_stride)(void *);
    uint32_t (*bo_get_offset)(void *, int);
    uint64_t (*bo_get_modifier)(void *);
    // A fence the kernel signals as a file, so waiting for the GPU sleeps
    // (EGL_ANDROID_native_fence_sync); NVIDIA's glFinish spins instead.
    void *(*CreateSyncKHR)(EGLDisplay, EGLenum, const EGLint *);
    EGLBoolean (*DestroySyncKHR)(EGLDisplay, void *);
    EGLint (*DupNativeFenceFDANDROID)(EGLDisplay, void *);
    void (*Flush)(void);

    GLuint draw, compare, paint;
    GLint draw_canvas, draw_picture, draw_texel, draw_src, draw_dst, draw_turn, draw_taps,
        draw_pq, draw_alpha;
    GLint compare_canvas, compare_size, compare_a, compare_b, compare_dst;
    GLint paint_canvas, paint_time;
    int bgra_reads;

    // The canvas the screens are drawn into, the scratch picture a screen
    // that did not flip is drawn into to be compared, and the tiles found
    // to differ.
    gpu_target canvas;
    GLuint scratch, scratch_fbo, flags, flags_fbo;
    uint32_t width, height, flags_w, flags_h;
    uint8_t *flag_bytes;

    gpu_import imports[IMPORTS];
    gpu_target tests[TEST_BUFFERS];
    uint32_t test_w, test_h;
} pace_kms_gpu;

static long long gpu_now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (long long)ts.tv_sec * 1000000000ll + ts.tv_nsec;
}

// The context is left current on the thread that draws, from one frame to
// the next: making it current costs more than a frame's drawing.
// pace_kms_gpu_rest() lets go of it before the compositor is used on
// another thread.
static int gpu_enter(pace_kms_gpu *g, char *err, size_t err_len) {
    pace_kms_egl *e = g->e;
    if (e->GetCurrentContext && e->GetCurrentContext() == e->context) return 0;
    if (!e->MakeCurrent(e->display, NULL, NULL, e->context)) {
        say(err, err_len,
            "the graphics context cannot be used on this thread (EGL error 0x%x)",
            e->GetError());
        return -1;
    }
    return 0;
}

void pace_kms_gpu_rest(pace_kms_gpu *g) {
    if (g && g->e->GetCurrentContext && g->e->GetCurrentContext() == g->e->context)
        g->e->MakeCurrent(g->e->display, NULL, NULL, NULL);
}

static GLuint gpu_shader(pace_kms_gpu *g, GLenum kind, const char *text, char *err,
                         size_t err_len) {
    GLuint shader = g->CreateShader(kind);
    g->ShaderSource(shader, 1, &text, NULL);
    g->CompileShader(shader);
    GLint ok = 0;
    g->GetShaderiv(shader, GL_COMPILE_STATUS, &ok);
    if (!ok) {
        char log[256] = {0};
        g->GetShaderInfoLog(shader, sizeof log - 1, NULL, log);
        say(err, err_len, "the graphics driver would not compile a shader: %s", log);
        g->DeleteShader(shader);
        return 0;
    }
    return shader;
}

static GLuint gpu_program(pace_kms_gpu *g, const char *vertex, const char *fragment, char *err,
                          size_t err_len) {
    GLuint vs = gpu_shader(g, GL_VERTEX_SHADER, vertex, err, err_len);
    if (!vs) return 0;
    GLuint fs = gpu_shader(g, GL_FRAGMENT_SHADER, fragment, err, err_len);
    if (!fs) {
        g->DeleteShader(vs);
        return 0;
    }
    GLuint program = g->CreateProgram();
    g->AttachShader(program, vs);
    g->AttachShader(program, fs);
    g->BindAttribLocation(program, 0, "corner");
    g->LinkProgram(program);
    g->DeleteShader(vs);
    g->DeleteShader(fs);
    GLint ok = 0;
    g->GetProgramiv(program, GL_LINK_STATUS, &ok);
    if (!ok) {
        say(err, err_len, "the graphics driver would not link a shader");
        g->DeleteProgram(program);
        return 0;
    }
    return program;
}

// Corners in canvas pixels; the canvas's first row is its top, as in
// memory, which is OpenGL's y = 0.
static const char *VERTEX = "#version 100\n"
                            "attribute vec2 corner;\n"
                            "uniform vec2 canvas;\n"
                            "void main() {\n"
                            "  gl_Position = vec4(corner / canvas * 2.0 - 1.0, 0.0, 1.0);\n"
                            "}\n";

// One canvas pixel: the average of `taps` by `taps` samples spread over
// the part of the framebuffer it covers (each sample itself the bilinear
// mix of the four texels around it), which at a whole ratio is the box
// filter's average and at one to one the texel itself.
static const char *DRAW =
    "#version 100\n"
    "#extension GL_OES_EGL_image_external : require\n"
    "precision highp float;\n"
    "uniform samplerExternalOES picture;\n"
    "uniform vec2 texel;\n" // one over the framebuffer's size
    "uniform vec4 src;\n"   // the part shown: x, y, width, height
    "uniform vec4 dst;\n"   // where it is drawn in the canvas
    "uniform int turn;\n"   // quarter turns clockwise that make it upright
    "uniform vec2 taps;\n"
    "uniform int pq;\n"
    "uniform int alpha;\n" // 1: keeps its alpha, to be blended over the canvas
    "vec3 sdr(vec3 e) {\n"
    "  float m1 = 0.1593017578125; float m2 = 78.84375;\n"
    "  float c1 = 0.8359375; float c2 = 18.8515625; float c3 = 18.6875;\n"
    "  vec3 p = pow(clamp(e, 0.0, 1.0), vec3(1.0 / m2));\n"
    "  vec3 l = pow(max(p - c1, 0.0) / (c2 - c3 * p), vec3(1.0 / m1)) * (10000.0 / 203.0);\n"
    "  vec3 s = clamp(vec3(dot(vec3(1.6605, -0.5876, -0.0728), l),\n"
    "                      dot(vec3(-0.1246, 1.1329, -0.0083), l),\n"
    "                      dot(vec3(-0.0182, -0.1006, 1.1187), l)), 0.0, 1.0);\n"
    "  return mix(12.92 * s, 1.055 * pow(s, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, s));\n"
    "}\n"
    "void main() {\n"
    "  vec2 at = floor(gl_FragCoord.xy - dst.xy);\n"
    "  vec4 sum = vec4(0.0);\n"
    "  for (int j = 0; j < 4; j++) {\n"
    "    if (float(j) >= taps.y) break;\n"
    "    for (int i = 0; i < 4; i++) {\n"
    "      if (float(i) >= taps.x) break;\n"
    "      vec2 q = (at + (vec2(float(i), float(j)) + 0.5) / taps) / dst.zw;\n"
    "      vec2 r = q;\n"
    "      if (turn == 1) r = vec2(q.y, 1.0 - q.x);\n"
    "      else if (turn == 2) r = vec2(1.0 - q.x, 1.0 - q.y);\n"
    "      else if (turn == 3) r = vec2(1.0 - q.y, q.x);\n"
    "      sum += texture2D(picture, (src.xy + r * src.zw) * texel);\n"
    "    }\n"
    "  }\n"
    "  vec3 c = sum.rgb / (taps.x * taps.y);\n"
    "  if (pq == 1) c = sdr(c);\n"
    "  gl_FragColor = vec4(c, alpha == 1 ? sum.a / (taps.x * taps.y) : 1.0);\n"
    "}\n";

// One tile of the region compared: 1 where the canvas and the scratch
// picture differ anywhere in it.
static const char *COMPARE =
    "#version 100\n"
    "precision highp float;\n"
    "uniform sampler2D a;\n"
    "uniform sampler2D b;\n"
    "uniform vec2 size;\n"
    "uniform vec4 dst;\n"
    "void main() {\n"
    "  vec2 base = dst.xy + floor(gl_FragCoord.xy) * 16.0;\n"
    "  vec2 end = dst.xy + dst.zw;\n"
    "  float d = 0.0;\n"
    "  for (int j = 0; j < 16; j++) {\n"
    "    for (int i = 0; i < 16; i++) {\n"
    "      vec2 p = base + vec2(float(i), float(j));\n"
    "      if (p.x < end.x && p.y < end.y) {\n"
    "        vec2 uv = (p + 0.5) / size;\n"
    "        vec3 v = abs(texture2D(a, uv).rgb - texture2D(b, uv).rgb);\n"
    "        d = max(d, max(v.r, max(v.g, v.b)));\n"
    "      }\n"
    "    }\n"
    "  }\n"
    "  gl_FragColor = vec4(d > 0.0 ? 1.0 : 0.0);\n"
    "}\n";

// The bench's stand-in desktop: motion over the whole screen every frame,
// colors, edges and grain as a game has, and a marker in each top corner
// (red at the left, green at the right) so a picture shown upside down or
// mirrored is seen.
static const char *PAINT =
    "#version 100\n"
    "precision highp float;\n"
    "uniform vec2 canvas;\n"
    "uniform float time;\n"
    "void main() {\n"
    "  vec2 f = gl_FragCoord.xy;\n"
    "  vec2 p = f / canvas;\n"
    "  vec3 c = 0.5 + 0.5 * cos(6.2831 * (p.x * 1.5 + time * 0.25 + vec3(0.0, 0.33, 0.67))\n"
    "                         + p.y * 4.0);\n"
    "  vec2 q = floor((f + vec2(time * 240.0, time * 120.0)) / 48.0);\n"
    "  c = mix(c, vec3(mod(q.x + q.y, 2.0)), 0.3);\n"
    "  float n = fract(sin(dot(f + time * 60.0, vec2(12.9898, 78.233))) * 43758.5453);\n"
    "  c += (n - 0.5) * 0.08;\n"
    "  if (f.y < 64.0 && f.x < 64.0) c = vec3(1.0, 0.0, 0.0);\n"
    "  if (f.y < 64.0 && f.x > canvas.x - 64.0) c = vec3(0.0, 1.0, 0.0);\n"
    "  gl_FragColor = vec4(c, 1.0);\n"
    "}\n";

static void gpu_forget(pace_kms_gpu *g, gpu_import *im) {
    if (im->texture) g->e->DeleteTextures(1, &im->texture);
    if (im->image) g->e->DestroyImageKHR(g->e->display, im->image);
    memset(im, 0, sizeof *im);
}

static void gpu_target_drop(pace_kms_gpu *g, gpu_target *t) {
    if (t->fbo) g->e->DeleteFramebuffers(1, &t->fbo);
    if (t->texture) g->e->DeleteTextures(1, &t->texture);
    if (t->image) g->e->DestroyImageKHR(g->e->display, t->image);
    if (t->bo) g->bo_destroy(t->bo);
    memset(t, 0, sizeof *t);
}

static void gpu_canvas_drop(pace_kms_gpu *g) {
    gpu_target_drop(g, &g->canvas);
    if (g->scratch_fbo) g->e->DeleteFramebuffers(1, &g->scratch_fbo);
    if (g->scratch) g->e->DeleteTextures(1, &g->scratch);
    if (g->flags_fbo) g->e->DeleteFramebuffers(1, &g->flags_fbo);
    if (g->flags) g->e->DeleteTextures(1, &g->flags);
    g->scratch = g->scratch_fbo = g->flags = g->flags_fbo = 0;
    g->width = g->height = g->flags_w = g->flags_h = 0;
}

void pace_kms_gpu_close(pace_kms_gpu *g) {
    if (!g) return;
    if (gpu_enter(g, NULL, 0) == 0) {
        for (int i = 0; i < IMPORTS; i++) gpu_forget(g, &g->imports[i]);
        for (int i = 0; i < TEST_BUFFERS; i++) gpu_target_drop(g, &g->tests[i]);
        gpu_canvas_drop(g);
        if (g->draw) g->DeleteProgram(g->draw);
        if (g->compare) g->DeleteProgram(g->compare);
        if (g->paint) g->DeleteProgram(g->paint);
    }
    free(g->flag_bytes);
    pace_kms_egl_close(g->e);
    free(g);
}

#define LOAD_GL(field, name)                                                   \
    do {                                                                       \
        *(void **)(&g->field) = e->GetProcAddress(name);                       \
        if (!g->field) {                                                       \
            say(err, err_len, "the graphics library has no %s", name);         \
            pace_kms_gpu_close(g);                                            \
            return NULL;                                                       \
        }                                                                      \
    } while (0)

#define LOAD_GBM(field, name)                                                  \
    do {                                                                       \
        *(void **)(&g->field) = dlsym(e->gbm_lib, name);                       \
        if (!g->field) {                                                       \
            say(err, err_len, "the buffer manager has no %s", name);           \
            pace_kms_gpu_close(g);                                            \
            return NULL;                                                       \
        }                                                                      \
    } while (0)

// Opens the compositor on `render_node` (a card's render node): an OpenGL
// ES 3 context, at a high priority where the driver gives one, so a game
// keeping the GPU busy delays a frame of the picture less. NULL, with the
// reason in `err`, when this GPU cannot.
pace_kms_gpu *pace_kms_gpu_open(const char *render_node, char *err, size_t err_len) {
    pace_kms_egl *e = open_display(render_node, 3, 1, err, err_len);
    if (!e) return NULL;
    pace_kms_gpu *g = calloc(1, sizeof *g);
    if (!g) {
        pace_kms_egl_close(e);
        return NULL;
    }
    g->e = e;
    LOAD_GL(CreateShader, "glCreateShader");
    LOAD_GL(ShaderSource, "glShaderSource");
    LOAD_GL(CompileShader, "glCompileShader");
    LOAD_GL(GetShaderiv, "glGetShaderiv");
    LOAD_GL(GetShaderInfoLog, "glGetShaderInfoLog");
    LOAD_GL(DeleteShader, "glDeleteShader");
    LOAD_GL(CreateProgram, "glCreateProgram");
    LOAD_GL(AttachShader, "glAttachShader");
    LOAD_GL(BindAttribLocation, "glBindAttribLocation");
    LOAD_GL(LinkProgram, "glLinkProgram");
    LOAD_GL(GetProgramiv, "glGetProgramiv");
    LOAD_GL(DeleteProgram, "glDeleteProgram");
    LOAD_GL(UseProgram, "glUseProgram");
    LOAD_GL(GetUniformLocation, "glGetUniformLocation");
    LOAD_GL(Uniform1i, "glUniform1i");
    LOAD_GL(Uniform1f, "glUniform1f");
    LOAD_GL(Uniform2f, "glUniform2f");
    LOAD_GL(Uniform4f, "glUniform4f");
    LOAD_GL(VertexAttribPointer, "glVertexAttribPointer");
    LOAD_GL(EnableVertexAttribArray, "glEnableVertexAttribArray");
    LOAD_GL(BindBuffer, "glBindBuffer");
    LOAD_GL(DrawArrays, "glDrawArrays");
    LOAD_GL(Viewport, "glViewport");
    LOAD_GL(ActiveTexture, "glActiveTexture");
    LOAD_GL(Disable, "glDisable");
    LOAD_GL(Enable, "glEnable");
    LOAD_GL(BlendFunc, "glBlendFunc");
    LOAD_GL(ClearColor, "glClearColor");
    LOAD_GL(Clear, "glClear");
    LOAD_GL(TexStorage2D, "glTexStorage2D");
    LOAD_GL(BlitFramebuffer, "glBlitFramebuffer");
    LOAD_GL(GetString, "glGetString");
    LOAD_GL(QueryDmaBufModifiersEXT, "eglQueryDmaBufModifiersEXT");
    LOAD_GBM(bo_create, "gbm_bo_create");
    LOAD_GBM(bo_create_with_modifiers, "gbm_bo_create_with_modifiers");
    LOAD_GBM(bo_destroy, "gbm_bo_destroy");
    *(void **)(&g->bo_create_with_modifiers2) = dlsym(e->gbm_lib, "gbm_bo_create_with_modifiers2");
    LOAD_GL(Flush, "glFlush");
    if (strstr(e->QueryString(e->display, EGL_EXTENSIONS), "EGL_ANDROID_native_fence_sync")) {
        *(void **)(&g->CreateSyncKHR) = e->GetProcAddress("eglCreateSyncKHR");
        *(void **)(&g->DestroySyncKHR) = e->GetProcAddress("eglDestroySyncKHR");
        *(void **)(&g->DupNativeFenceFDANDROID) = e->GetProcAddress("eglDupNativeFenceFDANDROID");
    }
    LOAD_GBM(bo_get_fd, "gbm_bo_get_fd");
    LOAD_GBM(bo_get_stride, "gbm_bo_get_stride");
    LOAD_GBM(bo_get_offset, "gbm_bo_get_offset");
    LOAD_GBM(bo_get_modifier, "gbm_bo_get_modifier");
    if (gpu_enter(g, err, err_len)) {
        pace_kms_gpu_close(g);
        return NULL;
    }
    const char *gl_ext = (const char *)g->GetString(GL_EXTENSIONS_NAME);
    if (!gl_ext || !strstr(gl_ext, "GL_OES_EGL_image_external")) {
        say(err, err_len, "the graphics driver cannot sample another program's framebuffer "
                          "(no GL_OES_EGL_image_external)");
        pace_kms_gpu_close(g);
        return NULL;
    }
    g->bgra_reads = strstr(gl_ext, "GL_EXT_read_format_bgra") != NULL;
    g->draw = gpu_program(g, VERTEX, DRAW, err, err_len);
    g->compare = g->draw ? gpu_program(g, VERTEX, COMPARE, err, err_len) : 0;
    if (!g->draw || !g->compare) {
        pace_kms_gpu_close(g);
        return NULL;
    }
    g->draw_canvas = g->GetUniformLocation(g->draw, "canvas");
    g->draw_picture = g->GetUniformLocation(g->draw, "picture");
    g->draw_texel = g->GetUniformLocation(g->draw, "texel");
    g->draw_src = g->GetUniformLocation(g->draw, "src");
    g->draw_dst = g->GetUniformLocation(g->draw, "dst");
    g->draw_turn = g->GetUniformLocation(g->draw, "turn");
    g->draw_taps = g->GetUniformLocation(g->draw, "taps");
    g->draw_pq = g->GetUniformLocation(g->draw, "pq");
    g->draw_alpha = g->GetUniformLocation(g->draw, "alpha");
    g->compare_canvas = g->GetUniformLocation(g->compare, "canvas");
    g->compare_size = g->GetUniformLocation(g->compare, "size");
    g->compare_a = g->GetUniformLocation(g->compare, "a");
    g->compare_b = g->GetUniformLocation(g->compare, "b");
    g->compare_dst = g->GetUniformLocation(g->compare, "dst");
    g->Disable(GL_BLEND);
    g->Disable(GL_SCISSOR_TEST);
    g->BindBuffer(GL_ARRAY_BUFFER, 0);
    g->EnableVertexAttribArray(0);
    return g;
}

// A buffer of the GPU's own, `width` by `height` of ARGB8888 (or `fourcc`),
// with one of `modifiers` that this driver also renders to, or any layout
// it likes when none is named or none of them is one it renders to; made
// an OpenGL texture and a framebuffer to draw into. 0, or -1 with `err`.
static int gpu_target_make(pace_kms_gpu *g, gpu_target *t, uint32_t width, uint32_t height,
                           uint32_t fourcc, uint32_t usage, const uint64_t *modifiers, int n,
                           char *err, size_t err_len) {
    pace_kms_egl *e = g->e;
    uint64_t ours[64];
    EGLBoolean external[64];
    EGLint found = 0;
    if (!g->QueryDmaBufModifiersEXT(e->display, (EGLint)fourcc, 64, ours, external, &found))
        found = 0;
    uint64_t both[64];
    int kept = 0;
    for (int i = 0; i < found; i++) {
        if (external[i]) continue;
        int wanted = n == 0;
        for (int j = 0; j < n && !wanted; j++) wanted = modifiers[j] == ours[i];
        if (wanted && kept < 64) both[kept++] = ours[i];
    }
    if (kept && g->bo_create_with_modifiers2)
        t->bo = g->bo_create_with_modifiers2(e->gbm, width, height, fourcc, both, kept, usage);
    if (kept && !t->bo)
        t->bo = g->bo_create_with_modifiers(e->gbm, width, height, fourcc, both, kept);
    if (!t->bo) t->bo = g->bo_create(e->gbm, width, height, fourcc, usage);
    if (!t->bo) t->bo = g->bo_create(e->gbm, width, height, fourcc, GBM_BO_USE_RENDERING);
    if (!t->bo) {
        say(err, err_len, "the graphics driver would not make a %ux%u picture", width, height);
        return -1;
    }
    int fd = g->bo_get_fd(t->bo);
    uint64_t modifier = g->bo_get_modifier(t->bo);
    EGLint attrs[] = {EGL_WIDTH,
                      (EGLint)width,
                      EGL_HEIGHT,
                      (EGLint)height,
                      EGL_LINUX_DRM_FOURCC_EXT,
                      (EGLint)fourcc,
                      EGL_DMA_BUF_PLANE0_FD_EXT,
                      fd,
                      EGL_DMA_BUF_PLANE0_OFFSET_EXT,
                      (EGLint)g->bo_get_offset(t->bo, 0),
                      EGL_DMA_BUF_PLANE0_PITCH_EXT,
                      (EGLint)g->bo_get_stride(t->bo),
                      modifier == MOD_INVALID ? EGL_NONE : EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                      (EGLint)(modifier & 0xffffffffu),
                      EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT + 1,
                      (EGLint)(modifier >> 32),
                      EGL_NONE};
    t->image = fd >= 0 ? e->CreateImageKHR(e->display, NULL, EGL_LINUX_DMA_BUF_EXT, NULL, attrs)
                       : NULL;
    if (fd >= 0) close(fd);
    if (!t->image) {
        say(err, err_len, "the graphics driver would not take its own picture (EGL error 0x%x)",
            e->GetError());
        gpu_target_drop(g, t);
        return -1;
    }
    while (e->glGetError() != GL_NO_ERROR) {
    }
    e->GenTextures(1, &t->texture);
    e->BindTexture(GL_TEXTURE_2D, t->texture);
    e->EGLImageTargetTexture2DOES(GL_TEXTURE_2D, t->image);
    e->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    e->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    e->GenFramebuffers(1, &t->fbo);
    e->BindFramebuffer(GL_FRAMEBUFFER, t->fbo);
    e->FramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, t->texture, 0);
    if (e->CheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) {
        say(err, err_len, "the graphics driver cannot draw into its own picture (GL error 0x%x)",
            e->glGetError());
        e->BindFramebuffer(GL_FRAMEBUFFER, 0);
        gpu_target_drop(g, t);
        return -1;
    }
    g->ClearColor(0, 0, 0, 1);
    g->Clear(GL_COLOR_BUFFER_BIT);
    e->BindFramebuffer(GL_FRAMEBUFFER, 0);
    return 0;
}

static int gpu_plain(pace_kms_gpu *g, GLuint *texture, GLuint *fbo, uint32_t w, uint32_t h,
                     char *err, size_t err_len) {
    pace_kms_egl *e = g->e;
    e->GenTextures(1, texture);
    e->BindTexture(GL_TEXTURE_2D, *texture);
    g->TexStorage2D(GL_TEXTURE_2D, 1, GL_RGBA8, (GLsizei)w, (GLsizei)h);
    e->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    e->TexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    e->GenFramebuffers(1, fbo);
    e->BindFramebuffer(GL_FRAMEBUFFER, *fbo);
    e->FramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, *texture, 0);
    int ok = e->CheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE;
    e->BindFramebuffer(GL_FRAMEBUFFER, 0);
    if (!ok) say(err, err_len, "the graphics driver cannot draw into a %ux%u picture", w, h);
    return ok ? 0 : -1;
}

// Makes the canvas, `width` by `height`, black, in place of any before, in
// one of `modifiers` (the layouts the encoder imports) where this driver
// renders to one. Its memory is handed out as a DMA-BUF: `fd` (the
// caller's to close), `fourcc`, `modifier`, `offset` and `pitch`.
int pace_kms_gpu_canvas(pace_kms_gpu *g, uint32_t width, uint32_t height,
                         const uint64_t *modifiers, int n_modifiers, int *fd, uint32_t *fourcc,
                         uint64_t *modifier, uint32_t *offset, uint32_t *pitch, char *err,
                         size_t err_len) {
    *fd = -1;
    if (gpu_enter(g, err, err_len)) return -1;
    gpu_canvas_drop(g);
    if (gpu_target_make(g, &g->canvas, width, height, GBM_FORMAT_ARGB8888,
                        GBM_BO_USE_RENDERING, modifiers, n_modifiers, err, err_len))
        return -1;
    if (gpu_plain(g, &g->scratch, &g->scratch_fbo, width, height, err, err_len)) {
        gpu_canvas_drop(g);
        return -1;
    }
    g->width = width;
    g->height = height;
    *fd = g->bo_get_fd(g->canvas.bo);
    *fourcc = GBM_FORMAT_ARGB8888;
    *modifier = g->bo_get_modifier(g->canvas.bo);
    *offset = g->bo_get_offset(g->canvas.bo, 0);
    *pitch = g->bo_get_stride(g->canvas.bo);
    return 0;
}

// The framebuffer named by the arguments (as pace_kms_egl_read() takes
// them), imported once and kept while it is drawn from.
static gpu_import *gpu_import_of(pace_kms_gpu *g, uint32_t width, uint32_t height,
                                 uint32_t fourcc, int has_modifier, uint64_t modifier, int layers,
                                 const int *fds, const uint32_t *offsets,
                                 const uint32_t *pitches, char *err, size_t err_len) {
    pace_kms_egl *e = g->e;
    struct stat st;
    if (layers < 1 || layers > 4 || fstat(fds[0], &st) != 0) {
        say(err, err_len, "the framebuffer's memory is gone");
        return NULL;
    }
    long long now = gpu_now();
    gpu_import *found = NULL, *free_slot = NULL, *oldest = NULL;
    for (int i = 0; i < IMPORTS; i++) {
        gpu_import *im = &g->imports[i];
        if (im->image && now - im->used > IMPORT_KEPT_NS) gpu_forget(g, im);
        if (!im->image) {
            if (!free_slot) free_slot = im;
            continue;
        }
        if (im->ino == st.st_ino && im->fourcc == fourcc && im->width == width &&
            im->height == height && im->modifier == (has_modifier ? modifier : MOD_INVALID) &&
            im->offset == offsets[0] && im->pitch == pitches[0])
            found = im;
        if (!oldest || im->used < oldest->used) oldest = im;
    }
    if (found) {
        found->used = now;
        return found;
    }
    gpu_import *im = free_slot;
    if (!im) {
        gpu_forget(g, oldest);
        im = oldest;
    }
    static const EGLint fd_names[4] = {EGL_DMA_BUF_PLANE0_FD_EXT, EGL_DMA_BUF_PLANE1_FD_EXT,
                                       EGL_DMA_BUF_PLANE2_FD_EXT, EGL_DMA_BUF_PLANE3_FD_EXT};
    EGLint attrs[64];
    int n = 0;
    attrs[n++] = EGL_WIDTH;
    attrs[n++] = (EGLint)width;
    attrs[n++] = EGL_HEIGHT;
    attrs[n++] = (EGLint)height;
    attrs[n++] = EGL_LINUX_DRM_FOURCC_EXT;
    attrs[n++] = (EGLint)fourcc;
    for (int i = 0; i < layers; i++) {
        EGLint offset_name =
            i < 3 ? EGL_DMA_BUF_PLANE0_OFFSET_EXT + 3 * i : EGL_DMA_BUF_PLANE3_FD_EXT + 1;
        EGLint pitch_name =
            i < 3 ? EGL_DMA_BUF_PLANE0_PITCH_EXT + 3 * i : EGL_DMA_BUF_PLANE3_FD_EXT + 2;
        attrs[n++] = fd_names[i];
        attrs[n++] = fds[i];
        attrs[n++] = offset_name;
        attrs[n++] = (EGLint)offsets[i];
        attrs[n++] = pitch_name;
        attrs[n++] = (EGLint)pitches[i];
        if (has_modifier) {
            EGLint lo = i < 3 ? EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT + 2 * i
                              : EGL_DMA_BUF_PLANE3_MODIFIER_LO_EXT;
            attrs[n++] = lo;
            attrs[n++] = (EGLint)(modifier & 0xffffffffu);
            attrs[n++] = lo + 1;
            attrs[n++] = (EGLint)(modifier >> 32);
        }
    }
    attrs[n] = EGL_NONE;
    im->image = e->CreateImageKHR(e->display, NULL, EGL_LINUX_DMA_BUF_EXT, NULL, attrs);
    if (!im->image) {
        say(err, err_len, "the graphics driver would not take the framebuffer (EGL error 0x%x)",
            e->GetError());
        return NULL;
    }
    while (e->glGetError() != GL_NO_ERROR) {
    }
    e->GenTextures(1, &im->texture);
    e->BindTexture(GL_TEXTURE_EXTERNAL_OES, im->texture);
    e->EGLImageTargetTexture2DOES(GL_TEXTURE_EXTERNAL_OES, im->image);
    e->TexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    e->TexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    e->TexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    e->TexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    GLenum failed = e->glGetError();
    if (failed != GL_NO_ERROR) {
        say(err, err_len, "the graphics driver cannot sample the framebuffer (GL error 0x%x)",
            failed);
        gpu_forget(g, im);
        return NULL;
    }
    im->ino = st.st_ino;
    im->fourcc = fourcc;
    im->width = width;
    im->height = height;
    im->modifier = has_modifier ? modifier : MOD_INVALID;
    im->offset = offsets[0];
    im->pitch = pitches[0];
    im->used = now;
    return im;
}

static void gpu_quad(pace_kms_gpu *g, float x, float y, float w, float h) {
    const float corners[8] = {x, y, x + w, y, x, y + h, x + w, y + h};
    g->VertexAttribPointer(0, 2, GL_FLOAT_TYPE, 0, 0, corners);
    g->DrawArrays(GL_TRIANGLE_STRIP, 0, 4);
}

// Samples across a canvas pixel, each way, for a framebuffer `from`
// pixels long drawn `to` pixels long: one at one to one or larger, up to
// four, which a picture scaled to a quarter or less still averages well.
static float gpu_taps(uint32_t from, uint32_t to) {
    if (to == 0 || from <= to) return 1.0f;
    uint32_t n = (from + to - 1) / to;
    return (float)(n > 4 ? 4 : n);
}

// Draws the rectangle `src` of a framebuffer into the bound target's
// rectangle `dst`, turned `turn` quarter turns clockwise; blended over
// what is there by its (premultiplied) alpha when `blend`.
static int gpu_draw_one(pace_kms_gpu *g, const pace_kms_gpu_layer *l, int turn, int pq,
                        int blend, char *err, size_t err_len) {
    pace_kms_egl *e = g->e;
    if (l->dst[2] == 0 || l->dst[3] == 0 || l->dst[0] + l->dst[2] > g->width ||
        l->dst[1] + l->dst[3] > g->height || l->src[2] == 0 || l->src[3] == 0 ||
        l->src[0] + l->src[2] > l->width || l->src[1] + l->src[3] > l->height) {
        say(err, err_len, "a %ux%u rectangle does not fit the %ux%u picture", l->dst[2],
            l->dst[3], g->width, g->height);
        return -1;
    }
    gpu_import *im = gpu_import_of(g, l->width, l->height, l->fourcc, l->has_modifier,
                                   l->modifier, l->layers, l->fds, l->offsets, l->pitches, err,
                                   err_len);
    if (!im) return -1;
    // Upright, the framebuffer's part is this many pixels across and down.
    int sideways = turn % 2 == 1;
    uint32_t across = sideways ? l->src[3] : l->src[2], down = sideways ? l->src[2] : l->src[3];
    g->UseProgram(g->draw);
    g->ActiveTexture(GL_TEXTURE0);
    e->BindTexture(GL_TEXTURE_EXTERNAL_OES, im->texture);
    g->Uniform1i(g->draw_picture, 0);
    g->Uniform2f(g->draw_canvas, (float)g->width, (float)g->height);
    g->Uniform2f(g->draw_texel, 1.0f / (float)l->width, 1.0f / (float)l->height);
    g->Uniform4f(g->draw_src, (float)l->src[0], (float)l->src[1], (float)l->src[2],
                 (float)l->src[3]);
    g->Uniform4f(g->draw_dst, (float)l->dst[0], (float)l->dst[1], (float)l->dst[2],
                 (float)l->dst[3]);
    g->Uniform1i(g->draw_turn, turn & 3);
    g->Uniform2f(g->draw_taps, gpu_taps(across, l->dst[2]), gpu_taps(down, l->dst[3]));
    g->Uniform1i(g->draw_pq, pq ? 1 : 0);
    g->Uniform1i(g->draw_alpha, blend ? 1 : 0);
    if (blend) {
        g->Enable(GL_BLEND);
        g->BlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
    }
    gpu_quad(g, (float)l->dst[0], (float)l->dst[1], (float)l->dst[2], (float)l->dst[3]);
    if (blend) g->Disable(GL_BLEND);
    e->BindTexture(GL_TEXTURE_EXTERNAL_OES, 0);
    return 0;
}

// Draws the rectangle `src` (x, y, width, height) of a framebuffer (named
// as pace_kms_egl_read() takes it) into the canvas's rectangle `dst`,
// turned `turn` quarter turns clockwise, its light decoded from PQ when
// `pq`, and then `over` (a pointer's image; may be NULL) blended over it,
// turned the same way. Without `compare`, `changed` is `dst`. With it, they
// are drawn into the scratch picture first and compared with the canvas,
// and only the tiles that differ are copied in: `changed` is the box
// around them, of no width when nothing did. Waits for nothing: the GPU
// has done the drawing once pace_kms_gpu_finish() returns, or as a read of
// the canvas starts. 0, or -1 with `err`.
int pace_kms_gpu_draw(pace_kms_gpu *g, uint32_t width, uint32_t height, uint32_t fourcc,
                       int has_modifier, uint64_t modifier, int layers, const int *fds,
                       const uint32_t *offsets, const uint32_t *pitches, const uint32_t *src,
                       const uint32_t *dst, int turn, int pq, int compare,
                       const pace_kms_gpu_layer *over, uint32_t *changed, char *err,
                       size_t err_len) {
    pace_kms_egl *e = g->e;
    changed[0] = changed[1] = changed[2] = changed[3] = 0;
    if (!g->canvas.fbo) {
        say(err, err_len, "the GPU has no picture to draw into");
        return -1;
    }
    pace_kms_gpu_layer screen = {width, height, fourcc, has_modifier, modifier, layers,
                                 {0}, {0}, {0}, {0}, {0}};
    for (int i = 0; i < layers && i < 4; i++) {
        screen.fds[i] = fds[i];
        screen.offsets[i] = offsets[i];
        screen.pitches[i] = pitches[i];
    }
    memcpy(screen.src, src, sizeof screen.src);
    memcpy(screen.dst, dst, sizeof screen.dst);
    if (gpu_enter(g, err, err_len)) return -1;
    while (e->glGetError() != GL_NO_ERROR) {
    }
    e->BindFramebuffer(GL_FRAMEBUFFER, compare ? g->scratch_fbo : g->canvas.fbo);
    g->Viewport(0, 0, (GLsizei)g->width, (GLsizei)g->height);
    if (gpu_draw_one(g, &screen, turn, pq, 0, err, err_len) ||
        (over && gpu_draw_one(g, over, turn, 0, 1, err, err_len))) {
        e->BindFramebuffer(GL_FRAMEBUFFER, 0);
        return -1;
    }
    GLenum failed = e->glGetError();
    if (failed != GL_NO_ERROR) {
        e->BindFramebuffer(GL_FRAMEBUFFER, 0);
        say(err, err_len, "drawing the framebuffer failed (GL error 0x%x)", failed);
        return -1;
    }
    if (!compare) {
        e->BindFramebuffer(GL_FRAMEBUFFER, 0);
        memcpy(changed, dst, 4 * sizeof *dst);
        return 0;
    }
    // One flag a tile of `dst`, read back.
    uint32_t tw = (dst[2] + TILE - 1) / TILE, th = (dst[3] + TILE - 1) / TILE;
    if (tw > g->flags_w || th > g->flags_h) {
        if (g->flags_fbo) e->DeleteFramebuffers(1, &g->flags_fbo);
        if (g->flags) e->DeleteTextures(1, &g->flags);
        g->flags = g->flags_fbo = 0;
        uint32_t fw = (g->width + TILE - 1) / TILE, fh = (g->height + TILE - 1) / TILE;
        if (gpu_plain(g, &g->flags, &g->flags_fbo, fw, fh, err, err_len)) return -1;
        g->flags_w = fw;
        g->flags_h = fh;
        free(g->flag_bytes);
        g->flag_bytes = malloc((size_t)fw * fh * 4);
        if (!g->flag_bytes) {
            say(err, err_len, "out of memory");
            return -1;
        }
    }
    e->BindFramebuffer(GL_FRAMEBUFFER, g->flags_fbo);
    g->Viewport(0, 0, (GLsizei)tw, (GLsizei)th);
    g->UseProgram(g->compare);
    g->ActiveTexture(GL_TEXTURE0);
    e->BindTexture(GL_TEXTURE_2D, g->canvas.texture);
    g->ActiveTexture(GL_TEXTURE0 + 1);
    e->BindTexture(GL_TEXTURE_2D, g->scratch);
    g->Uniform1i(g->compare_a, 0);
    g->Uniform1i(g->compare_b, 1);
    // The quad covers the tiles, one pixel each; the pictures compared are
    // the canvas's size.
    g->Uniform2f(g->compare_canvas, (float)tw, (float)th);
    g->Uniform2f(g->compare_size, (float)g->width, (float)g->height);
    g->Uniform4f(g->compare_dst, (float)dst[0], (float)dst[1], (float)dst[2], (float)dst[3]);
    gpu_quad(g, 0, 0, (float)tw, (float)th);
    e->BindTexture(GL_TEXTURE_2D, 0);
    g->ActiveTexture(GL_TEXTURE0);
    e->BindTexture(GL_TEXTURE_2D, 0);
    e->PixelStorei(GL_PACK_ALIGNMENT, 1);
    e->ReadPixels(0, 0, (GLsizei)tw, (GLsizei)th, GL_RGBA, GL_UNSIGNED_BYTE_TYPE, g->flag_bytes);
    failed = e->glGetError();
    if (failed != GL_NO_ERROR) {
        e->BindFramebuffer(GL_FRAMEBUFFER, 0);
        say(err, err_len, "comparing the framebuffer failed (GL error 0x%x)", failed);
        return -1;
    }
    uint32_t x0 = tw, y0 = th, x1 = 0, y1 = 0;
    for (uint32_t y = 0; y < th; y++)
        for (uint32_t x = 0; x < tw; x++)
            if (g->flag_bytes[((size_t)y * tw + x) * 4]) {
                if (x < x0) x0 = x;
                if (y < y0) y0 = y;
                if (x + 1 > x1) x1 = x + 1;
                if (y + 1 > y1) y1 = y + 1;
            }
    if (x1 == 0) {
        e->BindFramebuffer(GL_FRAMEBUFFER, 0);
        return 0;
    }
    uint32_t cx = dst[0] + x0 * TILE, cy = dst[1] + y0 * TILE;
    uint32_t cw = x1 * TILE > dst[2] ? dst[2] - x0 * TILE : (x1 - x0) * TILE;
    uint32_t ch = y1 * TILE > dst[3] ? dst[3] - y0 * TILE : (y1 - y0) * TILE;
    e->BindFramebuffer(GL_READ_FRAMEBUFFER, g->scratch_fbo);
    e->BindFramebuffer(GL_DRAW_FRAMEBUFFER, g->canvas.fbo);
    g->BlitFramebuffer((GLint)cx, (GLint)cy, (GLint)(cx + cw), (GLint)(cy + ch), (GLint)cx,
                       (GLint)cy, (GLint)(cx + cw), (GLint)(cy + ch), GL_COLOR_BUFFER_BIT,
                       GL_NEAREST);
    e->BindFramebuffer(GL_FRAMEBUFFER, 0);
    failed = e->glGetError();
    if (failed != GL_NO_ERROR) {
        say(err, err_len, "copying the changed part failed (GL error 0x%x)", failed);
        return -1;
    }
    changed[0] = cx;
    changed[1] = cy;
    changed[2] = cw;
    changed[3] = ch;
    return 0;
}

// Waits until the GPU has drawn everything asked of it, so another
// context (an encoder's) reads the canvas whole.
int pace_kms_gpu_finish(pace_kms_gpu *g, char *err, size_t err_len) {
    if (gpu_enter(g, err, err_len)) return -1;
    if (g->CreateSyncKHR && g->DestroySyncKHR && g->DupNativeFenceFDANDROID) {
        // EGL_SYNC_NATIVE_FENCE_ANDROID: signalled when the GPU reaches
        // it, which the flush sends it toward.
        void *sync = g->CreateSyncKHR(g->e->display, 0x3144, NULL);
        if (sync) {
            g->Flush();
            int fd = g->DupNativeFenceFDANDROID(g->e->display, sync);
            g->DestroySyncKHR(g->e->display, sync);
            if (fd >= 0) {
                struct pollfd done = {fd, POLLIN, 0};
                int ready = poll(&done, 1, 1000);
                close(fd);
                if (ready == 1) return 0;
            }
        }
    }
    g->e->Finish();
    return 0;
}

// Reads the canvas's rectangle (x, y, w, h) into `out`, `stride` bytes a
// row, as BGRA: the canvas for an encoder that cannot import it.
int pace_kms_gpu_read(pace_kms_gpu *g, uint32_t x, uint32_t y, uint32_t w, uint32_t h,
                       uint8_t *out, uint32_t stride, char *err, size_t err_len) {
    pace_kms_egl *e = g->e;
    if (!g->canvas.fbo || w == 0 || h == 0 || x + w > g->width || y + h > g->height ||
        stride < w * 4 || stride % 4) {
        say(err, err_len, "cannot read %ux%u at %u,%u of the picture", w, h, x, y);
        return -1;
    }
    if (gpu_enter(g, err, err_len)) return -1;
    while (e->glGetError() != GL_NO_ERROR) {
    }
    e->BindFramebuffer(GL_FRAMEBUFFER, g->canvas.fbo);
    e->PixelStorei(GL_PACK_ALIGNMENT, 4);
    e->PixelStorei(GL_PACK_ROW_LENGTH, (GLint)(stride / 4));
    e->ReadPixels((GLint)x, (GLint)y, (GLsizei)w, (GLsizei)h,
                  g->bgra_reads ? GL_BGRA_EXT : GL_RGBA, GL_UNSIGNED_BYTE_TYPE, out);
    e->PixelStorei(GL_PACK_ROW_LENGTH, 0);
    e->BindFramebuffer(GL_FRAMEBUFFER, 0);
    GLenum failed = e->glGetError();
    if (failed != GL_NO_ERROR) {
        say(err, err_len, "reading the picture back failed (GL error 0x%x)", failed);
        return -1;
    }
    if (!g->bgra_reads) {
        for (uint32_t row = 0; row < h; row++) {
            uint8_t *p = out + (size_t)row * stride;
            for (uint32_t i = 0; i < w; i++, p += 4) {
                uint8_t r = p[0];
                p[0] = p[2];
                p[2] = r;
            }
        }
    }
    return 0;
}

// The bench's stand-in for a desktop: `count` buffers (up to four) of
// `fourcc`, laid out as this driver lays out what it shows (scanout
// where it can), each handed out as a DMA-BUF in `fds` (the caller's to
// close), with `offsets`, `pitches` and the one `modifier`.
int pace_kms_gpu_test_buffers(pace_kms_gpu *g, uint32_t width, uint32_t height,
                               uint32_t fourcc, int count, int *fds, uint32_t *offsets,
                               uint32_t *pitches, uint64_t *modifier, char *err,
                               size_t err_len) {
    if (count < 1 || count > TEST_BUFFERS) {
        say(err, err_len, "%d test pictures", count);
        return -1;
    }
    if (gpu_enter(g, err, err_len)) return -1;
    if (!g->paint) {
        g->paint = gpu_program(g, VERTEX, PAINT, err, err_len);
        if (!g->paint) return -1;
        g->paint_canvas = g->GetUniformLocation(g->paint, "canvas");
        g->paint_time = g->GetUniformLocation(g->paint, "time");
    }
    for (int i = 0; i < count; i++) {
        gpu_target_drop(g, &g->tests[i]);
        if (gpu_target_make(g, &g->tests[i], width, height, fourcc,
                            GBM_BO_USE_SCANOUT | GBM_BO_USE_RENDERING, NULL, 0, err,
                            err_len))
            return -1;
        fds[i] = g->bo_get_fd(g->tests[i].bo);
        offsets[i] = g->bo_get_offset(g->tests[i].bo, 0);
        pitches[i] = g->bo_get_stride(g->tests[i].bo);
        *modifier = g->bo_get_modifier(g->tests[i].bo);
    }
    g->test_w = width;
    g->test_h = height;
    return 0;
}

// Paints test buffer `index` as the stand-in desktop looks at `time`
// seconds, and waits for it, as a desktop's picture is drawn before the
// screen flips to it.
int pace_kms_gpu_test_paint(pace_kms_gpu *g, int index, float time, char *err,
                             size_t err_len) {
    if (index < 0 || index >= TEST_BUFFERS || !g->tests[index].fbo) {
        say(err, err_len, "no test picture %d", index);
        return -1;
    }
    if (gpu_enter(g, err, err_len)) return -1;
    pace_kms_egl *e = g->e;
    e->BindFramebuffer(GL_FRAMEBUFFER, g->tests[index].fbo);
    g->Viewport(0, 0, (GLsizei)g->test_w, (GLsizei)g->test_h);
    g->UseProgram(g->paint);
    g->Uniform2f(g->paint_canvas, (float)g->test_w, (float)g->test_h);
    g->Uniform1f(g->paint_time, time);
    gpu_quad(g, 0, 0, (float)g->test_w, (float)g->test_h);
    e->BindFramebuffer(GL_FRAMEBUFFER, 0);
    e->Finish();
    GLenum failed = e->glGetError();
    if (failed != GL_NO_ERROR) {
        say(err, err_len, "painting the test picture failed (GL error 0x%x)", failed);
        return -1;
    }
    return 0;
}

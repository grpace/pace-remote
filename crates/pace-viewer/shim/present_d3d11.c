// Keeps a picture decoded by D3D11VA on the GPU all the way to the screen,
// for a renderer that draws with Direct3D 11 (SDL's).
//
// Direct3D copies between textures of one device only, and SDL's renderer
// makes its own device, so the direction is the reverse of present_vk.c:
// the decoder is opened on the renderer's device (pace_dev_from_d3d11()).
// The decoder writes each picture into one slice of a texture array that
// stays its own (its references live there too); each picture to show is
// copied once, on the GPU, into a texture the renderer owns and samples
// (pace_d3d11_copy()), and the decoder's is handed straight back. Nothing
// the renderer does later touches the decoder's textures.
//
// Two threads then use one device: the renderer's, and the decoder's. The
// device is switched to Direct3D's own protection for that, which makes
// each call on its immediate context whole, and the copy takes libavutil's
// lock as well, as its documentation asks of anyone using the context.
//
// SDL has no 4:4:4 texture, and D3D11VA hands 4:4:4 back packed (DXGI's
// AYUV), so a 4:4:4 picture is not copied but converted: Direct3D's video
// processor reads the decoder's slice and writes RGB into a texture of the
// presenter's that SDL draws (pace_d3d11_convert()). The GPU's own fixed
// function; no shader.
//
// It also says whether the renderer's device draws with the CPU
// (pace_d3d11_software()), where the window samples a picture shown pixel
// for pixel without filtering.
//
// Windows only; the policy (when to draw this way, what to do when it
// fails) is the caller's.

#ifdef _WIN32

#define COBJMACROS
#include <d3d11.h>

#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

#include <libavutil/buffer.h>
#include <libavutil/frame.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_d3d11va.h>
#include <libavutil/mem.h>

// ID3D10Multithread's identifier (d3d11.h brings the interface's
// declaration with it; every Direct3D 11 device answers to it), defined
// here so that the build needs no library of identifiers.
static const GUID pace_IID_ID3D10Multithread = {
    0x9b7e4e00, 0x342c, 0x4106, {0xa1, 0x9f, 0x4f, 0x27, 0x04, 0xf6, 0x89, 0xf0}};

// IDXGIDevice's and IDXGIAdapter1's identifiers, for the same reason.
static const GUID pace_IID_IDXGIDevice = {
    0x54ec77fa, 0x1377, 0x44e6, {0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c}};
static const GUID pace_IID_IDXGIAdapter1 = {
    0x29038f61, 0x3839, 0x4626, {0x91, 0xfd, 0x08, 0x68, 0x79, 0x01, 0x1a, 0x05}};

static void d3d_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || errlen == 0) return;
    va_list args;
    va_start(args, fmt);
    vsnprintf(err, errlen, fmt, args);
    va_end(args);
}

// Releases the module reference held on d3d11.dll once libavutil's
// device_uninit has released every ID3D11* interface on this context.
static void release_d3d11_module(AVHWDeviceContext *ctx) {
    if (ctx && ctx->user_opaque) {
        FreeLibrary((HMODULE)ctx->user_opaque);
        ctx->user_opaque = NULL;
    }
}

// A decoding device on `device_ptr`, the renderer's ID3D11Device, which is
// made safe to use from the decoder's thread beside the renderer's. The
// device keeps a reference of its own, and pins d3d11.dll so SDL unloading
// its own handle when the window closes cannot unmap the DLL while the
// decoder or device context still holds COM pointers into it. Returns NULL
// with `err` filled.
AVBufferRef *pace_dev_from_d3d11(void *device_ptr, char *err, size_t errlen) {
    ID3D11Device *device = device_ptr;
    if (!device) {
        d3d_err(err, errlen, "the renderer has no Direct3D 11 device");
        return NULL;
    }
    ID3D10Multithread *protect = NULL;
    HRESULT hr =
        ID3D11Device_QueryInterface(device, &pace_IID_ID3D10Multithread, (void **)&protect);
    if (FAILED(hr) || !protect) {
        d3d_err(err, errlen,
                "the renderer's device cannot be shared with the decoder's thread (0x%08lx)",
                (unsigned long)hr);
        return NULL;
    }
    ID3D10Multithread_SetMultithreadProtected(protect, TRUE);
    ID3D10Multithread_Release(protect);

    // SDL loads d3d11.dll dynamically and calls FreeLibrary when the
    // renderer is destroyed. Unlike av_hwdevice_ctx_create(), wrapping an
    // existing device does not take its own LoadLibrary reference, so take
    // one here and drop it in ctx->free (which libavutil runs after
    // device_uninit releases all COM interfaces).
    HMODULE d3d11 = LoadLibraryExW(L"d3d11.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!d3d11) {
        d3d_err(err, errlen, "Direct3D 11 (d3d11.dll) could not be referenced");
        return NULL;
    }

    AVBufferRef *ref = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA);
    if (!ref) {
        FreeLibrary(d3d11);
        d3d_err(err, errlen, "this FFmpeg build has no D3D11VA device");
        return NULL;
    }
    AVHWDeviceContext *ctx = (AVHWDeviceContext *)ref->data;
    ctx->user_opaque = d3d11;
    ctx->free = release_d3d11_module;
    AVD3D11VADeviceContext *hw = ctx->hwctx;
    // libavutil releases it with the device context.
    ID3D11Device_AddRef(device);
    hw->device = device;
    int rc = av_hwdevice_ctx_init(ref);
    if (rc < 0) {
        // No video decoding on this device: a software renderer, or a
        // driver without it.
        d3d_err(err, errlen, "the renderer's device does not decode video (error %d)", rc);
        av_buffer_unref(&ref);
        return NULL;
    }
    return ref;
}

// 1 when `device_ptr`, an ID3D11Device, draws with the CPU: a software
// adapter (WARP), or the Microsoft Basic Render Driver (vendor 0x1414,
// device 0x8c), which Windows runs on WARP where a GPU has no driver.
// 0 otherwise, and when it cannot be told.
int pace_d3d11_software(void *device_ptr) {
    ID3D11Device *device = device_ptr;
    if (!device) return 0;
    IDXGIDevice *dxgi = NULL;
    if (FAILED(ID3D11Device_QueryInterface(device, &pace_IID_IDXGIDevice, (void **)&dxgi)) ||
        !dxgi)
        return 0;
    IDXGIAdapter *adapter = NULL;
    HRESULT hr = IDXGIDevice_GetAdapter(dxgi, &adapter);
    IDXGIDevice_Release(dxgi);
    if (FAILED(hr) || !adapter) return 0;
    IDXGIAdapter1 *adapter1 = NULL;
    int software = 0;
    if (SUCCEEDED(IDXGIAdapter_QueryInterface(adapter, &pace_IID_IDXGIAdapter1,
                                              (void **)&adapter1)) &&
        adapter1) {
        DXGI_ADAPTER_DESC1 desc;
        if (SUCCEEDED(IDXGIAdapter1_GetDesc1(adapter1, &desc)))
            software = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE) != 0 ||
                       (desc.VendorId == 0x1414 && desc.DeviceId == 0x8c);
        IDXGIAdapter1_Release(adapter1);
    }
    IDXGIAdapter_Release(adapter);
    return software;
}

// Copies the picture in `frame` (a D3D11VA frame, two planes, 4:2:0) into
// `dst_ptr`, an ID3D11Texture2D of the renderer's on the same device, at
// least as large as the picture rounded up to even sizes. Returns 1, or -1
// with `err` filled.
int pace_d3d11_copy(AVFrame *frame, void *dst_ptr, char *err, size_t errlen) {
    ID3D11Texture2D *dst = dst_ptr;
    if (!frame || frame->format != AV_PIX_FMT_D3D11 || !frame->hw_frames_ctx || !frame->data[0] ||
        !dst) {
        d3d_err(err, errlen, "not a picture on the GPU");
        return -1;
    }
    AVHWFramesContext *frames = (AVHWFramesContext *)frame->hw_frames_ctx->data;
    AVD3D11VADeviceContext *hw = frames->device_ctx->hwctx;
    ID3D11Texture2D *src = (ID3D11Texture2D *)frame->data[0];
    UINT slice = (UINT)(uintptr_t)frame->data[1];

    ID3D11Device *owner = NULL;
    ID3D11Texture2D_GetDevice(dst, &owner);
    int same = owner == hw->device;
    if (owner) ID3D11Device_Release(owner);
    if (!same) {
        d3d_err(err, errlen, "the picture is on another device than the renderer's");
        return -1;
    }
    // Two-plane 4:2:0 textures have even sizes, and so must the box copied
    // between them; the decoder's surfaces are padded to its block size.
    UINT width = ((UINT)frame->width + 1) & ~1u, height = ((UINT)frame->height + 1) & ~1u;
    D3D11_TEXTURE2D_DESC from, to;
    ID3D11Texture2D_GetDesc(src, &from);
    ID3D11Texture2D_GetDesc(dst, &to);
    if (from.Format != DXGI_FORMAT_NV12 || to.Format != DXGI_FORMAT_NV12 || width > from.Width ||
        height > from.Height || width > to.Width || height > to.Height ||
        slice >= from.ArraySize) {
        d3d_err(err, errlen, "the decoder's pictures are not ones the presenter can copy");
        return -1;
    }
    D3D11_BOX box = {0, 0, 0, width, height, 1};
    hw->lock(hw->lock_ctx);
    // One mip level, so a slice's subresource number is the slice's own.
    ID3D11DeviceContext_CopySubresourceRegion(hw->device_context, (ID3D11Resource *)dst, 0, 0, 0,
                                              0, (ID3D11Resource *)src, slice, &box);
    hw->unlock(hw->lock_ctx);
    // A copy cannot fail by itself; a device that has gone away can.
    HRESULT gone = ID3D11Device_GetDeviceRemovedReason(hw->device);
    if (FAILED(gone)) {
        d3d_err(err, errlen, "the GPU device went away (0x%08lx)", (unsigned long)gone);
        return -1;
    }
    return 1;
}

// A texture of `width` x `height` on `device_ptr` (the renderer's
// ID3D11Device) that the video processor writes RGB into and SDL samples:
// B8G8R8A8, SDL's ARGB8888. The caller owns the reference. NULL with `err`
// filled.
void *pace_d3d11_rgb_texture(void *device_ptr, unsigned width, unsigned height, char *err,
                              size_t errlen) {
    ID3D11Device *device = device_ptr;
    D3D11_TEXTURE2D_DESC desc = {
        .Width = width,
        .Height = height,
        .MipLevels = 1,
        .ArraySize = 1,
        .Format = DXGI_FORMAT_B8G8R8A8_UNORM,
        .SampleDesc = {1, 0},
        .Usage = D3D11_USAGE_DEFAULT,
        .BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
    };
    ID3D11Texture2D *texture = NULL;
    HRESULT hr = device ? ID3D11Device_CreateTexture2D(device, &desc, NULL, &texture) : E_POINTER;
    if (FAILED(hr)) {
        d3d_err(err, errlen, "cannot make a %ux%u texture for them (0x%08lx)", width, height,
                (unsigned long)hr);
        return NULL;
    }
    return texture;
}

// Drops a reference pace_d3d11_rgb_texture() returned.
void pace_d3d11_release(void *texture) {
    if (texture) ID3D11Texture2D_Release((ID3D11Texture2D *)texture);
}

// The decoder's slices the video processor can read, each viewed once.
#define VIEWS 64

// What converting needs, made at the first picture and again when the
// picture's size or the texture written changes.
struct pace_d3d11_convert {
    ID3D11VideoDevice *video;
    ID3D11VideoProcessorEnumerator *formats;
    ID3D11VideoProcessor *processor;
    ID3D11VideoProcessorOutputView *output;
    ID3D11Texture2D *target; // not a reference: the caller's
    UINT width, height;
    int full_range, bt709;
    ID3D11Texture2D *source; // the decoder's array the views are of
    ID3D11VideoProcessorInputView *input[VIEWS];
};

static void forget_inputs(struct pace_d3d11_convert *c) {
    for (int i = 0; i < VIEWS; i++) {
        if (c->input[i]) ID3D11VideoProcessorInputView_Release(c->input[i]);
        c->input[i] = NULL;
    }
    c->source = NULL;
}

static void forget_processor(struct pace_d3d11_convert *c) {
    forget_inputs(c);
    if (c->output) ID3D11VideoProcessorOutputView_Release(c->output);
    if (c->processor) ID3D11VideoProcessor_Release(c->processor);
    if (c->formats) ID3D11VideoProcessorEnumerator_Release(c->formats);
    c->output = NULL;
    c->processor = NULL;
    c->formats = NULL;
    c->target = NULL;
    c->width = c->height = 0;
}

void pace_d3d11_convert_free(struct pace_d3d11_convert *c) {
    if (!c) return;
    forget_processor(c);
    av_free(c);
}

// Makes the processor for pictures of `width` x `height` into `target`.
// Called under libavutil's lock.
static int make_processor(struct pace_d3d11_convert *c, ID3D11VideoContext *context,
                          ID3D11Texture2D *target, UINT width, UINT height, int full_range,
                          int bt709, char *err, size_t errlen) {
    forget_processor(c);
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC content = {
        .InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        .InputFrameRate = {60, 1},
        .InputWidth = width,
        .InputHeight = height,
        .OutputFrameRate = {60, 1},
        .OutputWidth = width,
        .OutputHeight = height,
        .Usage = D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
    };
    HRESULT hr = ID3D11VideoDevice_CreateVideoProcessorEnumerator(c->video, &content, &c->formats);
    if (FAILED(hr)) {
        d3d_err(err, errlen, "the GPU has no video processor (0x%08lx)", (unsigned long)hr);
        return 0;
    }
    UINT in = 0, out = 0;
    ID3D11VideoProcessorEnumerator_CheckVideoProcessorFormat(c->formats, DXGI_FORMAT_AYUV, &in);
    ID3D11VideoProcessorEnumerator_CheckVideoProcessorFormat(c->formats,
                                                             DXGI_FORMAT_B8G8R8A8_UNORM, &out);
    if (!(in & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT) ||
        !(out & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT)) {
        d3d_err(err, errlen, "the GPU's video processor does not turn 4:4:4 into RGB");
        return 0;
    }
    hr = ID3D11VideoDevice_CreateVideoProcessor(c->video, c->formats, 0, &c->processor);
    if (SUCCEEDED(hr)) {
        D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC view = {
            .ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D,
        };
        hr = ID3D11VideoDevice_CreateVideoProcessorOutputView(
            c->video, (ID3D11Resource *)target, c->formats, &view, &c->output);
    }
    if (FAILED(hr)) {
        d3d_err(err, errlen, "cannot set up the GPU's video processor (0x%08lx)",
                (unsigned long)hr);
        return 0;
    }
    // The decoder's surfaces are padded to its block size: only the
    // picture is read, and it fills the texture one to one.
    RECT rect = {0, 0, (LONG)width, (LONG)height};
    ID3D11VideoContext_VideoProcessorSetStreamFrameFormat(context, c->processor, 0,
                                                          D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
    ID3D11VideoContext_VideoProcessorSetStreamSourceRect(context, c->processor, 0, TRUE, &rect);
    ID3D11VideoContext_VideoProcessorSetStreamDestRect(context, c->processor, 0, TRUE, &rect);
    ID3D11VideoContext_VideoProcessorSetOutputTargetRect(context, c->processor, TRUE, &rect);
    // No denoising, sharpening or anything else the driver would add.
    ID3D11VideoContext_VideoProcessorSetStreamAutoProcessingMode(context, c->processor, 0, FALSE);
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE from = {
        .YCbCr_Matrix = bt709 ? 1 : 0,
        .Nominal_Range = full_range ? D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255
                                    : D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235,
    };
    // RGB_Range 0: full range, 0 to 255, as SDL samples it.
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE to = {0};
    ID3D11VideoContext_VideoProcessorSetStreamColorSpace(context, c->processor, 0, &from);
    ID3D11VideoContext_VideoProcessorSetOutputColorSpace(context, c->processor, &to);
    c->target = target;
    c->width = width;
    c->height = height;
    c->full_range = full_range;
    c->bt709 = bt709;
    return 1;
}

// Converts the 4:4:4 picture in `frame` (a D3D11VA frame, packed AYUV)
// into `dst_ptr`, a texture from pace_d3d11_rgb_texture() of the
// picture's size on the same device, with the stream's range and colors.
// `*state` holds what converting needs between pictures (NULL at first;
// freed with pace_d3d11_convert_free()). Returns 1, or -1 with `err`
// filled.
int pace_d3d11_convert(struct pace_d3d11_convert **state, AVFrame *frame, void *dst_ptr,
                        int full_range, int bt709, char *err, size_t errlen) {
    ID3D11Texture2D *dst = dst_ptr;
    if (!frame || frame->format != AV_PIX_FMT_D3D11 || !frame->hw_frames_ctx || !frame->data[0] ||
        !dst) {
        d3d_err(err, errlen, "not a picture on the GPU");
        return -1;
    }
    AVHWFramesContext *frames = (AVHWFramesContext *)frame->hw_frames_ctx->data;
    AVD3D11VADeviceContext *hw = frames->device_ctx->hwctx;
    ID3D11Texture2D *src = (ID3D11Texture2D *)frame->data[0];
    UINT slice = (UINT)(uintptr_t)frame->data[1];
    UINT width = (UINT)frame->width, height = (UINT)frame->height;
    D3D11_TEXTURE2D_DESC from, to;
    ID3D11Texture2D_GetDesc(src, &from);
    ID3D11Texture2D_GetDesc(dst, &to);
    if (frames->sw_format != AV_PIX_FMT_VUYX || from.Format != DXGI_FORMAT_AYUV ||
        to.Format != DXGI_FORMAT_B8G8R8A8_UNORM || width > from.Width || height > from.Height ||
        width != to.Width || height != to.Height || slice >= from.ArraySize || slice >= VIEWS ||
        !hw->video_device || !hw->video_context) {
        d3d_err(err, errlen, "the decoder's pictures are not ones the presenter can convert");
        return -1;
    }
    ID3D11Device *owner = NULL;
    ID3D11Texture2D_GetDevice(dst, &owner);
    int same = owner == hw->device;
    if (owner) ID3D11Device_Release(owner);
    if (!same) {
        d3d_err(err, errlen, "the picture is on another device than the renderer's");
        return -1;
    }
    struct pace_d3d11_convert *c = *state;
    if (!c) {
        c = av_mallocz(sizeof *c);
        if (!c) {
            d3d_err(err, errlen, "out of memory");
            return -1;
        }
        *state = c;
    }
    c->video = hw->video_device;

    int rc = 1;
    hw->lock(hw->lock_ctx);
    if (c->target != dst || c->width != width || c->height != height ||
        c->full_range != full_range || c->bt709 != bt709) {
        if (!make_processor(c, hw->video_context, dst, width, height, full_range, bt709, err,
                            errlen))
            rc = -1;
    }
    if (rc == 1 && c->source != src) {
        // The decoder made a new pool: views of the old one are stale.
        forget_inputs(c);
        c->source = src;
    }
    if (rc == 1 && !c->input[slice]) {
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC view = {
            .ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D,
            .Texture2D = {.MipSlice = 0, .ArraySlice = slice},
        };
        HRESULT hr = ID3D11VideoDevice_CreateVideoProcessorInputView(
            c->video, (ID3D11Resource *)src, c->formats, &view, &c->input[slice]);
        if (FAILED(hr)) {
            d3d_err(err, errlen, "the video processor cannot read the decoder's picture (0x%08lx)",
                    (unsigned long)hr);
            rc = -1;
        }
    }
    if (rc == 1) {
        D3D11_VIDEO_PROCESSOR_STREAM stream = {.Enable = TRUE, .pInputSurface = c->input[slice]};
        HRESULT hr = ID3D11VideoContext_VideoProcessorBlt(hw->video_context, c->processor,
                                                          c->output, 0, 1, &stream);
        if (FAILED(hr)) {
            d3d_err(err, errlen, "the video processor failed (0x%08lx)", (unsigned long)hr);
            rc = -1;
        }
    }
    hw->unlock(hw->lock_ctx);
    if (rc == 1) {
        HRESULT gone = ID3D11Device_GetDeviceRemovedReason(hw->device);
        if (FAILED(gone)) {
            d3d_err(err, errlen, "the GPU device went away (0x%08lx)", (unsigned long)gone);
            rc = -1;
        }
    }
    return rc;
}

#endif // _WIN32

// Thin wrapper over libavcodec's H.264, HEVC and AV1 decoders, configured
// to hand back each picture as soon as its data is in: no frame threads,
// no reordering.
//
// With a hardware device (Vulkan Video, NVDEC through CUDA, VAAPI,
// D3D11VA, VideoToolbox) the GPU decodes and the picture is copied back to system
// memory. One device can serve several decoders, so the viewer opens it
// once and tries each codec on it. A picture from Vulkan Video, D3D11VA or
// VideoToolbox can instead stay on the GPU all the way to the screen
// (pace_dec_keep_on_gpu(); the presenters' sides are present_vk.c,
// present_d3d11.c and present_mtl.m).

#include <libavcodec/avcodec.h>
#include <libavutil/dict.h>
#include <libavutil/hwcontext.h>
#include <libavutil/imgutils.h>
#include <libavutil/pixdesc.h>
#include <libavutil/time.h>
#include <limits.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#ifdef __APPLE__
#include <CoreVideo/CoreVideo.h>
#endif

// Codec numbers shared with decode.rs.
#define PACE_CODEC_H264 0
#define PACE_CODEC_HEVC 1
#define PACE_CODEC_AV1 2

// Picture layouts shared with decode.rs.
#define PACE_LAYOUT_I420 0 // Y, U, V; chroma halved both ways
#define PACE_LAYOUT_NV12 1 // Y, interleaved UV; chroma halved both ways
#define PACE_LAYOUT_YUV444 2 // Y, U, V at full size
#define PACE_LAYOUT_NV24 3 // Y, interleaved UV at full size
#define PACE_LAYOUT_VUYX 4 // one plane: V, U, Y and an unused byte a pixel

struct pace_dec {
    AVCodecContext *ctx;
    AVPacket *pkt;
    AVBufferRef *pkt_buf;        // reusable padded packet buffer
    size_t pkt_cap;
    AVFrame *frame;
    AVFrame *downloaded;         // a hardware frame copied to system memory
    AVBufferRef *device;         // NULL for software decoding
    enum AVPixelFormat hw_format; // the device's surface format
    uint32_t decode_us, download_us; // where the last decode's time went
    int keep_on_gpu;                 // hand pictures over undownloaded
    int max_side;                    // the largest picture to allocate, as
    int64_t max_pixels;              // the caller's rule has it
    int too_large_w, too_large_h;    // a picture refused for its size
};

// A monotonic clock that exists on every platform FFmpeg does.
static uint64_t now_us(void) { return (uint64_t)av_gettime_relative(); }

struct pace_picture {
    int width, height;
    int layout;               // PACE_LAYOUT_*
    const uint8_t *planes[3]; // 8-bit samples
    int strides[3];
    int full_range; // 1 when samples use 0..255
    int bt709;      // 1 for the BT.709 matrix, 0 for BT.601
    // A picture left on the GPU: a frame the caller owns and frees with
    // pace_frame_free(). `planes` are then NULL.
    AVFrame *gpu;
};

static void set_err(char *err, size_t errlen, const char *what, int code) {
    if (!err || errlen == 0) return;
    char detail[128] = "";
    if (code) av_strerror(code, detail, sizeof detail);
    snprintf(err, errlen, "%s%s%s", what, code ? ": " : "", detail);
}

static const char *codec_name(int codec) {
    return codec == PACE_CODEC_HEVC ? "HEVC" : codec == PACE_CODEC_AV1 ? "AV1" : "H.264";
}

// Opens a hardware device by libavutil's name for it ("vulkan", "cuda",
// "vaapi", "d3d11va", "videotoolbox"). Returns NULL with `err` filled if it will not open.
AVBufferRef *pace_dev_open(const char *device, char *err, size_t errlen) {
    av_log_set_level(AV_LOG_ERROR);
    enum AVHWDeviceType type = av_hwdevice_find_type_by_name(device);
    if (type == AV_HWDEVICE_TYPE_NONE) {
        set_err(err, errlen, "this FFmpeg build has no such decoding device", 0);
        return NULL;
    }
    AVBufferRef *ref = NULL;
    int rc = -1;
    if (type == AV_HWDEVICE_TYPE_VULKAN) {
        // Also what a presenter needs to draw with this device, so decoded
        // pictures need not leave the GPU: a surface (whichever kinds this
        // system's Vulkan has; libavutil leaves out the rest) and a
        // swapchain. A device that will not open with them opens without.
        AVDictionary *opts = NULL;
        av_dict_set(&opts, "instance_extensions",
                    "VK_KHR_surface+VK_KHR_xlib_surface+VK_KHR_xcb_surface+VK_KHR_wayland_surface"
#ifdef _WIN32
                    "+VK_KHR_win32_surface"
#endif
                    "+VK_KHR_get_physical_device_properties2",
                    0);
        // SDL's Vulkan renderer samples two-plane pictures through the
        // extension's own entry points, which a driver hands out only when
        // the extension is named, though Vulkan 1.1 has it built in; the
        // rest are what that extension requires.
        av_dict_set(&opts, "device_extensions",
                    "VK_KHR_swapchain+VK_KHR_sampler_ycbcr_conversion+VK_KHR_maintenance1"
                    "+VK_KHR_bind_memory2+VK_KHR_get_memory_requirements2",
                    0);
        rc = av_hwdevice_ctx_create(&ref, type, NULL, opts, 0);
        av_dict_free(&opts);
    }
    if (rc < 0) rc = av_hwdevice_ctx_create(&ref, type, NULL, NULL, 0);
    if (rc < 0) {
        set_err(err, errlen, "cannot open the decoding device", rc);
        return NULL;
    }
    return ref;
}

void pace_dev_close(AVBufferRef *device) { av_buffer_unref(&device); }

void pace_dec_close(struct pace_dec *d) {
    if (!d) return;
    av_frame_free(&d->frame);
    av_frame_free(&d->downloaded);
    av_packet_free(&d->pkt);
    av_buffer_unref(&d->pkt_buf);
    avcodec_free_context(&d->ctx);
    av_buffer_unref(&d->device);
    av_free(d);
}

// Notes a picture past the caller's limit. Asked before anything of that
// size is allocated, on the GPU or off it.
static int past_limit(const struct pace_dec *d, int w, int h) {
    return w > d->max_side || h > d->max_side || (int64_t)w * h > d->max_pixels;
}

// `w` and `h` are what would be allocated, rounded up to the codec's blocks
// (1920x1088 for a 1080p H.264 stream). The refusal names the picture's own
// size when that is past the limit too, since that is the size a person knows.
static int refuse_size(struct pace_dec *d, const AVCodecContext *ctx, int w, int h) {
    if (!past_limit(d, w, h)) return 0;
    int shown = ctx->width > 0 && ctx->height > 0 && past_limit(d, ctx->width, ctx->height);
    d->too_large_w = shown ? ctx->width : w;
    d->too_large_h = shown ? ctx->height : h;
    return 1;
}

static int checked_buffer(AVCodecContext *ctx, AVFrame *frame, int flags) {
    struct pace_dec *d = ctx->opaque;
    if (refuse_size(d, ctx, frame->width, frame->height)) return AVERROR(EINVAL);
    return avcodec_default_get_buffer2(ctx, frame, flags);
}

// libavcodec offers the formats it can decode to; take the device's.
static enum AVPixelFormat pick_format(AVCodecContext *ctx, const enum AVPixelFormat *offered) {
    struct pace_dec *d = ctx->opaque;
    if (refuse_size(d, ctx, ctx->coded_width, ctx->coded_height)) return AV_PIX_FMT_NONE;
    for (const enum AVPixelFormat *f = offered; *f != AV_PIX_FMT_NONE; f++)
        if (*f == d->hw_format) return *f;
    // The device cannot take this stream. Failing here is reported as a
    // decode error, and the caller falls back to software.
    return AV_PIX_FMT_NONE;
}

// Testing only: 1 once H.264 is to be decoded through OpenH264 where
// FFmpeg has that decoder beside its own.
static int h264_through_openh264;

void pace_dec_h264_through_openh264(void) { h264_through_openh264 = 1; }

static const AVCodec *find_h264(void) {
    const AVCodec *codec =
        h264_through_openh264 ? avcodec_find_decoder_by_name("libopenh264") : NULL;
    return codec ? codec : avcodec_find_decoder(AV_CODEC_ID_H264);
}

// Which libavcodec this is: its version number and how it was configured.
unsigned pace_dec_avcodec_version(void) { return avcodec_version(); }
const char *pace_dec_avcodec_configuration(void) { return avcodec_configuration(); }

// The name of the decoder FFmpeg would use for H.264, or NULL.
const char *pace_dec_h264_name(void) {
    const AVCodec *codec = find_h264();
    return codec ? codec->name : NULL;
}

// `device` is from pace_dev_open(), or NULL for software decoding; the
// decoder keeps its own reference. `codec` is PACE_CODEC_*. A picture past
// `max_side` or `max_pixels` is refused before it is allocated.
struct pace_dec *pace_dec_open(AVBufferRef *device, int codec_id, int threads, int max_side,
                                 int64_t max_pixels, char *err, size_t errlen) {
    av_log_set_level(AV_LOG_ERROR);
    const AVCodec *codec = NULL;
    switch (codec_id) {
    case PACE_CODEC_H264: codec = find_h264(); break;
    case PACE_CODEC_HEVC: codec = avcodec_find_decoder(AV_CODEC_ID_HEVC); break;
    case PACE_CODEC_AV1:
        // FFmpeg's own AV1 decoder works only through a device; in
        // software the preferred one is dav1d.
        codec = device ? avcodec_find_decoder_by_name("av1") : avcodec_find_decoder(AV_CODEC_ID_AV1);
        break;
    default: break;
    }
    if (!codec) {
        char what[96];
        snprintf(what, sizeof what, "this FFmpeg build has no %s decoder", codec_name(codec_id));
        set_err(err, errlen, what, 0);
        return NULL;
    }
    struct pace_dec *d = av_mallocz(sizeof *d);
    if (!d) {
        set_err(err, errlen, "out of memory", 0);
        return NULL;
    }
    d->ctx = avcodec_alloc_context3(codec);
    d->pkt = av_packet_alloc();
    d->frame = av_frame_alloc();
    d->downloaded = av_frame_alloc();
    if (!d->ctx || !d->pkt || !d->frame || !d->downloaded) {
        set_err(err, errlen, "out of memory", 0);
        pace_dec_close(d);
        return NULL;
    }
    d->ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
    d->ctx->flags2 |= AV_CODEC_FLAG2_FAST;
    // Slice threads split one picture across cores without holding any
    // picture back. Frame threads would add a frame of delay per thread.
    d->ctx->thread_type = FF_THREAD_SLICE;
    d->ctx->thread_count = threads > 0 ? threads : 1;
    d->max_side = max_side;
    d->max_pixels = max_pixels;
    d->ctx->opaque = d;
    // Decoders that allocate through libavcodec ask here; those with an
    // allocator of their own (dav1d) are held to `max_pixels`.
    d->ctx->get_buffer2 = checked_buffer;
    d->ctx->max_pixels = max_pixels;

    if (device) {
        AVHWDeviceContext *hw = (AVHWDeviceContext *)device->data;
        d->hw_format = AV_PIX_FMT_NONE;
        for (int i = 0;; i++) {
            const AVCodecHWConfig *config = avcodec_get_hw_config(codec, i);
            if (!config) break;
            if ((config->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX) &&
                config->device_type == hw->type) {
                d->hw_format = config->pix_fmt;
                break;
            }
        }
        if (d->hw_format == AV_PIX_FMT_NONE) {
            char what[96];
            snprintf(what, sizeof what, "this FFmpeg build cannot decode %s on that device",
                     codec_name(codec_id));
            set_err(err, errlen, what, 0);
            pace_dec_close(d);
            return NULL;
        }
        d->device = av_buffer_ref(device);
        d->ctx->hw_device_ctx = av_buffer_ref(device);
        d->ctx->get_format = pick_format;
        d->ctx->thread_count = 1;
    }

    // dav1d holds frames back to work on several at once unless told not
    // to; other decoders ignore the option.
    AVDictionary *opts = NULL;
    av_dict_set(&opts, "max_frame_delay", "1", 0);
    int rc = avcodec_open2(d->ctx, codec, &opts);
    av_dict_free(&opts);
    if (rc < 0) {
        char what[96];
        snprintf(what, sizeof what, "cannot open the %s decoder", codec_name(codec_id));
        set_err(err, errlen, what, rc);
        pace_dec_close(d);
        return NULL;
    }
    return d;
}

// Whether pictures are handed over on the GPU (pace_picture.gpu) instead
// of copied back, where a presenter can draw them from there. May change
// between any two frames.
void pace_dec_keep_on_gpu(struct pace_dec *d, int on) { d->keep_on_gpu = on; }

// The layout of a picture that can stay on the GPU for its platform's
// presenter, or -1 for one that must be copied back: 8-bit, in a form that
// presenter draws. `*full_range` is set where the surface
// itself says which range it holds.
static int gpu_layout(const AVFrame *f, int *full_range) {
    (void)full_range; // only a Mac's surfaces say
    if (!f->hw_frames_ctx) return -1;
    enum AVPixelFormat sw = ((AVHWFramesContext *)f->hw_frames_ctx->data)->sw_format;
    switch (f->format) {
    case AV_PIX_FMT_VULKAN:
        switch (sw) {
        case AV_PIX_FMT_NV12: return PACE_LAYOUT_NV12;
        case AV_PIX_FMT_NV24: return PACE_LAYOUT_NV24;
        case AV_PIX_FMT_YUV444P: return PACE_LAYOUT_YUV444;
        default: return -1;
        }
#ifdef _WIN32
    // D3D11VA's 4:4:4 is packed (DXGI's AYUV, libavutil's VUYX).
    case AV_PIX_FMT_D3D11:
        return sw == AV_PIX_FMT_NV12   ? PACE_LAYOUT_NV12
               : sw == AV_PIX_FMT_VUYX ? PACE_LAYOUT_VUYX
                                       : -1;
#endif
#ifdef __APPLE__
    case AV_PIX_FMT_VIDEOTOOLBOX: {
        // The presenter wraps the surface's two planes as textures, so
        // the picture must be on a surface, in a two-plane 8-bit format.
        CVPixelBufferRef buffer = (CVPixelBufferRef)f->data[3];
        if (!buffer || !CVPixelBufferGetIOSurface(buffer)) return -1;
        switch (CVPixelBufferGetPixelFormatType(buffer)) {
        case kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange:
            *full_range = 0;
            return PACE_LAYOUT_NV12;
        case kCVPixelFormatType_420YpCbCr8BiPlanarFullRange:
            *full_range = 1;
            return PACE_LAYOUT_NV12;
        case kCVPixelFormatType_444YpCbCr8BiPlanarVideoRange:
            *full_range = 0;
            return PACE_LAYOUT_NV24;
        case kCVPixelFormatType_444YpCbCr8BiPlanarFullRange:
            *full_range = 1;
            return PACE_LAYOUT_NV24;
        default: return -1;
        }
    }
#endif
    default: return -1;
    }
}

// Frees a picture that was left on the GPU.
void pace_frame_free(AVFrame *frame) { av_frame_free(&frame); }

// Forgets every picture decoded so far, so the next must be a keyframe.
void pace_dec_flush(struct pace_dec *d) { avcodec_flush_buffers(d->ctx); }

// Says a picture was refused for its size, in `out`, or returns `rc`.
static int failure(struct pace_dec *d, struct pace_picture *out, int rc) {
    if (!d->too_large_w) return rc;
    out->width = d->too_large_w;
    out->height = d->too_large_h;
    d->too_large_w = d->too_large_h = 0;
    return -2;
}

// Decodes one access unit. Returns 1 with *out filled (valid until the next
// call), 0 when the decoder produced no picture, -2 with out's width and
// height for a picture past the limit, or -1 on any other error.
int pace_dec_decode(struct pace_dec *d, const uint8_t *data, size_t len,
                     struct pace_picture *out, char *err, size_t errlen) {
    uint64_t t0 = now_us();
    if (len > (size_t)(INT_MAX - AV_INPUT_BUFFER_PADDING_SIZE)) {
        set_err(err, errlen, "a frame too large to decode", 0);
        return -1;
    }
    size_t need = len + AV_INPUT_BUFFER_PADDING_SIZE;
    if (!d->pkt_buf || d->pkt_cap < need || !av_buffer_is_writable(d->pkt_buf)) {
        av_buffer_unref(&d->pkt_buf);
        size_t cap = need < 65536 ? 65536 : need;
        d->pkt_buf = av_buffer_alloc(cap);
        if (!d->pkt_buf) {
            d->pkt_cap = 0;
            set_err(err, errlen, "out of memory", AVERROR(ENOMEM));
            return -1;
        }
        d->pkt_cap = cap;
    }
    memcpy(d->pkt_buf->data, data, len);
    memset(d->pkt_buf->data + len, 0, AV_INPUT_BUFFER_PADDING_SIZE);
    d->pkt->buf = av_buffer_ref(d->pkt_buf);
    if (!d->pkt->buf) {
        set_err(err, errlen, "out of memory", AVERROR(ENOMEM));
        return -1;
    }
    d->pkt->data = d->pkt_buf->data;
    d->pkt->size = (int)len;
    int rc = avcodec_send_packet(d->ctx, d->pkt);
    av_packet_unref(d->pkt);
    if (rc < 0) {
        set_err(err, errlen, "the decoder rejected a frame", rc);
        return failure(d, out, -1);
    }
    av_frame_unref(d->frame);
    rc = avcodec_receive_frame(d->ctx, d->frame);
    if (rc == AVERROR(EAGAIN)) return 0;
    if (rc < 0) {
        set_err(err, errlen, "decoding failed", rc);
        return failure(d, out, -1);
    }
    AVFrame *f = d->frame;
    // A picture on the GPU is read as its frame's size from an image made
    // at its pool's size; a decoder that kept its pool across a change of
    // size (libavcodec's AV1) would have it read past the image.
    if (f->hw_frames_ctx) {
        const AVHWFramesContext *pool = (const AVHWFramesContext *)f->hw_frames_ctx->data;
        if (f->width > pool->width || f->height > pool->height) {
            char what[128];
            snprintf(what, sizeof what,
                     "the decoder returned a %dx%d picture in a %dx%d image", f->width,
                     f->height, pool->width, pool->height);
            set_err(err, errlen, what, 0);
            return -1;
        }
    }
    uint64_t t1 = now_us();
    d->decode_us = (uint32_t)(t1 - t0);
    d->download_us = 0;
    out->gpu = NULL;
    int full_range = f->color_range == AVCOL_RANGE_JPEG;
    int layout = d->keep_on_gpu ? gpu_layout(f, &full_range) : -1;
    if (layout >= 0) {
        // A reference of the caller's own: the decoder keeps and reuses
        // its frame.
        out->gpu = av_frame_clone(f);
        if (!out->gpu) {
            set_err(err, errlen, "out of memory", 0);
            return -1;
        }
        out->layout = layout;
        out->width = f->width;
        out->height = f->height;
        for (int i = 0; i < 3; i++) {
            out->planes[i] = NULL;
            out->strides[i] = 0;
        }
        out->full_range = full_range;
        out->bt709 = f->colorspace == AVCOL_SPC_BT709 ||
                     (f->colorspace == AVCOL_SPC_UNSPECIFIED && f->height >= 720);
        return 1;
    }
    if (d->device && f->format == d->hw_format) {
        av_frame_unref(d->downloaded);
        rc = av_hwframe_transfer_data(d->downloaded, f, 0);
        if (rc < 0) {
            set_err(err, errlen, "cannot read the decoded picture back from the GPU", rc);
            return -1;
        }
        // Color tags live on the hardware frame, not on the copy.
        d->downloaded->color_range = f->color_range;
        d->downloaded->colorspace = f->colorspace;
        f = d->downloaded;
        d->download_us = (uint32_t)(now_us() - t1);
    }
    switch (f->format) {
    case AV_PIX_FMT_YUV420P:
    case AV_PIX_FMT_YUVJ420P: out->layout = PACE_LAYOUT_I420; break;
    case AV_PIX_FMT_NV12: out->layout = PACE_LAYOUT_NV12; break;
    case AV_PIX_FMT_YUV444P:
    case AV_PIX_FMT_YUVJ444P: out->layout = PACE_LAYOUT_YUV444; break;
    case AV_PIX_FMT_NV24: out->layout = PACE_LAYOUT_NV24; break;
    case AV_PIX_FMT_VUYX: out->layout = PACE_LAYOUT_VUYX; break;
    default: {
        char what[96];
        const char *name = av_get_pix_fmt_name((enum AVPixelFormat)f->format);
        snprintf(what, sizeof what, "unsupported pixel format from the decoder (%s)",
                 name ? name : "unknown");
        set_err(err, errlen, what, 0);
        return -1;
    }
    }
    out->width = f->width;
    out->height = f->height;
    for (int i = 0; i < 3; i++) {
        out->planes[i] = f->data[i];
        out->strides[i] = f->linesize[i];
    }
    out->full_range = f->color_range == AVCOL_RANGE_JPEG || f->format == AV_PIX_FMT_YUVJ420P ||
                      f->format == AV_PIX_FMT_YUVJ444P;
    out->bt709 = f->colorspace == AVCOL_SPC_BT709 ||
                 (f->colorspace == AVCOL_SPC_UNSPECIFIED && f->height >= 720);
    return 1;
}

// Microseconds the last decode spent decoding, and copying the picture
// back from the GPU.
void pace_dec_timings(const struct pace_dec *d, uint32_t *decode_us, uint32_t *download_us) {
    *decode_us = d->decode_us;
    *download_us = d->download_us;
}

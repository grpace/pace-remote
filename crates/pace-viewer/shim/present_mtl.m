// Draws a picture decoded by VideoToolbox from the surface the decoder
// wrote it to, with Metal, inside the pass of the renderer that draws the
// rest of the window (SDL's Metal renderer). Nothing is copied: the
// surface's two planes are wrapped as textures, and one small shader turns
// them into the picture, 4:2:0 and 4:4:4 alike (the second plane is half
// size or full size). The shader is shaders/picture.metal, which the
// caller hands over as source: bilinear at one stream pixel on one screen
// pixel, and the sharp filter when the picture is shown at another size,
// unless the caller asks for bilinear there too.
//
// The decoder hands its surfaces out again and again from a pool, so the
// textures are kept, one pair a surface, and a steady stream makes none.
// A surface must not be written while the GPU may still read it: this
// keeps the frame it is drawing from, and the one before it, out of the
// decoder's pool, which a frame's reference does.
//
// Everything here runs on the renderer's thread. The policy (when to draw
// this way, which filter, what to do when it fails) is the caller's.

#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <IOSurface/IOSurface.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>

#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include <libavutil/frame.h>
#include <libavutil/pixfmt.h>

// Surfaces remembered at once: more than a decoder showing one picture at
// a time, with one reference, cycles through.
#define SURFACES 8
// A surface not seen for this many pictures has left the decoder's pool:
// its textures are let go, and its memory with them.
#define FORGET_AFTER 240

static void mtl_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || errlen == 0) return;
    va_list args;
    va_start(args, fmt);
    vsnprintf(err, errlen, fmt, args);
    va_end(args);
}

// What picture.metal's `Uniforms` holds, in the same layout.
struct uniforms {
    float r[4], g[4], b[4];
    float extent[2];
    float size[2];
    float origin[2];
    float scale[2];
    uint32_t full;
    // To the shader's size for the struct, a multiple of its float4s.
    uint32_t pad[3];
};

@interface FleetMetalPresenter : NSObject {
  @public
    id<MTLDevice> device;
    id<MTLFunction> vertex, linear, sharp;
    id<MTLSamplerState> sampler;
    // One pipeline each way, made for the drawable's format.
    id<MTLRenderPipelineState> linearPipeline, sharpPipeline;
    MTLPixelFormat pipelineFormat;
    // The surfaces seen lately, each with its planes as textures.
    IOSurfaceID ids[SURFACES];
    id<MTLTexture> luma[SURFACES], chroma[SURFACES];
    uint64_t seen[SURFACES];
    uint64_t pictures;
    // How many surfaces were wrapped, for the caller's log: a steady
    // stream wraps a handful, once.
    uint64_t wrapped;
    // Which of them holds the picture to draw, or -1.
    int shown;
    // The share of the surface the picture covers, each way.
    float extent[2];
    // The picture's size in pixels, and whether its chroma is full size.
    float size[2];
    int full;
    // The frame drawn from, and the one before it.
    AVFrame *current, *previous;
}
@end

@implementation FleetMetalPresenter
- (void)dealloc {
    av_frame_free(&current);
    av_frame_free(&previous);
}
@end

// `layer_ptr` is the renderer's CAMetalLayer, `source` picture.metal's
// text. Returns NULL with `err` filled when its device cannot be drawn
// with this way.
void *pace_mtl_presenter_new(void *layer_ptr, const char *source, char *err, size_t errlen) {
    @autoreleasepool {
        CAMetalLayer *layer = (__bridge CAMetalLayer *)layer_ptr;
        if (!layer || !layer.device) {
            mtl_err(err, errlen, "the renderer has no Metal device");
            return NULL;
        }
        FleetMetalPresenter *p = [[FleetMetalPresenter alloc] init];
        p->device = layer.device;
        p->shown = -1;
        NSError *error = nil;
        NSString *text = source ? [NSString stringWithUTF8String:source] : nil;
        id<MTLLibrary> library =
            text ? [p->device newLibraryWithSource:text options:nil error:&error] : nil;
        if (!library) {
            mtl_err(err, errlen, "the picture's shader did not compile: %s",
                    error.localizedDescription.UTF8String ?: "no reason given");
            return NULL;
        }
        p->vertex = [library newFunctionWithName:@"pace_vertex"];
        p->linear = [library newFunctionWithName:@"pace_linear"];
        p->sharp = [library newFunctionWithName:@"pace_sharp"];
        // Linear, as the copying path draws: exact at one stream pixel a
        // screen pixel, smooth at any other size. The sharp filter reads
        // luma pixel by pixel, and only chroma through this.
        MTLSamplerDescriptor *sampler = [[MTLSamplerDescriptor alloc] init];
        sampler.minFilter = MTLSamplerMinMagFilterLinear;
        sampler.magFilter = MTLSamplerMinMagFilterLinear;
        sampler.sAddressMode = MTLSamplerAddressModeClampToEdge;
        sampler.tAddressMode = MTLSamplerAddressModeClampToEdge;
        p->sampler = [p->device newSamplerStateWithDescriptor:sampler];
        if (!p->vertex || !p->linear || !p->sharp || !p->sampler) {
            mtl_err(err, errlen, "the picture's shader could not be set up");
            return NULL;
        }
        return (__bridge_retained void *)p;
    }
}

void pace_mtl_presenter_free(void *handle) {
    if (!handle) return;
    @autoreleasepool {
        // Back under ARC, which lets go of it here.
        (void)(__bridge_transfer FleetMetalPresenter *)handle;
    }
}

// Whether slot `i`'s textures are the size of each of `surface`'s planes.
static int wraps(FleetMetalPresenter *p, int i, IOSurfaceRef surface) {
    return p->luma[i].width == IOSurfaceGetWidthOfPlane(surface, 0) &&
           p->luma[i].height == IOSurfaceGetHeightOfPlane(surface, 0) &&
           p->chroma[i].width == IOSurfaceGetWidthOfPlane(surface, 1) &&
           p->chroma[i].height == IOSurfaceGetHeightOfPlane(surface, 1);
}

// Makes `frame`, a VideoToolbox picture, the one to draw, and takes the
// frame over in every case (the caller must not free it). Returns 1, or
// -1 with `err` filled.
int pace_mtl_presenter_take(void *handle, AVFrame *frame, char *err, size_t errlen) {
    @autoreleasepool {
        FleetMetalPresenter *p = (__bridge FleetMetalPresenter *)handle;
        CVPixelBufferRef buffer = frame && frame->format == AV_PIX_FMT_VIDEOTOOLBOX
                                      ? (CVPixelBufferRef)frame->data[3]
                                      : NULL;
        IOSurfaceRef surface = buffer ? CVPixelBufferGetIOSurface(buffer) : NULL;
        if (!surface || IOSurfaceGetPlaneCount(surface) != 2 || frame->width <= 0 ||
            frame->height <= 0) {
            mtl_err(err, errlen, "not a picture on a surface the presenter can draw");
            av_frame_free(&frame);
            return -1;
        }
        p->pictures++;
        IOSurfaceID sid = IOSurfaceGetID(surface);
        int slot = -1, oldest = 0;
        for (int i = 0; i < SURFACES; i++) {
            if (p->luma[i] && p->ids[i] == sid) {
                slot = i;
            } else if (p->luma[i] && p->pictures - p->seen[i] > FORGET_AFTER) {
                p->luma[i] = nil;
                p->chroma[i] = nil;
                p->seen[i] = 0;
            }
            if (p->seen[i] < p->seen[oldest]) oldest = i;
        }
        if (slot >= 0 && !wraps(p, slot, surface)) {
            slot = -1; // not the surface this number once named
        }
        if (slot < 0) {
            // A stream that changed size has a new pool of surfaces: the
            // old ones' textures would only hold their memory.
            int last = p->shown;
            if (last >= 0 && p->luma[last] && !wraps(p, last, surface)) {
                for (int i = 0; i < SURFACES; i++) {
                    p->luma[i] = nil;
                    p->chroma[i] = nil;
                    p->seen[i] = 0;
                }
                oldest = 0;
            }
            // A surface not met before: wrap its planes, each at its own
            // size, in place of the one seen longest ago.
            MTLTextureDescriptor *plane = [MTLTextureDescriptor
                texture2DDescriptorWithPixelFormat:MTLPixelFormatR8Unorm
                                             width:IOSurfaceGetWidthOfPlane(surface, 0)
                                            height:IOSurfaceGetHeightOfPlane(surface, 0)
                                         mipmapped:NO];
            plane.usage = MTLTextureUsageShaderRead;
            id<MTLTexture> luma = [p->device newTextureWithDescriptor:plane iosurface:surface plane:0];
            plane.pixelFormat = MTLPixelFormatRG8Unorm;
            plane.width = IOSurfaceGetWidthOfPlane(surface, 1);
            plane.height = IOSurfaceGetHeightOfPlane(surface, 1);
            id<MTLTexture> chroma = [p->device newTextureWithDescriptor:plane iosurface:surface plane:1];
            if (!luma || !chroma) {
                mtl_err(err, errlen, "the picture's surface could not be wrapped as textures");
                av_frame_free(&frame);
                return -1;
            }
            slot = oldest;
            p->wrapped++;
            p->ids[slot] = sid;
            p->luma[slot] = luma;
            p->chroma[slot] = chroma;
        }
        p->seen[slot] = p->pictures;
        p->shown = slot;
        // A surface may be padded past the picture.
        p->extent[0] = (float)frame->width / (float)p->luma[slot].width;
        p->extent[1] = (float)frame->height / (float)p->luma[slot].height;
        if (p->extent[0] > 1.0f) p->extent[0] = 1.0f;
        if (p->extent[1] > 1.0f) p->extent[1] = 1.0f;
        p->size[0] = (float)frame->width;
        p->size[1] = (float)frame->height;
        p->full = p->chroma[slot].width == p->luma[slot].width;
        av_frame_free(&p->previous);
        p->previous = p->current;
        p->current = frame;
        return 1;
    }
}

// How many pictures were taken, and how many surfaces had to be wrapped
// for them.
void pace_mtl_presenter_counts(void *handle, uint64_t *pictures, uint64_t *wrapped) {
    FleetMetalPresenter *p = (__bridge FleetMetalPresenter *)handle;
    *pictures = p->pictures;
    *wrapped = p->wrapped;
}

// One row of the conversion: what multiplies Y, U and V, and the constant
// that takes their offsets out.
static void row(float out[4], float y, float u, float v, float y_offset) {
    out[0] = y;
    out[1] = u;
    out[2] = v;
    out[3] = -(y * y_offset) - (u + v) * (128.0f / 255.0f);
}

// A pipeline drawing with `fragment` into `format`, or nil with `err`
// filled.
static id<MTLRenderPipelineState> pipeline_for(FleetMetalPresenter *p, id<MTLFunction> fragment,
                                               MTLPixelFormat format, char *err, size_t errlen) {
    MTLRenderPipelineDescriptor *desc = [[MTLRenderPipelineDescriptor alloc] init];
    desc.vertexFunction = p->vertex;
    desc.fragmentFunction = fragment;
    desc.colorAttachments[0].pixelFormat = format;
    NSError *error = nil;
    id<MTLRenderPipelineState> made = [p->device newRenderPipelineStateWithDescriptor:desc
                                                                                error:&error];
    if (!made) {
        mtl_err(err, errlen, "the picture's pipeline was refused: %s",
                error.localizedDescription.UTF8String ?: "no reason given");
    }
    return made;
}

// Draws the picture last taken into `encoder_ptr`, the renderer's pass on
// the window's drawable, over the rectangle given in the drawable's
// pixels: with the sharp filter when `sharp` is set, bilinear otherwise.
// `layer_ptr` is the renderer's layer, for the drawable's format. Returns
// 1 when drawn, 0 when there is no picture yet, -1 with `err` filled on
// failure.
int pace_mtl_presenter_draw(void *handle, void *layer_ptr, void *encoder_ptr, double x, double y,
                             double w, double h, int full_range, int bt709, int sharp, char *err,
                             size_t errlen) {
    @autoreleasepool {
        FleetMetalPresenter *p = (__bridge FleetMetalPresenter *)handle;
        CAMetalLayer *layer = (__bridge CAMetalLayer *)layer_ptr;
        id<MTLRenderCommandEncoder> encoder = (__bridge id<MTLRenderCommandEncoder>)encoder_ptr;
        if (p->shown < 0 || w <= 0 || h <= 0) return 0;
        if (!layer || !encoder) {
            mtl_err(err, errlen, "the renderer has no pass to draw into");
            return -1;
        }
        if (!p->linearPipeline || p->pipelineFormat != layer.pixelFormat) {
            p->linearPipeline = pipeline_for(p, p->linear, layer.pixelFormat, err, errlen);
            p->sharpPipeline = p->linearPipeline
                                   ? pipeline_for(p, p->sharp, layer.pixelFormat, err, errlen)
                                   : nil;
            if (!p->linearPipeline || !p->sharpPipeline) {
                p->linearPipeline = nil;
                return -1;
            }
            p->pipelineFormat = layer.pixelFormat;
        }
        // The same arithmetic the renderer's own shader uses for a picture
        // uploaded from system memory, so both paths show the same colors.
        float kr = bt709 ? 0.2126f : 0.299f, kb = bt709 ? 0.0722f : 0.114f;
        float kg = 1.0f - kr - kb;
        float ys = full_range ? 1.0f : 255.0f / 219.0f, cs = full_range ? 1.0f : 255.0f / 224.0f;
        float y_offset = full_range ? 0.0f : 16.0f / 255.0f;
        struct uniforms u = {
            .extent = {p->extent[0], p->extent[1]},
            .size = {p->size[0], p->size[1]},
            .origin = {(float)x, (float)y},
            .scale = {(float)(w / p->size[0]), (float)(h / p->size[1])},
            .full = (uint32_t)p->full,
        };
        row(u.r, ys, 0.0f, 2.0f * (1.0f - kr) * cs, y_offset);
        row(u.g, ys, -2.0f * kb * (1.0f - kb) / kg * cs, -2.0f * kr * (1.0f - kr) / kg * cs,
            y_offset);
        row(u.b, ys, 2.0f * (1.0f - kb) * cs, 0.0f, y_offset);

        MTLViewport viewport = {x, y, w, h, 0.0, 1.0};
        [encoder setRenderPipelineState:sharp ? p->sharpPipeline : p->linearPipeline];
        [encoder setViewport:viewport];
        [encoder setFragmentTexture:p->luma[p->shown] atIndex:0];
        [encoder setFragmentTexture:p->chroma[p->shown] atIndex:1];
        [encoder setFragmentSamplerState:p->sampler atIndex:0];
        [encoder setFragmentBytes:&u length:sizeof u atIndex:0];
        [encoder drawPrimitives:MTLPrimitiveTypeTriangleStrip vertexStart:0 vertexCount:4];
        return 1;
    }
}

// ---- When pictures reach the screen (measuring only) ----------------------
//
// A drawable says when the system put it on the display, or that it never
// did (a newer one replaced it in the same refresh). SDL's renderer takes
// its drawables from the layer itself, so the layer is made an instance of
// a subclass that hangs a note on each drawable taken while a picture is
// tagged. The subclass adds no state of its own, so the change of class is
// sound for the layer as it is.

#import <objc/runtime.h>
#include <pthread.h>
#include <stdatomic.h>
#include <time.h>

#define SHOWN_MAX 1024
static pthread_mutex_t shown_lock = PTHREAD_MUTEX_INITIALIZER;
static uint64_t shown_tags[SHOWN_MAX];
static int64_t shown_at[SHOWN_MAX];
static size_t shown_len;
static _Atomic uint64_t next_tag;

// A time on the media clock (CACurrentMediaTime's), in microseconds since
// the Unix epoch, which every time in the viewer's report is.
static int64_t unix_us_at(CFTimeInterval media_time) {
    struct timespec now;
    clock_gettime(CLOCK_REALTIME, &now);
    int64_t now_us = (int64_t)now.tv_sec * 1000000 + now.tv_nsec / 1000;
    return now_us - (int64_t)((CACurrentMediaTime() - media_time) * 1e6);
}

@interface FleetTimedLayer : CAMetalLayer
@end

@implementation FleetTimedLayer
- (id<CAMetalDrawable>)nextDrawable {
    id<CAMetalDrawable> drawable = [super nextDrawable];
    uint64_t tag = atomic_exchange(&next_tag, 0);
    if (drawable && tag) {
        [drawable addPresentedHandler:^(id<MTLDrawable> shown) {
            CFTimeInterval at = shown.presentedTime;
            int64_t us = at > 0 ? unix_us_at(at) : 0;
            pthread_mutex_lock(&shown_lock);
            if (shown_len < SHOWN_MAX) {
                shown_tags[shown_len] = tag;
                shown_at[shown_len] = us;
                shown_len++;
            }
            pthread_mutex_unlock(&shown_lock);
        }];
    }
    return drawable;
}
@end

// Starts noting when tagged pictures reach the screen. Returns 0 when the
// layer is not a plain CAMetalLayer (another subclass, or observed), which
// is left as it is.
int pace_mtl_glass_watch(void *layer_ptr) {
    CAMetalLayer *layer = (__bridge CAMetalLayer *)layer_ptr;
    if (!layer || object_getClass(layer) != [CAMetalLayer class]) return 0;
    object_setClass(layer, [FleetTimedLayer class]);
    return 1;
}

// The next drawable taken holds the picture tagged `tag`; 0 for none.
void pace_mtl_glass_tag(uint64_t tag) { atomic_store(&next_tag, tag); }

// Hands over what was noted since the last call: each picture's tag and
// when it reached the screen (Unix microseconds), 0 for one that never did.
size_t pace_mtl_glass_take(uint64_t *tags, int64_t *at, size_t max) {
    pthread_mutex_lock(&shown_lock);
    size_t n = shown_len < max ? shown_len : max;
    memcpy(tags, shown_tags, n * sizeof *tags);
    memcpy(at, shown_at, n * sizeof *at);
    memmove(shown_tags, shown_tags + n, (shown_len - n) * sizeof *shown_tags);
    memmove(shown_at, shown_at + n, (shown_len - n) * sizeof *shown_at);
    shown_len -= n;
    pthread_mutex_unlock(&shown_lock);
    return n;
}


// A VideoToolbox decompression session of the viewer's own, on a Mac: what
// the iPhone and iPad app does (apps/apple/PaceRemote/VideoDecoder.swift),
// in place of FFmpeg's wrapper around the same decoder. Each frame is handed
// straight to the session and decoded before the call returns; nothing of
// FFmpeg's parsing, packet copies or frame pools is in between.
//
// The caller (decode.rs) turns the host's Annex B into what a format
// description and a sample take (parameter sets apart, NAL units behind
// 4-byte lengths; for AV1 an `av1C` record and the OBUs) and decides when
// to describe the stream again. This wraps the calls.
//
// A decoded picture is a CVPixelBuffer on an IOSurface. It is handed out
// wrapped as an AVFrame of libavutil's VideoToolbox kind, the form
// present_mtl.m draws from, or with its planes locked for reading.

#include <CoreFoundation/CoreFoundation.h>
#include <CoreMedia/CoreMedia.h>
#include <CoreVideo/CoreVideo.h>
#include <VideoToolbox/VideoToolbox.h>

#include <libavutil/buffer.h>
#include <libavutil/frame.h>
#include <libavutil/pixfmt.h>

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// Codec numbers and picture layouts, as decode.c and decode.rs have them.
#define PACE_CODEC_H264 0
#define PACE_CODEC_HEVC 1
#define PACE_CODEC_AV1 2
#define PACE_LAYOUT_NV12 1
#define PACE_LAYOUT_NV24 3

struct pace_picture {
    int width, height;
    int layout;
    const uint8_t *planes[3];
    int strides[3];
    int full_range;
    int bt709;
    AVFrame *gpu;
};

struct pace_vt {
    CMVideoFormatDescriptionRef format; // the stream as last described
    VTDecompressionSessionRef session;
    OSType pixel_format;                // what the session was asked for
    CVPixelBufferRef decoded;           // set by the output callback
    OSStatus decode_status;
    CVPixelBufferRef locked;            // planes handed out for reading
};

static void vt_err(char *err, size_t errlen, const char *what, OSStatus status) {
    if (!err || errlen == 0) return;
    if (status)
        snprintf(err, errlen, "%s (VideoToolbox error %d)", what, (int)status);
    else
        snprintf(err, errlen, "%s", what);
}

struct pace_vt *pace_vt_new(void) { return calloc(1, sizeof(struct pace_vt)); }

static void unlock_planes(struct pace_vt *vt) {
    if (!vt->locked) return;
    CVPixelBufferUnlockBaseAddress(vt->locked, kCVPixelBufferLock_ReadOnly);
    CVPixelBufferRelease(vt->locked);
    vt->locked = NULL;
}

static void end_session(struct pace_vt *vt) {
    if (!vt->session) return;
    VTDecompressionSessionInvalidate(vt->session);
    CFRelease(vt->session);
    vt->session = NULL;
}

void pace_vt_free(struct pace_vt *vt) {
    if (!vt) return;
    unlock_planes(vt);
    end_session(vt);
    if (vt->format) CFRelease(vt->format);
    free(vt);
}

// Lets go of the picture handed out for reading. The session and the
// stream's description stay, for the next keyframe.
void pace_vt_flush(struct pace_vt *vt) { unlock_planes(vt); }

// Describes the stream: `count` parameter sets (H.264: SPS, PPS; HEVC: VPS,
// SPS, PPS; AV1: the `av1C` record, with `width` and `height`). Sets the
// picture's size the description gives. Returns 0, or -1 with `err` filled.
int pace_vt_describe(struct pace_vt *vt, int codec, const uint8_t *const *sets,
                      const size_t *lens, int count, int width, int height, int *out_w,
                      int *out_h, char *err, size_t errlen) {
    CMVideoFormatDescriptionRef format = NULL;
    OSStatus status = -1;
    if (codec == PACE_CODEC_H264 && count >= 2) {
        status = CMVideoFormatDescriptionCreateFromH264ParameterSets(NULL, (size_t)count, sets,
                                                                     lens, 4, &format);
    } else if (codec == PACE_CODEC_HEVC && count >= 3) {
        status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(NULL, (size_t)count, sets,
                                                                     lens, 4, NULL, &format);
    } else if (codec == PACE_CODEC_AV1 && count == 1 && width > 0 && height > 0) {
        // The decoder reads the record from the sample description's atoms.
        CFDataRef record = CFDataCreate(NULL, sets[0], (CFIndex)lens[0]);
        const void *atom_keys[] = {CFSTR("av1C")};
        const void *atom_values[] = {record};
        CFDictionaryRef atoms =
            CFDictionaryCreate(NULL, atom_keys, atom_values, 1, &kCFTypeDictionaryKeyCallBacks,
                               &kCFTypeDictionaryValueCallBacks);
        const void *keys[] = {kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms};
        const void *values[] = {atoms};
        CFDictionaryRef extensions =
            CFDictionaryCreate(NULL, keys, values, 1, &kCFTypeDictionaryKeyCallBacks,
                               &kCFTypeDictionaryValueCallBacks);
        status = CMVideoFormatDescriptionCreate(NULL, kCMVideoCodecType_AV1, width, height,
                                                extensions, &format);
        CFRelease(extensions);
        CFRelease(atoms);
        CFRelease(record);
    }
    if (status != noErr || !format) {
        vt_err(err, errlen, "the stream's parameter sets were not accepted", status);
        return -1;
    }
    if (vt->format) CFRelease(vt->format);
    vt->format = format;
    CMVideoDimensions size = CMVideoFormatDescriptionGetDimensions(format);
    *out_w = size.width;
    *out_h = size.height;
    return 0;
}

// Whether the described stream is 4:4:4: HEVC says so in its `hvcC`
// record, whose seventeenth byte ends with chromaFormat. The others are
// 4:2:0 here (a Mac decodes no 4:4:4 H.264 or AV1 in hardware).
static int is_444(CMVideoFormatDescriptionRef format) {
    if (CMFormatDescriptionGetMediaSubType(format) != kCMVideoCodecType_HEVC) return 0;
    CFDictionaryRef atoms = CMFormatDescriptionGetExtension(
        format, kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms);
    if (!atoms || CFGetTypeID(atoms) != CFDictionaryGetTypeID()) return 0;
    CFDataRef hvcc = CFDictionaryGetValue(atoms, CFSTR("hvcC"));
    if (!hvcc || CFGetTypeID(hvcc) != CFDataGetTypeID() || CFDataGetLength(hvcc) < 17) return 0;
    return (CFDataGetBytePtr(hvcc)[16] & 3) == 3;
}

static int is_full_range(CMVideoFormatDescriptionRef format) {
    CFBooleanRef full =
        CMFormatDescriptionGetExtension(format, kCMFormatDescriptionExtension_FullRangeVideo);
    return full && CFGetTypeID(full) == CFBooleanGetTypeID() && CFBooleanGetValue(full);
}

static void decoded(void *opaque, void *frame_ref, OSStatus status, VTDecodeInfoFlags flags,
                    CVImageBufferRef image, CMTime pts, CMTime duration) {
    (void)frame_ref, (void)flags, (void)pts, (void)duration;
    struct pace_vt *vt = opaque;
    vt->decode_status = status;
    if (status == noErr && image) {
        if (vt->decoded) CVPixelBufferRelease(vt->decoded);
        vt->decoded = CVPixelBufferRetain(image);
    }
}

static CFNumberRef number(int32_t value) {
    return CFNumberCreate(NULL, kCFNumberSInt32Type, &value);
}

// Makes the session for the stream as last described, unless the one there
// can go on with it. Returns 1 when a new session was made, 0 when the old
// one goes on, or -1 with `err` filled.
int pace_vt_start(struct pace_vt *vt, char *err, size_t errlen) {
    if (!vt->format) {
        vt_err(err, errlen, "no stream described yet", 0);
        return -1;
    }
    int full = is_full_range(vt->format);
    OSType pixel_format =
        is_444(vt->format)
            ? (full ? kCVPixelFormatType_444YpCbCr8BiPlanarFullRange
                    : kCVPixelFormatType_444YpCbCr8BiPlanarVideoRange)
            : (full ? kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
                    : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
    if (vt->session && vt->pixel_format == pixel_format &&
        VTDecompressionSessionCanAcceptFormatDescription(vt->session, vt->format))
        return 0;
    end_session(vt);

    const void *spec_keys[] = {kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder};
    const void *spec_values[] = {kCFBooleanTrue};
    CFDictionaryRef spec = CFDictionaryCreate(NULL, spec_keys, spec_values, 1,
                                              &kCFTypeDictionaryKeyCallBacks,
                                              &kCFTypeDictionaryValueCallBacks);
    // Pictures on IOSurfaces Metal can wrap, in the two-plane 8-bit form
    // the presenter draws. Asked for by name: left to itself the decoder
    // may hand out a compressed layout nothing else reads.
    CFDictionaryRef surface = CFDictionaryCreate(NULL, NULL, NULL, 0,
                                                 &kCFTypeDictionaryKeyCallBacks,
                                                 &kCFTypeDictionaryValueCallBacks);
    CFNumberRef format_number = number((int32_t)pixel_format);
    const void *attr_keys[] = {kCVPixelBufferPixelFormatTypeKey,
                               kCVPixelBufferIOSurfacePropertiesKey,
                               kCVPixelBufferMetalCompatibilityKey};
    const void *attr_values[] = {format_number, surface, kCFBooleanTrue};
    CFDictionaryRef attributes = CFDictionaryCreate(NULL, attr_keys, attr_values, 3,
                                                    &kCFTypeDictionaryKeyCallBacks,
                                                    &kCFTypeDictionaryValueCallBacks);
    VTDecompressionOutputCallbackRecord callback = {decoded, vt};
    OSStatus status =
        VTDecompressionSessionCreate(NULL, vt->format, spec, attributes, &callback, &vt->session);
    CFRelease(attributes);
    CFRelease(format_number);
    CFRelease(surface);
    CFRelease(spec);
    if (status != noErr || !vt->session) {
        vt->session = NULL;
        vt_err(err, errlen, "the decoder wouldn't start for this stream", status);
        return -1;
    }
    // Decoding for a person watching now, at the decoder's full speed.
    VTSessionSetProperty(vt->session, kVTDecompressionPropertyKey_RealTime, kCFBooleanTrue);
    vt->pixel_format = pixel_format;
    return 1;
}

static void release_buffer(void *opaque, uint8_t *data) {
    (void)opaque;
    CVPixelBufferRelease((CVPixelBufferRef)data);
}

// Decodes one frame, `data` in the form the description says, before it
// returns. Returns 1 with *out filled, 0 when the decoder gave no picture,
// or -1 with `err` filled. With `keep_on_gpu` the picture is handed out as
// a frame the caller frees with pace_frame_free(); otherwise its planes
// are readable until the next call.
int pace_vt_decode(struct pace_vt *vt, const uint8_t *data, size_t len, int keep_on_gpu,
                    struct pace_picture *out, char *err, size_t errlen) {
    unlock_planes(vt);
    // A session the system took away is made again for the same stream;
    // its first picture must be a keyframe, which the caller asks for when
    // this one fails.
    if (!vt->session && pace_vt_start(vt, err, errlen) < 0) return -1;
    // The frame is read in place: the decode is over before this returns.
    CMBlockBufferRef block = NULL;
    OSStatus status = CMBlockBufferCreateWithMemoryBlock(NULL, (void *)data, len, kCFAllocatorNull,
                                                         NULL, 0, len, 0, &block);
    CMSampleBufferRef sample = NULL;
    if (status == noErr)
        status = CMSampleBufferCreateReady(NULL, block, vt->format, 1, 0, NULL, 1, &len, &sample);
    if (status != noErr) {
        if (block) CFRelease(block);
        vt_err(err, errlen, "the frame could not be handed to the decoder", status);
        return -1;
    }
    vt->decode_status = noErr;
    VTDecodeInfoFlags info = 0;
    status = VTDecompressionSessionDecodeFrame(vt->session, sample, 0, NULL, &info);
    CFRelease(sample);
    CFRelease(block);
    if (status == noErr) status = vt->decode_status;
    CVPixelBufferRef image = vt->decoded;
    vt->decoded = NULL;
    if (status != noErr) {
        if (image) CVPixelBufferRelease(image);
        // A session the system took away (sleep, a GPU change) is made
        // again from the description at the next frame.
        if (status == kVTInvalidSessionErr) end_session(vt);
        vt_err(err, errlen, "decoding failed", status);
        return -1;
    }
    if (!image) return 0;

    OSType pixel_format = CVPixelBufferGetPixelFormatType(image);
    out->layout = (pixel_format == kCVPixelFormatType_444YpCbCr8BiPlanarVideoRange ||
                   pixel_format == kCVPixelFormatType_444YpCbCr8BiPlanarFullRange)
                      ? PACE_LAYOUT_NV24
                      : PACE_LAYOUT_NV12;
    out->full_range = pixel_format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange ||
                      pixel_format == kCVPixelFormatType_444YpCbCr8BiPlanarFullRange;
    out->width = (int)CVPixelBufferGetWidth(image);
    out->height = (int)CVPixelBufferGetHeight(image);
    CFTypeRef matrix = CVBufferCopyAttachment(image, kCVImageBufferYCbCrMatrixKey, NULL);
    if (matrix && CFGetTypeID(matrix) == CFStringGetTypeID())
        out->bt709 = CFEqual(matrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2);
    else
        out->bt709 = out->height >= 720;
    if (matrix) CFRelease(matrix);
    for (int i = 0; i < 3; i++) {
        out->planes[i] = NULL;
        out->strides[i] = 0;
    }
    out->gpu = NULL;

    if (keep_on_gpu && CVPixelBufferGetIOSurface(image)) {
        AVFrame *frame = av_frame_alloc();
        AVBufferRef *ref = frame ? av_buffer_create((uint8_t *)image, sizeof(void *),
                                                    release_buffer, NULL, 0)
                                 : NULL;
        if (!ref) {
            av_frame_free(&frame);
            CVPixelBufferRelease(image);
            vt_err(err, errlen, "out of memory", 0);
            return -1;
        }
        // The picture's reference passes to the frame, released with it.
        frame->buf[0] = ref;
        frame->data[3] = (uint8_t *)image;
        frame->format = AV_PIX_FMT_VIDEOTOOLBOX;
        frame->width = out->width;
        frame->height = out->height;
        frame->color_range = out->full_range ? AVCOL_RANGE_JPEG : AVCOL_RANGE_MPEG;
        out->gpu = frame;
        return 1;
    }
    if (CVPixelBufferGetPlaneCount(image) != 2 ||
        CVPixelBufferLockBaseAddress(image, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
        CVPixelBufferRelease(image);
        vt_err(err, errlen, "cannot read the decoded picture", 0);
        return -1;
    }
    vt->locked = image;
    for (int i = 0; i < 2; i++) {
        out->planes[i] = CVPixelBufferGetBaseAddressOfPlane(image, (size_t)i);
        out->strides[i] = (int)CVPixelBufferGetBytesPerRowOfPlane(image, (size_t)i);
    }
    return 1;
}

// Reads a screencast stream from PipeWire: the node the desktop portal
// hands out on Wayland. Thin by design: it connects to the portal's
// PipeWire remote, offers the formats the encoders take, asks for the
// pointer and damage as metadata, and lends out one buffer at a time. What
// to copy, and what the metadata means, is decided in Rust
// (src/wayland/stream.rs).
//
// Given the GPU's DMA-BUF layouts (format modifiers), it offers DMA-BUFs
// first, so the compositor can hand its pictures over without reading them
// back to system memory, and shared memory after them. A DMA-BUF stream
// keeps its newest buffer lent until the next comes, for the encoder to
// copy from on the GPU; pace_pw_use_shm() goes back to shared memory.
//
// libpipewire is opened with dlopen when a Wayland session first starts,
// not linked, so a machine without it still runs the host on X11. Only the
// handful of real functions below are looked up; everything else in the
// PipeWire and SPA headers is inline.
//
// The loop has no thread of its own: the capture thread runs it through
// pace_pw_iterate, so every callback here runs on that thread. Several
// streams (one per shared monitor) each have their own loop; the capture
// waits on all their descriptors (pace_pw_fd) at once.

#include <dlfcn.h>
#include <errno.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <pipewire/pipewire.h>
#include <spa/buffer/meta.h>
#include <spa/param/audio/format-utils.h>
#include <spa/param/video/format-utils.h>
#include <spa/pod/builder.h>

#define MAX_DAMAGE 16
#define CURSOR_SIDE 256
#define CURSOR_META_SIZE(w, h)                                                 \
    (sizeof(struct spa_meta_cursor) + sizeof(struct spa_meta_bitmap) +         \
     (size_t)(w) * (h) * 4)

typedef struct {
    int32_t x, y;
    uint32_t width, height;
} pace_pw_rect;

typedef struct {
    // enum pw_stream_state: -1 error, 0 unconnected, 1 connecting,
    // 2 paused, 3 streaming.
    int32_t state;
    uint32_t width, height;
    // enum spa_video_format of the pixels.
    uint32_t format;
    // Counts format negotiations: a new value means a new size.
    uint32_t serial;
    // 1 when the pictures come as DMA-BUFs laid out as `modifier`.
    uint32_t dmabuf;
    uint64_t modifier;
    char error[256];
} pace_pw_info;

typedef struct {
    // NULL when the buffer carries no picture (only the pointer moved).
    const uint8_t *pixels;
    int32_t stride;
    uint32_t size;
    // The format negotiation the pixels belong to.
    uint32_t serial;
    // -1: no damage metadata, so the whole picture may have changed.
    int32_t damage_count;
    pace_pw_rect damage[MAX_DAMAGE];
    // 0: no news about the pointer; 1: a new image below; 2: hidden.
    int32_t cursor;
    const uint8_t *cursor_pixels;
    uint32_t cursor_format, cursor_width, cursor_height;
    int32_t cursor_stride, cursor_hot_x, cursor_hot_y;
    // Where the pointer is. 0: not said; 1: on this stream, at the place
    // below, in the stream's pixels; 2: not on this stream.
    int32_t cursor_place, cursor_x, cursor_y;
    // A DMA-BUF stream's picture: its descriptor (-1 for none) and where it
    // starts in it. `stride` and `size` are then the buffer's.
    int32_t dmabuf_fd;
    uint32_t dmabuf_offset;
    // The producer's count of the buffers it sent (SPA_META_Header's
    // `seq`), when `has_seq`: a step of more than one means buffers were
    // lost on the way, and the damage of this one does not cover theirs.
    uint32_t has_seq;
    uint64_t seq;
} pace_pw_frame;

static struct {
    void (*init)(int *, char ***);
    struct pw_loop *(*loop_new)(const struct spa_dict *);
    void (*loop_destroy)(struct pw_loop *);
    struct pw_context *(*context_new)(struct pw_loop *, struct pw_properties *, size_t);
    void (*context_destroy)(struct pw_context *);
    struct pw_core *(*context_connect_fd)(struct pw_context *, int, struct pw_properties *,
                                          size_t);
    int (*core_disconnect)(struct pw_core *);
    struct pw_properties *(*properties_new)(const char *, ...);
    struct pw_stream *(*stream_new)(struct pw_core *, const char *, struct pw_properties *);
    void (*stream_add_listener)(struct pw_stream *, struct spa_hook *,
                                const struct pw_stream_events *, void *);
    int (*stream_connect)(struct pw_stream *, enum spa_direction, uint32_t,
                          enum pw_stream_flags, const struct spa_pod **, uint32_t);
    void (*stream_destroy)(struct pw_stream *);
    struct pw_buffer *(*stream_dequeue_buffer)(struct pw_stream *);
    int (*stream_queue_buffer)(struct pw_stream *, struct pw_buffer *);
    int (*stream_update_params)(struct pw_stream *, const struct spa_pod **, uint32_t);
    struct pw_core *(*context_connect)(struct pw_context *, struct pw_properties *, size_t);
    // Newer than the rest (0.3.50): without it, a sound's age is a guess.
    int (*stream_get_time_n)(struct pw_stream *, struct pw_time *, size_t);
    int loaded;
} pw;

static void set_err(char *err, size_t len, const char *fmt, ...) {
    if (!err || !len)
        return;
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(err, len, fmt, ap);
    va_end(ap);
}

// Loads libpipewire once. Returns 0, or -1 with the reason in err.
int pace_pw_load(char *err, size_t errlen) {
    if (pw.loaded)
        return 0;
    void *lib = dlopen("libpipewire-0.3.so.0", RTLD_NOW | RTLD_LOCAL);
    if (!lib) {
        set_err(err, errlen, "cannot load libpipewire-0.3.so.0 (%s)", dlerror());
        return -1;
    }
#define LOAD(field, name)                                                      \
    do {                                                                       \
        *(void **)&pw.field = dlsym(lib, name);                                \
        if (!pw.field) {                                                       \
            set_err(err, errlen, "libpipewire has no %s", name);               \
            return -1;                                                         \
        }                                                                      \
    } while (0)
    LOAD(init, "pw_init");
    LOAD(loop_new, "pw_loop_new");
    LOAD(loop_destroy, "pw_loop_destroy");
    LOAD(context_new, "pw_context_new");
    LOAD(context_destroy, "pw_context_destroy");
    LOAD(context_connect_fd, "pw_context_connect_fd");
    LOAD(core_disconnect, "pw_core_disconnect");
    LOAD(properties_new, "pw_properties_new");
    LOAD(stream_new, "pw_stream_new");
    LOAD(stream_add_listener, "pw_stream_add_listener");
    LOAD(stream_connect, "pw_stream_connect");
    LOAD(stream_destroy, "pw_stream_destroy");
    LOAD(stream_dequeue_buffer, "pw_stream_dequeue_buffer");
    LOAD(stream_queue_buffer, "pw_stream_queue_buffer");
    LOAD(stream_update_params, "pw_stream_update_params");
    LOAD(context_connect, "pw_context_connect");
#undef LOAD
    *(void **)&pw.stream_get_time_n = dlsym(lib, "pw_stream_get_time_n");
    pw.init(NULL, NULL);
    pw.loaded = 1;
    return 0;
}

typedef struct {
    struct pw_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_stream *stream;
    struct spa_hook stream_listener;
    struct spa_hook core_listener;
    pace_pw_info info;
    // The buffer lent out by pace_pw_take, until pace_pw_give_back.
    struct pw_buffer *held;
    // What was asked for, kept for offering the formats again.
    uint32_t fps, width, height;
    // The pointer's image from a buffer handed straight back.
    uint8_t cursor_copy[CURSOR_SIDE * CURSOR_SIDE * 4];
} pace_pw;

// The formats offered: for DMA-BUFs, BGRx and BGRA each with the GPU's
// layouts for it (when given), then every format in shared memory.
static uint32_t offer_formats(struct spa_pod_builder *b, const struct spa_pod **params,
                              const pace_pw *p, const uint64_t *mods_x, uint32_t n_x,
                              const uint64_t *mods_a, uint32_t n_a) {
    uint32_t n = 0;
    const struct {
        uint32_t format;
        const uint64_t *mods;
        uint32_t count;
    } gpu[2] = {{SPA_VIDEO_FORMAT_BGRx, mods_x, n_x}, {SPA_VIDEO_FORMAT_BGRA, mods_a, n_a}};
    for (int g = 0; g < 2; g++) {
        if (!gpu[g].count)
            continue;
        struct spa_pod_frame frame, choice;
        spa_pod_builder_push_object(b, &frame, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat);
        spa_pod_builder_add(b, SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
                            SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
                            SPA_FORMAT_VIDEO_format, SPA_POD_Id(gpu[g].format), 0);
        spa_pod_builder_prop(b, SPA_FORMAT_VIDEO_modifier,
                             SPA_POD_PROP_FLAG_MANDATORY | SPA_POD_PROP_FLAG_DONT_FIXATE);
        spa_pod_builder_push_choice(b, &choice, SPA_CHOICE_Enum, 0);
        spa_pod_builder_long(b, (int64_t)gpu[g].mods[0]);
        for (uint32_t i = 0; i < gpu[g].count; i++)
            spa_pod_builder_long(b, (int64_t)gpu[g].mods[i]);
        spa_pod_builder_pop(b, &choice);
        spa_pod_builder_add(b, SPA_FORMAT_VIDEO_framerate,
                            SPA_POD_CHOICE_RANGE_Fraction(&SPA_FRACTION(p->fps, 1),
                                                          &SPA_FRACTION(0, 1),
                                                          &SPA_FRACTION(p->fps, 1)),
                            0);
        if (p->width && p->height)
            spa_pod_builder_add(b, SPA_FORMAT_VIDEO_size,
                                SPA_POD_Rectangle(&SPA_RECTANGLE(p->width, p->height)), 0);
        params[n++] = spa_pod_builder_pop(b, &frame);
    }
    struct spa_pod_frame frame;
    spa_pod_builder_push_object(b, &frame, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat);
    spa_pod_builder_add(
        b, SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video), SPA_FORMAT_mediaSubtype,
        SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw), SPA_FORMAT_VIDEO_format,
        SPA_POD_CHOICE_ENUM_Id(5, SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRx,
                               SPA_VIDEO_FORMAT_BGRA, SPA_VIDEO_FORMAT_RGBx,
                               SPA_VIDEO_FORMAT_RGBA),
        SPA_FORMAT_VIDEO_framerate,
        SPA_POD_CHOICE_RANGE_Fraction(&SPA_FRACTION(p->fps, 1), &SPA_FRACTION(0, 1),
                                      &SPA_FRACTION(p->fps, 1)),
        0);
    if (p->width && p->height)
        spa_pod_builder_add(b, SPA_FORMAT_VIDEO_size,
                            SPA_POD_Rectangle(&SPA_RECTANGLE(p->width, p->height)), 0);
    params[n++] = spa_pod_builder_pop(b, &frame);
    return n;
}

static void on_state_changed(void *data, enum pw_stream_state old, enum pw_stream_state state,
                             const char *error) {
    (void)old;
    pace_pw *p = data;
    p->info.state = state;
    if (state == PW_STREAM_STATE_ERROR)
        set_err(p->info.error, sizeof p->info.error, "%s", error ? error : "stream error");
}

static void on_param_changed(void *data, uint32_t id, const struct spa_pod *param) {
    pace_pw *p = data;
    if (id != SPA_PARAM_Format || !param)
        return;
    struct spa_video_info_raw raw;
    memset(&raw, 0, sizeof raw);
    if (spa_format_video_raw_parse(param, &raw) < 0)
        return;
    p->info.width = raw.size.width;
    p->info.height = raw.size.height;
    p->info.format = raw.format;
    p->info.serial++;
    // A format with a modifier is one of the DMA-BUF ones offered.
    p->info.dmabuf = spa_pod_find_prop(param, NULL, SPA_FORMAT_VIDEO_modifier) != NULL;
    p->info.modifier = p->info.dmabuf ? raw.modifier : 0;

    // DMA-BUFs, or shared memory, with the damage and the pointer as
    // metadata.
    uint8_t buf[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof buf);
    const struct spa_pod *params[4];
    params[0] = spa_pod_builder_add_object(
        &b, SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers, SPA_PARAM_BUFFERS_buffers,
        SPA_POD_CHOICE_RANGE_Int(4, 2, 16), SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(1),
        SPA_PARAM_BUFFERS_dataType,
        SPA_POD_CHOICE_FLAGS_Int(p->info.dmabuf ? (1 << SPA_DATA_DmaBuf)
                                                : (1 << SPA_DATA_MemFd) | (1 << SPA_DATA_MemPtr)));
    params[1] = spa_pod_builder_add_object(&b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
                                           SPA_PARAM_META_type, SPA_POD_Id(SPA_META_Header),
                                           SPA_PARAM_META_size,
                                           SPA_POD_Int(sizeof(struct spa_meta_header)));
    params[2] = spa_pod_builder_add_object(
        &b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta, SPA_PARAM_META_type,
        SPA_POD_Id(SPA_META_VideoDamage), SPA_PARAM_META_size,
        SPA_POD_CHOICE_RANGE_Int(sizeof(struct spa_meta_region) * MAX_DAMAGE,
                                 sizeof(struct spa_meta_region) * 1,
                                 sizeof(struct spa_meta_region) * MAX_DAMAGE));
    params[3] = spa_pod_builder_add_object(
        &b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta, SPA_PARAM_META_type,
        SPA_POD_Id(SPA_META_Cursor), SPA_PARAM_META_size,
        SPA_POD_CHOICE_RANGE_Int(CURSOR_META_SIZE(CURSOR_SIDE, CURSOR_SIDE),
                                 CURSOR_META_SIZE(1, 1),
                                 CURSOR_META_SIZE(CURSOR_SIDE, CURSOR_SIDE)));
    pw.stream_update_params(p->stream, params, 4);
}

// A buffer going away (the stream negotiated anew) is no longer lent.
static void on_remove_buffer(void *data, struct pw_buffer *buffer) {
    pace_pw *p = data;
    if (p->held == buffer)
        p->held = NULL;
}

static const struct pw_stream_events stream_events = {
    PW_VERSION_STREAM_EVENTS,
    .state_changed = on_state_changed,
    .param_changed = on_param_changed,
    .remove_buffer = on_remove_buffer,
};

static void on_core_error(void *data, uint32_t id, int seq, int res, const char *message) {
    (void)id;
    (void)seq;
    pace_pw *p = data;
    p->info.state = PW_STREAM_STATE_ERROR;
    set_err(p->info.error, sizeof p->info.error, "%s (%s)", message ? message : "error",
            strerror(-res));
}

static const struct pw_core_events core_events = {
    PW_VERSION_CORE_EVENTS,
    .error = on_core_error,
};

void pace_pw_close(pace_pw *p);

// Connects to the PipeWire remote `fd` (taken over, closed on failure too)
// and starts reading node `node`. `fps` is the highest rate to ask for.
// `width` and `height`, when not zero, are the one size offered: a screen
// the compositor makes for this stream (a virtual output) takes it.
// `mods_x` and `mods_a` are the DMA-BUF layouts the encoder imports for
// BGRx and BGRA (none: shared memory only).
pace_pw *pace_pw_open(int fd, uint32_t node, uint32_t fps, uint32_t width, uint32_t height,
                        const uint64_t *mods_x, uint32_t n_x, const uint64_t *mods_a,
                        uint32_t n_a, char *err, size_t errlen) {
    if (pace_pw_load(err, errlen) != 0) {
        close(fd);
        return NULL;
    }
    pace_pw *p = calloc(1, sizeof *p);
    if (!p) {
        close(fd);
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    p->loop = pw.loop_new(NULL);
    if (!p->loop) {
        close(fd);
        set_err(err, errlen, "cannot create a PipeWire loop");
        pace_pw_close(p);
        return NULL;
    }
    pw_loop_enter(p->loop);
    p->context = pw.context_new(p->loop, NULL, 0);
    if (!p->context) {
        close(fd);
        set_err(err, errlen, "cannot create a PipeWire context");
        goto fail;
    }
    p->core = pw.context_connect_fd(p->context, fd, NULL, 0);
    if (!p->core) {
        set_err(err, errlen, "cannot connect to the portal's PipeWire remote (%s)",
                strerror(errno));
        goto fail;
    }
    pw_core_add_listener(p->core, &p->core_listener, &core_events, p);
    p->stream = pw.stream_new(p->core, "pace-remote-host",
                              pw.properties_new(PW_KEY_MEDIA_TYPE, "Video", PW_KEY_MEDIA_CATEGORY,
                                                "Capture", PW_KEY_MEDIA_ROLE, "Screen", NULL));
    if (!p->stream) {
        set_err(err, errlen, "cannot create a PipeWire stream");
        goto fail;
    }
    pw.stream_add_listener(p->stream, &p->stream_listener, &stream_events, p);

    // For one of the computer's own screens no size is offered: the
    // compositor's own size is taken, so one stream pixel is one screen
    // pixel (offered a size, a real output may be scaled). For a screen
    // made for this stream the size is offered, and the compositor makes
    // the screen that size: KWin's and Mutter's virtual outputs both take
    // their size from the format agreed here.
    p->fps = fps;
    p->width = width;
    p->height = height;
    uint8_t buf[4096];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof buf);
    const struct spa_pod *params[3];
    uint32_t n = offer_formats(&b, params, p, mods_x, n_x, mods_a, n_a);
    int rc = pw.stream_connect(p->stream, PW_DIRECTION_INPUT, node,
                               PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS, params, n);
    if (rc < 0) {
        set_err(err, errlen, "cannot connect to the screen's PipeWire node %u (%s)", node,
                strerror(-rc));
        goto fail;
    }
    pw_loop_leave(p->loop);
    return p;

fail:
    pw_loop_leave(p->loop);
    pace_pw_close(p);
    return NULL;
}

// Runs the loop once, waiting up to timeout_ms for something to happen.
int pace_pw_iterate(pace_pw *p, int timeout_ms) {
    pw_loop_enter(p->loop);
    int rc = pw_loop_iterate(p->loop, timeout_ms);
    pw_loop_leave(p->loop);
    return rc < 0 && rc != -EINTR ? rc : 0;
}

// The loop's file descriptor, readable when the loop has work: lets the
// capture wait on several streams at once and iterate those that are ready.
int pace_pw_fd(pace_pw *p) {
    return pw_loop_get_fd(p->loop);
}

void pace_pw_get_info(const pace_pw *p, pace_pw_info *out) {
    *out = p->info;
}

// Lends out the next buffer the compositor filled, with what its
// metadata says. Returns 1 with `out` filled, or 0 when none is waiting or
// one is still lent out. A DMA-BUF stream's lent buffer is handed back
// when the next is taken: it holds the picture until a newer one comes.
int pace_pw_take(pace_pw *p, pace_pw_frame *out) {
    if (!p->stream || (p->held && !p->info.dmabuf))
        return 0;
    struct pw_buffer *b = pw.stream_dequeue_buffer(p->stream);
    if (!b)
        return 0;
    memset(out, 0, sizeof *out);
    out->serial = p->info.serial;
    out->dmabuf_fd = -1;
    struct spa_buffer *sb = b->buffer;

    struct spa_data *d = sb->n_datas > 0 ? &sb->datas[0] : NULL;
    if (d && d->type == SPA_DATA_DmaBuf) {
        if (d->fd >= 0 && d->chunk && !(d->chunk->flags & SPA_CHUNK_FLAG_CORRUPTED) &&
            d->chunk->size > 0) {
            out->dmabuf_fd = (int32_t)d->fd;
            out->dmabuf_offset = d->chunk->offset;
            out->stride = d->chunk->stride;
            out->size = d->chunk->size;
        }
    } else if (d && d->data && d->chunk && d->chunk->size > 0 &&
               !(d->chunk->flags & SPA_CHUNK_FLAG_CORRUPTED)) {
        out->pixels = (const uint8_t *)d->data + d->chunk->offset;
        out->stride = d->chunk->stride;
        out->size = d->chunk->size;
    }

    struct spa_meta_header *header =
        spa_buffer_find_meta_data(sb, SPA_META_Header, sizeof(struct spa_meta_header));
    if (header) {
        out->has_seq = 1;
        out->seq = header->seq;
    }

    struct spa_meta *damage = spa_buffer_find_meta(sb, SPA_META_VideoDamage);
    if (damage) {
        struct spa_meta_region *r;
        int n = 0;
        spa_meta_for_each(r, damage) {
            if (!spa_meta_region_is_valid(r))
                break;
            if (n == MAX_DAMAGE) {
                n = -1;
                break;
            }
            out->damage[n].x = r->region.position.x;
            out->damage[n].y = r->region.position.y;
            out->damage[n].width = r->region.size.width;
            out->damage[n].height = r->region.size.height;
            n++;
        }
        out->damage_count = n;
    } else {
        out->damage_count = -1;
    }

    struct spa_meta_cursor *c =
        spa_buffer_find_meta_data(sb, SPA_META_Cursor, sizeof(struct spa_meta_cursor));
    if (c) {
        out->cursor_place = spa_meta_cursor_is_valid(c) ? 1 : 2;
        out->cursor_x = c->position.x;
        out->cursor_y = c->position.y;
    }
    if (c && spa_meta_cursor_is_valid(c) && c->bitmap_offset >= sizeof *c) {
        struct spa_meta_bitmap *bm = SPA_PTROFF(c, c->bitmap_offset, struct spa_meta_bitmap);
        if (bm->format == 0) {
            // No new image.
        } else if (bm->offset < sizeof *bm || bm->size.width == 0 || bm->size.height == 0) {
            out->cursor = 2;
        } else {
            out->cursor = 1;
            out->cursor_pixels = SPA_PTROFF(bm, bm->offset, const uint8_t);
            out->cursor_format = bm->format;
            out->cursor_width = bm->size.width;
            out->cursor_height = bm->size.height;
            out->cursor_stride = bm->stride;
            out->cursor_hot_x = c->hotspot.x;
            out->cursor_hot_y = c->hotspot.y;
        }
    }
    if (!p->info.dmabuf || out->dmabuf_fd >= 0 || !p->held) {
        // The newest picture: lent until the next (or give_back).
        if (p->held)
            pw.stream_queue_buffer(p->stream, p->held);
        p->held = b;
    } else {
        // A DMA-BUF stream's buffer with no picture (only the pointer
        // moved): the one lent before keeps the newest picture, and this
        // goes straight back, with the pointer's image copied out first.
        if (out->cursor == 1) {
            size_t n = (size_t)out->cursor_stride * out->cursor_height;
            if (out->cursor_stride > 0 && n <= sizeof p->cursor_copy) {
                memcpy(p->cursor_copy, out->cursor_pixels, n);
                out->cursor_pixels = p->cursor_copy;
            } else {
                out->cursor = 0;
            }
        }
        pw.stream_queue_buffer(p->stream, b);
    }
    return 1;
}

// Hands the lent buffer back to the compositor.
void pace_pw_give_back(pace_pw *p) {
    if (p->held && p->stream)
        pw.stream_queue_buffer(p->stream, p->held);
    p->held = NULL;
}

// Asks for the pictures in shared memory from now on (the encoder cannot
// read the DMA-BUFs): the formats are offered again without them, and the
// stream negotiates anew.
void pace_pw_use_shm(pace_pw *p) {
    if (!p->stream)
        return;
    pw_loop_enter(p->loop);
    pace_pw_give_back(p);
    uint8_t buf[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof buf);
    const struct spa_pod *params[1];
    uint32_t n = offer_formats(&b, params, p, NULL, 0, NULL, 0);
    pw.stream_update_params(p->stream, params, n);
    pw_loop_leave(p->loop);
}

void pace_pw_close(pace_pw *p) {
    if (!p)
        return;
    if (p->loop)
        pw_loop_enter(p->loop);
    pace_pw_give_back(p);
    if (p->stream)
        pw.stream_destroy(p->stream);
    if (p->core)
        pw.core_disconnect(p->core);
    if (p->context)
        pw.context_destroy(p->context);
    if (p->loop) {
        pw_loop_leave(p->loop);
        pw.loop_destroy(p->loop);
    }
    free(p);
}

// ---------------------------------------------------------------------
// What the speakers play, read straight from PipeWire.
//
// A stream of the class "Stream/Input/Audio/Internal" that captures the
// default output. PipeWire's PulseAudio server lists only the plain class
// as a program recording, and that list is what lights GNOME's microphone
// icon, though nothing here reads a microphone. WirePlumber links the
// stream to the default output and moves it when that changes.
//
// Each buffer is handed to `take` and given straight back, on PipeWire's
// own data thread (PW_STREAM_FLAG_RT_PROCESS): a stream holds only a few
// buffers, and one the reader had not given back by the next cycle left
// the graph nowhere to put it, so it was dropped. Read from the encoder's
// thread, as it was, that lost about 2% of the sound on a busy machine,
// each loss a click. `take` keeps the samples for the encoder; the loop
// itself, for the stream's state, runs on whoever calls pace_pws_iterate.

typedef void (*pace_pws_take)(void *user, const float *samples, uint32_t frames,
                              uint64_t age_us);

typedef struct {
    struct pw_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_stream *stream;
    struct spa_hook stream_listener;
    struct spa_hook core_listener;
    int failed;
    char error[256];
    uint32_t channels;
    pace_pws_take take;
    void *user;
} pace_pws;

static void on_sound_state(void *data, enum pw_stream_state old, enum pw_stream_state state,
                           const char *error) {
    (void)old;
    pace_pws *p = data;
    if (state == PW_STREAM_STATE_ERROR) {
        p->failed = 1;
        set_err(p->error, sizeof p->error, "%s", error ? error : "stream error");
    }
}

// On the data thread: every buffer waiting, to `take` and straight back.
static void on_sound_process(void *data) {
    pace_pws *p = data;
    // How long ago the newest sample was played, as near as PipeWire says.
    uint64_t age_us = 0;
    if (pw.stream_get_time_n) {
        struct pw_time t;
        memset(&t, 0, sizeof t);
        if (pw.stream_get_time_n(p->stream, &t, sizeof t) == 0 && t.rate.denom > 0 && t.delay > 0)
            age_us = (uint64_t)t.delay * 1000000 * t.rate.num / t.rate.denom;
    }
    struct pw_buffer *b;
    while ((b = pw.stream_dequeue_buffer(p->stream))) {
        struct spa_data *d = &b->buffer->datas[0];
        uint32_t stride = sizeof(float) * p->channels;
        if (d->data && d->chunk && d->chunk->size >= stride) {
            uint32_t offset = SPA_MIN(d->chunk->offset, d->maxsize);
            uint32_t size = SPA_MIN(d->chunk->size, d->maxsize - offset);
            p->take(p->user, (const float *)((const uint8_t *)d->data + offset), size / stride,
                    age_us);
        }
        pw.stream_queue_buffer(p->stream, b);
    }
}

static const struct pw_stream_events sound_events = {
    PW_VERSION_STREAM_EVENTS,
    .state_changed = on_sound_state,
    .process = on_sound_process,
};

static void on_sound_core_error(void *data, uint32_t id, int seq, int res, const char *message) {
    pace_pws *p = data;
    if (id != PW_ID_CORE || res == -EPIPE || seq == 0) {
        p->failed = 1;
        set_err(p->error, sizeof p->error, "%s (%s)", message ? message : "error",
                strerror(-res));
    }
}

static const struct pw_core_events sound_core_events = {
    PW_VERSION_CORE_EVENTS,
    .error = on_sound_core_error,
};

// Destroying the stream takes it off the data thread first, so `take` is
// not called once this returns.
void pace_pws_close(pace_pws *p) {
    if (!p)
        return;
    if (p->loop)
        pw_loop_enter(p->loop);
    if (p->stream)
        pw.stream_destroy(p->stream);
    if (p->core)
        pw.core_disconnect(p->core);
    if (p->context)
        pw.context_destroy(p->context);
    if (p->loop) {
        pw_loop_leave(p->loop);
        pw.loop_destroy(p->loop);
    }
    free(p);
}

// Starts reading the default output as `channels` of 32-bit float at
// `rate`, asking the graph for `frames` at a time. `take` gets what comes,
// with `user`, on PipeWire's data thread, until pace_pws_close.
pace_pws *pace_pws_open(uint32_t rate, uint32_t channels, uint32_t frames, pace_pws_take take,
                          void *user, char *err, size_t errlen) {
    if (pace_pw_load(err, errlen) != 0)
        return NULL;
    pace_pws *p = calloc(1, sizeof *p);
    if (!p) {
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    p->channels = channels;
    p->take = take;
    p->user = user;
    p->loop = pw.loop_new(NULL);
    if (!p->loop) {
        set_err(err, errlen, "cannot create a PipeWire loop");
        pace_pws_close(p);
        return NULL;
    }
    pw_loop_enter(p->loop);
    p->context = pw.context_new(p->loop, NULL, 0);
    if (!p->context) {
        set_err(err, errlen, "cannot create a PipeWire context");
        goto fail;
    }
    p->core = pw.context_connect(p->context, NULL, 0);
    if (!p->core) {
        set_err(err, errlen, "cannot connect to PipeWire (%s)", strerror(errno));
        goto fail;
    }
    pw_core_add_listener(p->core, &p->core_listener, &sound_core_events, p);
    char latency[32];
    snprintf(latency, sizeof latency, "%u/%u", frames, rate);
    p->stream = pw.stream_new(
        p->core, "pace-remote-sound",
        pw.properties_new(PW_KEY_MEDIA_TYPE, "Audio", PW_KEY_MEDIA_CATEGORY, "Capture",
                          PW_KEY_MEDIA_CLASS, "Stream/Input/Audio/Internal",
                          PW_KEY_STREAM_CAPTURE_SINK, "true", PW_KEY_NODE_NAME,
                          "pace-remote-sound", PW_KEY_NODE_DESCRIPTION, "Shared screen sound",
                          PW_KEY_APP_NAME, "Pace Remote host", PW_KEY_NODE_LATENCY, latency,
                          NULL));
    if (!p->stream) {
        set_err(err, errlen, "cannot create a PipeWire stream");
        goto fail;
    }
    pw.stream_add_listener(p->stream, &p->stream_listener, &sound_events, p);
    uint8_t buf[512];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof buf);
    struct spa_audio_info_raw info = {.format = SPA_AUDIO_FORMAT_F32, .rate = rate,
                                      .channels = channels};
    if (channels == 2) {
        info.position[0] = SPA_AUDIO_CHANNEL_FL;
        info.position[1] = SPA_AUDIO_CHANNEL_FR;
    }
    const struct spa_pod *params[1] = {
        spa_format_audio_raw_build(&b, SPA_PARAM_EnumFormat, &info)};
    int rc = pw.stream_connect(
        p->stream, PW_DIRECTION_INPUT, PW_ID_ANY,
        PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS | PW_STREAM_FLAG_RT_PROCESS,
        params, 1);
    if (rc < 0) {
        set_err(err, errlen, "cannot connect to the default output (%s)", strerror(-rc));
        goto fail;
    }
    pw_loop_leave(p->loop);
    return p;

fail:
    pw_loop_leave(p->loop);
    pace_pws_close(p);
    return NULL;
}

// Runs the loop (the stream's state, never its samples) for up to
// `timeout_ms`. Negative, with the reason in err, when the stream failed.
int pace_pws_iterate(pace_pws *p, int timeout_ms, char *err, size_t errlen) {
    pw_loop_enter(p->loop);
    int n = pw_loop_iterate(p->loop, timeout_ms);
    pw_loop_leave(p->loop);
    if (p->failed) {
        set_err(err, errlen, "%s", p->error);
        return -EIO;
    }
    if (n < 0 && n != -EINTR) {
        set_err(err, errlen, "PipeWire's loop failed (%s)", strerror(-n));
        return n;
    }
    return 0;
}

// --- A microphone of the host's own ----------------------------------------
//
// A source other programs can record from, carrying a viewer's microphone.
// The loop runs on the caller's thread (pace_pwm_iterate), and each time
// PipeWire wants samples it asks `fill`, which holds the logic.

typedef void (*pace_pwm_fill)(void *user, float *out, uint32_t frames);

typedef struct {
    struct pw_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_stream *stream;
    struct spa_hook stream_listener;
    struct spa_hook core_listener;
    int failed;
    char error[256];
    uint32_t channels;
    pace_pwm_fill fill;
    void *user;
} pace_pwm;

static void on_mic_state(void *data, enum pw_stream_state old, enum pw_stream_state state,
                         const char *error) {
    (void)old;
    pace_pwm *p = data;
    if (state == PW_STREAM_STATE_ERROR) {
        p->failed = 1;
        set_err(p->error, sizeof p->error, "%s", error ? error : "stream error");
    }
}

// pw_buffer as PipeWire 0.3.49 and later have it. The AppImage is built
// against older headers (0.3.48) and runs on newer libraries, which are
// what allocate the buffer.
struct pace_pw_buffer_49 {
    struct spa_buffer *buffer;
    void *user_data;
    uint64_t size;
    uint64_t requested;
};

// How many frames the graph asked for, or 0 when the library doesn't say.
// pw_stream_get_time_n came in 0.3.50, so having it shows the field exists.
static uint64_t mic_requested(const struct pw_buffer *b) {
    uint64_t requested = 0;
    if (pw.stream_get_time_n)
        memcpy(&requested, (const char *)b + offsetof(struct pace_pw_buffer_49, requested),
               sizeof requested);
    return requested;
}

static void on_mic_process(void *data) {
    pace_pwm *p = data;
    struct pw_buffer *b = pw.stream_dequeue_buffer(p->stream);
    if (!b)
        return;
    struct spa_data *d = &b->buffer->datas[0];
    if (d->data && d->chunk) {
        uint32_t stride = sizeof(float) * p->channels;
        uint32_t frames = d->maxsize / stride;
        uint64_t requested = mic_requested(b);
        if (requested && requested < frames)
            frames = (uint32_t)requested;
        p->fill(p->user, d->data, frames);
        d->chunk->offset = 0;
        d->chunk->stride = (int32_t)stride;
        d->chunk->size = frames * stride;
    }
    pw.stream_queue_buffer(p->stream, b);
}

static const struct pw_stream_events mic_events = {
    PW_VERSION_STREAM_EVENTS,
    .state_changed = on_mic_state,
    .process = on_mic_process,
};

static void on_mic_core_error(void *data, uint32_t id, int seq, int res, const char *message) {
    pace_pwm *p = data;
    if (id != PW_ID_CORE || res == -EPIPE || seq == 0) {
        p->failed = 1;
        set_err(p->error, sizeof p->error, "%s (%s)", message ? message : "error",
                strerror(-res));
    }
}

static const struct pw_core_events mic_core_events = {
    PW_VERSION_CORE_EVENTS,
    .error = on_mic_core_error,
};

void pace_pwm_close(pace_pwm *p) {
    if (!p)
        return;
    if (p->loop)
        pw_loop_enter(p->loop);
    if (p->stream)
        pw.stream_destroy(p->stream);
    if (p->core)
        pw.core_disconnect(p->core);
    if (p->context)
        pw.context_destroy(p->context);
    if (p->loop) {
        pw_loop_leave(p->loop);
        pw.loop_destroy(p->loop);
    }
    free(p);
}

// Makes the source, `channels` of 32-bit float at `rate`, asking for about
// `frames` at a time. It goes when closed.
pace_pwm *pace_pwm_open(uint32_t rate, uint32_t channels, uint32_t frames, pace_pwm_fill fill,
                          void *user, char *err, size_t errlen) {
    if (pace_pw_load(err, errlen) != 0)
        return NULL;
    pace_pwm *p = calloc(1, sizeof *p);
    if (!p) {
        set_err(err, errlen, "out of memory");
        return NULL;
    }
    p->channels = channels;
    p->fill = fill;
    p->user = user;
    p->loop = pw.loop_new(NULL);
    if (!p->loop) {
        set_err(err, errlen, "cannot create a PipeWire loop");
        pace_pwm_close(p);
        return NULL;
    }
    pw_loop_enter(p->loop);
    p->context = pw.context_new(p->loop, NULL, 0);
    if (!p->context) {
        set_err(err, errlen, "cannot create a PipeWire context");
        goto fail;
    }
    p->core = pw.context_connect(p->context, NULL, 0);
    if (!p->core) {
        set_err(err, errlen, "cannot connect to PipeWire (%s)", strerror(errno));
        goto fail;
    }
    pw_core_add_listener(p->core, &p->core_listener, &mic_core_events, p);
    char latency[32];
    snprintf(latency, sizeof latency, "%u/%u", frames, rate);
    /* The lowest priority, so the session manager never makes it the
     * default over a microphone the computer has: the owner chooses it. */
    p->stream = pw.stream_new(
        p->core, "pace-remote-microphone",
        pw.properties_new(PW_KEY_MEDIA_TYPE, "Audio", PW_KEY_MEDIA_CATEGORY, "Source",
                          PW_KEY_MEDIA_ROLE, "Communication", PW_KEY_MEDIA_CLASS, "Audio/Source",
                          PW_KEY_NODE_NAME, "pace-remote-microphone", PW_KEY_NODE_DESCRIPTION,
                          "Pace Remote Microphone", PW_KEY_APP_NAME, "Pace Remote host",
                          PW_KEY_NODE_LATENCY, latency, PW_KEY_PRIORITY_SESSION, "1", NULL));
    if (!p->stream) {
        set_err(err, errlen, "cannot create a PipeWire stream");
        goto fail;
    }
    pw.stream_add_listener(p->stream, &p->stream_listener, &mic_events, p);
    uint8_t buf[512];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buf, sizeof buf);
    struct spa_audio_info_raw info = {.format = SPA_AUDIO_FORMAT_F32, .rate = rate,
                                      .channels = channels};
    if (channels == 2) {
        info.position[0] = SPA_AUDIO_CHANNEL_FL;
        info.position[1] = SPA_AUDIO_CHANNEL_FR;
    }
    const struct spa_pod *params[1] = {
        spa_format_audio_raw_build(&b, SPA_PARAM_EnumFormat, &info)};
    int rc = pw.stream_connect(p->stream, PW_DIRECTION_OUTPUT, PW_ID_ANY,
                               PW_STREAM_FLAG_MAP_BUFFERS, params, 1);
    if (rc < 0) {
        set_err(err, errlen, "cannot make the microphone (%s)", strerror(-rc));
        goto fail;
    }
    pw_loop_leave(p->loop);
    return p;

fail:
    pw_loop_leave(p->loop);
    pace_pwm_close(p);
    return NULL;
}

// Runs the loop for up to `timeout_ms`. Negative, with the reason in err,
// when the stream failed.
int pace_pwm_iterate(pace_pwm *p, int timeout_ms, char *err, size_t errlen) {
    pw_loop_enter(p->loop);
    int n = pw_loop_iterate(p->loop, timeout_ms);
    pw_loop_leave(p->loop);
    if (p->failed) {
        set_err(err, errlen, "%s", p->error);
        return -EIO;
    }
    if (n < 0 && n != -EINTR) {
        set_err(err, errlen, "PipeWire's loop failed (%s)", strerror(-n));
        return n;
    }
    return 0;
}

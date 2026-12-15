// Logs when an OpenGL program shows each frame, for scripts/versus.sh's
// game load: preloaded into the game (LD_PRELOAD), it wraps glXSwapBuffers
// and writes the Unix time of each call, in microseconds, one a line, to
// the file $FRAMETIME_LOG. When the GPU is the limit the driver holds the
// call until a frame's turn comes, so the times between calls are the
// game's frame times, as a frame-time overlay would read them.
//
// With $FRAMETIME_FPS set, it also holds the game to that many frames a
// second, sleeping before a frame is shown as a game's own limit does.
//
// A game that opens libGL itself and looks the function up by name (as
// Unigine's engine does) is reached through dlsym and glXGetProcAddress,
// which are wrapped too. A measuring tool only: never part of the product.
//
//   cc -shared -fPIC -O2 -o frametime.so scripts/frametime.c -ldl

#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

typedef void (*swap_fn)(void *, unsigned long);
typedef void *(*proc_fn)(const unsigned char *);
typedef void *(*dlsym_fn)(void *, const char *);

static swap_fn real_swap;
static proc_fn real_proc, real_proc_arb;
static int log_fd = -2;
static long long frame_ns; // the held frame time, 0 for none
static long long due_ns;   // when the next frame may be shown
static char buf[8192];
static size_t used;

static dlsym_fn real_dlsym(void) {
    static dlsym_fn f;
    if (!f) f = (dlsym_fn)dlvsym(RTLD_NEXT, "dlsym", "GLIBC_2.34");
    if (!f) f = (dlsym_fn)dlvsym(RTLD_NEXT, "dlsym", "GLIBC_2.2.5");
    return f;
}

static void flush(void) {
    if (log_fd >= 0 && used) {
        ssize_t n = write(log_fd, buf, used);
        (void)n;
    }
    used = 0;
}

static long long mono_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (long long)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

// Sleeps until the next frame's turn when the frame rate is held.
static void hold(void) {
    if (!frame_ns) return;
    long long now = mono_ns();
    if (due_ns > now) {
        struct timespec ts = {(time_t)(due_ns / 1000000000), (long)(due_ns % 1000000000)};
        clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &ts, NULL);
        due_ns += frame_ns;
    } else {
        // Late: the next turn is a whole frame from now.
        due_ns = now + frame_ns;
    }
}

static void note_frame(void) {
    if (log_fd == -2) {
        const char *path = getenv("FRAMETIME_LOG");
        log_fd = path ? open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644) : -1;
        if (log_fd >= 0) atexit(flush);
        const char *fps = getenv("FRAMETIME_FPS");
        if (fps && atoi(fps) > 0) frame_ns = 1000000000LL / atoi(fps);
    }
    hold();
    if (log_fd < 0) return;
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    used += (size_t)snprintf(buf + used, sizeof buf - used, "%lld\n",
                             (long long)ts.tv_sec * 1000000 + ts.tv_nsec / 1000);
    // Written every few frames, so a game that is killed loses little and
    // the log costs one small write a quarter of a second or so.
    if (used > sizeof buf - 64) flush();
}

void glXSwapBuffers(void *dpy, unsigned long drawable) {
    // A frame is counted once, however many wrapped calls it passes.
    static __thread int depth;
    if (depth++ == 0) note_frame();
    if (!real_swap) real_swap = (swap_fn)real_dlsym()(RTLD_NEXT, "glXSwapBuffers");
    if (real_swap) real_swap(dpy, drawable);
    depth--;
}

// The first glXSwapBuffers found is the one wrapped; any other (a vendor
// library's, looked up by libGL itself) is handed back as it is, so the
// wrapper never calls itself.
static void *wrapped(const char *name, void *found) {
    if (found && strcmp(name, "glXSwapBuffers") == 0) {
        if (!real_swap) real_swap = (swap_fn)found;
        if (found == (void *)real_swap) return (void *)glXSwapBuffers;
    }
    return found;
}

void *glXGetProcAddressARB(const unsigned char *name) {
    if (!real_proc_arb) real_proc_arb = (proc_fn)real_dlsym()(RTLD_NEXT, "glXGetProcAddressARB");
    return wrapped((const char *)name, real_proc_arb ? real_proc_arb(name) : NULL);
}

void *glXGetProcAddress(const unsigned char *name) {
    if (!real_proc) real_proc = (proc_fn)real_dlsym()(RTLD_NEXT, "glXGetProcAddress");
    return wrapped((const char *)name, real_proc ? real_proc(name) : NULL);
}

void *dlsym(void *handle, const char *name) {
    void *found = real_dlsym()(handle, name);
    if (!found) return NULL;
    if (strcmp(name, "glXGetProcAddressARB") == 0) {
        real_proc_arb = (proc_fn)found;
        return (void *)glXGetProcAddressARB;
    }
    if (strcmp(name, "glXGetProcAddress") == 0) {
        real_proc = (proc_fn)found;
        return (void *)glXGetProcAddress;
    }
    return wrapped(name, found);
}

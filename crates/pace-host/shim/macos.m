// Thin wrappers over the Apple frameworks the macOS host uses, for the
// parts that need Objective-C or callbacks: ScreenCaptureKit (capture and
// sound), VideoToolbox (encode), AppKit (the pointer's image and the
// clipboard) and IOKit's virtual HID devices (game controllers). Everything that
// decides anything lives in Rust (crates/pace-host/src/macos/ and
// src/encode/videotoolbox.rs); these functions only move frames, bytes
// and errors across.
//
// Built with ARC. Every function that touches Objective-C objects runs in
// its own autorelease pool, since Rust threads have none.

#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <IOKit/IOKitLib.h>
#import <IOKit/hid/IOHIDKeys.h>
#import <ImageIO/ImageIO.h>
#import <IOKit/hidsystem/IOHIDUserDevice.h>
#import <IOKit/pwr_mgt/IOPMLib.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <Security/SecTask.h>
#import <Security/Security.h>
#import <VideoToolbox/VideoToolbox.h>
#include <errno.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

static void set_err(char *err, size_t errlen, NSString *what) {
    if (!err || errlen == 0) return;
    snprintf(err, errlen, "%s", what.UTF8String ? what.UTF8String : "unknown error");
}

static void set_status(char *err, size_t errlen, const char *what, OSStatus status) {
    if (!err || errlen == 0) return;
    snprintf(err, errlen, "%s (OSStatus %d)", what, (int)status);
}

// Now on a clock nobody sets, in nanoseconds: what the waits below count
// by. A deadline on the wall clock would stall capture for as long as the
// clock is set back, and cut a wait short when it is set forward.
static uint64_t mono_ns(void) { return clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW); }

// One wait on `cond`, at most until `deadline` (`mono_ns`). Returns 0 when
// woken, ETIMEDOUT once the deadline has passed.
static int cond_wait_until(pthread_cond_t *cond, pthread_mutex_t *lock, uint64_t deadline) {
    uint64_t now = mono_ns();
    if (now >= deadline) return ETIMEDOUT;
    uint64_t left = deadline - now;
    struct timespec rel = {.tv_sec = (time_t)(left / 1000000000ull),
                           .tv_nsec = (long)(left % 1000000000ull)};
    return pthread_cond_timedwait_relative_np(cond, lock, &rel);
}

// ---------------------------------------------------------------------------
// Screen capture: ScreenCaptureKit
// ---------------------------------------------------------------------------

#define STAND_IN_PAGES 8

@interface FleetCapture : NSObject <SCStreamOutput, SCStreamDelegate> {
  @public
    SCStream *stream;
    SCStreamConfiguration *config;
    dispatch_queue_t queue;
    pthread_mutex_t lock;
    pthread_cond_t cond;
    CVPixelBufferRef latest; // the newest complete frame, retained
    int fresh;               // a frame with changes came since the last wait saw one
    CGRect dirty;            // what changed since the last take, in frame pixels
    int stopped;
    char stop_reason[256];
    CVPixelBufferRef handed_out; // locked for reading by the last take
    SCDisplay *display;          // what it captures, for a new filter
    dispatch_source_t painter;   // a stand-in screen's (`pace_sck_stand_in`), with no stream
    CVPixelBufferRef pages[STAND_IN_PAGES];
    uint64_t painted;
}
@end

@implementation FleetCapture

- (instancetype)init {
    if ((self = [super init])) {
        pthread_mutex_init(&lock, NULL);
        pthread_cond_init(&cond, NULL);
        dirty = CGRectNull;
    }
    return self;
}

- (void)dealloc {
    if (handed_out) {
        CVPixelBufferUnlockBaseAddress(handed_out, kCVPixelBufferLock_ReadOnly);
        CVPixelBufferRelease(handed_out);
    }
    if (latest) CVPixelBufferRelease(latest);
    for (int i = 0; i < STAND_IN_PAGES; i++) CVPixelBufferRelease(pages[i]);
    pthread_mutex_destroy(&lock);
    pthread_cond_destroy(&cond);
}

- (void)stream:(SCStream *)s didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (type != SCStreamOutputTypeScreen) return;
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sample, false);
    if (!attachments || CFArrayGetCount(attachments) == 0) return;
    NSDictionary *info = (__bridge NSDictionary *)CFArrayGetValueAtIndex(attachments, 0);
    NSNumber *status = info[SCStreamFrameInfoStatus];
    // Idle, blank and suspended frames carry no new picture.
    if (!status || status.integerValue != SCFrameStatusComplete) return;
    CVPixelBufferRef frame = CMSampleBufferGetImageBuffer(sample);
    if (!frame) return;
    CGRect whole = CGRectMake(0, 0, CVPixelBufferGetWidth(frame), CVPixelBufferGetHeight(frame));
    CGRect changed = CGRectNull;
    // Dirty rectangles come in the frame's own pixels, scaled or not
    // (macOS 27.0.1: a window at 1208 points across on a 2x display reads
    // 2416 at full size and 1420 in a 2032-pixel-wide fitted frame).
    // Scaling them again put a fitted frame's changes off its right and
    // bottom edges, and most of a changing window was never sent.
    NSArray *rects = info[SCStreamFrameInfoDirtyRects];
    if (rects) {
        for (id r in rects) {
            CGRect rect;
            if (CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)r, &rect))
                changed = CGRectUnion(changed, rect);
        }
    } else {
        changed = whole;
    }
    pthread_mutex_lock(&lock);
    // Frames still in flight from before a change of size are dropped:
    // grabs hand out the configured size only.
    if (CVPixelBufferGetWidth(frame) != config.width || CVPixelBufferGetHeight(frame) != config.height) {
        pthread_mutex_unlock(&lock);
        return;
    }
    CVPixelBufferRetain(frame);
    if (latest) CVPixelBufferRelease(latest);
    latest = frame;
    if (!CGRectIsNull(changed)) {
        dirty = CGRectUnion(dirty, changed);
        fresh = 1;
    }
    pthread_cond_broadcast(&cond);
    pthread_mutex_unlock(&lock);
}

- (void)stream:(SCStream *)s didStopWithError:(NSError *)error {
    pthread_mutex_lock(&lock);
    stopped = 1;
    snprintf(stop_reason, sizeof stop_reason, "%s",
             error.localizedDescription.UTF8String ? error.localizedDescription.UTF8String
                                                   : "the screen capture stopped");
    pthread_cond_broadcast(&cond);
    pthread_mutex_unlock(&lock);
}

@end

// Waits for a completion handler, at most `seconds`. Returns 0 when it ran.
static long wait_for(dispatch_semaphore_t sem, double seconds) {
    return dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(seconds * NSEC_PER_SEC)));
}

// An AI agent's mark (the sign's windows titled "Pace Remote Agent
// Mark") is left out of every screen stream. ScreenCaptureKit no longer
// honors a window's sharingType by itself, so each stream's filter names
// the mark's windows, found again whenever the host asks
// (`pace_sck_exclude_marks`): the windows stay the sign's while it runs.
static NSHashTable<FleetCapture *> *live_captures; // guarded by marks_lock
static NSArray<SCWindow *> *mark_windows;          // guarded by marks_lock
static NSObject *marks_lock;

static NSObject *marks_guard(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
      marks_lock = [NSObject new];
      live_captures = [NSHashTable weakObjectsHashTable];
      mark_windows = @[];
    });
    return marks_lock;
}

// The mark's windows in `content`, with those found before (a window
// ordered out is not listed as on screen).
static NSArray<SCWindow *> *marks_in(SCShareableContent *content) {
    NSMutableArray<SCWindow *> *found = [NSMutableArray array];
    NSMutableSet *seen = [NSMutableSet set];
    for (SCWindow *w in content.windows)
        if ([w.title isEqualToString:@"Pace Remote Agent Mark"]) {
            [found addObject:w];
            [seen addObject:@(w.windowID)];
        }
    @synchronized(marks_guard()) {
        for (SCWindow *w in mark_windows)
            if (![seen containsObject:@(w.windowID)]) [found addObject:w];
    }
    return found;
}

// Whether every screen stream draws the pointer into its frames: the
// viewer shows the computer's own (`pace_sck_shows_cursor`).
static _Atomic int shows_cursor;

// Draws the pointer into every screen stream's frames from now on, or
// stops: the streams open now are changed in place, and those opened
// later start so.
void pace_sck_shows_cursor(int on) {
    shows_cursor = on ? 1 : 0;
    NSArray<FleetCapture *> *open;
    @synchronized(marks_guard()) {
        open = live_captures.allObjects;
    }
    for (FleetCapture *cap in open) {
        pthread_mutex_lock(&cap->lock);
        cap->config.showsCursor = on ? YES : NO;
        pthread_mutex_unlock(&cap->lock);
        [cap->stream updateConfiguration:cap->config
                       completionHandler:^(NSError *e) {
                         (void)e;
                       }];
    }
}

void pace_sck_exclude_marks(void) {
    [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                               onScreenWindowsOnly:NO
                                                 completionHandler:^(SCShareableContent *c, NSError *e) {
      (void)e;
      if (!c) return;
      NSMutableArray<SCWindow *> *found = [NSMutableArray array];
      for (SCWindow *w in c.windows)
          if ([w.title isEqualToString:@"Pace Remote Agent Mark"]) [found addObject:w];
      NSArray<FleetCapture *> *captures;
      @synchronized(marks_guard()) {
          NSMutableSet *now = [NSMutableSet set], *was = [NSMutableSet set];
          for (SCWindow *w in found) [now addObject:@(w.windowID)];
          for (SCWindow *w in mark_windows) [was addObject:@(w.windowID)];
          if ([now isEqualToSet:was]) return;
          mark_windows = found;
          captures = live_captures.allObjects;
      }
      for (FleetCapture *cap in captures) {
          SCStream *stream = cap->stream;
          if (!stream || !cap->display) continue;
          SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:cap->display
                                                            excludingWindows:found];
          [stream updateContentFilter:filter completionHandler:^(NSError *e) { (void)e; }];
      }
    }];
}

// Takes a screen stream down on every way out, a failed start included:
// asks it to stop and waits for that, then removes its output. The stream
// holds its output, which holds the stream, so without the removal
// neither is ever freed, and a start that completes late would leave a
// capture running that holds the screen against the next one.
static void capture_teardown(FleetCapture *cap) {
    if (cap->painter) {
        // The last page being shown is waited for, on its own queue.
        dispatch_source_cancel(cap->painter);
        dispatch_sync(cap->queue, ^{
        });
        cap->painter = nil;
        return;
    }
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [cap->stream stopCaptureWithCompletionHandler:^(NSError *e) {
      (void)e;
      dispatch_semaphore_signal(sem);
    }];
    wait_for(sem, 2.0);
    [cap->stream removeStreamOutput:cap type:SCStreamOutputTypeScreen error:nil];
    cap->stream = nil;
}

// A stand-in screen for a test host: made-up pictures in place of
// ScreenCaptureKit's, so a whole session runs with nobody's screen read and
// no permission asked. Still lines of ink with one small block moving over
// them, `fps` times a second; with `rest_ms`, for `move_ms` at a time and
// then still for `rest_ms`, as a pointer moved by a hand is.
static struct {
    uint32_t width, height, fps, move_ms, rest_ms;
} stand_in;

void pace_sck_stand_in(uint32_t width, uint32_t height, uint32_t fps, uint32_t move_ms, uint32_t rest_ms) {
    stand_in.height = height & ~1u;
    stand_in.fps = fps ? fps : 60;
    stand_in.move_ms = move_ms;
    stand_in.rest_ms = rest_ms;
    stand_in.width = width & ~1u;
}

static CGRect stand_in_block(size_t width, int page) {
    return CGRectMake((CGFloat)(width / 4 + (size_t)page * 24), 96, 24, 32);
}

// Paints the pages at this size. 0, or -1 when there is no memory for them.
static int stand_in_paint(FleetCapture *cap, size_t width, size_t height) {
    CVPixelBufferRef pages[STAND_IN_PAGES] = {0};
    for (int n = 0; n < STAND_IN_PAGES; n++) {
        if (CVPixelBufferCreate(NULL, width, height, kCVPixelFormatType_32BGRA,
                                (__bridge CFDictionaryRef) @{
                                    (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey : @{}
                                },
                                &pages[n]) != kCVReturnSuccess) {
            for (int i = 0; i < n; i++) CVPixelBufferRelease(pages[i]);
            return -1;
        }
        CVPixelBufferLockBaseAddress(pages[n], 0);
        uint8_t *base = CVPixelBufferGetBaseAddress(pages[n]);
        size_t stride = CVPixelBufferGetBytesPerRow(pages[n]);
        CGRect block = stand_in_block(width, n);
        for (size_t y = 0; y < height; y++) {
            uint32_t *row = (uint32_t *)(void *)(base + y * stride);
            for (size_t x = 0; x < width; x++) {
                uint32_t ink = (uint32_t)(x / 3) * 2654435761u ^ (uint32_t)(y / 4) * 2246822519u;
                ink ^= ink >> 15;
                int dark = (y % 24 < 14 && (ink & 3) == 0) || CGRectContainsPoint(block, CGPointMake(x, y));
                row[x] = dark ? 0xff202428u : 0xfff2f2f0u;
            }
        }
        CVPixelBufferUnlockBaseAddress(pages[n], 0);
    }
    pthread_mutex_lock(&cap->lock);
    for (int n = 0; n < STAND_IN_PAGES; n++) {
        CVPixelBufferRelease(cap->pages[n]);
        cap->pages[n] = pages[n];
    }
    if (cap->latest) CVPixelBufferRelease(cap->latest);
    cap->latest = CVPixelBufferRetain(pages[0]);
    cap->dirty = CGRectMake(0, 0, width, height);
    cap->fresh = 1;
    pthread_cond_broadcast(&cap->cond);
    pthread_mutex_unlock(&cap->lock);
    return 0;
}

static void *stand_in_open(uint32_t want_width, uint32_t want_height, uint32_t *width, uint32_t *height,
                           char *err, size_t errlen) {
    FleetCapture *cap = [[FleetCapture alloc] init];
    *width = want_width ? want_width : stand_in.width;
    *height = want_height ? want_height : stand_in.height;
    if (stand_in_paint(cap, *width, *height) != 0) {
        set_err(err, errlen, @"no memory for the stand-in screen");
        return NULL;
    }
    cap->queue = dispatch_queue_create(
        "paceremote.stand-in", dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL,
                                                                       QOS_CLASS_USER_INTERACTIVE, 0));
    cap->painter = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, DISPATCH_TIMER_STRICT, cap->queue);
    uint64_t every = NSEC_PER_SEC / stand_in.fps;
    dispatch_source_set_timer(cap->painter, dispatch_time(DISPATCH_TIME_NOW, (int64_t)every), every, 0);
    uint64_t started = mono_ns();
    __weak FleetCapture *weak = cap;
    dispatch_source_set_event_handler(cap->painter, ^{
      FleetCapture *c = weak;
      uint64_t cycle = (uint64_t)stand_in.move_ms + stand_in.rest_ms;
      if (!c || (stand_in.rest_ms && (mono_ns() - started) / 1000000 % cycle >= stand_in.move_ms)) return;
      pthread_mutex_lock(&c->lock);
      int was = (int)(c->painted % STAND_IN_PAGES);
      int now = (int)(++c->painted % STAND_IN_PAGES);
      size_t w = CVPixelBufferGetWidth(c->pages[now]);
      if (c->latest) CVPixelBufferRelease(c->latest);
      c->latest = CVPixelBufferRetain(c->pages[now]);
      c->dirty = CGRectUnion(c->dirty, CGRectUnion(stand_in_block(w, was), stand_in_block(w, now)));
      c->fresh = 1;
      pthread_cond_broadcast(&c->cond);
      pthread_mutex_unlock(&c->lock);
    });
    dispatch_resume(cap->painter);
    return (__bridge_retained void *)cap;
}

// Starts capturing the main display at its full pixel size, at most `fps`
// frames a second, without the pointer. Waits for the first frame and
// returns its size. NULL with `err` filled on failure.
// Captures the display with this ID, or the main display for 0.
// The display this program made for a viewer, and the pixels behind each
// of its points: CoreGraphics gives a program that runs no main run loop
// no mode for a display that appeared after it started, so whoever made
// the display says. 0 for none.
static _Atomic uint32_t made_display;
static _Atomic uint32_t made_display_scale = 1;

void pace_sck_made_display(uint32_t display_id, uint32_t scale) {
    made_display_scale = scale ? scale : 1;
    made_display = display_id;
}

// `want_width` by `want_height`, when not 0, is the size the frames are
// scaled to (as `pace_sck_set_size`); 0 for the display's own pixels.
void *pace_sck_open(uint32_t display_id, uint32_t fps, uint32_t want_width, uint32_t want_height,
                     uint32_t *width, uint32_t *height, char *err, size_t errlen) {
    @autoreleasepool {
        if (stand_in.width) return stand_in_open(want_width, want_height, width, height, err, errlen);
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        __block SCShareableContent *content = nil;
        __block NSError *failure = nil;
        [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                                   onScreenWindowsOnly:YES
                                                     completionHandler:^(SCShareableContent *c, NSError *e) {
                                                       content = c;
                                                       failure = e;
                                                       dispatch_semaphore_signal(sem);
                                                     }];
        if (wait_for(sem, 10.0) != 0) {
            set_err(err, errlen, @"macOS did not list the displays in time");
            return NULL;
        }
        if (!content) {
            set_err(err, errlen,
                    failure ? failure.localizedDescription : @"macOS would not list the displays");
            return NULL;
        }
        CGDirectDisplayID main = display_id ? display_id : CGMainDisplayID();
        SCDisplay *display = nil;
        for (SCDisplay *d in content.displays)
            if (d.displayID == main) display = d;
        if (!display) {
            set_err(err, errlen,
                    display_id ? @"that display is not available to capture (was it unplugged?)"
                               : @"the main display is not available to capture");
            return NULL;
        }

        // The display's size in pixels, from its mode: points times its
        // backing scale. The frames themselves have the final word.
        // A display made for a viewer has no mode to ask here: its
        // maker's word for the pixels behind each point stands in.
        SCContentFilter *filter =
            [[SCContentFilter alloc] initWithDisplay:display
                                    excludingWindows:marks_in(content)];
        size_t scale = main == made_display ? made_display_scale : 1;
        CGDisplayModeRef mode = CGDisplayCopyDisplayMode(main);
        size_t pixel_w = mode ? CGDisplayModeGetPixelWidth(mode) : (size_t)display.width * scale;
        size_t pixel_h = mode ? CGDisplayModeGetPixelHeight(mode) : (size_t)display.height * scale;
        if (mode) CGDisplayModeRelease(mode);

        SCStreamConfiguration *config = [[SCStreamConfiguration alloc] init];
        config.width = (want_width ? want_width : pixel_w) & ~(size_t)1;
        config.height = (want_height ? want_height : pixel_h) & ~(size_t)1;
        if (want_width && want_height) {
            if (@available(macOS 14.0, *)) config.preservesAspectRatio = NO;
        }
        config.pixelFormat = kCVPixelFormatType_32BGRA;
        config.showsCursor = shows_cursor ? YES : NO;
        config.minimumFrameInterval = CMTimeMake(1, (int32_t)(fps ? fps : 60));
        config.queueDepth = 5;
        config.colorSpaceName = kCGColorSpaceSRGB;
        if (@available(macOS 14.0, *)) config.captureResolution = SCCaptureResolutionBest;

        FleetCapture *cap = [[FleetCapture alloc] init];
        cap->config = config;
        cap->display = display;
        @synchronized(marks_guard()) {
            [live_captures addObject:cap];
        }
        cap->queue = dispatch_queue_create("paceremote.capture", DISPATCH_QUEUE_SERIAL);
        cap->stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:cap];
        NSError *added = nil;
        if (![cap->stream addStreamOutput:cap
                                     type:SCStreamOutputTypeScreen
                       sampleHandlerQueue:cap->queue
                                    error:&added]) {
            set_err(err, errlen, added ? added.localizedDescription : @"cannot receive frames");
            cap->stream = nil;
            return NULL;
        }
        dispatch_semaphore_t started = dispatch_semaphore_create(0);
        __block NSError *start_error = nil;
        [cap->stream startCaptureWithCompletionHandler:^(NSError *e) {
          start_error = e;
          dispatch_semaphore_signal(started);
        }];
        if (wait_for(started, 10.0) != 0) {
            set_err(err, errlen,
                    @"the screen capture did not start in time. This happens while another "
                    @"program started from a remote shell is capturing the screen, such as a "
                    @"pace-host that is already running: stop it and try again");
            capture_teardown(cap);
            return NULL;
        }
        if (start_error) {
            set_err(err, errlen, start_error.localizedDescription);
            capture_teardown(cap);
            return NULL;
        }

        // The first frame always comes, changed or not.
        uint64_t until = mono_ns() + 5000000000ull;
        pthread_mutex_lock(&cap->lock);
        while (!cap->latest && !cap->stopped) {
            if (cond_wait_until(&cap->cond, &cap->lock, until) != 0) break;
        }
        int have = cap->latest != NULL;
        if (have) {
            *width = (uint32_t)CVPixelBufferGetWidth(cap->latest);
            *height = (uint32_t)CVPixelBufferGetHeight(cap->latest);
        } else if (cap->stopped) {
            set_err(err, errlen, [NSString stringWithUTF8String:cap->stop_reason]);
        } else {
            set_err(err, errlen, @"the screen capture started but sent no picture");
        }
        pthread_mutex_unlock(&cap->lock);
        if (!have) {
            capture_teardown(cap);
            return NULL;
        }
        return (__bridge_retained void *)cap;
    }
}

// Changes the size of the frames the stream sends: ScreenCaptureKit scales
// on the GPU. Waits for the first frame at the new size. Returns 0, or -1
// with `err` filled.
int pace_sck_set_size(void *handle, uint32_t width, uint32_t height, char *err, size_t errlen) {
    @autoreleasepool {
        FleetCapture *cap = (__bridge FleetCapture *)handle;
        if (cap->painter) return stand_in_paint(cap, width, height);
        pthread_mutex_lock(&cap->lock);
        cap->config.width = width;
        cap->config.height = height;
        // Fill the frame exactly: the fitted size can differ from the
        // screen's shape by a few pixels, and bars would shift the
        // pointer.
        if (@available(macOS 14.0, *)) cap->config.preservesAspectRatio = NO;
        if (cap->latest) CVPixelBufferRelease(cap->latest);
        cap->latest = NULL;
        cap->dirty = CGRectNull;
        pthread_mutex_unlock(&cap->lock);
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        __block NSError *failure = nil;
        [cap->stream updateConfiguration:cap->config
                       completionHandler:^(NSError *e) {
                         failure = e;
                         dispatch_semaphore_signal(sem);
                       }];
        if (wait_for(sem, 5.0) != 0 || failure) {
            set_err(err, errlen,
                    failure ? failure.localizedDescription : @"the capture did not change size in time");
            return -1;
        }
        uint64_t until = mono_ns() + 3000000000ull;
        pthread_mutex_lock(&cap->lock);
        while (!cap->latest && !cap->stopped) {
            if (cond_wait_until(&cap->cond, &cap->lock, until) != 0) break;
        }
        int have = cap->latest != NULL;
        pthread_mutex_unlock(&cap->lock);
        if (!have) {
            // A still screen may send nothing new: the caller starts a
            // stream at the new size, whose first frame always comes.
            set_err(err, errlen, @"the capture sent no picture at its new size");
            return -2;
        }
        return 0;
    }
}

// Reads the screen at most `fps` times a second from now on. Returns 0, or
// -1 with `err` filled.
int pace_sck_set_rate(void *handle, uint32_t fps, char *err, size_t errlen) {
    @autoreleasepool {
        FleetCapture *cap = (__bridge FleetCapture *)handle;
        if (cap->painter) return 0;
        pthread_mutex_lock(&cap->lock);
        cap->config.minimumFrameInterval = CMTimeMake(1, (int32_t)(fps ? fps : 60));
        pthread_mutex_unlock(&cap->lock);
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        __block NSError *failure = nil;
        [cap->stream updateConfiguration:cap->config
                       completionHandler:^(NSError *e) {
                         failure = e;
                         dispatch_semaphore_signal(sem);
                       }];
        if (wait_for(sem, 2.0) != 0 || failure) {
            set_err(err, errlen,
                    failure ? failure.localizedDescription : @"the capture did not change its rate in time");
            return -1;
        }
        return 0;
    }
}

// Another hold on the capture, for an encoder that reads its frames in
// place (`pace_sck_frame`): the capture's state outlives its stream
// until this hold is let go with `pace_sck_release`.
void *pace_sck_retain(void *handle) {
    FleetCapture *cap = (__bridge FleetCapture *)handle;
    return (__bridge_retained void *)cap;
}

void pace_sck_release(void *handle) {
    @autoreleasepool {
        FleetCapture *cap = (__bridge_transfer FleetCapture *)handle;
        (void)cap;
    }
}

// The newest frame, retained for the caller (`pace_sck_frame_release`),
// or NULL when there is none (between sizes, or the stream was closed).
// For an encoder that reads it in place: nothing is copied.
CVPixelBufferRef pace_sck_frame(void *handle) {
    FleetCapture *cap = (__bridge FleetCapture *)handle;
    pthread_mutex_lock(&cap->lock);
    CVPixelBufferRef frame = cap->latest ? CVPixelBufferRetain(cap->latest) : NULL;
    pthread_mutex_unlock(&cap->lock);
    return frame;
}

void pace_sck_frame_release(CVPixelBufferRef frame) {
    if (frame) CVPixelBufferRelease(frame);
}

// Waits up to `timeout_us` for a frame with changes. Returns 1 when one
// came since the last call that returned 1, 0 when none did, -1 with `err`
// filled when the capture stopped.
int pace_sck_wait(void *handle, int64_t timeout_us, char *err, size_t errlen) {
    FleetCapture *cap = (__bridge FleetCapture *)handle;
    uint64_t until = mono_ns() + (uint64_t)(timeout_us > 0 ? timeout_us : 0) * 1000;
    pthread_mutex_lock(&cap->lock);
    while (!cap->fresh && !cap->stopped && timeout_us > 0) {
        if (cond_wait_until(&cap->cond, &cap->lock, until) != 0) break;
    }
    int result;
    if (cap->stopped) {
        set_err(err, errlen, [NSString stringWithUTF8String:cap->stop_reason]);
        result = -1;
    } else {
        result = cap->fresh;
        cap->fresh = 0;
    }
    pthread_mutex_unlock(&cap->lock);
    return result;
}

// Hands out the newest frame for reading, and what changed in it since the
// last take (`rect`: x, y, width, height, in pixels, clipped to the frame;
// the whole frame when `all` is set). The frame stays locked until the next
// take or close. Without `read`, only what changed is said, and *base is
// NULL: the encoder reads the frame in place (`pace_sck_frame`). Returns
// 1, or 0 when nothing changed.
int pace_sck_take(void *handle, int all, int read, const uint8_t **base, size_t *stride,
                   uint32_t rect[4]) {
    FleetCapture *cap = (__bridge FleetCapture *)handle;
    if (cap->handed_out) {
        CVPixelBufferUnlockBaseAddress(cap->handed_out, kCVPixelBufferLock_ReadOnly);
        CVPixelBufferRelease(cap->handed_out);
        cap->handed_out = NULL;
    }
    pthread_mutex_lock(&cap->lock);
    CVPixelBufferRef frame = cap->latest ? CVPixelBufferRetain(cap->latest) : NULL;
    CGRect changed = cap->dirty;
    cap->dirty = CGRectNull;
    pthread_mutex_unlock(&cap->lock);
    if (!frame) return 0;
    CGRect whole = CGRectMake(0, 0, CVPixelBufferGetWidth(frame), CVPixelBufferGetHeight(frame));
    CGRect out = all ? whole : CGRectIntegral(CGRectIntersection(changed, whole));
    if (CGRectIsNull(out) || CGRectIsEmpty(out) ||
        (read && CVPixelBufferLockBaseAddress(frame, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess)) {
        CVPixelBufferRelease(frame);
        return 0;
    }
    if (read) {
        cap->handed_out = frame;
        *base = CVPixelBufferGetBaseAddress(frame);
        *stride = CVPixelBufferGetBytesPerRow(frame);
    } else {
        CVPixelBufferRelease(frame);
        *base = NULL;
        *stride = 0;
    }
    rect[0] = (uint32_t)out.origin.x;
    rect[1] = (uint32_t)out.origin.y;
    rect[2] = (uint32_t)out.size.width;
    rect[3] = (uint32_t)out.size.height;
    return 1;
}

void pace_sck_close(void *handle) {
    @autoreleasepool {
        FleetCapture *cap = (__bridge_transfer FleetCapture *)handle;
        // Give the frames back first: the stream's pool waits for them.
        if (cap->handed_out) {
            CVPixelBufferUnlockBaseAddress(cap->handed_out, kCVPixelBufferLock_ReadOnly);
            CVPixelBufferRelease(cap->handed_out);
            cap->handed_out = NULL;
        }
        pthread_mutex_lock(&cap->lock);
        if (cap->latest) CVPixelBufferRelease(cap->latest);
        cap->latest = NULL;
        pthread_mutex_unlock(&cap->lock);
        capture_teardown(cap);
        cap = nil;
    }
}

// ---------------------------------------------------------------------------
// Video encoding: VideoToolbox
// ---------------------------------------------------------------------------

struct pace_vt {
    VTCompressionSessionRef session;
    CVPixelBufferRef picture; // the encoder's copy of the screen, BGRA; NULL when it is handed frames
    CMVideoCodecType codec;
    // What the output callback writes, VideoToolbox's thread, and the
    // encoding thread reads, under `lock`: only for the frame `waiting`
    // names (each frame carries its number), so a frame that comes after
    // its wait gave up, or after a refused one, is dropped rather than
    // taken for the next.
    pthread_mutex_t lock;
    pthread_cond_t cond;
    uint64_t sent;    // the number of the last frame handed in
    uint64_t waiting; // the frame whose result is wanted, 0 for none
    int arrived;      // its result is in
    uint8_t *out;     // the last frame, as VideoToolbox wrote it
    size_t out_len, out_cap;
    int keyframe;
    // The last frame's long-term reference token, -1 when it is not one.
    int64_t ltr_token;
    OSStatus status;
    CMFormatDescriptionRef format; // parameter sets, from the last keyframe
    int ltr;                       // long-term references are on
    // Optional properties refused at open (bit 0: MaximizePowerEfficiency=false,
    // bit 1: PixelTransferProperties RealTime=true).
    uint32_t refused;
};

static void vt_store(struct pace_vt *e, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef sample);

static void vt_output(void *refcon, void *frame_refcon, OSStatus status, VTEncodeInfoFlags flags,
                      CMSampleBufferRef sample) {
    struct pace_vt *e = refcon;
    uint64_t number = (uint64_t)(uintptr_t)frame_refcon;
    pthread_mutex_lock(&e->lock);
    if (number != 0 && number == e->waiting && !e->arrived) {
        vt_store(e, status, flags, sample);
        e->arrived = 1;
        pthread_cond_broadcast(&e->cond);
    }
    pthread_mutex_unlock(&e->lock);
}

static void vt_store(struct pace_vt *e, OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef sample) {
    e->status = status;
    e->out_len = 0;
    e->ltr_token = -1;
    if (status != noErr || !sample || (flags & kVTEncodeInfo_FrameDropped)) return;
    int key = 1;
    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sample, false);
    if (attachments && CFArrayGetCount(attachments) > 0) {
        CFDictionaryRef a = CFArrayGetValueAtIndex(attachments, 0);
        CFBooleanRef not_sync = NULL;
        if (CFDictionaryGetValueIfPresent(a, kCMSampleAttachmentKey_NotSync, (const void **)&not_sync) &&
            not_sync && CFBooleanGetValue(not_sync))
            key = 0;
        // A long-term reference: the encoder refers back to it, after a
        // loss, once it is told every viewer has it.
        CFNumberRef token = NULL;
        int64_t value = -1;
        if (CFDictionaryGetValueIfPresent(a, kVTSampleAttachmentKey_RequireLTRAcknowledgementToken,
                                          (const void **)&token) &&
            token && CFNumberGetValue(token, kCFNumberSInt64Type, &value))
            e->ltr_token = value;
    }
    CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sample);
    if (!block) return;
    size_t len = CMBlockBufferGetDataLength(block);
    if (len > e->out_cap) {
        uint8_t *grown = realloc(e->out, len);
        if (!grown) {
            e->status = kCMBlockBufferBlockAllocationFailedErr;
            return;
        }
        e->out = grown;
        e->out_cap = len;
    }
    if (CMBlockBufferCopyDataBytes(block, 0, len, e->out) != kCMBlockBufferNoErr) {
        e->status = kCMBlockBufferBadOffsetParameterErr;
        return;
    }
    e->out_len = len;
    e->keyframe = key;
    if (key) {
        CMFormatDescriptionRef format = CMSampleBufferGetFormatDescription(sample);
        if (format) {
            CFRetain(format);
            if (e->format) CFRelease(e->format);
            e->format = format;
        }
    }
}

void pace_vt_close(struct pace_vt *e) {
    if (!e) return;
    if (e->session) {
        // Every frame handed in is finished, and its output callback has
        // run, before the session and `e`, its callback's context, go.
        VTCompressionSessionCompleteFrames(e->session, kCMTimeInvalid);
        VTCompressionSessionInvalidate(e->session);
        CFRelease(e->session);
    }
    if (e->picture) CVPixelBufferRelease(e->picture);
    if (e->format) CFRelease(e->format);
    pthread_mutex_destroy(&e->lock);
    pthread_cond_destroy(&e->cond);
    free(e->out);
    free(e);
}

// Tags a picture with the stream's own color, so the encoder applies only
// the BT.709 matrix and no transfer conversion, as the other encoders do.
// Whatever else said what its colors are (the capture's sRGB) goes.
static void tag_709(CVPixelBufferRef picture) {
    CVBufferRemoveAttachment(picture, kCVImageBufferCGColorSpaceKey);
    CVBufferRemoveAttachment(picture, kCVImageBufferICCProfileKey);
    CVBufferRemoveAttachment(picture, kCVImageBufferGammaLevelKey);
    CVBufferSetAttachment(picture, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2,
                          kCVAttachmentMode_ShouldPropagate);
    CVBufferSetAttachment(picture, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2,
                          kCVAttachmentMode_ShouldPropagate);
    CVBufferSetAttachment(picture, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                          kCVAttachmentMode_ShouldPropagate);
}

// Opens an encoder: `codec` 0 for H.264, 1 for HEVC; `h264_baseline` makes
// H.264 in Baseline, not High. Low-latency rate
// control, real time, no reordering, BT.709 tags, and for HEVC long-term
// references, which recovery from a loss refers back to
// (pace_vt_encode()). With `hardware_only`, fails rather than encode on
// the CPU. With `handed`, it keeps no picture of its own: each encode is
// handed the capture's frame, of any size (it is scaled to the encoder's).
// NULL with `err` filled on failure.
struct pace_vt *pace_vt_open(int codec, uint32_t width, uint32_t height, uint32_t expected_fps,
                               uint32_t bitrate_kbps, int hardware_only, int handed,
                               int speed_priority, int h264_baseline, char *err, size_t errlen) {
    @autoreleasepool {
        struct pace_vt *e = calloc(1, sizeof *e);
        if (!e) {
            set_err(err, errlen, @"out of memory");
            return NULL;
        }
        e->codec = codec == 1 ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264;
        pthread_mutex_init(&e->lock, NULL);
        pthread_cond_init(&e->cond, NULL);
        NSMutableDictionary *spec = [NSMutableDictionary dictionary];
        spec[(__bridge NSString *)kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = @YES;
        if (hardware_only)
            spec[(__bridge NSString *)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder] = @YES;
        NSDictionary *source = @{
            (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_32BGRA),
            (__bridge NSString *)kCVPixelBufferWidthKey : @(width),
            (__bridge NSString *)kCVPixelBufferHeightKey : @(height),
            (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey : @{},
        };
        OSStatus s = VTCompressionSessionCreate(NULL, (int32_t)width, (int32_t)height, e->codec,
                                                (__bridge CFDictionaryRef)spec,
                                                (__bridge CFDictionaryRef)source, NULL, vt_output, e,
                                                &e->session);
        if (s != noErr) {
            set_status(err, errlen,
                       hardware_only ? "the hardware encoder will not start for this codec and size"
                                     : "VideoToolbox will not start an encoder for this codec and size",
                       s);
            pace_vt_close(e);
            return NULL;
        }
        VTCompressionSessionRef vt = e->session;
        CFStringRef profile = codec == 1        ? kVTProfileLevel_HEVC_Main_AutoLevel
                              : h264_baseline ? kVTProfileLevel_H264_Baseline_AutoLevel
                                              : kVTProfileLevel_H264_High_AutoLevel;
        struct {
            CFStringRef key;
            CFTypeRef value;
        } props[] = {
            {kVTCompressionPropertyKey_RealTime, kCFBooleanTrue},
            {kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse},
            {kVTCompressionPropertyKey_ProfileLevel, profile},
            {kVTCompressionPropertyKey_AverageBitRate, (__bridge CFTypeRef) @((uint64_t)bitrate_kbps * 1000)},
            // Chosen in Rust (videotoolbox.rs, `expected_fps`).
            {kVTCompressionPropertyKey_ExpectedFrameRate, (__bridge CFTypeRef) @(expected_fps)},
            // No keyframes but the ones asked for.
            {kVTCompressionPropertyKey_MaxKeyFrameInterval, (__bridge CFTypeRef) @(INT32_MAX)},
            {kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, (__bridge CFTypeRef) @(0)},
            {kVTCompressionPropertyKey_ColorPrimaries, kCMFormatDescriptionColorPrimaries_ITU_R_709_2},
            {kVTCompressionPropertyKey_TransferFunction, kCMFormatDescriptionTransferFunction_ITU_R_709_2},
            {kVTCompressionPropertyKey_YCbCrMatrix, kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2},
        };
        for (size_t i = 0; i < sizeof props / sizeof props[0]; i++) {
            s = VTSessionSetProperty(vt, props[i].key, props[i].value);
            if (s != noErr && props[i].key != kVTCompressionPropertyKey_MaxKeyFrameInterval &&
                props[i].key != kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration) {
                char what[160];
                snprintf(what, sizeof what, "the encoder refused the setting %s",
                         [(__bridge NSString *)props[i].key UTF8String]);
                set_status(err, errlen, what, s);
                pace_vt_close(e);
                return NULL;
            }
        }
        // Power efficiency off, said outright (with RealTime on, an encoder
        // may already act as though it were: VTCompressionProperties.h), and
        // the conversion from BGRA marked as part of real-time work, so it is
        // given precedence over work that is not. An encoder that refuses
        // either goes on as it did before.
        if (VTSessionSetProperty(vt, kVTCompressionPropertyKey_MaximizePowerEfficiency,
                                 kCFBooleanFalse) != noErr)
            e->refused |= 1u << 0;
        NSDictionary *transfer = @{
            (__bridge NSString *)kVTPixelTransferPropertyKey_RealTime : @YES,
        };
        if (VTSessionSetProperty(vt, kVTCompressionPropertyKey_PixelTransferProperties,
                                 (__bridge CFDictionaryRef)transfer) != noErr)
            e->refused |= 1u << 1;
        // The person's choice of speed (P1) or quality (P3), for an encoder
        // that takes the hint; left alone otherwise. Apple silicon's encoder
        // with low-latency rate control refuses it (-12900) and keeps its
        // own low-latency profile.
        if (@available(macOS 11.0, *)) {
            if (speed_priority != 0) {
                CFBooleanRef v = speed_priority > 0 ? kCFBooleanTrue : kCFBooleanFalse;
                VTSessionSetProperty(vt, kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality,
                                     v);
            }
        }
        // Long-term references, for recovery frames. In H.264 such a frame
        // skips frame numbers, which its SPS is rewritten to allow
        // (videotoolbox.rs); only viewers whose decoder takes it are sent
        // one.
        e->ltr = VTSessionSetProperty(vt, kVTCompressionPropertyKey_EnableLTR, kCFBooleanTrue) == noErr;
        s = VTCompressionSessionPrepareToEncodeFrames(vt);
        if (s != noErr) {
            set_status(err, errlen, "the encoder would not prepare", s);
            pace_vt_close(e);
            return NULL;
        }
        if (handed) return e;
        CVReturn cv = CVPixelBufferCreate(NULL, width, height, kCVPixelFormatType_32BGRA,
                                          (__bridge CFDictionaryRef) @{
                                              (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey : @{}
                                          },
                                          &e->picture);
        if (cv != kCVReturnSuccess) {
            set_status(err, errlen, "cannot make the encoder's picture", cv);
            pace_vt_close(e);
            return NULL;
        }
        tag_709(e->picture);
        return e;
    }
}

// Whether the encoder runs on the media engine rather than the CPU.
int pace_vt_is_hardware(struct pace_vt *e) {
    CFBooleanRef hw = NULL;
    if (VTSessionCopyProperty(e->session, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
                              NULL, &hw) != noErr ||
        !hw)
        return 0;
    int result = CFBooleanGetValue(hw);
    CFRelease(hw);
    return result;
}

// Locks the encoder's picture for writing. Returns 0 on success.
int pace_vt_lock(struct pace_vt *e, uint8_t **base, size_t *stride) {
    if (!e->picture || CVPixelBufferLockBaseAddress(e->picture, 0) != kCVReturnSuccess) return -1;
    *base = CVPixelBufferGetBaseAddress(e->picture);
    *stride = CVPixelBufferGetBytesPerRow(e->picture);
    return 0;
}

void pace_vt_unlock(struct pace_vt *e) { CVPixelBufferUnlockBaseAddress(e->picture, 0); }

// Whether long-term references are on (HEVC).
int pace_vt_ltr(const struct pace_vt *e) { return e->ltr; }

// Bitmask of optional latency properties refused at open.
uint32_t pace_vt_refused(const struct pace_vt *e) { return e->refused; }

// Encodes the picture and waits for the result. Returns 1 with the frame
// (length-prefixed NAL units, valid until the next call) in *out, 0 when
// the encoder dropped the frame, -1 with `err` filled on failure. The
// picture is `frame`, the capture's, when not NULL (the caller keeps it
// until this returns), and the encoder's own otherwise.
// `refresh` makes it a frame that refers only to acknowledged long-term
// references; `acks` (`n_acks` of them) are long-term references every
// viewer now has. *ltr_token is the frame's own long-term reference token,
// or -1.
int pace_vt_encode(struct pace_vt *e, CVPixelBufferRef frame, int force_key, int refresh,
                    const int64_t *acks, size_t n_acks, int64_t pts_us, const uint8_t **out,
                    size_t *out_len, int *keyframe, int64_t *ltr_token, char *err, size_t errlen) {
    @autoreleasepool {
        CVPixelBufferRef picture = frame ? frame : e->picture;
        if (!picture) {
            set_err(err, errlen, @"the encoder was handed no picture");
            return -1;
        }
        // The capture's frame says it is sRGB; it is tagged as the
        // encoder's own picture is, so the colors come out the same.
        if (frame) tag_709(frame);
        NSMutableDictionary *options = nil;
        if (force_key || refresh || n_acks) {
            options = [NSMutableDictionary dictionary];
            if (force_key) options[(__bridge NSString *)kVTEncodeFrameOptionKey_ForceKeyFrame] = @YES;
            if (refresh && e->ltr)
                options[(__bridge NSString *)kVTEncodeFrameOptionKey_ForceLTRRefresh] = @YES;
            if (n_acks && e->ltr) {
                NSMutableArray *tokens = [NSMutableArray arrayWithCapacity:n_acks];
                for (size_t i = 0; i < n_acks; i++) [tokens addObject:@(acks[i])];
                options[(__bridge NSString *)kVTEncodeFrameOptionKey_AcknowledgedLTRTokens] = tokens;
            }
        }
        pthread_mutex_lock(&e->lock);
        uint64_t number = ++e->sent;
        e->waiting = number;
        e->arrived = 0;
        e->out_len = 0;
        e->status = noErr;
        pthread_mutex_unlock(&e->lock);
        CMTime pts = CMTimeMake(pts_us, 1000000);
        OSStatus s = VTCompressionSessionEncodeFrame(e->session, picture, pts, kCMTimeInvalid,
                                                     (__bridge CFDictionaryRef)options,
                                                     (void *)(uintptr_t)number, NULL);
        pthread_mutex_lock(&e->lock);
        if (s != noErr) {
            e->waiting = 0;
            pthread_mutex_unlock(&e->lock);
            set_status(err, errlen, "the encoder refused a frame", s);
            return -1;
        }
        // One frame in, one out: wait for this frame's callback. (Asking
        // the session to complete its frames instead measured no faster.)
        uint64_t until = mono_ns() + 2000000000ull;
        while (!e->arrived) {
            if (cond_wait_until(&e->cond, &e->lock, until) != 0) break;
        }
        int arrived = e->arrived;
        // From here no late callback writes: what it left stays as it is
        // until the next frame.
        e->waiting = 0;
        pthread_mutex_unlock(&e->lock);
        if (!arrived) {
            set_err(err, errlen, @"the encoder did not return a frame within two seconds");
            return -1;
        }
        if (e->status != noErr) {
            set_status(err, errlen, "encoding failed", e->status);
            return -1;
        }
        if (e->out_len == 0) return 0;
        *out = e->out;
        *out_len = e->out_len;
        *keyframe = e->keyframe;
        *ltr_token = e->ltr_token;
        return 1;
    }
}

// Whether it makes a frame at all, tried on a blank picture of its size.
int pace_vt_prove(struct pace_vt *e, uint32_t width, uint32_t height) {
    CVPixelBufferRef blank = NULL;
    if (CVPixelBufferCreate(NULL, width, height, kCVPixelFormatType_32BGRA,
                            (__bridge CFDictionaryRef) @{
                                (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey : @{}
                            },
                            &blank) != kCVReturnSuccess)
        return 0;
    const uint8_t *out;
    size_t len;
    int key;
    int64_t token;
    char err[8];
    int made = pace_vt_encode(e, blank, 1, 0, NULL, 0, 0, &out, &len, &key, &token, err, sizeof err);
    CVPixelBufferRelease(blank);
    return made == 1;
}

// Parameter set `index` (SPS, PPS, and VPS first for HEVC) from the last
// keyframe. Returns the number of sets, or -1 when there is none; fills
// `nal_length` with the size of each NAL unit's length prefix.
int pace_vt_parameter_set(struct pace_vt *e, size_t index, const uint8_t **data, size_t *len,
                           int *nal_length) {
    if (!e->format) return -1;
    size_t count = 0;
    OSStatus s;
    if (e->codec == kCMVideoCodecType_HEVC)
        s = CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(e->format, index, data, len, &count,
                                                               nal_length);
    else
        s = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(e->format, index, data, len, &count,
                                                               nal_length);
    return s == noErr ? (int)count : -1;
}

int pace_vt_set_bitrate(struct pace_vt *e, uint32_t bitrate_kbps) {
    // Called from the capture thread on every change of rate: the number
    // is boxed in this call's own pool, not the thread's, which is only
    // drained when the thread ends.
    @autoreleasepool {
        return VTSessionSetProperty(e->session, kVTCompressionPropertyKey_AverageBitRate,
                                    (__bridge CFTypeRef) @((uint64_t)bitrate_kbps * 1000)) == noErr
                   ? 0
                   : -1;
    }
}

// ---------------------------------------------------------------------------
// The focused element: the Accessibility API
// ---------------------------------------------------------------------------

static void pace_copy_name(CFTypeRef value, char *out, size_t len) {
    out[0] = 0;
    if (value && CFGetTypeID(value) == CFStringGetTypeID()) {
        CFStringGetCString(value, out, (CFIndex)len, kCFStringEncodingUTF8);
    }
}

// The process owning the frontmost ordinary window, or 0. Read from the
// window list, which is current without a run loop.
static pid_t pace_front_pid(void) {
    CFArrayRef windows = CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID);
    if (!windows) return 0;
    pid_t found = 0;
    for (CFIndex i = 0; i < CFArrayGetCount(windows) && !found; i++) {
        CFDictionaryRef window = CFArrayGetValueAtIndex(windows, i);
        CFNumberRef layer = CFDictionaryGetValue(window, kCGWindowLayer);
        CFNumberRef owner = CFDictionaryGetValue(window, kCGWindowOwnerPID);
        int level = -1, pid = 0;
        if (layer) CFNumberGetValue(layer, kCFNumberIntType, &level);
        if (owner) CFNumberGetValue(owner, kCFNumberIntType, &pid);
        if (level == 0 && pid > 0) found = pid;
    }
    CFRelease(windows);
    return found;
}

// Reads the focused element: its role and subrole, whether its value can
// be set, an identity, and in global points the caret, or else its box.
// Returns 1 with those filled, 0 when nothing has the focus, -1 without
// the Accessibility permission.
int pace_focus_read(char *role, size_t role_len, char *subrole, size_t subrole_len, int *settable,
                     double *rect, int *has_rect, uint64_t *id) {
    if (!AXIsProcessTrusted()) return -1;
    *has_rect = 0;
    AXUIElementRef system = AXUIElementCreateSystemWide();
    if (!system) return 0;
    // An application that has stopped answering costs one reading.
    AXUIElementSetMessagingTimeout(system, 0.2f);
    CFTypeRef focused = NULL;
    AXError err = AXUIElementCopyAttributeValue(system, kAXFocusedUIElementAttribute, &focused);
    CFRelease(system);
    if (err == kAXErrorAPIDisabled) return -1;
    // The system-wide element does not answer for every application, nor
    // for a process with no window server connection of its own: ask the
    // application that owns the frontmost window.
    if (err != kAXErrorSuccess || !focused) {
        focused = NULL;
        pid_t pid = pace_front_pid();
        if (pid <= 0) return 0;
        AXUIElementRef owner = AXUIElementCreateApplication(pid);
        if (!owner) return 0;
        AXUIElementSetMessagingTimeout(owner, 0.2f);
        err = AXUIElementCopyAttributeValue(owner, kAXFocusedUIElementAttribute, &focused);
        CFRelease(owner);
        if (err == kAXErrorAPIDisabled) return -1;
        if (err != kAXErrorSuccess || !focused) return 0;
    }
    AXUIElementRef element = (AXUIElementRef)focused;
    AXUIElementSetMessagingTimeout(element, 0.2f);

    CFTypeRef value = NULL;
    AXUIElementCopyAttributeValue(element, kAXRoleAttribute, &value);
    pace_copy_name(value, role, role_len);
    if (value) CFRelease(value);
    value = NULL;
    AXUIElementCopyAttributeValue(element, kAXSubroleAttribute, &value);
    pace_copy_name(value, subrole, subrole_len);
    if (value) CFRelease(value);

    Boolean can_set = false;
    AXUIElementIsAttributeSettable(element, kAXValueAttribute, &can_set);
    *settable = can_set ? 1 : 0;
    *id = (uint64_t)CFHash(element);

    CFTypeRef range = NULL;
    if (AXUIElementCopyAttributeValue(element, kAXSelectedTextRangeAttribute, &range) ==
            kAXErrorSuccess && range) {
        CFTypeRef bounds = NULL;
        CGRect r;
        if (AXUIElementCopyParameterizedAttributeValue(
                element, kAXBoundsForRangeParameterizedAttribute, range, &bounds) ==
                kAXErrorSuccess && bounds) {
            if (AXValueGetValue(bounds, kAXValueTypeCGRect, &r) && r.size.height > 0) {
                rect[0] = r.origin.x;
                rect[1] = r.origin.y;
                rect[2] = r.size.width > 1 ? r.size.width : 1;
                rect[3] = r.size.height;
                *has_rect = 1;
            }
            CFRelease(bounds);
        }
        CFRelease(range);
    }
    if (!*has_rect) {
        CFTypeRef position = NULL, size = NULL;
        CGPoint p;
        CGSize z;
        if (AXUIElementCopyAttributeValue(element, kAXPositionAttribute, &position) ==
                kAXErrorSuccess && position &&
            AXUIElementCopyAttributeValue(element, kAXSizeAttribute, &size) == kAXErrorSuccess &&
            size && AXValueGetValue(position, kAXValueTypeCGPoint, &p) &&
            AXValueGetValue(size, kAXValueTypeCGSize, &z)) {
            rect[0] = p.x;
            rect[1] = p.y;
            rect[2] = z.width;
            rect[3] = z.height;
            *has_rect = 1;
        }
        if (position) CFRelease(position);
        if (size) CFRelease(size);
    }
    CFRelease(focused);
    return 1;
}

// ---------------------------------------------------------------------------
// The pointer's image: AppKit
// ---------------------------------------------------------------------------

// Draws the system's current cursor at `scale` pixels per point into
// `rgba` (premultiplied, `max_side` pixels square at most). Returns 1 with
// the size and hot spot filled, 0 when there is no cursor to read.
int pace_cursor_current(double scale, uint8_t *rgba, uint32_t max_side, uint32_t *width,
                         uint32_t *height, uint32_t *hot_x, uint32_t *hot_y) {
    @autoreleasepool {
        NSCursor *cursor = [NSCursor currentSystemCursor];
        if (!cursor) return 0;
        NSImage *image = cursor.image;
        NSSize size = image.size;
        if (size.width <= 0 || size.height <= 0) return 0;
        uint32_t w = (uint32_t)ceil(size.width * scale), h = (uint32_t)ceil(size.height * scale);
        if (w == 0 || h == 0 || w > max_side || h > max_side) return 0;
        // The image's best picture for this many pixels, drawn with
        // CoreGraphics alone: this runs on the pointer's own thread, and
        // AppKit's drawing (a graphics context made current) belongs to the
        // main thread.
        NSRect proposed = NSMakeRect(0, 0, w, h);
        CGImageRef picture = [image CGImageForProposedRect:&proposed context:nil hints:nil];
        if (!picture) return 0;
        memset(rgba, 0, (size_t)w * h * 4);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef ctx = CGBitmapContextCreate(rgba, w, h, 8, (size_t)w * 4, space,
                                                 kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(space);
        if (!ctx) return 0;
        CGContextSetBlendMode(ctx, kCGBlendModeCopy);
        CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
        CGContextDrawImage(ctx, CGRectMake(0, 0, w, h), picture);
        CGContextRelease(ctx);
        NSPoint hot = cursor.hotSpot; // from the image's top left, in points
        *width = w;
        *height = h;
        *hot_x = (uint32_t)fmin(fmax(round(hot.x * scale), 0), w - 1);
        *hot_y = (uint32_t)fmin(fmax(round(hot.y * scale), 0), h - 1);
        return 1;
    }
}

// The double-click interval the user set, in seconds.
double pace_double_click_interval(void) { return [NSEvent doubleClickInterval]; }

// The display's name as System Settings shows it ("LG UltraFine",
// "Built-in Retina Display"), into `out`. Returns 0 when macOS does not
// know the display.
int pace_mac_display_name(uint32_t display_id, char *out, size_t len) {
    @autoreleasepool {
        if (!out || len == 0) return 0;
        out[0] = 0;
        for (NSScreen *screen in [NSScreen screens]) {
            NSNumber *number = screen.deviceDescription[@"NSScreenNumber"];
            if (number.unsignedIntValue != display_id) continue;
            NSString *name = nil;
            if (@available(macOS 10.15, *)) name = screen.localizedName;
            if (!name.length) return 0;
            snprintf(out, len, "%s", name.UTF8String ? name.UTF8String : "");
            return out[0] != 0;
        }
        return 0;
    }
}

// Whether this Mac's lid is closed: 1 closed, 0 open, -1 when it has no
// lid or macOS does not say.
int pace_mac_lid_closed(void) {
    io_service_t power =
        IOServiceGetMatchingService(MACH_PORT_NULL, IOServiceMatching("IOPMrootDomain"));
    if (!power) return -1;
    CFTypeRef state =
        IORegistryEntryCreateCFProperty(power, CFSTR("AppleClamshellState"), kCFAllocatorDefault, 0);
    IOObjectRelease(power);
    if (!state) return -1;
    int closed = -1;
    if (CFGetTypeID(state) == CFBooleanGetTypeID()) closed = CFBooleanGetValue(state) ? 1 : 0;
    CFRelease(state);
    return closed;
}

// Asks macOS for one permission the host needs (1 Screen Recording,
// 2 Accessibility): the system's own prompt, which leads to its switch in
// System Settings.
void pace_mac_ask_permission(int which) {
    @autoreleasepool {
        if (which == 1) {
            CGRequestScreenCaptureAccess();
        } else if (which == 2) {
            NSDictionary *options = @{(__bridge NSString *)kAXTrustedCheckOptionPrompt : @YES};
            AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)options);
        }
    }
}

// ---------------------------------------------------------------------------
// The display's sleep (src/awake/macos.rs)
// ---------------------------------------------------------------------------

// Declares that a person is here, which lights a sleeping display. `id` is
// the declaration's number from the call before, or 0, and is updated.
void pace_awake_declare(uint32_t *id) {
    IOPMAssertionID assertion = *id;
    if (IOPMAssertionDeclareUserActivity(CFSTR("Pace Remote: someone opened this Mac's screen"),
                                         kIOPMUserActiveLocal, &assertion) == kIOReturnSuccess)
        *id = assertion;
}

// Holds the display awake until the assertion is released or the process
// ends. Returns the assertion's number, or 0.
uint32_t pace_awake_hold(void) {
    IOPMAssertionID assertion = kIOPMNullAssertionID;
    IOReturn made = IOPMAssertionCreateWithName(
        kIOPMAssertionTypePreventUserIdleDisplaySleep, kIOPMAssertionLevelOn,
        CFSTR("Pace Remote: someone is viewing this Mac's screen"), &assertion);
    return made == kIOReturnSuccess ? assertion : 0;
}

void pace_awake_release(uint32_t id) { IOPMAssertionRelease(id); }

int pace_awake_display_asleep(void) { return CGDisplayIsAsleep(CGMainDisplayID()) ? 1 : 0; }

int pace_awake_saver_running(void) {
    @autoreleasepool {
        return [NSRunningApplication
                   runningApplicationsWithBundleIdentifier:@"com.apple.ScreenSaver.Engine"]
                       .count > 0;
    }
}

// Moves the pointer a point and back, which ends a screen saver.
void pace_awake_nudge(void) {
    CGEventRef now = CGEventCreate(NULL);
    if (!now) return;
    CGPoint at = CGEventGetLocation(now);
    CFRelease(now);
    CGPoint points[] = {CGPointMake(at.x + 1, at.y), at};
    for (int i = 0; i < 2; i++) {
        CGEventRef move =
            CGEventCreateMouseEvent(NULL, kCGEventMouseMoved, points[i], kCGMouseButtonLeft);
        if (!move) return;
        CGEventPost(kCGHIDEventTap, move);
        CFRelease(move);
    }
}

// ---------------------------------------------------------------------------
// The clipboard: AppKit's general pasteboard
// ---------------------------------------------------------------------------

// The general pasteboard's change count, which moves whenever any program
// puts something on it. Reading it never asks the user.
int64_t pace_pb_change_count(void) {
    @autoreleasepool {
        return (int64_t)[NSPasteboard generalPasteboard].changeCount;
    }
}

// What macOS does when this program reads the general pasteboard without
// the user pasting (macOS 15.4 and later): 0 not asked yet (the first read
// asks), 1 ask every time, 2 always allow, 3 always deny. Earlier systems
// never ask: 2.
int pace_pb_access_behavior(void) {
    @autoreleasepool {
        if (@available(macOS 15.4, *)) return (int)[NSPasteboard generalPasteboard].accessBehavior;
        return 2;
    }
}

static int copy_out(NSData *data, uint8_t **out, size_t *len) {
    if (!data.length) return 0;
    *out = malloc(data.length);
    if (!*out) return 0;
    memcpy(*out, data.bytes, data.length);
    *len = data.length;
    return 1;
}

// Reads the general pasteboard's text (UTF-8) and image, decoding
// nothing: the image as PNG when it is there, else as the TIFF many Mac
// programs copy alone, for Rust to judge by its size before anything
// decodes it (`pace_image_size`, `pace_image_convert`). Each buffer
// found is malloc'd for the caller to free with `pace_pb_free`; a PNG
// over `max_png` bytes or a TIFF over `max_tiff` is left out, and its
// size put in `over` (0 when nothing was).
void pace_pb_read(uint8_t **text, size_t *text_len, uint8_t **png, size_t *png_len, uint8_t **tiff,
                   size_t *tiff_len, size_t max_png, size_t max_tiff, size_t *over) {
    @autoreleasepool {
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        *text = *png = *tiff = NULL;
        *text_len = *png_len = *tiff_len = 0;
        *over = 0;
        NSString *string = [pb stringForType:NSPasteboardTypeString];
        if (string) copy_out([string dataUsingEncoding:NSUTF8StringEncoding], text, text_len);
        NSData *image = [pb dataForType:NSPasteboardTypePNG];
        if (image.length && image.length <= max_png) {
            copy_out(image, png, png_len);
            return;
        }
        if (image.length) *over = image.length;
        NSData *other = [pb dataForType:NSPasteboardTypeTIFF];
        if (other.length && other.length <= max_tiff) {
            copy_out(other, tiff, tiff_len);
        } else if (other.length && !*over) {
            *over = other.length;
        }
    }
}

void pace_pb_free(uint8_t *buffer) { free(buffer); }

// The pixel size an image file (PNG or TIFF) declares, read from its
// header with ImageIO, which does not decode the picture for this.
// Returns 0 when ImageIO does not know the data.
int pace_image_size(const uint8_t *data, size_t len, uint32_t *width, uint32_t *height) {
    @autoreleasepool {
        CFDataRef bytes = CFDataCreateWithBytesNoCopy(NULL, data, (CFIndex)len, kCFAllocatorNull);
        CGImageSourceRef source = bytes ? CGImageSourceCreateWithData(bytes, NULL) : NULL;
        if (bytes) CFRelease(bytes);
        if (!source) return 0;
        NSDictionary *props =
            CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source, 0, NULL));
        CFRelease(source);
        NSNumber *w = props[(__bridge NSString *)kCGImagePropertyPixelWidth];
        NSNumber *h = props[(__bridge NSString *)kCGImagePropertyPixelHeight];
        if (!w || !h) return 0;
        *width = w.unsignedIntValue;
        *height = h.unsignedIntValue;
        return 1;
    }
}

// Decodes an image (PNG or TIFF) and writes it as PNG (`to_png` 1) or
// TIFF (0) into a malloc'd buffer for `pace_pb_free`. Rust has checked
// its declared size first. Returns 0 when it cannot.
int pace_image_convert(const uint8_t *data, size_t len, int to_png, uint8_t **out, size_t *out_len) {
    @autoreleasepool {
        *out = NULL;
        *out_len = 0;
        NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:[NSData dataWithBytesNoCopy:(void *)data
                                                                                       length:len
                                                                                 freeWhenDone:NO]];
        if (!rep) return 0;
        NSData *converted = to_png ? [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}]
                                   : rep.TIFFRepresentation;
        return copy_out(converted, out, out_len);
    }
}

// Replaces the general pasteboard's content with `text` (UTF-8), `png`
// and `tiff`, each of which may be NULL; nothing is decoded here. Returns
// the new change count, or -1 when AppKit refused.
int64_t pace_pb_write(const uint8_t *text, size_t text_len, const uint8_t *png, size_t png_len,
                       const uint8_t *tiff, size_t tiff_len) {
    @autoreleasepool {
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        BOOL ok = YES;
        if (text) {
            NSString *string = [[NSString alloc] initWithBytes:text length:text_len encoding:NSUTF8StringEncoding];
            ok = string && [pb setString:string forType:NSPasteboardTypeString];
        }
        if (ok && png) ok = [pb setData:[NSData dataWithBytes:png length:png_len] forType:NSPasteboardTypePNG];
        if (ok && tiff) [pb setData:[NSData dataWithBytes:tiff length:tiff_len] forType:NSPasteboardTypeTIFF];
        return ok ? (int64_t)pb.changeCount : -1;
    }
}

// ---------------------------------------------------------------------------
// Sound: ScreenCaptureKit's system audio
// ---------------------------------------------------------------------------

// Hands over each block of captured samples: `buffer_count` pointers, one
// per channel (`interleaved` 0) or one to interleaved samples
// (`interleaved` 1), each `sizes[i]` bytes long, 32-bit float when
// `is_float`, and the host time of its first sample in nanoseconds (the
// clock of `pace_host_time_ns`). Called on the stream's queue, with the
// stream's lock held, and never after the stream is detached.
typedef void (*pace_audio_fn)(void *ctx, const float *const *buffers, const uint32_t *sizes,
                               uint32_t buffer_count, uint32_t channels, uint32_t interleaved,
                               uint32_t is_float, uint32_t frames, double rate, uint64_t host_ns);

@interface FleetAudio : NSObject <SCStreamOutput, SCStreamDelegate> {
  @public
    SCStream *stream;
    dispatch_queue_t queue;
    pthread_mutex_t lock;
    // Where blocks go, while attached; both NULL once detached. Read and
    // cleared only with `lock` held, and a block is handed over with it
    // held, so once `detach` returns Rust's `ctx` is never touched again.
    void *ctx;
    pace_audio_fn fn;
    int stopped;
    char stop_reason[256];
}
@end

@implementation FleetAudio

- (instancetype)init {
    if ((self = [super init])) pthread_mutex_init(&lock, NULL);
    return self;
}

- (void)dealloc {
    pthread_mutex_destroy(&lock);
}

- (void)detach {
    pthread_mutex_lock(&lock);
    fn = NULL;
    ctx = NULL;
    pthread_mutex_unlock(&lock);
}

- (void)stream:(SCStream *)s didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if (type != SCStreamOutputTypeAudio || !CMSampleBufferDataIsReady(sample)) return;
    CMFormatDescriptionRef format = CMSampleBufferGetFormatDescription(sample);
    const AudioStreamBasicDescription *asbd = format ? CMAudioFormatDescriptionGetStreamBasicDescription(format) : NULL;
    if (!asbd) return;
    CMItemCount frames = CMSampleBufferGetNumSamples(sample);
    size_t needed = 0;
    CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(sample, &needed, NULL, 0, NULL, NULL, 0, NULL);
    // An AudioBufferList for up to 16 buffers, aligned as the struct is.
    _Alignas(AudioBufferList) char storage[sizeof(AudioBufferList) + 15 * sizeof(AudioBuffer)];
    if (needed == 0 || needed > sizeof storage) return;
    AudioBufferList *list = (AudioBufferList *)storage;
    CMBlockBufferRef block = NULL;
    if (CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sample, NULL, list, needed, NULL, NULL, kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            &block) != noErr)
        return;
    const float *buffers[16];
    uint32_t sizes[16];
    uint32_t count = list->mNumberBuffers < 16 ? list->mNumberBuffers : 16;
    for (uint32_t i = 0; i < count; i++) {
        buffers[i] = (const float *)list->mBuffers[i].mData;
        sizes[i] = buffers[i] ? list->mBuffers[i].mDataByteSize : 0;
    }
    CMTime pts = CMSampleBufferGetPresentationTimeStamp(sample);
    uint64_t host_ns = CMTIME_IS_VALID(pts) ? (uint64_t)(CMTimeGetSeconds(pts) * 1e9) : 0;
    uint32_t interleaved = (asbd->mFormatFlags & kAudioFormatFlagIsNonInterleaved) ? 0 : 1;
    uint32_t is_float = (asbd->mFormatFlags & kAudioFormatFlagIsFloat) && asbd->mBitsPerChannel == 32;
    pthread_mutex_lock(&lock);
    if (fn)
        fn(ctx, buffers, sizes, count, asbd->mChannelsPerFrame, interleaved, is_float, (uint32_t)frames,
           asbd->mSampleRate, host_ns);
    pthread_mutex_unlock(&lock);
    if (block) CFRelease(block);
}

- (void)stream:(SCStream *)s didStopWithError:(NSError *)error {
    pthread_mutex_lock(&lock);
    stopped = 1;
    snprintf(stop_reason, sizeof stop_reason, "%s",
             error.localizedDescription.UTF8String ? error.localizedDescription.UTF8String
                                                   : "the sound capture stopped");
    pthread_mutex_unlock(&lock);
}

@end

// Now on the host clock that sample timestamps use, in nanoseconds.
uint64_t pace_host_time_ns(void) {
    return (uint64_t)(CMTimeGetSeconds(CMClockGetTime(CMClockGetHostTimeClock())) * 1e9);
}

// Takes a sound stream down on every way out, a failed start included:
// detaches Rust's callback first (after which nothing calls it, whatever
// the stream does later), removes the output, asks the stream to stop and
// waits for that, and waits out the queue. A start that completes after
// this, late, starts a stream with no output that hands nothing to anyone.
static void audio_teardown(FleetAudio *audio) {
    [audio detach];
    if (@available(macOS 13.0, *)) [audio->stream removeStreamOutput:audio type:SCStreamOutputTypeAudio error:nil];
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [audio->stream stopCaptureWithCompletionHandler:^(NSError *e) {
      (void)e;
      dispatch_semaphore_signal(sem);
    }];
    wait_for(sem, 3.0);
    // Blocks already queued run (and find no callback) before this returns.
    dispatch_sync(audio->queue, ^{
                  });
    audio->stream = nil;
}

// Starts capturing what the Mac plays, all programs but this one, at
// `rate` Hz in `channels` channels, and calls `fn` with each block from a
// queue of its own; waits at most `start_ms` for the capture to start.
// With `start` 0 the stream is set up without capturing anything (for
// `doctor`). ScreenCaptureKit captures sound only beside a display, so the
// stream also has the main display at the smallest size and rate, whose
// frames nobody receives. Returns the stream for `pace_sck_audio_close`,
// or NULL with `err` filled; after NULL nothing calls `fn` or reads `ctx`.
void *pace_sck_audio_open(void *ctx, pace_audio_fn fn, uint32_t rate, uint32_t channels, int start,
                           uint32_t start_ms, char *err, size_t errlen) {
    @autoreleasepool {
        if (@available(macOS 13.0, *)) {
        } else {
            set_err(err, errlen, @"capturing sound needs macOS 13 or later");
            return NULL;
        }
        dispatch_semaphore_t listed = dispatch_semaphore_create(0);
        __block SCShareableContent *content = nil;
        __block NSError *failure = nil;
        [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                                   onScreenWindowsOnly:YES
                                                     completionHandler:^(SCShareableContent *c, NSError *e) {
                                                       content = c;
                                                       failure = e;
                                                       dispatch_semaphore_signal(listed);
                                                     }];
        if (wait_for(listed, 10.0) != 0) {
            set_err(err, errlen, @"macOS did not list the displays in time");
            return NULL;
        }
        if (!content) {
            set_err(err, errlen, failure ? failure.localizedDescription : @"macOS would not list the displays");
            return NULL;
        }
        SCDisplay *display = nil;
        for (SCDisplay *d in content.displays)
            if (d.displayID == CGMainDisplayID()) display = d;
        if (!display) display = content.displays.firstObject;
        if (!display) {
            set_err(err, errlen, @"no display is available, which macOS needs to capture sound (is the screen locked?)");
            return NULL;
        }
        SCStreamConfiguration *config = [[SCStreamConfiguration alloc] init];
        config.width = 64;
        config.height = 64;
        config.minimumFrameInterval = CMTimeMake(1, 1);
        config.queueDepth = 3;
        config.showsCursor = NO;
        if (@available(macOS 13.0, *)) {
            config.capturesAudio = YES;
            config.sampleRate = rate;
            config.channelCount = channels;
            config.excludesCurrentProcessAudio = YES;
        }
        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
        FleetAudio *audio = [[FleetAudio alloc] init];
        audio->queue = dispatch_queue_create("paceremote.sound", DISPATCH_QUEUE_SERIAL);
        audio->stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:audio];
        NSError *added = nil;
        BOOL ok = NO;
        // Nothing is attached until the output is in place: a failure here
        // leaves no callback to clear.
        if (@available(macOS 13.0, *))
            ok = [audio->stream addStreamOutput:audio
                                           type:SCStreamOutputTypeAudio
                             sampleHandlerQueue:audio->queue
                                          error:&added];
        if (!ok) {
            set_err(err, errlen, added ? added.localizedDescription : @"cannot receive sound");
            audio->stream = nil;
            return NULL;
        }
        pthread_mutex_lock(&audio->lock);
        audio->ctx = ctx;
        audio->fn = fn;
        pthread_mutex_unlock(&audio->lock);
        if (!start) return (__bridge_retained void *)audio;
        dispatch_semaphore_t started = dispatch_semaphore_create(0);
        __block NSError *start_error = nil;
        [audio->stream startCaptureWithCompletionHandler:^(NSError *e) {
          start_error = e;
          dispatch_semaphore_signal(started);
        }];
        if (wait_for(started, start_ms / 1000.0) != 0) {
            set_err(err, errlen,
                    [NSString stringWithFormat:@"the sound capture did not start within %.1f s", start_ms / 1000.0]);
            audio_teardown(audio);
            return NULL;
        }
        if (start_error) {
            set_err(err, errlen, start_error.localizedDescription);
            audio_teardown(audio);
            return NULL;
        }
        return (__bridge_retained void *)audio;
    }
}

// Whether the capture stopped by itself, with the reason in `err`.
int pace_sck_audio_stopped(void *handle, char *err, size_t errlen) {
    FleetAudio *audio = (__bridge FleetAudio *)handle;
    pthread_mutex_lock(&audio->lock);
    int stopped = audio->stopped;
    if (stopped) set_err(err, errlen, [NSString stringWithUTF8String:audio->stop_reason]);
    pthread_mutex_unlock(&audio->lock);
    return stopped;
}

// Stops the capture (or a stream set up and never started), and releases
// it. After this `fn` is not called again and `ctx` is not read.
void pace_sck_audio_close(void *handle) {
    @autoreleasepool {
        FleetAudio *audio = (__bridge_transfer FleetAudio *)handle;
        audio_teardown(audio);
    }
}

// How many times the Mac's sound server (`coreaudiod`) has started again
// since this process first asked. ScreenCaptureKit's sound goes quiet for
// good when it does (as `pace share microphone on` makes it), without
// saying the stream stopped, so the host asks this to know when to capture
// anew. The first call starts listening, on a queue of Core Audio's.
static _Atomic uint32_t audio_server_restarts;

uint32_t pace_audio_server_restarts(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
      AudioObjectPropertyAddress address = {kAudioHardwarePropertyServiceRestarted,
                                            kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
      AudioObjectAddPropertyListenerBlock(
          kAudioObjectSystemObject, &address, dispatch_get_global_queue(QOS_CLASS_UTILITY, 0),
          ^(UInt32 count, const AudioObjectPropertyAddress *addresses) {
            (void)count, (void)addresses;
            audio_server_restarts++;
          });
    });
    return audio_server_restarts;
}

// ---------------------------------------------------------------------------
// Game controllers: IOKit's virtual HID devices
// ---------------------------------------------------------------------------

// What a program asks of a virtual device: a report read from it, or one
// written to it. Each returns an IOReturn (0 for success). `get` fills
// `report`, which has room for `*len` bytes, and sets `*len`.
typedef int32_t (*pace_hid_get_fn)(void *user, uint32_t type, uint32_t report_id, uint8_t *report, long *len);
typedef int32_t (*pace_hid_set_fn)(void *user, uint32_t type, uint32_t report_id, const uint8_t *report, long len);

// One virtual device, and the queue its requests arrive on when it hears
// any.
@interface PaceHid : NSObject {
  @public
    IOHIDUserDeviceRef device;
    dispatch_queue_t queue;
    dispatch_semaphore_t cancelled;
}
@end
@implementation PaceHid
@end

// Whether this program's signature carries Apple's entitlement for making
// virtual HID devices, "com.apple.developer.hid.virtual.device". The
// kernel asks the same question when a device is made
// (IOHIDResourceDeviceUserClient::initWithTask), of every program, root's
// included.
int pace_hid_entitled(void) {
    SecTaskRef task = SecTaskCreateFromSelf(kCFAllocatorDefault);
    if (!task) return 0;
    CFTypeRef value = SecTaskCopyValueForEntitlement(task, CFSTR("com.apple.developer.hid.virtual.device"), NULL);
    int yes = value && CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue((CFBooleanRef)value);
    if (value) CFRelease(value);
    CFRelease(task);
    return yes;
}

// Creates a virtual HID device with this report descriptor and identity,
// which games see as a controller plugged in. macOS allows it only to a
// program signed with the entitlement above, which Apple grants through a
// provisioning profile; without it this returns NULL with `err` filled.
// With `get` or `set`, what programs read from the device and write to it
// (feature and output reports) arrives there, on a queue of the device's
// own, until `pace_hid_destroy` returns. macOS names the device's
// transport "Virtual" whatever is asked for here. `mark` is a property
// published on the device with the value true.
void *pace_hid_create(const uint8_t *descriptor, size_t len, const char *name, const char *maker,
                       const char *serial, const char *mark, uint32_t vendor, uint32_t product, uint32_t version,
                       pace_hid_get_fn get, pace_hid_set_fn set, void *user, char *err, size_t errlen) {
    @autoreleasepool {
        NSDictionary *properties = @{
            @kIOHIDReportDescriptorKey : [NSData dataWithBytes:descriptor length:len],
            @kIOHIDProductKey : [NSString stringWithUTF8String:name],
            @kIOHIDManufacturerKey : [NSString stringWithUTF8String:maker],
            @kIOHIDVendorIDKey : @(vendor),
            @kIOHIDProductIDKey : @(product),
            @kIOHIDVersionNumberKey : @(version),
            @kIOHIDSerialNumberKey : [NSString stringWithUTF8String:serial],
            @kIOHIDTransportKey : @"Virtual",
            // Published on the device, where a viewer on this Mac reads it.
            [NSString stringWithUTF8String:mark] : @YES,
        };
        IOHIDUserDeviceRef device =
            IOHIDUserDeviceCreateWithProperties(kCFAllocatorDefault, (__bridge CFDictionaryRef)properties, 0);
        if (!device) {
            set_err(err, errlen,
                    pace_hid_entitled()
                        ? @"macOS refused to create a virtual controller, though this program is signed with "
                          @"Apple's virtual HID device entitlement"
                        : @"macOS refused to create a virtual controller: this program is not signed with "
                          @"Apple's virtual HID device entitlement (com.apple.developer.hid.virtual.device)");
            return NULL;
        }
        PaceHid *hid = [PaceHid new];
        hid->device = device;
        if (get || set) {
            hid->queue = dispatch_queue_create("com.paceremote.host.controller", DISPATCH_QUEUE_SERIAL);
            hid->cancelled = dispatch_semaphore_create(0);
            if (get) {
                IOHIDUserDeviceRegisterGetReportBlock(
                    device, ^IOReturn(IOHIDReportType type, uint32_t reportID, uint8_t *report, CFIndex *reportLength) {
                      long n = (long)*reportLength;
                      int32_t result = get(user, (uint32_t)type, reportID, report, &n);
                      *reportLength = (CFIndex)n;
                      return (IOReturn)result;
                    });
            }
            if (set) {
                IOHIDUserDeviceRegisterSetReportBlock(
                    device, ^IOReturn(IOHIDReportType type, uint32_t reportID, const uint8_t *report, CFIndex reportLength) {
                      return (IOReturn)set(user, (uint32_t)type, reportID, report, (long)reportLength);
                    });
            }
            dispatch_semaphore_t done = hid->cancelled;
            IOHIDUserDeviceSetCancelHandler(device, ^{
              dispatch_semaphore_signal(done);
            });
            IOHIDUserDeviceSetDispatchQueue(device, hid->queue);
            IOHIDUserDeviceActivate(device);
        }
        return (__bridge_retained void *)hid;
    }
}

// Sends one input report. Returns 0, or the IOReturn macOS gave.
int pace_hid_send(void *handle, const uint8_t *report, size_t len) {
    PaceHid *hid = (__bridge PaceHid *)handle;
    return IOHIDUserDeviceHandleReportWithTimeStamp(hid->device, mach_absolute_time(), report, (CFIndex)len);
}

// Unplugs the device. Returns 0 once nothing will call `get` or `set`
// again, so what `user` points to may go; otherwise the device's queue did
// not stop in two seconds, and `user` must be left alive.
int pace_hid_destroy(void *handle) {
    @autoreleasepool {
        PaceHid *hid = (__bridge_transfer PaceHid *)handle;
        if (hid->queue) {
            // The device may be released only after its cancel handler ran.
            IOHIDUserDeviceCancel(hid->device);
            if (dispatch_semaphore_wait(hid->cancelled, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)) != 0) {
                return 1; // left alone: releasing it now could race its queue
            }
        }
        CFRelease(hid->device);
        return 0;
    }
}

// ----- A display made for a viewer, and the privacy screen -----
//
// CoreGraphics can make a display that exists only in software: the
// window server lays the desktop out on it like on any monitor, and
// ScreenCaptureKit reads it. The classes are in the framework and not in
// its headers, so what the host calls of them is declared here, as
// protocols, and the classes are looked up by name: on a macOS without
// them the host says so instead of failing to start.

@protocol FleetVirtualDisplayMode <NSObject>
- (instancetype)initWithWidth:(unsigned int)width height:(unsigned int)height refreshRate:(double)rate;
@end

@protocol FleetVirtualDisplaySettings <NSObject>
@property(nonatomic) unsigned int hiDPI;
@property(nonatomic, strong) NSArray *modes;
@end

@protocol FleetVirtualDisplayDescriptor <NSObject>
- (void)setDispatchQueue:(dispatch_queue_t)queue;
@property(nonatomic, strong) NSString *name;
@property(nonatomic) unsigned int maxPixelsWide;
@property(nonatomic) unsigned int maxPixelsHigh;
@property(nonatomic) CGSize sizeInMillimeters;
@property(nonatomic) unsigned int productID;
@property(nonatomic) unsigned int vendorID;
@property(nonatomic) unsigned int serialNum;
@end

@protocol FleetVirtualDisplay <NSObject>
- (instancetype)initWithDescriptor:(id)descriptor;
- (BOOL)applySettings:(id)settings;
@property(nonatomic, readonly) unsigned int displayID;
@end

// Whether this macOS has the classes a made display needs.
int pace_vd_available(void) {
    return NSClassFromString(@"CGVirtualDisplay") && NSClassFromString(@"CGVirtualDisplayDescriptor") &&
           NSClassFromString(@"CGVirtualDisplaySettings") && NSClassFromString(@"CGVirtualDisplayMode");
}

// Makes a display of `width` by `height` pixels. With `hidpi` it is a
// Retina display: the desktop is laid out at half that in points, each
// drawn with four pixels. Returns the display, to hand back to
// `pace_vd_destroy`, and its ID in `display_id`; NULL with `err` filled
// when macOS would not make it. `serial` is the display's serial number,
// part of what macOS knows it by.
void *pace_vd_create(uint32_t width, uint32_t height, int hidpi, uint32_t serial, const char *name,
                      uint32_t *display_id, char *err, size_t errlen) {
    @autoreleasepool {
        if (!pace_vd_available()) {
            set_err(err, errlen, @"this macOS has no virtual displays");
            return NULL;
        }
        id<FleetVirtualDisplayDescriptor> descriptor =
            [[NSClassFromString(@"CGVirtualDisplayDescriptor") alloc] init];
        [descriptor setDispatchQueue:dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0)];
        descriptor.name = name ? [NSString stringWithUTF8String:name] : @"Screen";
        // As wide as it is tall at most, so a device turned on its side
        // gets the display turned in place (`pace_vd_resize`).
        uint32_t most = width > height ? width : height;
        descriptor.maxPixelsWide = most;
        descriptor.maxPixelsHigh = most;
        // About 110 pixels an inch at one pixel a point, as a desktop
        // monitor has; macOS only uses it to say how large the display is.
        double dpi = hidpi ? 220.0 : 110.0;
        descriptor.sizeInMillimeters = CGSizeMake(width / dpi * 25.4, height / dpi * 25.4);
        descriptor.vendorID = 0x5052; // "PR"
        descriptor.productID = 0x0001;
        // macOS remembers the mode a display was last in, by these three
        // numbers, and puts a display it knows back in that mode: the
        // caller gives each size a serial of its own.
        descriptor.serialNum = serial;
        id<FleetVirtualDisplay> display =
            [(id<FleetVirtualDisplay>)[NSClassFromString(@"CGVirtualDisplay") alloc] initWithDescriptor:descriptor];
        if (!display) {
            set_err(err, errlen, @"macOS made no display");
            return NULL;
        }
        id<FleetVirtualDisplaySettings> settings = [[NSClassFromString(@"CGVirtualDisplaySettings") alloc] init];
        settings.hiDPI = hidpi ? 1 : 0;
        unsigned int w = hidpi ? width / 2 : width, h = hidpi ? height / 2 : height;
        id<FleetVirtualDisplayMode> mode =
            [(id<FleetVirtualDisplayMode>)[NSClassFromString(@"CGVirtualDisplayMode") alloc] initWithWidth:w
                                                                                                    height:h
                                                                                               refreshRate:60.0];
        if (!mode) {
            set_err(err, errlen, @"macOS made no mode for the display");
            return NULL;
        }
        settings.modes = @[ mode ];
        if (![display applySettings:settings]) {
            set_err(err, errlen, @"macOS would not give the display its size");
            return NULL;
        }
        if (display_id) *display_id = display.displayID;
        return (__bridge_retained void *)(id)display;
    }
}

// Gives display `handle` (from `pace_vd_create`) another size in place:
// the display, its ID and the windows on it stay. Within the size it was
// made for, turned or not. Returns 0, or -1 with `err` filled.
int pace_vd_resize(void *handle, uint32_t width, uint32_t height, int hidpi, char *err, size_t errlen) {
    @autoreleasepool {
        id<FleetVirtualDisplay> display = (__bridge id<FleetVirtualDisplay>)handle;
        id<FleetVirtualDisplaySettings> settings = [[NSClassFromString(@"CGVirtualDisplaySettings") alloc] init];
        settings.hiDPI = hidpi ? 1 : 0;
        unsigned int w = hidpi ? width / 2 : width, h = hidpi ? height / 2 : height;
        id<FleetVirtualDisplayMode> mode =
            [(id<FleetVirtualDisplayMode>)[NSClassFromString(@"CGVirtualDisplayMode") alloc] initWithWidth:w
                                                                                                    height:h
                                                                                               refreshRate:60.0];
        if (!mode) {
            set_err(err, errlen, @"macOS made no mode for the display");
            return -1;
        }
        settings.modes = @[ mode ];
        if (![display applySettings:settings]) {
            set_err(err, errlen, @"macOS would not give the display its new size");
            return -1;
        }
        return 0;
    }
}

// Starts this process as an application with no Dock icon, no menu bar
// and no windows, whose events `pace_events_pump` runs on the main
// thread: how a process hears of displays that appear. Without it,
// CoreGraphics lists a display made after the first with no mode and no
// place, and a viewer's screen cannot be made a second time.
void pace_events_start(void) {
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    [NSApp finishLaunching];
}

// Runs the application's events for up to `seconds`. Main thread only.
void pace_events_pump(double seconds) {
    @autoreleasepool {
        NSDate *until = [NSDate dateWithTimeIntervalSinceNow:seconds];
        NSEvent *event;
        while ((event = [NSApp nextEventMatchingMask:NSEventMaskAny
                                           untilDate:until
                                              inMode:NSDefaultRunLoopMode
                                             dequeue:YES])) {
            [NSApp sendEvent:event];
            until = [NSDate distantPast];
        }
    }
}

// Makes display `made` the main one, so the menu bar, the Dock and new
// windows go to it: the main display is whichever sits at the origin, so
// every display moves by the same amount and keeps its place beside the
// others. For this process only: macOS undoes it when the process ends,
// however it ends. Returns whether it took.
int pace_vd_make_main(uint32_t made) {
    CGDirectDisplayID ids[16];
    uint32_t count = 0;
    if (CGGetActiveDisplayList(16, ids, &count) != kCGErrorSuccess) return 0;
    CGRect shown = CGDisplayBounds(made);
    CGDisplayConfigRef config = NULL;
    if (CGBeginDisplayConfiguration(&config) != kCGErrorSuccess) return 0;
    for (uint32_t i = 0; i < count && i < 16; i++) {
        CGRect at = CGDisplayBounds(ids[i]);
        if (CGConfigureDisplayOrigin(config, ids[i], (int32_t)(at.origin.x - shown.origin.x),
                                     (int32_t)(at.origin.y - shown.origin.y)) != kCGErrorSuccess) {
            CGCancelDisplayConfiguration(config);
            return 0;
        }
    }
    return CGCompleteDisplayConfiguration(config, kCGConfigureForAppOnly) == kCGErrorSuccess;
}

// Puts the displays back where the person arranged them.
void pace_vd_restore_main(void) { CGRestorePermanentDisplayConfiguration(); }

// One Screen: the pixel sizes of display `id`'s modes, up to `most`, into
// `widths` and `heights`. Returns how many. Which one to take is Rust's.
int pace_one_modes(uint32_t id, uint32_t *widths, uint32_t *heights, int most) {
    CFArrayRef modes = CGDisplayCopyAllDisplayModes(id, NULL);
    if (!modes) return 0;
    int n = 0;
    for (CFIndex i = 0; i < CFArrayGetCount(modes) && n < most; i++) {
        CGDisplayModeRef mode = (CGDisplayModeRef)CFArrayGetValueAtIndex(modes, i);
        widths[n] = (uint32_t)CGDisplayModeGetPixelWidth(mode);
        heights[n] = (uint32_t)CGDisplayModeGetPixelHeight(mode);
        n++;
    }
    CFRelease(modes);
    return n;
}

// One Screen: each of the `count` displays in `others` mirrors `keep`,
// which takes its mode numbered `mode` in `pace_one_modes`' order (-1: as
// it is). Which displays mirror is Rust's. For this process only, as
// above: macOS undoes it when the process ends. Returns 0 when it took,
// or the CGError of the step macOS refused.
int pace_one_screen(uint32_t keep, const uint32_t *others, int count, int mode) {
    CGDisplayConfigRef config = NULL;
    CGError err = CGBeginDisplayConfiguration(&config);
    if (err != kCGErrorSuccess) return (int)err;
    for (int i = 0; i < count; i++) {
        if (others[i] == keep) continue;
        err = CGConfigureDisplayMirrorOfDisplay(config, others[i], keep);
        if (err != kCGErrorSuccess) {
            CGCancelDisplayConfiguration(config);
            return (int)err;
        }
    }
    CFArrayRef modes = mode >= 0 ? CGDisplayCopyAllDisplayModes(keep, NULL) : NULL;
    if (modes && mode < CFArrayGetCount(modes)) {
        CGDisplayModeRef chosen = (CGDisplayModeRef)CFArrayGetValueAtIndex(modes, mode);
        err = CGConfigureDisplayWithDisplayMode(config, keep, chosen, NULL);
        if (err != kCGErrorSuccess) {
            CFRelease(modes);
            CGCancelDisplayConfiguration(config);
            return (int)err;
        }
    }
    if (modes) CFRelease(modes);
    return (int)CGCompleteDisplayConfiguration(config, kCGConfigureForAppOnly);
}

// One Screen's check (`pace-host one-screen-test`): what macOS says of
// display `id` now. Returns whether it is online; fills the rest.
int pace_one_state(uint32_t id, int *builtin, int *active, uint32_t *mirrors,
                   double *x, double *y, uint32_t *width, uint32_t *height) {
    *builtin = CGDisplayIsBuiltin(id) != 0;
    *active = CGDisplayIsActive(id) != 0;
    *mirrors = CGDisplayMirrorsDisplay(id);
    CGRect at = CGDisplayBounds(id);
    *x = at.origin.x;
    *y = at.origin.y;
    *width = 0;
    *height = 0;
    CGDisplayModeRef mode = CGDisplayCopyDisplayMode(id);
    if (mode) {
        *width = (uint32_t)CGDisplayModeGetPixelWidth(mode);
        *height = (uint32_t)CGDisplayModeGetPixelHeight(mode);
        CGDisplayModeRelease(mode);
    }
    return CGDisplayIsOnline(id) != 0;
}

// The displays macOS has online, mirrored ones included, up to `most`.
int pace_one_online(uint32_t *ids, int most) {
    uint32_t count = 0;
    if (CGGetOnlineDisplayList((uint32_t)most, ids, &count) != kCGErrorSuccess) return 0;
    return (int)count;
}

// Places display `made` right of every other display, level with the
// main one's top, moving nothing else. For this process only, as above.
// Returns whether it took.
int pace_vd_place_beside(uint32_t made) {
    CGDirectDisplayID ids[16];
    uint32_t count = 0;
    if (CGGetActiveDisplayList(16, ids, &count) != kCGErrorSuccess) return 0;
    CGFloat right = 0;
    for (uint32_t i = 0; i < count && i < 16; i++) {
        if (ids[i] == made) continue;
        CGRect at = CGDisplayBounds(ids[i]);
        if (CGRectGetMaxX(at) > right) right = CGRectGetMaxX(at);
    }
    CGDisplayConfigRef config = NULL;
    if (CGBeginDisplayConfiguration(&config) != kCGErrorSuccess) return 0;
    if (CGConfigureDisplayOrigin(config, made, (int32_t)right, 0) != kCGErrorSuccess) {
        CGCancelDisplayConfiguration(config);
        return 0;
    }
    return CGCompleteDisplayConfiguration(config, kCGConfigureForAppOnly) == kCGErrorSuccess;
}

// Whether display `made` is where `pace_vd_place_beside` puts it.
int pace_vd_is_beside(uint32_t made) {
    CGDirectDisplayID ids[16];
    uint32_t count = 0;
    if (CGGetActiveDisplayList(16, ids, &count) != kCGErrorSuccess) return 0;
    CGFloat right = 0;
    for (uint32_t i = 0; i < count && i < 16; i++) {
        if (ids[i] == made) continue;
        CGRect at = CGDisplayBounds(ids[i]);
        if (CGRectGetMaxX(at) > right) right = CGRectGetMaxX(at);
    }
    CGRect shown = CGDisplayBounds(made);
    return shown.origin.x == right && shown.origin.y == 0;
}

// How long since the last keyboard, mouse or touch input on this Mac, in
// seconds. Read from the HID system's registry entry, not with
// CGEventSourceSecondsSinceLastEventType: in the login window's session
// that call, made as root, waited forever on a lock inside SkyLight, and
// held the screen's job with it. A negative number: not known.
double pace_input_idle_seconds(void) {
    io_service_t hid = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOHIDSystem"));
    if (!hid) return -1;
    CFTypeRef value = IORegistryEntryCreateCFProperty(hid, CFSTR("HIDIdleTime"), kCFAllocatorDefault, 0);
    IOObjectRelease(hid);
    if (!value) return -1;
    int64_t ns = -1;
    if (CFGetTypeID(value) == CFNumberGetTypeID()) {
        CFNumberGetValue((CFNumberRef)value, kCFNumberSInt64Type, &ns);
    } else if (CFGetTypeID(value) == CFDataGetTypeID() && CFDataGetLength((CFDataRef)value) == sizeof ns) {
        memcpy(&ns, CFDataGetBytePtr((CFDataRef)value), sizeof ns);
    }
    CFRelease(value);
    return ns < 0 ? -1 : (double)ns / 1e9;
}

// Whether this login session's screen is locked.
int pace_screen_locked(void) {
    CFDictionaryRef session = CGSessionCopyCurrentDictionary();
    if (!session) return 0;
    CFBooleanRef locked = CFDictionaryGetValue(session, CFSTR("CGSSessionScreenIsLocked"));
    int is = locked && CFBooleanGetValue(locked);
    CFRelease(session);
    return is;
}

// Lets go of a display `pace_vd_create` made: it leaves the desktop.
void pace_vd_destroy(void *handle) {
    @autoreleasepool {
        if (!handle) return;
        // Taken back under ARC, which releases it as this pool ends.
        (void)(__bridge_transfer id)handle;
    }
}

// Sets the brightness table of every active display but `except` to
// black, and returns how many. What is captured is read before that
// table, so the picture on the wire is unchanged. macOS puts the tables
// back by itself when this process ends, however it ends.
int pace_gamma_blank(uint32_t except) {
    CGDirectDisplayID ids[16];
    uint32_t count = 0;
    if (CGGetActiveDisplayList(16, ids, &count) != kCGErrorSuccess) return -1;
    int blanked = 0;
    for (uint32_t i = 0; i < count && i < 16; i++) {
        if (ids[i] == except) continue;
        if (CGSetDisplayTransferByFormula(ids[i], 0, 0, 1, 0, 0, 1, 0, 0, 1) == kCGErrorSuccess) blanked++;
    }
    return blanked;
}

// Whether display `id`'s brightness table is black now.
int pace_gamma_is_black(uint32_t id) {
    CGGammaValue r[2], g[2], b[2];
    uint32_t n = 0;
    if (CGGetDisplayTransferByTable(id, 2, r, g, b, &n) != kCGErrorSuccess || n == 0) return 0;
    return r[n - 1] == 0 && g[n - 1] == 0 && b[n - 1] == 0;
}

// Puts every display's brightness table back as its color profile has it.
void pace_gamma_restore(void) { CGDisplayRestoreColorSyncSettings(); }

// ---------------------------------------------------------------- Drags

static NSPasteboard *drag_board(const char *name) {
    return [NSPasteboard pasteboardWithName:name ? [NSString stringWithUTF8String:name]
                                                 : NSPasteboardNameDrag];
}

// The drag pasteboard's change count (`name`: another one, for a test).
int64_t pace_drag_count(const char *name) {
    @autoreleasepool {
        return (int64_t)[drag_board(name) changeCount];
    }
}

// The local files on it, one path a line, in a malloc'd C string; NULL when
// it holds none. Freed with pace_pb_free.
char *pace_drag_files(const char *name) {
    @autoreleasepool {
        NSDictionary *only = @{NSPasteboardURLReadingFileURLsOnlyKey : @YES};
        NSArray<NSURL *> *urls = [drag_board(name) readObjectsForClasses:@[ NSURL.class ]
                                                                 options:only];
        if (urls.count == 0) return NULL;
        NSMutableString *list = [NSMutableString string];
        for (NSURL *url in urls) {
            if (url.path && ![url.path containsString:@"\n"]) {
                [list appendFormat:@"%@\n", url.path];
            }
        }
        return strdup(list.UTF8String);
    }
}

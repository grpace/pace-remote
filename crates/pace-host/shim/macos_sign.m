// The connected sign's process on macOS (`crate::sign`): an application
// with no Dock icon and no window, whose events Rust runs a little at a
// time. The menu bar item itself is the tray-icon crate's.

#import <AppKit/AppKit.h>

// A system notice that stays until the person answers it. A null text
// takes the one up down.
void pace_sign_keep(const char *header, const char *text) {
    static CFUserNotificationRef kept;
    if (kept) {
        CFUserNotificationCancel(kept);
        CFRelease(kept);
        kept = NULL;
    }
    if (!text) return;
    NSDictionary *words = @{
        (__bridge NSString *)kCFUserNotificationAlertHeaderKey: @(header),
        (__bridge NSString *)kCFUserNotificationAlertMessageKey: @(text),
    };
    SInt32 error = 0;
    kept = CFUserNotificationCreate(kCFAllocatorDefault, 0, kCFUserNotificationNoteAlertLevel,
                                    &error, (__bridge CFDictionaryRef)words);
}

// The devices asking to be let in: one alert each, its buttons the
// choices, kept until answered there or taken back with pace_sign_unask.
// Each answer waits in `answers` until Rust reads it.
@interface PaceAsk : NSObject
@property(nonatomic) CFUserNotificationRef note;
@property(nonatomic) CFRunLoopSourceRef source;
@end
@implementation PaceAsk
@end

static NSMutableDictionary<NSString *, PaceAsk *> *asks;
static NSMutableArray<NSArray *> *answers;

static void drop_ask(PaceAsk *ask) {
    CFRunLoopSourceInvalidate(ask.source);
    CFRelease(ask.source);
    CFUserNotificationCancel(ask.note);
    CFRelease(ask.note);
}

static void answered(CFUserNotificationRef note, CFOptionFlags response) {
    NSString *found = nil;
    for (NSString *key in asks) {
        if (asks[key].note == note) {
            found = key;
            break;
        }
    }
    if (!found) return;
    // Default is the first choice, alternate the second; a cancel (the
    // alert taken away some other way) chooses nothing.
    CFOptionFlags button = response & 0x3;
    if (button == kCFUserNotificationDefaultResponse ||
        button == kCFUserNotificationAlternateResponse) {
        [answers addObject:@[ found, @(button == kCFUserNotificationDefaultResponse ? 0 : 1) ]];
    }
    PaceAsk *ask = asks[found];
    [asks removeObjectForKey:found];
    drop_ask(ask);
}

int pace_sign_ask(const char *key, const char *header, const char *text, const char *first,
                  const char *second) {
    if (!asks) asks = [NSMutableDictionary dictionary];
    if (!answers) answers = [NSMutableArray array];
    NSString *name = @(key);
    if (asks[name]) return 1;
    NSMutableDictionary *words = [@{
        (__bridge NSString *)kCFUserNotificationAlertHeaderKey: @(header),
        (__bridge NSString *)kCFUserNotificationAlertMessageKey: @(text),
    } mutableCopy];
    if (first) words[(__bridge NSString *)kCFUserNotificationDefaultButtonTitleKey] = @(first);
    if (second)
        words[(__bridge NSString *)kCFUserNotificationAlternateButtonTitleKey] = @(second);
    SInt32 error = 0;
    CFUserNotificationRef note =
        CFUserNotificationCreate(kCFAllocatorDefault, 0, kCFUserNotificationCautionAlertLevel,
                                 &error, (__bridge CFDictionaryRef)words);
    if (!note) return 0;
    CFRunLoopSourceRef source =
        CFUserNotificationCreateRunLoopSource(kCFAllocatorDefault, note, answered, 0);
    if (!source) {
        CFUserNotificationCancel(note);
        CFRelease(note);
        return 0;
    }
    CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
    PaceAsk *ask = [PaceAsk new];
    ask.note = note;
    ask.source = source;
    asks[name] = ask;
    return 1;
}

void pace_sign_unask(const char *key) {
    NSString *name = @(key);
    PaceAsk *ask = asks[name];
    if (!ask) return;
    [asks removeObjectForKey:name];
    drop_ask(ask);
}

int pace_sign_answered(char *key, size_t len, int *choice) {
    if (answers.count == 0 || len == 0) return 0;
    NSArray *answer = answers.firstObject;
    [answers removeObjectAtIndex:0];
    strlcpy(key, [answer[0] UTF8String], len);
    *choice = [answer[1] intValue];
    return 1;
}

void pace_sign_app_start(void) {
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
    [NSApp finishLaunching];
}

void pace_sign_app_pump(double seconds) {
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

// An AI agent's mark (`crate::overlay::macos`): borderless windows above
// everything, each showing one picture Rust drew. Only the chip takes the
// mouse; what it hears waits in `heard` until Rust reads it. Windows are
// never released while the process runs: the host's capture leaves them
// out by their number, which stays theirs.

static NSString *const PaceMarkTitle = @"Pace Remote Agent Mark";

@interface PaceMarkView : NSView
@end

static NSMutableArray<NSArray *> *heard;

static void hear(NSWindow *window, int kind, NSPoint at) {
    if (!heard) heard = [NSMutableArray array];
    // From the window's top left, in points.
    double y = window.contentView.bounds.size.height - at.y;
    [heard addObject:@[ @((uintptr_t)(__bridge void *)window), @(kind), @(at.x), @(y) ]];
}

@implementation PaceMarkView
- (BOOL)acceptsFirstMouse:(NSEvent *)event {
    return YES;
}
- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    for (NSTrackingArea *area in self.trackingAreas) [self removeTrackingArea:area];
    [self addTrackingArea:[[NSTrackingArea alloc]
                              initWithRect:self.bounds
                                   options:NSTrackingMouseMoved | NSTrackingMouseEnteredAndExited |
                                           NSTrackingActiveAlways | NSTrackingInVisibleRect
                                     owner:self
                                  userInfo:nil]];
}
- (void)mouseMoved:(NSEvent *)e {
    hear(self.window, 0, [self convertPoint:e.locationInWindow fromView:nil]);
}
- (void)mouseDragged:(NSEvent *)e {
    hear(self.window, 1, [self convertPoint:e.locationInWindow fromView:nil]);
}
- (void)mouseDown:(NSEvent *)e {
    hear(self.window, 1, [self convertPoint:e.locationInWindow fromView:nil]);
}
- (void)mouseUp:(NSEvent *)e {
    hear(self.window, 2, [self convertPoint:e.locationInWindow fromView:nil]);
}
- (void)mouseExited:(NSEvent *)e {
    hear(self.window, 3, NSZeroPoint);
}
@end

void *pace_mark_window(int clickable) {
    @autoreleasepool {
        NSPanel *w = [[NSPanel alloc] initWithContentRect:NSMakeRect(0, 0, 1, 1)
                                                styleMask:NSWindowStyleMaskBorderless |
                                                          NSWindowStyleMaskNonactivatingPanel
                                                  backing:NSBackingStoreBuffered
                                                    defer:NO];
        w.title = PaceMarkTitle;
        w.opaque = NO;
        w.backgroundColor = NSColor.clearColor;
        w.hasShadow = NO;
        w.level = NSScreenSaverWindowLevel;
        w.ignoresMouseEvents = !clickable;
        w.releasedWhenClosed = NO;
        w.hidesOnDeactivate = NO;
        w.becomesKeyOnlyIfNeeded = YES;
        // Never in a picture: older captures honor this, and the host's
        // own leaves the window out by its number.
        w.sharingType = NSWindowSharingNone;
        w.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
                               NSWindowCollectionBehaviorStationary |
                               NSWindowCollectionBehaviorFullScreenAuxiliary |
                               NSWindowCollectionBehaviorIgnoresCycle;
        PaceMarkView *view = [[PaceMarkView alloc] initWithFrame:NSMakeRect(0, 0, 1, 1)];
        view.wantsLayer = YES;
        view.layer.contentsGravity = @"resize"; // kCAGravityResize
        w.contentView = view;
        return (__bridge_retained void *)w;
    }
}

// Gives the window `rgba` (premultiplied, `pw` by `ph` pixels) at x, y, w,
// h: points from the top left of the main display, as CoreGraphics counts
// them. It shows now when `front`, else at `pace_mark_front`.
void pace_mark_put(void *handle, double x, double y, double w, double h, const uint8_t *rgba,
                   uint32_t pw, uint32_t ph, int front) {
    @autoreleasepool {
        NSPanel *window = (__bridge NSPanel *)handle;
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef bitmap =
            CGBitmapContextCreate(NULL, pw, ph, 8, (size_t)pw * 4, space,
                                  kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(space);
        if (!bitmap) return;
        memcpy(CGBitmapContextGetData(bitmap), rgba, (size_t)pw * ph * 4);
        CGImageRef image = CGBitmapContextCreateImage(bitmap);
        CGContextRelease(bitmap);
        if (!image) return;
        double top = NSScreen.screens.firstObject.frame.size.height;
        [window setFrame:NSMakeRect(x, top - y - h, w, h) display:NO];
        window.contentView.layer.contents = (__bridge id)image;
        CGImageRelease(image);
        if (front) [window orderFrontRegardless];
    }
}

void pace_mark_front(void *handle) {
    NSPanel *window = (__bridge NSPanel *)handle;
    [window orderFrontRegardless];
}

void pace_mark_hide(void *handle) {
    NSPanel *window = (__bridge NSPanel *)handle;
    [window orderOut:nil];
}

// The next thing a chip heard: its window, what (0 moved, 1 pressed or
// dragged, 2 let go, 3 left), and where in points from its top left.
int pace_mark_heard(void **window, int *kind, double *x, double *y) {
    if (heard.count == 0) return 0;
    NSArray *next = heard.firstObject;
    [heard removeObjectAtIndex:0];
    *window = (void *)(uintptr_t)[next[0] unsignedLongLongValue];
    *kind = [next[1] intValue];
    *x = [next[2] doubleValue];
    *y = [next[3] doubleValue];
    return 1;
}

// Where display `id` is, in points from the top left of the main display,
// and its pixels per point. 0 when it is not connected.
int pace_mark_display(uint32_t id, double *x, double *y, double *w, double *h, double *scale) {
    @autoreleasepool {
        CGRect bounds = CGDisplayBounds(id);
        if (CGRectIsEmpty(bounds)) return 0;
        *x = bounds.origin.x;
        *y = bounds.origin.y;
        *w = bounds.size.width;
        *h = bounds.size.height;
        *scale = 1;
        for (NSScreen *screen in NSScreen.screens) {
            NSNumber *number = screen.deviceDescription[@"NSScreenNumber"];
            if (number.unsignedIntValue == id) *scale = screen.backingScaleFactor;
        }
        return 1;
    }
}

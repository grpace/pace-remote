// A link the Mac app was opened with. macOS hands a clicked
// paceremote:// link to the app as an Apple event, not as an argument:
// this takes the event and keeps the link until the app asks for it.
// And the app opened again while it runs (from the Finder, Launchpad,
// Spotlight or a notification), which is an Apple event too, or only the
// app becoming active.

#import <Cocoa/Cocoa.h>

@interface PaceLinkTaker : NSObject
@end

static NSLock *link_lock = nil;
static NSString *link_taken = nil;
static PaceLinkTaker *link_taker = nil;
static void (*reopen_wake)(void) = NULL;

@implementation PaceLinkTaker
- (void)take:(NSAppleEventDescriptor *)event withReply:(NSAppleEventDescriptor *)reply {
    NSString *link = [[event paramDescriptorForKeyword:keyDirectObject] stringValue];
    if (link == nil) {
        return;
    }
    [link_lock lock];
    link_taken = [link copy];
    [link_lock unlock];
    // The app may be at rest, drawing nothing: it is told to look.
    if (reopen_wake != NULL) {
        reopen_wake();
    }
}
- (void)reopen:(NSAppleEventDescriptor *)event withReply:(NSAppleEventDescriptor *)reply {
    if (reopen_wake != NULL) {
        reopen_wake();
    }
}
- (void)becameActive:(NSNotification *)note {
    if (reopen_wake != NULL) {
        reopen_wake();
    }
}
@end

// Starts taking links. Called once, on the main thread, before the app's
// event loop runs, so the link the app was launched with is taken too.
void pace_link_listen(void) {
    if (link_taker != nil) {
        return;
    }
    link_lock = [[NSLock alloc] init];
    link_taker = [[PaceLinkTaker alloc] init];
    [[NSAppleEventManager sharedAppleEventManager]
        setEventHandler:link_taker
            andSelector:@selector(take:withReply:)
          forEventClass:kInternetEventClass
             andEventID:kAEGetURL];
}

// Copies the link taken since the last call into `buf`, without a
// terminator, and returns its length in bytes: 0 when there is none, or
// when it does not fit in `cap`.
size_t pace_link_take(char *buf, size_t cap) {
    if (link_lock == nil) {
        return 0;
    }
    [link_lock lock];
    NSString *link = link_taken;
    link_taken = nil;
    [link_lock unlock];
    if (link == nil) {
        return 0;
    }
    NSData *bytes = [link dataUsingEncoding:NSUTF8StringEncoding];
    if (bytes == nil || bytes.length > cap) {
        return 0;
    }
    memcpy(buf, bytes.bytes, bytes.length);
    return bytes.length;
}

// Calls `wake` on the main thread whenever the app is opened again while
// it runs, or becomes the active app. Called once, on the main thread,
// after the app has finished launching: AppKit installs its own handler
// for the reopen event as it launches, which this one replaces.
void pace_reopen_listen(void (*wake)(void)) {
    if (reopen_wake != NULL) {
        return;
    }
    reopen_wake = wake;
    if (link_taker == nil) {
        link_lock = [[NSLock alloc] init];
        link_taker = [[PaceLinkTaker alloc] init];
    }
    [[NSAppleEventManager sharedAppleEventManager]
        setEventHandler:link_taker
            andSelector:@selector(reopen:withReply:)
          forEventClass:kCoreEventClass
             andEventID:kAEReopenApplication];
    [[NSNotificationCenter defaultCenter]
        addObserver:link_taker
           selector:@selector(becameActive:)
               name:NSApplicationDidBecomeActiveNotification
             object:nil];
}

// Whether the app shows in the Dock and the app switcher (`regular`), or
// only in the menu bar. With `regular`, it is made the active app too, so
// its window comes to the front. On the main thread.
void pace_dock_shown(bool regular) {
    NSApplication *app = [NSApplication sharedApplication];
    [app setActivationPolicy:regular ? NSApplicationActivationPolicyRegular
                                     : NSApplicationActivationPolicyAccessory];
    if (regular) {
        [app activateIgnoringOtherApps:YES];
    }
}

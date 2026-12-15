// A link the Mac app was opened with. macOS hands a clicked
// paceremote:// link to the app as an Apple event, not as an argument:
// this takes the event and keeps the link until the app asks for it.

#import <Cocoa/Cocoa.h>

@interface PaceLinkTaker : NSObject
@end

static NSLock *link_lock = nil;
static NSString *link_taken = nil;
static PaceLinkTaker *link_taker = nil;

@implementation PaceLinkTaker
- (void)take:(NSAppleEventDescriptor *)event withReply:(NSAppleEventDescriptor *)reply {
    NSString *link = [[event paramDescriptorForKeyword:keyDirectObject] stringValue];
    if (link == nil) {
        return;
    }
    [link_lock lock];
    link_taken = [link copy];
    [link_lock unlock];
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

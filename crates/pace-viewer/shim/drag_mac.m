// A dragging session of file promises, for files that are still on their
// way from another computer (src/drag/mac.rs).

#import <AppKit/AppKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <stdint.h>

typedef int (*pace_drag_write)(void *context, uint32_t index, const char *path);
typedef void (*pace_drag_ended)(void *context, int delivered);

@interface FleetDragSource : NSObject <NSDraggingSource, NSFilePromiseProviderDelegate>
@property(nonatomic) void *context;
@property(nonatomic) pace_drag_write write;
@property(nonatomic) pace_drag_ended ended;
@property(nonatomic, strong) NSArray<NSString *> *names;
@property(nonatomic, strong) NSOperationQueue *queue;
@property(atomic) BOOL wrote;
@end

// The session holds its source only weakly enough to need this: kept until
// it ends.
static NSMutableSet *sources;

@implementation FleetDragSource
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    return context == NSDraggingContextOutsideApplication ? NSDragOperationCopy
                                                          : NSDragOperationNone;
}

- (void)draggingSession:(NSDraggingSession *)session
           endedAtPoint:(NSPoint)point
              operation:(NSDragOperation)operation {
    // The promises are written on the queue after the drop.
    FleetDragSource *source = self;
    NSOperationQueue *queue = self.queue;
    [queue addBarrierBlock:^{
        source.ended(source.context, operation != NSDragOperationNone && source.wrote);
        dispatch_async(dispatch_get_main_queue(), ^{
            [sources removeObject:source];
        });
    }];
}

- (NSString *)filePromiseProvider:(NSFilePromiseProvider *)provider
                  fileNameForType:(NSString *)fileType {
    return self.names[[provider.userInfo unsignedIntegerValue]];
}

- (NSOperationQueue *)operationQueueForFilePromiseProvider:(NSFilePromiseProvider *)provider {
    return self.queue;
}

- (void)filePromiseProvider:(NSFilePromiseProvider *)provider
          writePromiseToURL:(NSURL *)url
          completionHandler:(void (^)(NSError *))done {
    uint32_t index = (uint32_t)[provider.userInfo unsignedIntegerValue];
    if (self.write(self.context, index, url.fileSystemRepresentation)) {
        self.wrote = YES;
        done(nil);
    } else {
        done([NSError errorWithDomain:NSCocoaErrorDomain
                                 code:NSFileWriteUnknownError
                             userInfo:nil]);
    }
}
@end

int pace_drag_begin(void *window_ptr, const char *const *names, size_t count, void *context,
                     pace_drag_write write, pace_drag_ended ended) {
    // SDL hands over its NSWindow, winit its NSView.
    id given = (__bridge id)window_ptr;
    NSView *view = [given isKindOfClass:NSWindow.class] ? ((NSWindow *)given).contentView
                                                        : (NSView *)given;
    NSWindow *window = view.window;
    if (!view || !window) return 0;
    // AppKit starts a drag only from a mouse event, and the event a window
    // that polls has last dequeued can be anything.
    NSEvent *event =
        [NSEvent mouseEventWithType:NSEventTypeLeftMouseDragged
                           location:window.mouseLocationOutsideOfEventStream
                      modifierFlags:0
                          timestamp:NSProcessInfo.processInfo.systemUptime
                       windowNumber:window.windowNumber
                            context:nil
                        eventNumber:0
                         clickCount:1
                           pressure:1];
    if (!event) return 0;
    if (!sources) sources = [NSMutableSet set];

    FleetDragSource *source = [FleetDragSource new];
    source.context = context;
    source.write = write;
    source.ended = ended;
    source.queue = [NSOperationQueue new];
    source.queue.qualityOfService = NSQualityOfServiceUserInitiated;

    NSMutableArray<NSString *> *list = [NSMutableArray arrayWithCapacity:count];
    NSMutableArray<NSDraggingItem *> *items = [NSMutableArray arrayWithCapacity:count];
    NSPoint at = [view convertPoint:window.mouseLocationOutsideOfEventStream fromView:nil];
    NSImage *icon = [NSWorkspace.sharedWorkspace iconForContentType:UTTypeData];
    for (size_t i = 0; i < count; i++) {
        NSString *name = [NSString stringWithUTF8String:names[i]] ?: @"file";
        [list addObject:name];
        NSString *type = UTTypeData.identifier;
        NSFilePromiseProvider *provider =
            [[NSFilePromiseProvider alloc] initWithFileType:type delegate:source];
        provider.userInfo = @(i);
        NSDraggingItem *item = [[NSDraggingItem alloc] initWithPasteboardWriter:provider];
        CGFloat offset = (CGFloat)i * 6;
        [item setDraggingFrame:NSMakeRect(at.x - 24 + offset, at.y - 24 - offset, 48, 48)
                      contents:icon];
        [items addObject:item];
    }
    source.names = list;
    [sources addObject:source];
    NSDraggingSession *session = nil;
    @try {
        session = [view beginDraggingSessionWithItems:items event:event source:source];
    } @catch (NSException *e) {
        session = nil;
    }
    if (!session) {
        [sources removeObject:source];
        return 0;
    }
    session.animatesToStartingPositionsOnCancelOrFail = NO;
    return 1;
}

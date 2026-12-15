// The Mac pasteboard's promise, held by a small process of its own
// (src/mac.rs). AppKit asks for promised data only on a program's main
// thread: in a viewer that is the window's, so the promise lives here,
// where the main thread has nothing else to do.

#import <AppKit/AppKit.h>
#include <stdint.h>

// Asks for one kind (0 text, 1 PNG). Returns nonzero with the bytes, valid
// until the next call.
typedef int (*pace_keeper_want)(int kind, const uint8_t **data, size_t *len);

@interface PaceKeeper : NSObject <NSPasteboardItemDataProvider>
@end

static NSPasteboard *board;
static PaceKeeper *keeper;
static pace_keeper_want want;

@implementation PaceKeeper
- (void)pasteboard:(NSPasteboard *)pasteboard
                  item:(NSPasteboardItem *)item
    provideDataForType:(NSPasteboardType)type {
    BOOL text = [type isEqualToString:NSPasteboardTypeString];
    const uint8_t *bytes = NULL;
    size_t len = 0;
    if (!want(text ? 0 : 1, &bytes, &len)) return;
    NSData *data = [NSData dataWithBytes:bytes length:len];
    if ([type isEqualToString:NSPasteboardTypeTIFF]) {
        data = [[NSBitmapImageRep imageRepWithData:data] TIFFRepresentation];
    }
    if (data) [item setData:data forType:type];
}
- (void)pasteboardFinishedWithDataProvider:(NSPasteboard *)pasteboard {
}
@end

// Opens the pasteboard: the one named, for a test, or the general one.
void pace_keeper_open(const char *name, pace_keeper_want w) {
    want = w;
    keeper = [PaceKeeper new];
    board = name ? [NSPasteboard pasteboardWithName:[NSString stringWithUTF8String:name]]
                 : [NSPasteboard generalPasteboard];
}

long pace_keeper_count(void) { return (long)[board changeCount]; }

// Claims the pasteboard, on the main thread. `done` hears its change count.
void pace_keeper_claim(int text, int png, void (*done)(long)) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NSMutableArray<NSPasteboardType> *types = [NSMutableArray array];
        if (text) [types addObject:NSPasteboardTypeString];
        if (png) {
            [types addObject:NSPasteboardTypePNG];
            [types addObject:NSPasteboardTypeTIFF];
        }
        [board clearContents];
        NSPasteboardItem *item = [NSPasteboardItem new];
        [item setDataProvider:keeper forTypes:types];
        BOOL wrote = [board writeObjects:@[ item ]];
        done(wrote ? (long)[board changeCount] : -1);
    });
}

// Empties the pasteboard if it still has this change count.
void pace_keeper_release(long count) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if ([board changeCount] == count) [board clearContents];
    });
}

void pace_keeper_run(void) { CFRunLoopRun(); }

// A named pasteboard read and written whole, for a test that must never
// touch the general one (`TestPasteboard`). Any thread may call these.

// One kind of what it holds (0 text, 1 PNG): a copy the caller frees
// with `pace_named_free`, or NULL when it holds none.
uint8_t *pace_named_read(const char *name, int kind, size_t *len) {
    @autoreleasepool {
        NSPasteboard *b = [NSPasteboard pasteboardWithName:[NSString stringWithUTF8String:name]];
        NSData *data = kind == 0
            ? [[b stringForType:NSPasteboardTypeString] dataUsingEncoding:NSUTF8StringEncoding]
            : [b dataForType:NSPasteboardTypePNG];
        if (!data) return NULL;
        *len = data.length;
        uint8_t *out = malloc(data.length ? data.length : 1);
        if (out) memcpy(out, data.bytes, data.length);
        return out;
    }
}

void pace_named_free(uint8_t *bytes) { free(bytes); }

// Replaces what it holds: text, a PNG, or both (a NULL one is left out).
// Returns nonzero when it was written.
int pace_named_write(const char *name, const uint8_t *text, size_t text_len,
                      const uint8_t *png, size_t png_len) {
    @autoreleasepool {
        NSPasteboard *b = [NSPasteboard pasteboardWithName:[NSString stringWithUTF8String:name]];
        [b clearContents];
        BOOL ok = YES;
        if (text) {
            NSString *s = [[NSString alloc] initWithBytes:text length:text_len
                                                 encoding:NSUTF8StringEncoding];
            ok = s && [b setString:s forType:NSPasteboardTypeString];
        }
        if (ok && png) {
            ok = [b setData:[NSData dataWithBytes:png length:png_len] forType:NSPasteboardTypePNG];
        }
        return ok;
    }
}

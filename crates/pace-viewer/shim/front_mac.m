// Bringing the viewer's window to the front on a Mac.
//
// The desktop app starts the viewer from inside its own bundle, so macOS
// counts the viewer as part of the app; under the system's cooperative
// activation its window then opens, and stays, behind the windows already
// on the screen, and SDL's raise (activate, then make key and order
// front) does not move it. Ordering the window front regardless of
// activation, then making it key, does.

#import <AppKit/AppKit.h>

// `window` is the NSWindow SDL made (SDL_PROP_WINDOW_COCOA_WINDOW_POINTER).
// Main thread only, as every AppKit call on a window.
void pace_window_to_front(void *window) {
    NSWindow *w = (__bridge NSWindow *)window;
    if (w == nil || w.miniaturized) return;
    if (@available(macOS 14.0, *)) {
        [NSApp activate];
    } else {
        [NSApp activateIgnoringOtherApps:YES];
    }
    [w orderFrontRegardless];
    [w makeKeyWindow];
}

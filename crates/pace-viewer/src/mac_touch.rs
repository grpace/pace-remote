//! Touches on a Mac with a touch display (macOS 27 and later), or an iPad
//! in Sidecar. AppKit hands a window's direct touches (`NSTouch`) only to
//! gesture recognizers: neither SDL's view nor winit's gets them, and
//! AppKit would otherwise turn one finger into clicks for them and drop
//! the rest. So the app and the viewer each put one recognizer of their
//! own on their window's view, which only watches: every touch it sees is
//! handed to the program's sink, where it goes through the same gestures
//! and the same touch controller as a touch on Linux or Windows.
//!
//! The bundle says `NSIsTouchNative` (packaging/macos/Info.plist), so
//! AppKit adds no recognizers of its own that turn touches into clicks;
//! each program makes the clicks its own controls need from the touches.
//!
//! Apple: "Adopting gesture recognizers in your app" and the
//! `NSIsTouchNative` key, developer.apple.com/touch-on-mac.

use objc2::{
    Encode, Encoding, class, msg_send,
    runtime::{AnyClass, AnyObject, ClassBuilder, Sel},
    sel,
};
use pace_client::touch::TouchPhase;
use std::{ffi::c_void, sync::OnceLock};

/// One finger's change, in the view's points from its top left corner.
#[derive(Debug, Clone, Copy)]
pub struct MacTouch {
    pub id: u64,
    pub x: f64,
    pub y: f64,
    pub phase: TouchPhase,
}

/// Where touches go: the view they landed on (the pointer
/// [`watch`] was given), and the changes, in order.
pub type Sink = fn(view: usize, touches: &[MacTouch]);

static SINK: OnceLock<Sink> = OnceLock::new();

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

// SAFETY: laid out as CGPoint, two doubles.
unsafe impl Encode for Point {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    origin: Point,
    size: Point,
}

// SAFETY: laid out as CGRect: a CGPoint and a CGSize, each two doubles.
unsafe impl Encode for Rect {
    const ENCODING: Encoding = Encoding::Struct(
        "CGRect",
        &[
            Point::ENCODING,
            Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]),
        ],
    );
}

// NSTouchPhase's bits.
const BEGAN: usize = 1 << 0;
const MOVED: usize = 1 << 1;
const ENDED: usize = 1 << 3;
const CANCELLED: usize = 1 << 4;
const ANY: usize = usize::MAX;
/// NSTouchTypeMaskDirect.
const DIRECT: usize = 1 << 0;

/// The recognizer's class, made once.
fn class() -> Option<&'static AnyClass> {
    static CLASS: OnceLock<Option<usize>> = OnceLock::new();
    let made = *CLASS.get_or_init(|| {
        let mut builder = ClassBuilder::new(c"PaceTouchWatcher", class!(NSGestureRecognizer))?;
        // SAFETY: each function takes the receiver, the selector and one
        // NSEvent, and returns nothing, as these NSGestureRecognizer
        // methods do.
        unsafe {
            builder.add_method(
                sel!(touchesBeganWithEvent:),
                began as extern "C-unwind" fn(_, _, _),
            );
            builder.add_method(
                sel!(touchesMovedWithEvent:),
                changed as extern "C-unwind" fn(_, _, _),
            );
            builder.add_method(
                sel!(touchesEndedWithEvent:),
                changed as extern "C-unwind" fn(_, _, _),
            );
            builder.add_method(
                sel!(touchesCancelledWithEvent:),
                changed as extern "C-unwind" fn(_, _, _),
            );
            builder.add_method(
                sel!(gestureRecognizer:shouldRecognizeSimultaneouslyWithGestureRecognizer:),
                beside as extern "C-unwind" fn(_, _, _, _) -> _,
            );
        }
        Some(builder.register() as *const AnyClass as usize)
    });
    // SAFETY: a registered class lives as long as the process.
    made.map(|c| unsafe { &*(c as *const AnyClass) })
}

extern "C-unwind" fn began(this: &AnyObject, _: Sel, event: *mut AnyObject) {
    deliver(this, event);
}

extern "C-unwind" fn changed(this: &AnyObject, _: Sel, event: *mut AnyObject) {
    deliver(this, event);
}

extern "C-unwind" fn beside(
    _: &AnyObject,
    _: Sel,
    _: *mut AnyObject,
    _: *mut AnyObject,
) -> objc2::runtime::Bool {
    objc2::runtime::Bool::YES
}

/// Hands the event's touches on this recognizer's view to the sink.
fn deliver(this: &AnyObject, event: *mut AnyObject) {
    let Some(sink) = SINK.get() else { return };
    if event.is_null() {
        return;
    }
    // SAFETY: `this` is a live NSGestureRecognizer and `event` the live
    // NSEvent AppKit passed it; every message here is one AppKit's
    // classes answer, with the argument and return types they declare.
    unsafe {
        let view: *mut AnyObject = msg_send![this, view];
        if view.is_null() {
            return;
        }
        let touches: *mut AnyObject = msg_send![event, touchesMatchingPhase: ANY, inView: view];
        if touches.is_null() {
            return;
        }
        let all: *mut AnyObject = msg_send![touches, allObjects];
        let count: usize = msg_send![all, count];
        let bounds: Rect = msg_send![view, bounds];
        let flipped: bool = msg_send![view, isFlipped];
        let mut changes = Vec::with_capacity(count);
        for i in 0..count {
            let touch: *mut AnyObject = msg_send![all, objectAtIndex: i];
            let kind: isize = msg_send![touch, type];
            // NSTouchTypeDirect is 0: only touches on the display itself.
            if kind != 0 {
                continue;
            }
            let phase: usize = msg_send![touch, phase];
            let phase = if phase & BEGAN != 0 {
                TouchPhase::Down
            } else if phase & MOVED != 0 {
                TouchPhase::Moved
            } else if phase & ENDED != 0 {
                TouchPhase::Up
            } else if phase & CANCELLED != 0 {
                TouchPhase::Canceled
            } else {
                // Stationary: nothing changed.
                continue;
            };
            let identity: *mut AnyObject = msg_send![touch, identity];
            let id: usize = msg_send![identity, hash];
            let at: Point = msg_send![touch, locationInView: view];
            let y = if flipped {
                at.y - bounds.origin.y
            } else {
                bounds.origin.y + bounds.size.y - at.y
            };
            changes.push(MacTouch {
                id: id as u64,
                x: at.x - bounds.origin.x,
                y,
                phase,
            });
        }
        if !changes.is_empty() {
            sink(view as usize, &changes);
        }
    }
}

/// Watches the direct touches on `view` (an NSView), handing them to
/// `sink` on the main thread as they come. The first sink given is the
/// process's. Does nothing before macOS 27, where no Mac has a touch
/// display.
///
/// # Safety
/// `view` is a live NSView, and this runs on the main thread.
pub unsafe fn watch(view: *mut c_void, sink: Sink) {
    let _ = SINK.set(sink);
    let Some(class) = class() else { return };
    let view = view.cast::<AnyObject>();
    if view.is_null() {
        return;
    }
    // SAFETY: the caller's view is live and this is the main thread;
    // the recognizer is made, set up and given to the view, which keeps
    // it, with messages NSGestureRecognizer declares.
    unsafe {
        let recognizer: *mut AnyObject = msg_send![class, alloc];
        let recognizer: *mut AnyObject = msg_send![recognizer, init];
        if recognizer.is_null() {
            return;
        }
        let _: () = msg_send![recognizer, setAllowedTouchTypes: DIRECT];
        let _: () = msg_send![recognizer, setDelaysPrimaryMouseButtonEvents: false];
        let _: () = msg_send![recognizer, setDelaysSecondaryMouseButtonEvents: false];
        // It only watches: it never leaves the possible state, and lets
        // any other recognizer of the view recognize beside it.
        let _: () = msg_send![recognizer, setDelegate: recognizer];
        let _: () = msg_send![view, addGestureRecognizer: recognizer];
        let _: () = msg_send![recognizer, release];
    }
}

/// Whether one of this Mac's screens takes touch (`NSScreen`'s
/// `touchCapabilities`, macOS 27 and later).
pub fn screen_has_touch() -> bool {
    // SAFETY: class messages AppKit answers; the selector is asked about
    // before it is sent, so an older macOS is never sent it.
    unsafe {
        let Some(screen_class) = AnyClass::get(c"NSScreen") else {
            return false;
        };
        let screens: *mut AnyObject = msg_send![screen_class, screens];
        if screens.is_null() {
            return false;
        }
        let count: usize = msg_send![screens, count];
        (0..count).any(|i| {
            let screen: *mut AnyObject = msg_send![screens, objectAtIndex: i];
            let answers: bool = msg_send![screen, respondsToSelector: sel!(touchCapabilities)];
            if !answers {
                return false;
            }
            // NSScreenTouchCapabilities: any bit set takes touch.
            let caps: usize = msg_send![screen, touchCapabilities];
            caps != 0
        })
    }
}

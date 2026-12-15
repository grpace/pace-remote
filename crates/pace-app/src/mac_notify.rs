//! A Mac's system notifications through the User Notifications framework,
//! for the app started from its bundle: listed under Pace Remote's own
//! name, and taken back when their notice is (a knock answered on another
//! device). Where the framework has none for this program (run outside a
//! bundle, where asking raises an exception, or a build the system does
//! not allow them, which it answers with an error rather than asking) they
//! go through `osascript`, which the system lists as Script Editor's and
//! which cannot be taken back. A person who said no to Pace Remote's is
//! sent none.

use block2::{Block, RcBlock};
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_foundation::NSString;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

/// UNAuthorizationOptionSound | UNAuthorizationOptionAlert.
const SOUND_AND_ALERT: usize = (1 << 1) | (1 << 2);

/// Whether this program is an app bundle with an identifier, which the
/// framework needs.
fn bundled() -> bool {
    static BUNDLED: OnceLock<bool> = OnceLock::new();
    *BUNDLED.get_or_init(|| {
        let Some(class) = AnyClass::get(c"NSBundle") else {
            return false;
        };
        // SAFETY: NSBundle's class method for this program's bundle, and
        // two of its properties, each an NSString or nil.
        unsafe {
            let bundle: Option<Retained<AnyObject>> = msg_send![class, mainBundle];
            let Some(bundle) = bundle else {
                return false;
            };
            let id: Option<Retained<NSString>> = msg_send![&*bundle, bundleIdentifier];
            let path: Option<Retained<NSString>> = msg_send![&*bundle, bundlePath];
            id.is_some() && path.is_some_and(|p| p.to_string().ends_with(".app"))
        }
    })
}

/// The shared notification center, in an app bundle only.
fn center() -> Option<Retained<AnyObject>> {
    if !bundled() {
        return None;
    }
    let class = AnyClass::get(c"UNUserNotificationCenter")?;
    // SAFETY: the class method for this app's center; a bundled program
    // (checked above) has one, so it raises nothing.
    unsafe { msg_send![class, currentNotificationCenter] }
}

/// Shows `title` and `detail` as the notification `key` names (a fresh one
/// for an empty key), asking the person first the first time; nothing is
/// shown if they said no. Never blocks, and never puts the words in a
/// script's text.
pub fn send(key: String, title: String, detail: String) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let Some(center) = center() else {
        script(title, detail);
        return;
    };
    let id = if key.is_empty() {
        format!("unkeyed-{}", NEXT.fetch_add(1, Ordering::Relaxed))
    } else {
        key
    };
    // Answered at once once the person has said; the first time, when they
    // have.
    // A no from the person comes without an error; a build the system
    // allows none, with one.
    let handler = RcBlock::new(move |granted: Bool, error: *mut AnyObject| {
        if granted.as_bool() {
            add(&id, &title, &detail);
        } else if !error.is_null() {
            script(title.clone(), detail.clone());
        }
    });
    // SAFETY: the center's method takes the options and a block it calls
    // once, on a queue of its own; the block owns what it captured.
    unsafe {
        let _: () = msg_send![
            &*center,
            requestAuthorizationWithOptions: SOUND_AND_ALERT,
            completionHandler: &*handler
        ];
    }
}

fn add(id: &str, title: &str, detail: &str) {
    let Some(center) = center() else {
        return;
    };
    let (Some(content), Some(request)) = (
        AnyClass::get(c"UNMutableNotificationContent"),
        AnyClass::get(c"UNNotificationRequest"),
    ) else {
        return;
    };
    let none: Option<&Block<dyn Fn(*mut AnyObject)>> = None;
    // SAFETY: a new notification content with its title and body set, a
    // request for it shown now (no trigger), and the center's method that
    // adds it, with no completion block.
    unsafe {
        let content: Retained<AnyObject> = msg_send![content, new];
        let _: () = msg_send![&*content, setTitle: &*NSString::from_str(title)];
        let _: () = msg_send![&*content, setBody: &*NSString::from_str(detail)];
        let request: Option<Retained<AnyObject>> = msg_send![
            request,
            requestWithIdentifier: &*NSString::from_str(id),
            content: &*content,
            trigger: Option::<&AnyObject>::None
        ];
        let Some(request) = request else {
            return;
        };
        let _: () =
            msg_send![&*center, addNotificationRequest: &*request, withCompletionHandler: none];
    }
}

/// Takes back the notification `key` names, shown or still to be.
pub fn withdraw(key: &str) {
    let (Some(center), Some(array)) = (center(), AnyClass::get(c"NSArray")) else {
        return;
    };
    // SAFETY: an NSArray of the one NSString, and the center's two methods
    // that take such an array of identifiers.
    unsafe {
        let ids: Retained<AnyObject> = msg_send![array, arrayWithObject: &*NSString::from_str(key)];
        let _: () = msg_send![&*center, removeDeliveredNotificationsWithIdentifiers: &*ids];
        let _: () = msg_send![&*center, removePendingNotificationRequestsWithIdentifiers: &*ids];
    }
}

/// The notification through `osascript`: the words are its arguments.
fn script(title: String, detail: String) {
    std::thread::spawn(move || {
        let _ = std::process::Command::new("osascript")
            .args([
                "-e",
                "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run",
                "--",
                &title,
                &detail,
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

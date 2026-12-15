//! Focus hints: telling a phone or tablet that a text field has the
//! keyboard's focus on this computer, and where, so its keyboard comes up
//! by itself.
//!
//! Each platform has a watcher (`platform::Focus`): AT-SPI on Linux
//! (`linux::focus`), the Accessibility API on a Mac (`macos::focus`), UI
//! Automation on Windows (`windows::focus`). A session starts one only for
//! a viewer that asked (`Hello::focus_hints`). A watcher that cannot tell
//! sends nothing, and the viewer goes on as it does without hints.
//!
//! What is sent never includes what a field holds, only that it is there.

use crate::platform::{DesktopArea, Focus, FocusWatcher, Screen};
use pace_protocol::control::Control;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc,
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

/// How long the focus must stay off a text field before the viewer hears
/// it left: moving between two fields often passes through nothing.
const LEAVE_AFTER: Duration = Duration::from_millis(150);
/// At most this often for a caret moving within one field.
const CARET_EVERY: Duration = Duration::from_millis(100);
/// How often the sender looks at `stop` while nothing happens.
const IDLE: Duration = Duration::from_millis(200);

/// Where the keyboard's focus is, as a watcher reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Focused {
    pub editable: bool,
    pub password: bool,
    /// Changes when the focus moves to another element.
    pub field: u32,
    /// The caret or the field, `[x, y, width, height]` in the desktop's
    /// pixels (`DesktopArea`'s coordinates), when known.
    pub rect: Option<[i32; 4]>,
}

/// What a phone hears at a sign-in or lock screen, where nothing reads the
/// focus: no helper runs in a login screen's session, and a lock screen's
/// fields are hidden from the desktop's accessibility tools on purpose. A
/// password is what those screens are for, so the phone's keyboard comes
/// up for one, with no place to scroll to. It says nothing of what is on
/// the screen beyond what the viewer is already told (`Control::Showing`).
///
/// Whoever watches keeps one of these and shows it the screen at each
/// look; while it stands, what a desktop's watcher says is not passed on.
#[derive(Default)]
pub struct SignInHint {
    standing: bool,
}

impl SignInHint {
    /// The field number of the hint, which no real element is given.
    const FIELD: u32 = u32::MAX;

    /// Notes whether the screen is a sign-in or lock screen now, telling
    /// the viewer when that changed. `false` when the viewer has gone.
    pub fn see(&mut self, waiting: bool, send: &mut impl FnMut(Focused) -> bool) -> bool {
        if waiting == self.standing {
            return true;
        }
        self.standing = waiting;
        send(Focused {
            editable: waiting,
            password: waiting,
            field: Self::FIELD,
            rect: None,
        })
    }

    /// Whether it stands, so that a desktop's focus is not passed on.
    pub fn standing(&self) -> bool {
        self.standing
    }
}

/// `rect` as fractions of the picture showing `area`, as the wire carries
/// them; `None` when its middle is not in the picture.
fn in_picture(rect: [i32; 4], area: DesktopArea) -> Option<[u16; 4]> {
    let [x, y, w, h] = rect.map(i64::from);
    let (left, top) = (i64::from(area.left), i64::from(area.top));
    let (aw, ah) = (i64::from(area.width), i64::from(area.height));
    if aw <= 0 || ah <= 0 || w < 0 || h < 0 {
        return None;
    }
    let (mx, my) = (x + w / 2 - left, y + h / 2 - top);
    if !(0..aw).contains(&mx) || !(0..ah).contains(&my) {
        return None;
    }
    let part = |v: i64, of: i64| (v.clamp(0, of) * 65535 / of) as u16;
    Some([
        part(x - left, aw),
        part(y - top, ah),
        part(w, aw),
        part(h, ah),
    ])
}

fn hint(focused: &Focused, area: DesktopArea) -> Control {
    Control::FocusHint {
        editable: focused.editable,
        password: focused.editable && focused.password,
        field: focused.field,
        rect: focused
            .editable
            .then_some(focused.rect)
            .flatten()
            .and_then(|r| in_picture(r, area)),
    }
}

/// Starts watching for this session. Both threads end soon after `stop`
/// is set, and neither is waited for: a watcher may be inside a call to
/// an application that has stopped answering.
pub fn start(
    screen: Screen,
    stop: Arc<AtomicBool>,
    area: Arc<Mutex<DesktopArea>>,
    tell: mpsc::Sender<Control>,
) -> anyhow::Result<()> {
    let (tx, rx) = std_mpsc::channel();
    {
        let stop = stop.clone();
        std::thread::Builder::new()
            .name("focus".into())
            .spawn(move || {
                // Again after a failure: the desktop's accessibility bus
                // can start late or restart during a session.
                let mut said = false;
                while !stop.load(Ordering::Relaxed) {
                    let watched = Focus::for_screen(&screen)
                        .and_then(|w| w.watch(&stop, |focused| tx.send(focused).is_ok()));
                    if let Err(e) = watched
                        && !std::mem::replace(&mut said, true)
                    {
                        tracing::info!("no focus hints from this computer for now: {e:#}");
                    }
                    for _ in 0..25 {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(IDLE);
                    }
                }
            })?;
    }
    std::thread::Builder::new()
        .name("focus-tell".into())
        .spawn(move || tell_viewer(&rx, &stop, &area, &tell))?;
    Ok(())
}

/// Sends what the watcher reads: a new text field at once, the focus
/// leaving one once it has stayed away, a moving caret at a modest rate.
fn tell_viewer(
    rx: &std_mpsc::Receiver<Focused>,
    stop: &AtomicBool,
    area: &Mutex<DesktopArea>,
    tell: &mpsc::Sender<Control>,
) {
    let mut last: Option<Control> = None;
    let mut told_at = Instant::now()
        .checked_sub(CARET_EVERY)
        .unwrap_or_else(Instant::now);
    let mut waiting: Option<(Focused, Instant)> = None;
    while !stop.load(Ordering::Relaxed) {
        let wait = waiting
            .as_ref()
            .map_or(IDLE, |(_, due)| {
                due.saturating_duration_since(Instant::now())
            })
            .min(IDLE);
        let now_due = match rx.recv_timeout(wait) {
            Ok(focused) => {
                let same_field = matches!(
                    last,
                    Some(Control::FocusHint { editable: true, field, .. }) if field == focused.field
                );
                if !focused.editable {
                    let due = waiting
                        .as_ref()
                        .filter(|(w, _)| !w.editable)
                        .map_or(Instant::now() + LEAVE_AFTER, |(_, due)| *due);
                    waiting = Some((focused, due));
                    None
                } else if same_field {
                    waiting = Some((focused, told_at + CARET_EVERY));
                    None
                } else {
                    waiting = None;
                    Some(focused)
                }
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => match &waiting {
                Some((_, due)) if *due <= Instant::now() => waiting.take().map(|(f, _)| f),
                _ => None,
            },
            Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let Some(focused) = now_due else { continue };
        let shown = *area.lock().unwrap_or_else(|e| e.into_inner());
        let message = hint(&focused, shown);
        if last.as_ref() == Some(&message) {
            continue;
        }
        // A full queue drops this one; the next change is right.
        if tell.try_send(message.clone()).is_ok() {
            last = Some(message);
            told_at = Instant::now();
        }
    }
}

/// `pace doctor focus`: prints each change of the focus for `seconds`,
/// to check on a real desktop what a phone would hear.
pub fn check(screen: &Screen, seconds: u64) -> anyhow::Result<()> {
    println!("Watching the keyboard's focus for {seconds} seconds: click into a text field.");
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds));
            stop.store(true, Ordering::Relaxed);
        });
    }
    let mut heard = 0u32;
    Focus::for_screen(screen)?.watch(&stop, |f| {
        heard += 1;
        let what = match (f.editable, f.password) {
            (true, true) => "Password field",
            (true, false) => "Text field",
            _ => "Not a text field",
        };
        match f.rect {
            Some([x, y, w, h]) => println!("{what} (field {}) at {x},{y}, {w}x{h}", f.field),
            None => println!("{what} (field {}), place not known", f.field),
        }
        true
    })?;
    if heard == 0 {
        println!(
            "Nothing was heard. Without focus hints a phone's keyboard is raised by hand, as \
             before."
        );
    }
    Ok(())
}

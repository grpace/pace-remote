//! Screens the host makes and blanks for a viewer (protocol section 5.6).
//!
//! **A screen the viewer's size.** A viewer may ask for a screen of its
//! own (`Shown::Fitted`) instead of one of the computer's monitors. The
//! host then makes a virtual screen as large as the viewer's display, and
//! the capture shows that: one more monitor of the desktop while the
//! session lasts. How it is made is the system's own business, one module
//! each:
//!
//! - `x11`: RandR. A server whose one output is not a real monitor (Xvnc,
//!   Xvfb, a dummy driver: a computer with no screen) takes a new mode; a
//!   server with no output lit takes a new screen size; beside real
//!   monitors, a spare output is lit.
//! - `wayland`: KDE Plasma and GNOME make a virtual output for a portal
//!   session that asks for one (`crate::wayland::portal`), sized by the
//!   stream it feeds; `desk` then sets its scale and turns the other
//!   outputs off for the privacy screen. Sway and Hyprland make a headless
//!   output through their own command, which `wayland::direct` reads.
//! - `mac`: `CGVirtualDisplay`.
//! - `windows`: needs an indirect display driver, which is not shipped
//!   yet; this module finds one when it is there and says so when not.
//!
//! A made screen joins the desktop as its main screen or beside its
//! monitors (`join`), and what the owner last chose is kept with the
//! computer (`last`).
//!
//! A made screen outlives a dropped connection for a minute (`kept`), so
//! a viewer that comes back finds its windows where they were.
//!
//! **The privacy screen** blanks the computer's own monitors while a
//! viewer has the screen open. On X11 and macOS their brightness tables
//! go to black, which the capture does not see; on Wayland desktops they
//! are turned off while the session works in a screen of its own. What
//! was changed is put back when the session ends, and on Linux by a
//! small watcher process (`guard`) if the host dies first: a monitor must
//! never stay dark because a program crashed.

#[cfg(target_os = "linux")]
pub mod desk;
#[cfg(any(target_os = "linux", windows))]
pub mod guard;
pub mod join;
pub mod kept;
pub mod last;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod made;
pub mod one;
#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
pub mod windows_driver;
pub mod withhold;
#[cfg(target_os = "linux")]
pub mod x11;

use crate::composite::{ENCODER_PIXELS, ENCODER_SIDE};

/// The computer's own monitors as its system lists them now, named as a
/// picture names them, read without opening a picture: no capture, no
/// dialog, nothing shown or made, and no screen made for a viewer among
/// them ([`is_made`]). For choosing a guest's screen while nobody has the
/// computer open (`crate::guests`). Under a system service they are read
/// as the service reads them for a picture: on Linux from the kernel and
/// the desktop's arrangement, on Windows and macOS through the helper in
/// the person's session.
pub fn list_monitors(
    screen: &crate::platform::Screen,
) -> anyhow::Result<Vec<pace_protocol::monitor::Monitor>> {
    let listed = {
        #[cfg(target_os = "linux")]
        {
            if crate::system::in_service() {
                crate::system::console::list_monitors()
            } else {
                match screen.backend() {
                    crate::linux::Backend::X11 => {
                        crate::x11::capture::list_monitors(screen.display.as_deref())
                    }
                    crate::linux::Backend::Wayland => crate::wayland::compositor::monitors_now(),
                }
            }
        }
        #[cfg(windows)]
        {
            let _ = screen;
            if crate::windows::remote::in_service() {
                crate::windows::remote::list_monitors()
            } else {
                crate::windows::capture::monitor_list()
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = screen;
            if crate::system::in_service() {
                crate::system::mac::list_monitors()
            } else {
                Ok(crate::macos::displays())
            }
        }
    }?;
    Ok(listed.into_iter().filter(|m| !is_made(&m.id)).collect())
}

/// Whether the monitor `id` is a screen made for a viewer, by this process
/// or another of Pace Remote's (a system service's helper, another
/// device's second screen), and not one of the computer's own.
pub fn is_made(id: &str) -> bool {
    // Made by another process: the system service's console lists the
    // screens the owner's helper made (Linux), and every display made on
    // a Mac carries Pace Remote's vendor.
    #[cfg(target_os = "linux")]
    let elsewhere = || crate::system::in_service() && crate::system::console::is_made(id);
    #[cfg(target_os = "macos")]
    let elsewhere = || id.parse().is_ok_and(crate::macos::is_made_display);
    #[cfg(windows)]
    let elsewhere = || false;
    made::ids().iter().any(|m| m == id) || elsewhere()
}

/// The viewer's own screen, as its `Hello` and `Display` say it: physical
/// pixels, and its display scale in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewerScreen {
    pub width: u32,
    pub height: u32,
    pub scale: u32,
}

/// The screen to make for a viewer: its size in physical pixels, and the
/// display scale to give it, in percent, where the system has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fit {
    pub width: u32,
    pub height: u32,
    pub scale: u32,
}

/// The least a made screen's shorter and longer sides are, in the points
/// a desktop lays itself out in: below this a desktop's own windows
/// (settings, dialogs) no longer fit.
const LEAST_POINTS: (u32, u32) = (600, 800);

/// The least and most a made screen is a side, in pixels.
const LEAST_SIDE: u32 = 320;

/// The screen to make for `viewer`.
///
/// As many pixels as the viewer has, so one stream pixel lands on one
/// screen pixel (rule 5 of "Scaling and Display Density"), within what
/// the encoders take. The scale is the viewer's, lowered in quarter steps
/// until the desktop has room: a phone at 300% would get a desktop 430
/// points high.
///
/// `scales` says whether the system gives each screen a scale of its own
/// (Wayland desktops, macOS). Where it does not (X11), the screen is made
/// smaller by the whole part of the scale instead, and the viewer shows
/// it larger: text comes out the size the viewer's own is, as on a
/// monitor of that many pixels.
pub fn plan(viewer: ViewerScreen, scales: bool) -> Fit {
    let (mut w, mut h) = (viewer.width.max(LEAST_SIDE), viewer.height.max(LEAST_SIDE));
    // No more than the encoders take, keeping the shape.
    let most = |w: u32, h: u32| {
        w > ENCODER_SIDE || h > ENCODER_SIDE || w as u64 * h as u64 > ENCODER_PIXELS
    };
    if most(w, h) {
        let k = (ENCODER_SIDE as f64 / w as f64)
            .min(ENCODER_SIDE as f64 / h as f64)
            .min((ENCODER_PIXELS as f64 / (w as f64 * h as f64)).sqrt());
        (w, h) = ((w as f64 * k) as u32, (h as f64 * k) as u32);
    }
    let (short, long) = (w.min(h), w.max(h));
    let mut scale = viewer.scale.clamp(100, 400) / 25 * 25;
    while scale > 100
        && (short * 100 / scale < LEAST_POINTS.0 || long * 100 / scale < LEAST_POINTS.1)
    {
        scale -= 25;
    }
    if !scales {
        let by = (scale / 100).max(1);
        (w, h, scale) = (w / by, h / by, 100);
    }
    Fit {
        width: (w & !1).max(LEAST_SIDE),
        height: (h & !1).max(LEAST_SIDE),
        scale,
    }
}

/// A failure asked for by `PACE_FAIL_SCREEN`, to see on a real computer
/// what a viewer gets when its screen cannot be made: `make` fails every
/// screen made for a viewer, `remake` every one made again for a screen
/// that changed size or turned (`again`). Nothing sets it; it is for
/// checking by hand (docs/development.md, "Trying a Change").
pub fn forced_failure(again: bool) -> anyhow::Result<()> {
    match std::env::var("PACE_FAIL_SCREEN").as_deref() {
        Ok("make") => anyhow::bail!("PACE_FAIL_SCREEN=make is set, so no screen is made"),
        Ok("remake") if again => {
            anyhow::bail!("PACE_FAIL_SCREEN=remake is set, so the screen is not made again")
        }
        _ => Ok(()),
    }
}

/// Why a screen asked for beside the computer's monitors is not made while
/// the computer has none of its own lit (a MacBook with its lid closed and
/// no monitor): it would be the only one, with the whole desktop on it,
/// which nobody asked for. A viewer puts it to its person and asks again
/// for the main screen (`Monitors::only_screen`).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub const ONLY_SCREEN: &str =
    "it has no screen of its own lit, so an added screen would be its main and only screen";

/// `PACE_FAIL_SCREEN=only`: the host behaves as a computer with no monitor
/// of its own lit does, to see what a viewer asks its person where there
/// is no such computer to hand. Only a Mac can be one for real
/// (`crate::macos::no_own_display`); an X11 host reads this too.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn pretend_only() -> bool {
    std::env::var("PACE_FAIL_SCREEN").as_deref() == Ok("only")
}

/// What `doctor` says of the two things a viewer may ask of this
/// computer's screens: how each is done here, or why it cannot be.
pub struct Report {
    /// A screen made at the viewer's size.
    pub made: Result<String, String>,
    /// The computer's own monitors blanked.
    pub blank: Result<String, String>,
}

/// Reads what this computer can do, changing nothing.
pub fn report(screen: &crate::platform::Screen) -> Report {
    #[cfg(target_os = "linux")]
    {
        use crate::wayland::{Desktop, desktop, portal};
        if crate::system::in_service() || crate::system::install::status().is_some() {
            // The service hands both to the owner's own helper, which does
            // them on the signed-in desktop as a host there would.
            let how = "by the system service through your own helper, on your signed-in \
                       desktop; not at the sign-in or lock screens, where nobody's desktop is \
                       there to do it"
                .to_owned();
            return Report {
                made: Ok(how.clone()),
                blank: Ok(how),
            };
        }
        if screen.backend() == crate::linux::Backend::X11 {
            let display = screen.display.as_deref();
            return Report {
                made: x11::offer(display),
                blank: x11::can_blank(display, None).map(|()| {
                    "by setting each monitor's brightness table to black, which the picture \
                     sent does not pass through"
                        .to_owned()
                }),
            };
        }
        let desk = desktop();
        let made = match desk {
            Desktop::Wlroots => match desk::tiling() {
                Some(_) => Ok(
                    "by a headless output the compositor makes for the session, read directly"
                        .to_owned(),
                ),
                None => Err(
                    "of the wlroots desktops only Sway and Hyprland have a command \
                             that makes an output"
                        .to_owned(),
                ),
            },
            _ if crate::wayland::sharing::direct().is_some() => Ok(format!(
                "by a virtual output {} makes for the session, with no dialog",
                desk.name()
            )),
            _ => match portal::probe().map(|p| p.screencast) {
                Ok(Ok((_, types))) if types & portal::SOURCE_VIRTUAL != 0 => Ok(format!(
                    "by a virtual output {} makes for the session, through its portal",
                    desk.name()
                )),
                _ => Err(format!(
                    "the portal of {} makes no screens of its own",
                    desk.name()
                )),
            },
        };
        Report {
            made,
            blank: desk::can_blank(desk).map(|()| {
                "by turning the monitors off while the session works in a screen of the \
                 viewer's size (it needs an added screen: a monitor that is off sends no \
                 picture)"
                    .to_owned()
            }),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = screen;
        Report {
            made: mac::offer().map(|()| {
                if mac::only_screen(None) {
                    "by a virtual display (CGVirtualDisplay). This Mac has no screen of its own \
                     lit now, so one made would be its main and only screen, with the menu \
                     bar, the Dock and every window on it: a device is asked before it gets one"
                        .to_owned()
                } else {
                    "by a virtual display (CGVirtualDisplay)".to_owned()
                }
            }),
            blank: mac::can_blank(None).map(|()| {
                "by setting each display's brightness table to black, which the picture sent \
                 does not pass through; macOS puts the tables back if the host stops"
                    .to_owned()
            }),
        }
    }
    #[cfg(windows)]
    {
        let _ = screen;
        Report {
            made: windows::offer(),
            blank: Ok(
                "by covering each monitor with a black window that is left out of the picture \
                 sent (Windows 10 version 2004 and later)"
                    .to_owned(),
            ),
        }
    }
}

/// `pace doctor screen`: makes a screen as a viewer of `viewer`'s size
/// would get, with the privacy screen if asked, holds it for `seconds`,
/// gives it the size `then` if asked (a device turned on its side) and
/// holds it as long again, then puts everything back, saying at each step
/// what a viewer would be sent. The way to check on a real computer what
/// `report` only reads.
pub fn try_out(
    screen: &crate::platform::Screen,
    viewer: ViewerScreen,
    privacy: bool,
    seconds: u64,
    then: Option<(u32, u32)>,
    shot: Option<&std::path::Path>,
) -> anyhow::Result<()> {
    use crate::platform::{Capture, ScreenCapture, Shown};
    let mut capture = Capture::for_screen(screen)?;
    println!(
        "The screen as it is: {}x{} ({}).",
        capture.width(),
        capture.height(),
        capture.describe()
    );
    capture.set_viewer(viewer)?;
    capture.show(&Shown::Fitted)?;
    if capture.resized() {
        capture.resize()?;
    }
    say_sent(&capture, viewer);
    if privacy {
        capture.set_privacy(true);
        match capture.monitors().privacy {
            Some(p) if p.on => println!("The privacy screen is on: its own monitors are blank."),
            Some(p) => println!(
                "The privacy screen stayed off: {}.",
                p.can.why_not().unwrap_or("the computer did not say why")
            ),
            None => println!("The privacy screen stayed off."),
        }
    }
    println!("Holding for {seconds} s; look at the monitors now.");
    hold(&mut capture, seconds, shot)?;
    if let Some((width, height)) = then {
        let turned = ViewerScreen {
            width,
            height,
            ..viewer
        };
        let started = std::time::Instant::now();
        capture.set_viewer(turned)?;
        if capture.resized() {
            capture.resize()?;
        }
        println!(
            "The viewer's screen became {width}x{height}: {:.2} s later,",
            started.elapsed().as_secs_f64()
        );
        say_sent(&capture, turned);
        if privacy {
            let on = capture.monitors().privacy.is_some_and(|p| p.on);
            println!(
                "The privacy screen is {}.",
                if on { "still on" } else { "off" }
            );
        }
        println!("Holding for {seconds} s; look at the monitors now.");
        hold(&mut capture, seconds, shot)?;
    }
    drop(capture);
    println!("Everything is as it was.");
    Ok(())
}

/// Holds the screen for `seconds`. With `shot`, reads its picture all the
/// while as a session's encoder would (handed pixels), then writes the last
/// one there and says what came.
fn hold(
    capture: &mut crate::platform::Capture,
    seconds: u64,
    shot: Option<&std::path::Path>,
) -> anyhow::Result<()> {
    use crate::platform::ScreenCapture;
    use std::time::{Duration, Instant};
    let Some(path) = shot else {
        std::thread::sleep(Duration::from_secs(seconds));
        return Ok(());
    };
    capture.set_direct(false)?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut changes = 0u32;
    while Instant::now() < deadline {
        if capture.resized() {
            capture.resize()?;
        }
        if capture.wait_for_change(deadline)? && capture.grab_changed()?.is_some() {
            changes += 1;
        }
    }
    if capture.resized() {
        capture.resize()?;
    }
    let grab = capture.grab_all()?;
    let (w, h) = (grab.rect.width, grab.rect.height);
    if w == 0 || h == 0 || grab.pixels.len() < (h as usize - 1) * grab.stride + w as usize * 4 {
        println!("No picture came of it.");
        return Ok(());
    }
    let rgb: Vec<u8> = grab
        .pixels
        .chunks(grab.stride.max(1))
        .take(h as usize)
        .flat_map(|row| row[..w as usize * 4].as_chunks::<4>().0.iter())
        .flat_map(|p| [p[2], p[1], p[0]])
        .collect();
    let lit = rgb.iter().any(|&v| v > 8);
    let mut encoder =
        png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), w, h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&rgb)?;
    println!(
        "Its picture changed {changes} times; the last, {w}x{h}{}, is in {}.",
        if lit { "" } else { ", is all black" },
        path.display()
    );
    Ok(())
}

/// Says what a viewer of `viewer`'s size that asked for a screen of its
/// own would be sent now.
fn say_sent(capture: &crate::platform::Capture, viewer: ViewerScreen) {
    use crate::platform::{ScreenCapture, Shown};
    use pace_protocol::monitor::Offer;
    let list = capture.monitors();
    match (&list.withheld, &list.shown, &list.fitted) {
        (Some(why), _, _) => println!(
            "No screen was made: {why}. The viewer would be sent a black {}x{} picture and that \
             reason, never one of this computer's monitors.",
            capture.width(),
            capture.height()
        ),
        (None, Shown::Fitted, _) => println!(
            "Made a screen for a viewer of {}x{} at {}%: the picture is now {}x{}.",
            viewer.width,
            viewer.height,
            viewer.scale,
            capture.width(),
            capture.height()
        ),
        (None, _, Some(Offer::No(why))) => println!("No screen was made: {why}."),
        _ => println!("No screen was made, and the computer did not say why."),
    }
}

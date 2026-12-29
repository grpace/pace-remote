//! The Linux host on Wayland. On KDE Plasma and GNOME, one sharing session
//! (`sharing`) by the desktop's own route, with no dialog (`kwin`, `mutter`),
//! or through the desktop portal when that route is not there (`portal`).
//! PipeWire streams carry the picture and the pointer's shape (`stream`,
//! `capture`, `cursor`), and the session carries the viewer's input
//! (`input`).
//!
//! On wlroots desktops (Sway, Hyprland and others), straight from the
//! compositor: `direct` reads every output with wlr-screencopy,
//! `virtual_input` types and points through virtual devices, and
//! `data_control` holds the clipboard. Their portal is the fallback. On
//! GNOME the clipboard comes through the sharing session
//! (`portal_clipboard`).
//!
//! Frames arrive in shared memory and are copied, damaged rectangles only
//! when the compositor says what changed, into the buffer the encoders
//! read, so the capture costs one copy. A zero-copy path (DMA-BUFs handed
//! to NVENC or VAAPI) is planned.

pub mod capture;
pub mod compositor;
pub mod consent;
pub mod cursor;
pub mod direct;
pub mod input;
pub mod kwin;
pub mod layout;
pub mod mutter;
pub mod portal;
pub mod portal_clipboard;
pub mod power;
mod screencopy;
pub mod sharing;
pub mod stream;
pub mod virtual_input;

/// Why the privacy screen is off while the picture shows one of the
/// computer's own monitors.
const NEEDS_MADE: &str = "on a Wayland desktop a monitor that is off sends no picture, so the \
                          privacy screen works in a screen of your own: add a screen from the \
                          Monitors menu first";

/// The privacy screen as the viewer hears of it: on while monitors are
/// `blanked`; else offered unless blanking failed (`not_blanked` says why),
/// the picture shows none of a screen `made` for the viewer, or this
/// desktop cannot blank its monitors.
fn privacy(
    blanked: bool,
    not_blanked: Option<&str>,
    made: bool,
) -> pace_protocol::monitor::Privacy {
    use pace_protocol::monitor::{Offer, Privacy};
    Privacy {
        on: blanked,
        can: match not_blanked {
            _ if blanked => Offer::Yes,
            Some(why) => Offer::No(why.to_owned()),
            None if !made => Offer::No(NEEDS_MADE.to_owned()),
            None => match crate::display::desk::can_blank(desktop()) {
                Ok(()) => Offer::Yes,
                Err(why) => Offer::No(why),
            },
        },
    }
}

/// A failure on this machine (the portal, PipeWire, the owner's consent),
/// as opposed to the network.
#[derive(Debug)]
pub struct Failure(pub String);

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failure {}

/// The names of what the compositor in `WAYLAND_DISPLAY` offers a client,
/// or `None` when it cannot be reached.
pub fn globals() -> Option<Vec<String>> {
    use wayland_client::{
        Connection, Dispatch, QueueHandle,
        globals::{GlobalListContents, registry_queue_init},
        protocol::wl_registry,
    };
    struct Listing;
    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Listing {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    let conn = Connection::connect_to_env().ok()?;
    let (globals, _queue) = registry_queue_init::<Listing>(&conn).ok()?;
    Some(
        globals
            .contents()
            .clone_list()
            .into_iter()
            .map(|g| g.interface)
            .collect(),
    )
}

/// The desktop the session runs, from `XDG_CURRENT_DESKTOP`, in a word.
pub fn desktop() -> Desktop {
    let current = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let has = |name: &str| current.split(':').any(|d| d == name);
    if has("kde") {
        Desktop::Kde
    } else if has("gnome") || has("ubuntu") || has("unity") {
        Desktop::Gnome
    } else if ["sway", "hyprland", "river", "wayfire", "labwc", "niri"]
        .iter()
        .any(|d| has(d))
        // Started from a console, Sway may not set the variable.
        || ["SWAYSOCK", "HYPRLAND_INSTANCE_SIGNATURE"]
            .iter()
            .any(|v| std::env::var_os(v).is_some_and(|s| !s.is_empty()))
    {
        Desktop::Wlroots
    } else {
        Desktop::Other
    }
}

/// The compositor's own name, for what a person reads.
pub fn compositor_name() -> String {
    let current = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let first = current.split(':').next().unwrap_or("").to_ascii_lowercase();
    match first.as_str() {
        "sway" => "Sway".to_owned(),
        "hyprland" => "Hyprland".to_owned(),
        "river" => "river".to_owned(),
        "wayfire" => "Wayfire".to_owned(),
        "labwc" => "labwc".to_owned(),
        "niri" => "niri".to_owned(),
        _ => desktop().name().to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desktop {
    Kde,
    Gnome,
    /// Sway, Hyprland and others whose portal backend is
    /// xdg-desktop-portal-wlr or a relative.
    Wlroots,
    Other,
}

impl Desktop {
    pub fn name(self) -> &'static str {
        match self {
            Desktop::Kde => "KDE Plasma",
            Desktop::Gnome => "GNOME",
            Desktop::Wlroots => "a wlroots-based desktop",
            Desktop::Other => "this desktop",
        }
    }

    /// The portal backend package that gives this desktop screen sharing.
    pub fn portal_package(self) -> &'static str {
        match self {
            Desktop::Kde => "xdg-desktop-portal-kde",
            Desktop::Gnome => "xdg-desktop-portal-gnome",
            Desktop::Wlroots => {
                "xdg-desktop-portal-wlr (or xdg-desktop-portal-hyprland on Hyprland)"
            }
            Desktop::Other => "your desktop's xdg-desktop-portal backend",
        }
    }
}

/// Whether this desktop's clipboard is reached through a data-control
/// protocol (`pace_clipboard::wlr`): KWin's `ext-data-control` sees what
/// every program copies, where XWayland's selections see a native
/// Wayland program's copy only while an X11 window has the focus.
pub fn data_control_wanted() -> bool {
    matches!(desktop(), Desktop::Wlroots | Desktop::Kde | Desktop::Other)
        && globals().is_some_and(|g| {
            g.iter()
                .any(|n| pace_clipboard::wlr::GLOBALS.contains(&n.as_str()))
        })
}

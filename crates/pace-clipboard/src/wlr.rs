//! The clipboard through a compositor's data-control protocol: it tells
//! this client what is copied and lets it read and set the clipboard
//! without a window or the focus, so it works with no XWayland and on a
//! screen nobody is at. wlroots has `wlr-data-control`; KDE has its
//! standard successor, `ext-data-control`, which is the same protocol
//! under another name, so one body (`data_control.inc.rs`) is built for
//! each.
//!
//! What this program put on the clipboard is marked with a type of its
//! own, so its own copy is not heard as someone else's.

use crate::{Board, Promised};
use anyhow::Context;
use pace_protocol::share::Clip;
use std::{sync::Arc, time::Duration};

/// The type that marks this program's own copy.
const MINE: &str = "application/x-pace-remote-own";
/// The types text is offered and taken as, in order of preference.
pub const TEXT: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];
/// The type a picture is offered and taken as.
pub const PNG: &str = "image/png";

/// The names of the data-control globals, for a host to look for.
pub const GLOBALS: [&str; 2] = [
    "ext_data_control_manager_v1",
    "zwlr_data_control_manager_v1",
];

mod ext {
    use device::ExtDataControlDeviceV1 as Device;
    use manager::ExtDataControlManagerV1 as Manager;
    use offer::ExtDataControlOfferV1 as Offer;
    use source::ExtDataControlSourceV1 as Source;
    use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1 as device, ext_data_control_manager_v1 as manager,
        ext_data_control_offer_v1 as offer, ext_data_control_source_v1 as source,
    };
    include!("data_control.inc.rs");
}

mod zwlr {
    use device::ZwlrDataControlDeviceV1 as Device;
    use manager::ZwlrDataControlManagerV1 as Manager;
    use offer::ZwlrDataControlOfferV1 as Offer;
    use source::ZwlrDataControlSourceV1 as Source;
    use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1 as device, zwlr_data_control_manager_v1 as manager,
        zwlr_data_control_offer_v1 as offer, zwlr_data_control_source_v1 as source,
    };
    include!("data_control.inc.rs");
}

/// This compositor's clipboard, through whichever protocol it offers.
pub enum WlrClipboard {
    Ext(Box<ext::DataControl>),
    Zwlr(Box<zwlr::DataControl>),
}

impl WlrClipboard {
    /// Opens the clipboard of the compositor `WAYLAND_DISPLAY` names.
    pub fn connect() -> anyhow::Result<Self> {
        match ext::DataControl::connect() {
            Ok(board) => Ok(Self::Ext(Box::new(board))),
            Err(_) => zwlr::DataControl::connect()
                .map(|board| Self::Zwlr(Box::new(board)))
                .context("the compositor has no data-control protocol"),
        }
    }
}

impl Board for WlrClipboard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        match self {
            Self::Ext(b) => b.wait_for_change(timeout),
            Self::Zwlr(b) => b.wait_for_change(timeout),
        }
    }

    fn read(&mut self) -> anyhow::Result<Clip> {
        match self {
            Self::Ext(b) => b.read(),
            Self::Zwlr(b) => b.read(),
        }
    }

    fn set(&mut self, clip: Clip) -> anyhow::Result<()> {
        match self {
            Self::Ext(b) => b.set(clip),
            Self::Zwlr(b) => b.set(clip),
        }
    }

    fn claim(&mut self, promised: Arc<Promised>) -> anyhow::Result<()> {
        match self {
            Self::Ext(b) => b.claim(promised),
            Self::Zwlr(b) => b.claim(promised),
        }
    }

    fn holds(&self, promised: &Arc<Promised>) -> bool {
        match self {
            Self::Ext(b) => b.holds(promised),
            Self::Zwlr(b) => b.holds(promised),
        }
    }

    fn release(&mut self, promised: &Arc<Promised>) -> anyhow::Result<()> {
        match self {
            Self::Ext(b) => b.release(promised),
            Self::Zwlr(b) => b.release(promised),
        }
    }
}

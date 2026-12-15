//! An AI agent's session, as the host follows it for its mark on the
//! computer's own screen (`Hello::agent`): what it looks at, from its
//! `Looking` messages, and where it points and clicks, from its input.
//! Each change goes to the connected sign's process, which draws the mark
//! (`crate::overlay`), as fractions of the host's monitors.
//!
//! Nothing here is on the frame path: an agent sends a few messages a
//! second at most, and each is a lock and a notify.

use crate::{
    connected::{self, OnSign},
    platform::DesktopArea,
    sign::{AgentMark, Place},
};
use pace_protocol::monitor::{Monitor, Monitors};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// One agent session's mark, kept up to date.
pub struct Following<'a> {
    on: &'a OnSign,
    area: Arc<Mutex<DesktopArea>>,
    monitors: watch::Receiver<Monitors>,
    live: watch::Receiver<crate::settings::Resolved>,
    now: Mutex<Now>,
}

/// What the agent did last.
struct Now {
    mark: AgentMark,
    /// The part of the picture it looks at, in wire fractions.
    part: Option<[u16; 4]>,
    /// Where it last pointed, in wire fractions of the picture.
    pointer: Option<(u16, u16)>,
}

impl<'a> Following<'a> {
    /// The session on `on` is the agent `agent`'s, from the device the
    /// roster calls `device`.
    pub fn start(
        on: &'a OnSign,
        agent: &str,
        device: &str,
        area: Arc<Mutex<DesktopArea>>,
        monitors: watch::Receiver<Monitors>,
        live: watch::Receiver<crate::settings::Resolved>,
    ) -> Self {
        let me = Self {
            on,
            area,
            monitors,
            live,
            now: Mutex::new(Now {
                mark: AgentMark {
                    agent: pace_protocol::text::shown_within(agent, 48).into_owned(),
                    device: if device.is_empty() {
                        "Unnamed Device".to_owned()
                    } else {
                        pace_protocol::text::shown_within(device, 48).into_owned()
                    },
                    outline: Vec::new(),
                    pointer: None,
                    clicks: 0,
                    marks: true,
                    main: None,
                },
                part: None,
                pointer: None,
            }),
        };
        me.publish(|_| {});
        me
    }

    /// It looks at `part` of the picture now, or all of it.
    pub fn looking(&self, part: Option<[u16; 4]>) {
        self.publish(|now| now.part = part);
    }

    /// It put the pointer at `(x, y)`, wire fractions of the picture.
    pub fn pointed(&self, x: u16, y: u16) {
        self.publish(|now| now.pointer = Some((x, y)));
    }

    /// It pressed a mouse button.
    pub fn clicked(&self) {
        self.publish(|now| now.mark.clicks = now.mark.clicks.wrapping_add(1));
    }

    /// Whether the agent points at its own chip, or near it, on this
    /// computer's screen: a click there waits for the chip to move away.
    pub fn on_chip(&self) -> bool {
        let Some((x, y)) = self.now.lock().unwrap_or_else(|e| e.into_inner()).pointer else {
            return false;
        };
        let area = *self.area.lock().unwrap_or_else(|e| e.into_inner());
        let x = area.left + (f64::from(x) / 65535.0 * f64::from(area.width)) as i32;
        let y = area.top + (f64::from(y) / 65535.0 * f64::from(area.height)) as i32;
        connected::on_chip(x, y)
    }

    /// The owner's setting, or what the picture shows, may have changed.
    pub fn refresh(&self) {
        self.publish(|_| {});
    }

    fn publish(&self, change: impl FnOnce(&mut Now)) {
        let area = *self.area.lock().unwrap_or_else(|e| e.into_inner());
        let list = self.monitors.borrow().monitors.clone();
        let marks = self.live.borrow().bool("agent-marks");
        let mark = {
            let mut now = self.now.lock().unwrap_or_else(|e| e.into_inner());
            change(&mut now);
            let whole = [0, 0, 65535, 65535];
            let part = now.part.unwrap_or(whole).map(|v| f64::from(v) / 65535.0);
            now.mark.outline = places(area, part, &list);
            now.mark.pointer = now.pointer.and_then(|(x, y)| {
                let (x, y) = (f64::from(x) / 65535.0, f64::from(y) / 65535.0);
                spot(area, (x, y), &list)
            });
            now.mark.marks = marks;
            now.mark.main = list.iter().find(|m| m.primary).or(list.first()).cloned();
            now.mark.clone()
        };
        tracing::debug!(?area, monitors = list.len(), ?mark, "an agent's mark");
        connected::agent(self.on, mark);
    }
}

/// The part `part` (fractions of `area`) on each monitor it covers.
fn places(area: DesktopArea, part: [f64; 4], monitors: &[Monitor]) -> Vec<Place> {
    let (w, h) = (f64::from(area.width), f64::from(area.height));
    let x0 = f64::from(area.left) + part[0].min(part[2]) * w;
    let x1 = f64::from(area.left) + part[0].max(part[2]) * w;
    let y0 = f64::from(area.top) + part[1].min(part[3]) * h;
    let y1 = f64::from(area.top) + part[1].max(part[3]) * h;
    monitors
        .iter()
        .filter_map(|m| {
            let (mx, my) = (f64::from(m.x), f64::from(m.y));
            let (mw, mh) = (f64::from(m.width.max(1)), f64::from(m.height.max(1)));
            let (ix0, ix1) = (x0.max(mx), x1.min(mx + mw));
            let (iy0, iy1) = (y0.max(my), y1.min(my + mh));
            (ix1 - ix0 >= 1.0 && iy1 - iy0 >= 1.0).then(|| Place {
                monitor: m.clone(),
                part: [
                    ((ix0 - mx) / mw) as f32,
                    ((iy0 - my) / mh) as f32,
                    ((ix1 - mx) / mw) as f32,
                    ((iy1 - my) / mh) as f32,
                ],
            })
        })
        .collect()
}

/// The point `at` (fractions of `area`) on the monitor that holds it.
fn spot(area: DesktopArea, at: (f64, f64), monitors: &[Monitor]) -> Option<Place> {
    let x = f64::from(area.left) + at.0 * f64::from(area.width);
    let y = f64::from(area.top) + at.1 * f64::from(area.height);
    let m = monitors.iter().find(|m| {
        let (mx, my) = (f64::from(m.x), f64::from(m.y));
        x >= mx && y >= my && x < mx + f64::from(m.width) && y < my + f64::from(m.height)
    })?;
    let fx = ((x - f64::from(m.x)) / f64::from(m.width.max(1))) as f32;
    let fy = ((y - f64::from(m.y)) / f64::from(m.height.max(1))) as f32;
    Some(Place {
        monitor: m.clone(),
        part: [fx, fy, fx, fy],
    })
}

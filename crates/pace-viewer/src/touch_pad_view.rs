//! The touch controller on a desktop's picture: the app's screen tabs and
//! the viewer's window both hold one of these over a session, on a
//! touchscreen laptop. Where each control goes, what it sends, the layouts
//! kept for the device and the edit mode are `pace_client::TouchGamepad`'s,
//! as on the phones and tablets; this keeps the fingers it holds, what it
//! shows, and what to draw, in shapes either program paints in its own way.
//!
//! Places are in the picture's area, in the window's logical units (an
//! egui point in the app, an SDL window unit in the viewer), from its top
//! left corner.

use crate::{
    motion::{self, Kind, Tween},
    touch_prefs::words,
};
use pace_client::{
    PadControl, PadControlKind, PadEdit, PadFold, PadLive, Session, TouchGamepad,
    touch::{RawTouch, TouchPhase},
};
use pace_protocol::gamepad::buttons as b;
use std::{path::Path, sync::Arc};

/// The id a mouse's button stands under as a finger, while a layout is
/// edited with it.
pub const MOUSE_FINGER: u64 = u64::MAX - 1;

/// A button of the edit bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarButton {
    Reset,
    Smaller,
    Larger,
    Done,
}

impl BarButton {
    pub const ALL: [Self; 4] = [Self::Reset, Self::Smaller, Self::Larger, Self::Done];

    /// Its words: Smaller and Larger are drawn as − and +, and named so.
    pub fn name(self) -> &'static str {
        match self {
            Self::Reset => words::RESET_LAYOUT,
            Self::Smaller => words::SMALLER,
            Self::Larger => words::LARGER,
            Self::Done => words::DONE,
        }
    }

    /// What is written on it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Smaller => "\u{2212}",
            Self::Larger => "+",
            other => other.name(),
        }
    }
}

/// Something to draw, in the picture area's units, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum PadShape {
    /// The whole area darkened this much (0 to 255) while editing.
    Backdrop { alpha: u8 },
    /// A rounded rectangle: left, top, width, height, its corner, the
    /// fill and the line (each RGBA; a line of alpha 0 is none).
    Round {
        rect: [f32; 4],
        radius: f32,
        fill: [u8; 4],
        line: [u8; 4],
    },
    /// A closed line through these points, this wide: Guide's house,
    /// which the brand's fonts have no character for. The phones and
    /// tablets draw the same house.
    Line {
        points: Vec<(f32, f32)>,
        width: f32,
        color: [u8; 4],
    },
    /// Words centered here, this tall (the font's size).
    Label {
        center: (f32, f32),
        text: String,
        size: f32,
        color: [u8; 4],
    },
}

/// How wide the controls' lines are.
pub const LINE: f32 = 1.5;

/// The controller over one session's picture.
pub struct DeskPad {
    pad: Arc<TouchGamepad>,
    controls: Vec<PadControl>,
    live: Option<PadLive>,
    edit: Option<PadEdit>,
    size: (f32, f32),
    /// Fingers the pad holds while it plays.
    fingers: Vec<u64>,
    dim: Tween,
    /// Where the edit bar was last drawn, and its buttons, set by the
    /// program that draws it: a finger there is the bar's.
    bar: Option<[f32; 4]>,
    buttons: Vec<(BarButton, [f32; 4])>,
    /// A finger or the mouse pressing a bar button.
    pressing: Option<(u64, BarButton)>,
}

impl DeskPad {
    /// Puts a controller on `session`'s computer, keeping its layouts in
    /// `data_dir` (the viewer's data folder, which the app's tabs share).
    /// The notice's lines when `host`, the computer, takes no controller.
    pub fn show(session: &Arc<Session>, data_dir: &Path, host: &str) -> Result<Self, Vec<String>> {
        let pad = TouchGamepad::new(session.clone());
        pad.keep_layouts_in(data_dir.to_string_lossy().into_owned());
        if !pad.show() {
            return Err(pace_client::says(pace_client::Moment::NoTouchController {
                host: host.to_owned(),
                why: session.touch_controller_off(host.to_owned()),
            }));
        }
        Ok(Self {
            pad,
            controls: Vec::new(),
            live: None,
            edit: None,
            size: (0.0, 0.0),
            fingers: Vec::with_capacity(4),
            dim: Tween::default(),
            bar: None,
            buttons: Vec::new(),
            pressing: None,
        })
    }

    /// The picture's area, in its units. A desktop window is never held
    /// any way but one, and has no system bars over it.
    pub fn set_surface(&mut self, width: f32, height: f32) {
        if (width, height) == self.size || width < 1.0 || height < 1.0 {
            return;
        }
        self.size = (width, height);
        self.controls = self.pad.set_surface(
            f64::from(width),
            f64::from(height),
            0.0,
            0.0,
            0.0,
            0.0,
            PadFold::None,
        );
        self.fingers.clear();
        if self.edit.is_some() {
            self.edit = Some(self.pad.edit_touches(Vec::new()));
        }
    }

    pub fn editing(&self) -> bool {
        self.edit.is_some()
    }

    /// Whether a finger coming down here is the pad's: on a control, or
    /// anywhere while the layout is edited but on the edit bar, which is
    /// the program's own.
    pub fn takes(&self, x: f32, y: f32) -> bool {
        if self.on_bar(x, y) {
            return false;
        }
        self.pad.hit(f64::from(x), f64::from(y))
    }

    /// Whether this point is on the edit bar.
    pub fn on_bar(&self, x: f32, y: f32) -> bool {
        self.edit.is_some() && self.bar.is_some_and(|r| inside(r, x, y))
    }

    /// A finger's change. True when what is drawn changed.
    pub fn touch(&mut self, id: u64, x: f32, y: f32, phase: TouchPhase) -> bool {
        let raw = RawTouch {
            id,
            x: f64::from(x),
            y: f64::from(y),
            phase,
        };
        if self.edit.is_some() {
            match phase {
                TouchPhase::Down => self.fingers.push(id),
                TouchPhase::Up | TouchPhase::Canceled => self.fingers.retain(|f| *f != id),
                TouchPhase::Moved => {}
            }
            let now = self.pad.edit_touches(vec![raw]);
            return self.edit.replace(now.clone()) != Some(now);
        }
        match phase {
            TouchPhase::Down => self.fingers.push(id),
            _ if !self.fingers.contains(&id) => return false,
            TouchPhase::Up | TouchPhase::Canceled => self.fingers.retain(|f| *f != id),
            TouchPhase::Moved => {}
        }
        let now = self.pad.touches(vec![raw]);
        self.live.replace(now.clone()) != Some(now)
    }

    /// Lets go of every finger: the window lost the focus.
    pub fn release_all(&mut self) {
        self.pressing = None;
        let fingers = std::mem::take(&mut self.fingers);
        if self.edit.is_some() {
            let canceled = fingers
                .into_iter()
                .map(|id| RawTouch {
                    id,
                    x: 0.0,
                    y: 0.0,
                    phase: TouchPhase::Canceled,
                })
                .collect();
            self.edit = Some(self.pad.edit_touches(canceled));
        } else {
            self.live = Some(self.pad.release_all());
        }
    }

    pub fn begin_edit(&mut self) {
        if self.edit.is_none() {
            self.fingers.clear();
            self.live = None;
            self.edit = Some(self.pad.begin_edit());
            self.dim.toward(true, motion::now(), Kind::Enter);
        }
    }

    /// Done editing: the layout is kept, and the pad plays again.
    pub fn end_edit(&mut self) {
        if self.edit.take().is_some() {
            self.controls = self.pad.end_edit();
            self.bar = None;
            self.buttons.clear();
            self.pressing = None;
            self.dim.toward(false, motion::now(), Kind::Enter);
        }
    }

    /// Does what an edit bar button says.
    pub fn press(&mut self, button: BarButton) {
        if !self.enabled(button) {
            return;
        }
        match button {
            BarButton::Reset => self.edit = Some(self.pad.reset_layout()),
            BarButton::Smaller => self.edit = Some(self.pad.edit_size(false)),
            BarButton::Larger => self.edit = Some(self.pad.edit_size(true)),
            BarButton::Done => self.end_edit(),
        }
    }

    /// Whether a bar button does anything now.
    pub fn enabled(&self, button: BarButton) -> bool {
        let Some(edit) = &self.edit else { return false };
        match button {
            BarButton::Reset => edit.changed,
            BarButton::Smaller => edit.can_shrink,
            BarButton::Larger => edit.can_grow,
            BarButton::Done => true,
        }
    }

    /// The edit bar's hint.
    pub fn hint(&self) -> &'static str {
        match self.edit.as_ref().and_then(|e| e.selected) {
            Some(_) => words::EDIT_HINT_PICKED,
            None => words::EDIT_HINT,
        }
    }

    /// Whether the edit bar shows: while editing, and not while a control
    /// is being moved, so it keeps out of the way.
    pub fn bar_shown(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| !e.moving)
    }

    /// Where an edit bar `w` by `h` goes: its top left corner. Where the
    /// controls leave it room (the core says where), else at the edge away
    /// from the control picked.
    pub fn bar_place(&self, w: f32, h: f32, gap: f32) -> (f32, f32) {
        if let Some(spot) = self.pad.pill_spot(f64::from(w), f64::from(h)) {
            return (spot.x as f32, spot.y as f32);
        }
        let picked = self
            .edit
            .as_ref()
            .and_then(|e| e.controls.iter().find(|c| Some(c.id) == e.selected));
        let low = picked.is_none_or(|c| (c.y + c.height / 2.0) as f32 >= self.size.1 / 2.0);
        let x = ((self.size.0 - w) / 2.0).max(0.0);
        let y = if low { gap } else { self.size.1 - gap - h };
        (x, y)
    }

    /// The program drew the edit bar here, with these buttons.
    pub fn bar_drawn(&mut self, bar: Option<[f32; 4]>, buttons: Vec<(BarButton, [f32; 4])>) {
        self.bar = bar;
        self.buttons = buttons;
    }

    /// A finger or the mouse on the edit bar, for a program whose bar
    /// takes no input of its own (the viewer's). True when it was the
    /// bar's.
    pub fn bar_input(&mut self, id: u64, x: f32, y: f32, phase: TouchPhase) -> bool {
        let at = self
            .buttons
            .iter()
            .find(|(_, r)| inside(*r, x, y))
            .map(|(b, _)| *b);
        match phase {
            TouchPhase::Down => {
                if !self.on_bar(x, y) {
                    return false;
                }
                self.pressing = at.map(|b| (id, b));
                true
            }
            _ => {
                let Some((finger, button)) = self.pressing else {
                    return false;
                };
                if finger != id {
                    return false;
                }
                if phase == TouchPhase::Up {
                    self.pressing = None;
                    if at == Some(button) {
                        self.press(button);
                    }
                } else if phase == TouchPhase::Canceled {
                    self.pressing = None;
                }
                true
            }
        }
    }

    /// The bar button held down now, for drawing it pressed.
    pub fn pressed(&self) -> Option<BarButton> {
        self.pressing.map(|(_, b)| b)
    }

    /// Whether something drawn is still on its way.
    pub fn moving(&self) -> bool {
        self.dim.moving(motion::now())
    }

    /// What to draw, in order.
    pub fn shapes(&self) -> Vec<PadShape> {
        let mut out = Vec::with_capacity(self.controls.len() + 8);
        let dim = self.dim.value(motion::now());
        if dim > 0.0 {
            out.push(PadShape::Backdrop {
                alpha: (115.0 * dim) as u8,
            });
        }
        let controls = self.edit.as_ref().map_or(&self.controls, |e| &e.controls);
        let pressed = self
            .live
            .as_ref()
            .map(|l| l.pressed.as_slice())
            .unwrap_or(&[]);
        let picked = self.edit.as_ref().and_then(|e| e.selected);
        for c in controls {
            let held = pressed.contains(&c.id);
            // The control picked while editing is lit, as a held one is,
            // with a whole line: the accent is too dark for this ground.
            let accented = picked == Some(c.id);
            let (fill, line) = if accented {
                ([255, 255, 255, 107], [255, 255, 255, 255])
            } else if held {
                ([255, 255, 255, 107], [255, 255, 255, 217])
            } else {
                ([255, 255, 255, 36], [255, 255, 255, 102])
            };
            let rect = [c.x as f32, c.y as f32, c.width as f32, c.height as f32];
            match c.kind {
                PadControlKind::Button | PadControlKind::Pill => {
                    out.push(PadShape::Round {
                        rect,
                        radius: rect[2].min(rect[3]) / 2.0,
                        fill,
                        line,
                    });
                    let center = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
                    let size = 15.0f32.min(rect[3] * 0.36);
                    if c.label == "\u{2302}" {
                        // A house, drawn in the brand's line.
                        let k = size * 1.1;
                        out.push(PadShape::Line {
                            points: [
                                (-0.38, 0.42),
                                (-0.38, -0.05),
                                (0.0, -0.42),
                                (0.38, -0.05),
                                (0.38, 0.42),
                            ]
                            .iter()
                            .map(|(x, y)| (center.0 + x * k, center.1 + y * k))
                            .collect(),
                            width: LINE,
                            color: [255, 255, 255, 235],
                        });
                    } else {
                        out.push(PadShape::Label {
                            center,
                            text: c.label.clone(),
                            size,
                            color: [255, 255, 255, 235],
                        });
                    }
                }
                PadControlKind::Stick => {
                    out.push(PadShape::Round {
                        rect,
                        radius: rect[2] / 2.0,
                        fill,
                        line,
                    });
                    let live = self.live.as_ref();
                    let (kx, ky) = if c.right_stick {
                        live.map_or((0.0, 0.0), |l| (l.right_x, l.right_y))
                    } else {
                        live.map_or((0.0, 0.0), |l| (l.left_x, l.left_y))
                    };
                    let knob = rect[2] * 0.42;
                    let travel = (rect[2] - knob) / 2.0;
                    let (cx, cy) = (
                        rect[0] + rect[2] / 2.0 + kx as f32 * travel,
                        rect[1] + rect[3] / 2.0 + ky as f32 * travel,
                    );
                    out.push(PadShape::Round {
                        rect: [cx - knob / 2.0, cy - knob / 2.0, knob, knob],
                        radius: knob / 2.0,
                        fill: [255, 255, 255, 140],
                        line: [0; 4],
                    });
                }
                PadControlKind::DPad => {
                    let held = self.live.as_ref().map_or(0, |l| l.dpad);
                    let arm = rect[2] / 3.0;
                    let (l, t, r, bottom) =
                        (rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]);
                    for (x, y, bit) in [
                        (l + arm, t, b::DPAD_UP),
                        (l + arm, bottom - arm, b::DPAD_DOWN),
                        (l, t + arm, b::DPAD_LEFT),
                        (r - arm, t + arm, b::DPAD_RIGHT),
                    ] {
                        let on = held & bit != 0;
                        let (fill, line) = if accented {
                            (fill, line)
                        } else if on {
                            ([255, 255, 255, 128], [255, 255, 255, 217])
                        } else {
                            ([255, 255, 255, 36], [255, 255, 255, 102])
                        };
                        out.push(PadShape::Round {
                            rect: [x + 1.0, y + 1.0, arm - 2.0, arm - 2.0],
                            radius: 5.0,
                            fill,
                            line,
                        });
                    }
                }
            }
        }
        out
    }
}

impl Drop for DeskPad {
    fn drop(&mut self) {
        self.pad.hide();
    }
}

fn inside([l, t, w, h]: [f32; 4], x: f32, y: f32) -> bool {
    x >= l && x < l + w && y >= t && y < t + h
}

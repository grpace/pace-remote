//! Drawing a flow (`pace_client::flow`): the one place this app turns a
//! flow's screen into widgets, and does what a flow asks of it.
//!
//! A flow is a walk a person takes through a change to their fleet
//! (creating it, adding a machine, using the recovery code…). Its steps,
//! its words and its work are in `pace-client`, shared with the phone and
//! tablet apps; here each kind of block is drawn once with the kit, as a
//! dialog or as a page. Nothing in this file knows which flow it draws.

use crate::{
    app::App,
    fleet::plain,
    ops::Problem,
    theme::{self, Type, size, space},
    widgets::{self, Button},
};
use eframe::egui::{self, Id, Ui};
use pace_client::{
    Block, Device, Effect, Flow, FlowButton, FlowKind, FlowListener, Screen,
    flow::{
        Action, ActionsLook, ActivityRow, ButtonRole, CodeLook, FieldKind, LampKind, StepState,
        TextStyle, ToggleLook, Tone,
    },
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// One flow the app is walking: the flow, and its screen as last read.
pub struct Walk {
    pub flow: Arc<Flow>,
    /// Invite a Guest's computer, for a walk kept to hear knocks after its
    /// dialog closed (`App::let_go_flow`): a new one for it takes over.
    pub invite_for: Option<String>,
    /// Join as a Guest: on a device in no fleet, the only thing on screen.
    pub joins: bool,
    screen: Screen,
    read: Instant,
    /// The flow said it changed.
    changed: Arc<AtomicBool>,
    /// The join code a screen shows, as a QR code: made once per code.
    qr: Option<(String, (usize, Vec<bool>))>,
    /// The person pressed or switched something since this was last read.
    acted: bool,
    /// The screen whose field last took the keyboard: its title and the
    /// field the flow said takes it, so a new one (switching tabs) does.
    focused_step: Option<(String, Option<String>)>,
    /// The field to give the keyboard to as it is next drawn.
    focus: Option<String>,
    /// Drawing a step's content, whose words start at its left: a code
    /// there lines up with them rather than centering under them.
    in_step: bool,
    /// Drawn as a page (first run, This Computer), not in a dialog: a
    /// stack of buttons takes the column's width.
    on_page: bool,
    /// A tab of a segmented bar was chosen: the dialog takes the new
    /// view's height (its buttons move with a view switched on purpose).
    reshaped: bool,
    /// The answers its banners offer now ("Let In Sam"), none before its
    /// first pass, and those new this pass: a request someone just made,
    /// or a question a press raised, scrolls into view wherever its
    /// banner sits (a knock at the top, a confirmation beside the guest it
    /// removes). Nothing moves as it opens.
    asks: Option<Vec<String>>,
    fresh: Vec<String>,
    /// What makes this walk's widgets its own: two flows on screen at
    /// once (a dialog over the first-run page) each have a field called
    /// "name", and egui keys a widget's state by its id.
    salt: usize,
}

/// Wakes the window when a flow changes on one of its own threads.
struct Repaint {
    ctx: egui::Context,
    changed: Arc<AtomicBool>,
}

impl FlowListener for Repaint {
    fn changed(&self) {
        self.changed.store(true, Ordering::Relaxed);
        self.ctx.request_repaint();
    }
}

impl Walk {
    pub fn start(device: &Arc<Device>, kind: FlowKind, ctx: &egui::Context) -> Self {
        let invite_for = match &kind {
            FlowKind::InviteGuest { computer } => Some(computer.clone()),
            _ => None,
        };
        let joins = matches!(kind, FlowKind::JoinAsGuest { .. });
        let flow = device.clone().start_flow(kind);
        let changed = Arc::new(AtomicBool::new(false));
        flow.watch(Arc::new(Repaint {
            ctx: ctx.clone(),
            changed: changed.clone(),
        }));
        Self {
            invite_for,
            joins,
            screen: flow.screen(),
            salt: Arc::as_ptr(&flow) as usize,
            reshaped: false,
            asks: None,
            fresh: Vec::new(),
            flow,
            read: Instant::now(),
            changed,
            qr: None,
            acted: false,
            focused_step: None,
            focus: None,
            in_step: false,
            on_page: false,
        }
    }

    /// When a screen first shows the field the flow says the person types
    /// in now (`focus`), it gets the keyboard.
    fn focus_field(&mut self, screen: &Screen) {
        let wanted = screen.blocks.iter().find_map(|b| match b {
            Block::Field {
                id,
                enabled: true,
                focus: true,
                ..
            } => Some(id.clone()),
            _ => None,
        });
        let key = (screen.title.clone(), wanted.clone());
        if self.focused_step.as_ref() == Some(&key) {
            return;
        }
        self.focused_step = Some(key);
        self.focus = wanted;
    }

    /// The screen to draw: read again when the flow changed, and a few
    /// times a second besides (a screen can follow what the flow does not
    /// hear of: Tailscale coming on, the host's checks).
    pub fn screen(&mut self) -> &Screen {
        if self.changed.swap(false, Ordering::Relaxed)
            || self.read.elapsed() > Duration::from_millis(250)
        {
            self.screen = self.flow.screen();
            self.read = Instant::now();
        }
        &self.screen
    }

    /// Whether a segmented bar switched its view since this was asked.
    pub fn take_reshaped(&mut self) -> bool {
        std::mem::take(&mut self.reshaped)
    }

    /// Whether the flow is over.
    pub fn finished(&mut self) -> bool {
        self.screen().finished
    }

    fn touch(&self) {
        self.changed.store(true, Ordering::Relaxed);
    }
}

/// What the person did to a screen while it was drawn.
#[derive(Default)]
struct Did {
    texts: Vec<(String, String)>,
    toggles: Vec<(String, bool)>,
    pressed: Option<String>,
    /// Enter in a field: the step's main button.
    submit: bool,
}

fn lamp(lamp: LampKind) -> Option<widgets::Lamp> {
    match lamp {
        LampKind::Idle => Some(widgets::Lamp::Idle),
        LampKind::Live => Some(widgets::Lamp::Live),
        LampKind::Good => None,
        LampKind::Warning => Some(widgets::Lamp::Attention),
        LampKind::Failed => Some(widgets::Lamp::Failed),
    }
}

/// Draws a flow status: a quiet muted check mark for `LampKind::Good`, or a
/// status lamp otherwise.
pub(crate) fn flow_status(ui: &mut Ui, l: LampKind, word: &str) -> egui::Response {
    match lamp(l) {
        Some(l) => widgets::status(ui, l, word),
        None => widgets::passed(ui, word),
    }
}

/// Quiet muted pill for non-status badges like `"Recommended"` — no green lamp.
fn quiet_badge(ui: &mut Ui, word: &str) {
    let p = theme::palette(ui.ctx());
    let g = widgets::galley(ui, word, Type::Status, p.muted);
    let pad = egui::vec2(space::S2, 2.0);
    let (rect, response) = ui.allocate_exact_size(g.size() + pad * 2.0, egui::Sense::hover());
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(theme::radius::KEY as u8),
        p.sunken,
        egui::Stroke::new(theme::size::BORDER, p.border),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(rect.min + pad, g, p.muted);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, word));
}

fn banner_tone(tone: Tone) -> widgets::Tone {
    match tone {
        Tone::Live => widgets::Tone::Live,
        Tone::Good => widgets::Tone::Done,
        Tone::Working => widgets::Tone::Working,
        Tone::Warning => widgets::Tone::Attention,
        Tone::Danger => widgets::Tone::Failed,
    }
}

/// One of a flow's buttons, in its role's look. True when pressed.
fn flow_button_widget<'a>(b: &'a FlowButton) -> Button<'a> {
    let label = b.busy.as_deref().unwrap_or(&b.label);
    let look = match b.role {
        ButtonRole::Primary => Button::primary(&b.label),
        ButtonRole::Secondary | ButtonRole::Close | ButtonRole::Done => Button::secondary(&b.label),
        // Standing alone in a flow (Use Recovery Code, Stop Waiting, Back),
        // a Quiet button's bare words read as text: it wears the
        // Secondary's outline, so it is seen to be pressable.
        ButtonRole::Quiet => Button::secondary(&b.label),
        ButtonRole::Danger => Button::danger(&b.label),
        ButtonRole::Destructive => Button::secondary(&b.label).danger_text(),
    };
    let look = look.busy(b.busy.is_some(), label);
    if b.why.is_empty() {
        look.enabled(b.enabled)
    } else {
        look.disabled_because(!b.enabled, &b.why)
    }
}

fn button(ui: &mut Ui, b: &FlowButton) -> bool {
    flow_button_widget(b).show(ui).clicked() && b.enabled && b.busy.is_none()
}

/// A choice that says what it does, as a full-width choice row.
fn choice_row(ui: &mut Ui, b: &FlowButton, text: &str) -> bool {
    let pressed = choice_row_only(ui, b, text);
    why_under(ui, b);
    pressed
}

/// Why a button cannot be pressed now, under it in Small, muted, as on
/// every platform (its tooltip says it too).
fn why_under(ui: &mut Ui, b: &FlowButton) {
    if !b.enabled && !b.why.is_empty() {
        let p = theme::palette(ui.ctx());
        widgets::text(ui, plain(&b.why), Type::Small, p.muted);
    }
}

fn choice_row_only(ui: &mut Ui, b: &FlowButton, text: &str) -> bool {
    let look = match b.role {
        ButtonRole::Primary => widgets::ChoiceLook::Primary,
        ButtonRole::Danger | ButtonRole::Destructive => widgets::ChoiceLook::Danger,
        _ => widgets::ChoiceLook::Secondary,
    };
    widgets::ChoiceRow {
        label: &b.label,
        text,
        look,
        icon: None,
        enabled: b.enabled,
        why_disabled: &b.why,
        busy: b.busy.as_deref(),
    }
    .show(ui)
    .clicked()
        && b.enabled
        && b.busy.is_none()
}

/// Whether a block is a Quiet action that rides on the line above it.
fn is_beside(block: &Block) -> bool {
    matches!(
        block,
        Block::Actions {
            look: ActionsLook::Beside,
            ..
        }
    )
}

/// A Quiet action on the line of a heading or a finished step: its words
/// in the text's column, its fill under the pointer only.
fn beside_button(ui: &mut Ui, b: &FlowButton) -> bool {
    // With the soft fill at rest: beside a heading, bare words read as
    // text (brand/README.md, "Button").
    let look = Button::quiet(b.busy.as_deref().unwrap_or(&b.label))
        .soft()
        .busy(b.busy.is_some(), b.busy.as_deref().unwrap_or(&b.label));
    let look = if b.why.is_empty() {
        look.enabled(b.enabled)
    } else {
        look.disabled_because(!b.enabled, &b.why)
    };
    look.show(ui).clicked() && b.enabled && b.busy.is_none()
}

/// A time as the app shows times: 24-hour, the same on every platform.
fn local_time(row: &ActivityRow) -> String {
    match chrono::DateTime::from_timestamp(row.when as i64, 0) {
        Some(t) if row.when > 0 => t
            .with_timezone(&chrono::Local)
            .format("%b %-d, %H:%M")
            .to_string(),
        // A time another computer wrote that is not a time: its own
        // characters.
        _ => row.time.clone(),
    }
}

/// One logged action: which device did what, how it ended, from where
/// and when, and who else holds the entry.
fn activity_row(ui: &mut Ui, row: &ActivityRow) {
    let p = theme::palette(ui.ctx());
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = space::S1;
        // The title's line is the line's own height, so what is under it
        // stays with it rather than floating a control's height below.
        let line = theme::line(ui.ctx(), Type::Label);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), line),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                // What was asked; the status says, once, how it ended.
                widgets::text(ui, &row.title, Type::Label, p.text);
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| match row.lamp {
                        Some(l) => flow_status(ui, l, &row.word),
                        None => widgets::passed(ui, &row.word),
                    },
                );
            },
        );
        widgets::text(
            ui,
            format!("{}, {}.", row.from, local_time(row)),
            Type::Small,
            p.muted,
        );
        if !row.code.is_empty() {
            widgets::text(ui, &row.code, Type::Code, p.text);
        }
        if !row.why.is_empty() {
            let color = if row.lamp == Some(LampKind::Failed) {
                p.danger_text
            } else {
                p.warning_text
            };
            widgets::text(ui, plain(&row.why), Type::Small, color);
        }
        if !row.kept.is_empty() {
            widgets::text(ui, &row.kept, Type::Small, p.muted);
        }
        if !row.dispute.is_empty() {
            widgets::text(ui, &row.dispute, Type::Small, p.danger_text);
        }
    });
}

impl Walk {
    /// The invite block (brand/README.md, "Invite Link"): its QR code
    /// (opening large) and Copy Link. The link itself is never shown: it is
    /// a key to hand over, not words to read. A desktop has no share sheet
    /// to offer.
    fn invite_link(
        &mut self,
        ui: &mut Ui,
        text: &str,
        large: Option<&pace_client::flow::LargeCode>,
    ) {
        ui.vertical_centered(|ui| {
            if self.qr_button(ui, text, 176.0)
                && let Some(large) = large
            {
                widgets::show_large(ui.ctx(), widgets::Large::from(large));
            }
            ui.add_space(space::S2);
            let id = Id::unique(("flow-link", self.salt, text));
            let copied = widgets::was_copied(ui, id);
            // Copied keeps the width Copy Link had: nothing moves.
            let wide = Button::secondary("Copy Link")
                .icon(widgets::Icon::Copy)
                .width(ui)
                .max(size::BUTTON_MIN);
            if Button::secondary(if copied { "Copied" } else { "Copy Link" })
                .icon(if copied {
                    widgets::Icon::Check
                } else {
                    widgets::Icon::Copy
                })
                .min_width(wide)
                .show(ui)
                .clicked()
            {
                widgets::copy_now(ui, id, text);
            }
        });
    }

    /// The QR panel of `value`, made once per value; true when clicked.
    fn qr_button(&mut self, ui: &mut Ui, value: &str, side: f32) -> bool {
        if self.qr.as_ref().is_none_or(|(code, _)| code != value) {
            let qr = pace_cli::qr_modules(value).unwrap_or_default();
            self.qr = Some((value.to_owned(), qr));
        }
        match &self.qr {
            Some((_, qr)) if qr.0 > 0 => widgets::qr_button(ui, qr, side),
            _ => false,
        }
    }

    /// Draws `blocks` from top to bottom. A step's heading takes the
    /// blocks after it as its content, up to the next step.
    fn blocks(&mut self, ui: &mut Ui, blocks: &[Block], did: &mut Did) {
        let mut at = 0;
        while at < blocks.len() {
            if let Block::Step {
                number,
                title,
                state,
            } = &blocks[at]
            {
                let end = blocks[at + 1..]
                    .iter()
                    .position(|b| matches!(b, Block::Step { .. }))
                    .map_or(blocks.len(), |i| at + 1 + i);
                let state = match state {
                    StepState::Done => widgets::StepState::Done,
                    StepState::Current => widgets::StepState::Current,
                    StepState::Later => widgets::StepState::Later,
                };
                // A finished step's way back (Edit Name) rides on its line.
                let (beside, inner): (Vec<&Block>, Vec<&Block>) =
                    blocks[at + 1..end].iter().partition(|b| is_beside(b));
                let inner: Vec<Block> = inner.into_iter().cloned().collect();
                let mut pressed = None;
                widgets::step(
                    ui,
                    *number as usize,
                    state,
                    title,
                    |ui| {
                        for b in beside {
                            if let Block::Actions { actions, .. } = b {
                                for a in actions {
                                    if beside_button(ui, &a.button) {
                                        pressed = Some(a.button.id.clone());
                                    }
                                }
                            }
                        }
                    },
                    |ui| {
                        self.in_step = true;
                        self.run(ui, &inner, did);
                        self.in_step = false;
                    },
                );
                if let Some(id) = pressed {
                    did.pressed = Some(id);
                }
                at = end;
            } else {
                let next = blocks[at + 1..]
                    .iter()
                    .position(|b| matches!(b, Block::Step { .. }))
                    .map_or(blocks.len(), |i| at + 1 + i);
                self.run(ui, &blocks[at..next], did);
                at = next;
            }
        }
    }

    /// Blocks in a row of steps' content, in order. A heading with a
    /// Quiet action beside it shares its line.
    fn run(&mut self, ui: &mut Ui, blocks: &[Block], did: &mut Did) {
        let mut at = 0;
        while at < blocks.len() {
            if let (Block::Heading { text }, Some(next)) = (&blocks[at], blocks.get(at + 1))
                && is_beside(next)
            {
                ui.add_space(space::S2);
                ui.horizontal(|ui| {
                    widgets::section_title(ui, text);
                    self.beside(ui, next, did);
                });
                at += 2;
            } else {
                self.block(ui, &blocks[at], did);
                at += 1;
            }
        }
    }

    /// A Quiet action at the right of the line it shares.
    fn beside(&mut self, ui: &mut Ui, block: &Block, did: &mut Did) {
        if let Block::Actions { actions, .. } = block {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for a in actions {
                    if beside_button(ui, &a.button) {
                        did.pressed = Some(a.button.id.clone());
                    }
                }
            });
        }
    }

    /// A group of actions as the flow says to draw it (brand/README.md,
    /// "Button Groups and Choice Rows"): choice rows of one width; or a
    /// stack whose buttons share one width, the column's on a page and
    /// the widest in a dialog, each with its sentence under it.
    fn actions(&mut self, ui: &mut Ui, look: ActionsLook, actions: &[Action], did: &mut Did) {
        let p = theme::palette(ui.ctx());
        match look {
            ActionsLook::Choices => {
                ui.add_space(space::S1);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = space::S2;
                    for a in actions {
                        if choice_row(ui, &a.button, &plain(&a.text)) {
                            did.pressed = Some(a.button.id.clone());
                        }
                    }
                });
            }
            ActionsLook::Beside => {
                ui.horizontal(|ui| {
                    self.beside(
                        ui,
                        &Block::Actions {
                            look,
                            actions: actions.to_vec(),
                        },
                        did,
                    )
                });
            }
            // On a page, what fixes the status above sits at the right, side
            // by side at the Settings Row's control width, as Settings'
            // buttons do; in a dialog, as a stack.
            ActionsLook::Fix if self.on_page => {
                let width = crate::pages::settings_button_width(ui);
                widgets::button_row_in_order(ui, |ui| {
                    for a in actions {
                        if flow_button_widget(&a.button)
                            .min_width(width)
                            .show(ui)
                            .clicked()
                            && a.button.enabled
                            && a.button.busy.is_none()
                        {
                            did.pressed = Some(a.button.id.clone());
                        }
                    }
                });
                for a in actions {
                    why_under(ui, &a.button);
                    if !a.text.is_empty() {
                        widgets::text(ui, plain(&a.text), Type::Small, p.muted);
                    }
                }
            }
            ActionsLook::Stack | ActionsLook::Fix => {
                let widest = actions
                    .iter()
                    .map(|a| flow_button_widget(&a.button).width(ui))
                    .fold(size::BUTTON_MIN, f32::max);
                // On a page every stack is the column's width, as on a
                // phone, so its edges line up with the fields and rows
                // above it; in a dialog, the widest button's.
                let width = if self.on_page {
                    ui.available_width()
                } else {
                    widest.min(ui.available_width())
                };
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = space::S2;
                    for a in actions {
                        if flow_button_widget(&a.button)
                            .min_width(width)
                            .show(ui)
                            .clicked()
                            && a.button.enabled
                            && a.button.busy.is_none()
                        {
                            did.pressed = Some(a.button.id.clone());
                        }
                        why_under(ui, &a.button);
                        if !a.text.is_empty() {
                            widgets::text(ui, plain(&a.text), Type::Small, p.muted);
                        }
                    }
                });
            }
        }
    }

    /// A switch or a check box with its label, as every platform draws `Block::Toggle`.
    fn toggle_row(&mut self, ui: &mut Ui, block: &Block, did: &mut Did) {
        let p = theme::palette(ui.ctx());
        let Block::Toggle {
            id,
            label,
            detail,
            on,
            enabled,
            why,
            badge,
            look,
            pending,
        } = block
        else {
            return;
        };
        let mut now = *on;
        let changed = match look {
            ToggleLook::Switch => {
                let mut changed = false;
                widgets::settings_row(ui, label, &plain(detail), |ui| {
                    let r = widgets::switch(ui, &mut now, *enabled, *pending, label);
                    if !why.is_empty() && !enabled {
                        r.clone().on_hover_text(why);
                    }
                    changed = r.changed();
                });
                changed
            }
            ToggleLook::Check => {
                let mut changed = false;
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.horizontal(|ui| {
                        let r = widgets::checkbox(ui, &mut now, label, *enabled);
                        if !why.is_empty() && !enabled {
                            r.clone().on_hover_text(why);
                        }
                        changed = r.changed();
                        // The badge after its label, on its line, as
                        // on every platform.
                        if !badge.is_empty() {
                            ui.add_space(space::S2);
                            quiet_badge(ui, badge);
                        }
                    });
                    if !detail.is_empty() {
                        // Under the label, in its column, 2 from it:
                        // the box's row is taller than its words.
                        let lh = theme::line(ui.ctx(), Type::Label);
                        ui.add_space(
                            space::S0_5 - ((theme::size::ICON_BUTTON - lh) / 2.0).max(0.0),
                        );
                        ui.horizontal(|ui| {
                            ui.add_space(theme::size::ICON + space::S2);
                            ui.vertical(|ui| {
                                widgets::text(ui, plain(detail), Type::Small, p.muted);
                            });
                        });
                    }
                });
                changed
            }
        };
        if changed {
            did.toggles.push((id.clone(), now));
        }
    }

    /// One status row on every platform: the name at the left, its lamp (or the spinner) and word at the right, what it means under them.
    fn status_row(&mut self, ui: &mut Ui, block: &Block) {
        let p = theme::palette(ui.ctx());
        let Block::Status {
            name,
            lamp: l,
            word,
            text,
            working,
        } = block
        else {
            return;
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::S1;
            // The spinner before its word, whichever way the row
            // is laid out.
            let mark = |ui: &mut Ui| {
                if *working {
                    ui.spacing_mut().item_spacing.x = space::S2;
                    if ui.layout().prefer_right_to_left() {
                        widgets::text(ui, word, Type::Status, p.text);
                        widgets::lamp_spinner(ui);
                    } else {
                        widgets::lamp_spinner(ui);
                        widgets::text(ui, word, Type::Status, p.text);
                    }
                } else {
                    flow_status(ui, *l, word);
                }
            };
            ui.horizontal(|ui| {
                if name.is_empty() {
                    mark(ui);
                } else {
                    widgets::text(ui, name, Type::Label, p.text);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), mark);
                }
            });
            if !text.is_empty() {
                widgets::text(ui, plain(text), Type::Small, p.muted);
            }
        });
    }

    /// One permission, on every platform: the status row (the name and
    /// whose it is at the left, its lamp and word at the right, what it
    /// is for and what to do under them), the program to add and a
    /// command each with Copy, then what fixes it.
    fn permission(&mut self, ui: &mut Ui, block: &Block, did: &mut Did) {
        let p = theme::palette(ui.ctx());
        let Block::Permission {
            id,
            name,
            holder,
            lamp,
            word,
            text,
            working,
            path,
            command,
            buttons,
        } = block
        else {
            return;
        };
        ui.push_id(id, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = space::S2;
                ui.horizontal(|ui| {
                    widgets::text(ui, name, Type::Label, p.text);
                    if !holder.is_empty() {
                        ui.add_space(space::S2);
                        quiet_badge(ui, holder);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if *working {
                            ui.spacing_mut().item_spacing.x = space::S2;
                            widgets::text(ui, word, Type::Status, p.text);
                            widgets::lamp_spinner(ui);
                        } else {
                            flow_status(ui, *lamp, word);
                        }
                    });
                });
                if !text.is_empty() {
                    widgets::text(ui, plain(text), Type::Small, p.muted);
                }
                if !path.is_empty() {
                    widgets::code_block(ui, Id::unique(("perm-path", self.salt, path)), path);
                }
                if !command.is_empty() {
                    widgets::code_block(
                        ui,
                        Id::unique(("perm-command", self.salt, command)),
                        command,
                    );
                }
            });
            if !buttons.is_empty() {
                let actions: Vec<pace_client::flow::Action> = buttons
                    .iter()
                    .map(|b| pace_client::flow::Action {
                        button: b.clone(),
                        text: String::new(),
                    })
                    .collect();
                // In the row's own id: each row's buttons measure
                // themselves apart from the others'.
                self.actions(ui, pace_client::flow::ActionsLook::Fix, &actions, did);
            }
        });
    }

    /// One choice of several, each a row with its radio mark.
    fn radio_group(&mut self, ui: &mut Ui, block: &Block, did: &mut Did) {
        let p = theme::palette(ui.ctx());
        let Block::RadioGroup {
            id,
            selected,
            options,
        } = block
        else {
            return;
        };
        ui.push_id(id, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = space::S2;
                for opt in options {
                    let chosen = opt.id == *selected;
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.horizontal(|ui| {
                            let r = widgets::radio(ui, chosen, &opt.label, opt.enabled);
                            if r.clicked() && opt.enabled && !chosen {
                                did.pressed = Some(opt.id.clone());
                                self.reshaped = true;
                            }
                            if !opt.badge.is_empty() {
                                ui.add_space(space::S2);
                                quiet_badge(ui, &opt.badge);
                            }
                        });
                        if !opt.detail.is_empty() {
                            let lh = theme::line(ui.ctx(), Type::Label);
                            ui.add_space(
                                space::S0_5 - ((theme::size::ICON_BUTTON - lh) / 2.0).max(0.0),
                            );
                            ui.horizontal(|ui| {
                                ui.add_space(theme::size::ICON + space::S2);
                                ui.vertical(|ui| {
                                    widgets::text(ui, plain(&opt.detail), Type::Small, p.muted);
                                });
                            });
                        }
                    });
                }
            });
        });
    }

    /// A few choices side by side, one chosen.
    fn segmented(&mut self, ui: &mut Ui, block: &Block, did: &mut Did) {
        let p = theme::palette(ui.ctx());
        let Block::Segmented {
            id,
            selected,
            options,
        } = block
        else {
            return;
        };
        ui.push_id(id, |ui| {
            let inner_r = pace_brand::radius::concentric(theme::radius::CONTROL, space::S1) as u8;
            let min_h = (theme::line(ui.ctx(), Type::Label) + space::S2)
                .max(theme::density(ui.ctx()).control - space::S1 * 2.0);
            let mut focused_idx = None;
            let mut ids = Vec::with_capacity(options.len());
            egui::Frame::NONE
                .fill(p.sunken)
                .stroke(egui::Stroke::new(theme::size::BORDER, p.border))
                .corner_radius(egui::CornerRadius::same(theme::radius::CONTROL as u8))
                .inner_margin(egui::Margin::same(space::S1 as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let count = options.len().max(1) as f32;
                    let seg_w =
                        ((ui.available_width() - space::S1 * (count - 1.0)) / count).max(0.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = space::S1;
                        for (idx, opt) in options.iter().enumerate() {
                            let chosen = opt.id == *selected;
                            // The chosen one takes the accent's fill, as a
                            // switch that is on does: never mistaken for
                            // the focus ring, which is its own outline.
                            let text_color = if chosen {
                                p.on_accent
                            } else if opt.enabled {
                                p.text
                            } else {
                                p.muted
                            };
                            let fill = if chosen {
                                p.accent
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            let stroke = egui::Stroke::NONE;
                            let btn = egui::Button::new(
                                egui::RichText::new(&opt.label)
                                    .font(theme::font(ui.ctx(), Type::Label))
                                    .color(text_color),
                            )
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(egui::CornerRadius::same(inner_r))
                            .min_size(egui::vec2(seg_w, min_h));
                            let r = ui.add_enabled(opt.enabled, btn);
                            // Reached by Tab like any control, so it shows
                            // the kit's ring when it has the keyboard.
                            widgets::focus_ring(ui, &r, r.rect, inner_r as f32);
                            ids.push(r.id);
                            if r.has_focus() {
                                focused_idx = Some(idx);
                            }
                            if r.clicked() && opt.enabled && !chosen {
                                did.pressed = Some(opt.id.clone());
                            }
                        }
                    });
                });
            if let Some(cur) = focused_idx {
                let step = ui.input(|i| {
                    if i.key_pressed(egui::Key::ArrowRight) {
                        1isize
                    } else if i.key_pressed(egui::Key::ArrowLeft) {
                        -1isize
                    } else {
                        0
                    }
                });
                if step != 0 && !options.is_empty() {
                    let n = options.len() as isize;
                    for d in 1..=n {
                        let next = ((cur as isize + step * d).rem_euclid(n)) as usize;
                        if options[next].enabled {
                            ui.memory_mut(|m| m.request_focus(ids[next]));
                            if options[next].id != *selected {
                                did.pressed = Some(options[next].id.clone());
                                self.reshaped = true;
                            }
                            break;
                        }
                    }
                }
            }
        });
    }

    /// A join code to scan or type, with what the other device has done.
    fn pairing_card(&mut self, ui: &mut Ui, block: &Block) {
        let p = theme::palette(ui.ctx());
        let Block::QrPair {
            payload,
            code,
            status,
            clock,
            note,
            large,
        } = block
        else {
            return;
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::S3;
            // Composed centered pairing stage: QR panel, vertically
            // centered join code row, and live waiting countdown inside
            // one calm framed card.
            egui::Frame::NONE
                .fill(p.sunken)
                .stroke(egui::Stroke::new(theme::size::BORDER, p.border))
                .corner_radius(egui::CornerRadius::same(theme::radius::PANEL as u8))
                .inner_margin(egui::Margin::same(space::S5 as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        ui.spacing_mut().item_spacing.y = space::S4;
                        if !payload.is_empty()
                            && self.qr_button(ui, payload, 196.0)
                            && let Some(large) = large
                        {
                            widgets::show_large(ui.ctx(), widgets::Large::from(large));
                        }
                        if !code.is_empty() {
                            egui::Frame::NONE
                                .fill(p.surface)
                                .stroke(egui::Stroke::new(theme::size::BORDER, p.border))
                                .corner_radius(egui::CornerRadius::same(
                                    theme::radius::CONTROL as u8,
                                ))
                                .inner_margin(egui::Margin::symmetric(
                                    space::S4 as i8,
                                    space::S2 as i8,
                                ))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(code)
                                                    .font(theme::font(ui.ctx(), Type::Code))
                                                    .color(p.text),
                                            )
                                            .selectable(true),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                widgets::copy_button(
                                                    ui,
                                                    Id::unique(("flow-qrpair", self.salt, code)),
                                                    code,
                                                );
                                                if widgets::IconButton::new(
                                                    widgets::Icon::FullScreen,
                                                    widgets::VIEW_LARGER,
                                                )
                                                .show(ui)
                                                .clicked()
                                                    && let Some(large) = large
                                                {
                                                    widgets::show_large(
                                                        ui.ctx(),
                                                        widgets::Large::from(large),
                                                    );
                                                }
                                            },
                                        );
                                    });
                                });
                        }
                        if !status.is_empty() || clock.is_some() {
                            let status_w = if status.is_empty() {
                                0.0
                            } else {
                                widgets::galley(ui, status, Type::Small, p.muted).size().x
                                    + space::S2
                            };
                            let clock_w = clock.as_ref().map_or(0.0, |c| {
                                widgets::galley(ui, c, Type::Code, p.text).size().x + space::S2
                            });
                            // A long status wraps inside the card, never past it.
                            let beside = widgets::LAMP_SPINNER + clock_w;
                            let status_w = status_w.min(ui.available_width() - beside);
                            let row_w = beside + status_w;
                            ui.allocate_ui_with_layout(
                                egui::vec2(row_w, 20.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = space::S2;
                                    widgets::lamp_spinner(ui);
                                    if !status.is_empty() {
                                        ui.vertical(|ui| {
                                            ui.set_max_width(status_w - space::S2);
                                            widgets::text(ui, status, Type::Small, p.muted);
                                        });
                                    }
                                    if let Some(clock) = clock {
                                        widgets::text(ui, clock, Type::Code, p.text);
                                        ui.ctx().request_repaint_after(Duration::from_secs(1));
                                    }
                                },
                            );
                        }
                    });
                });
            if !note.is_empty() {
                widgets::text(ui, plain(note), Type::Small, p.muted);
            }
        });
    }

    /// A title that opens to show facts, a code and a button under it.
    fn disclosure(&mut self, ui: &mut Ui, block: &Block, did: &mut Did) {
        let p = theme::palette(ui.ctx());
        let Block::Disclosure {
            id,
            title,
            summary,
            lines,
            code,
            button: b,
        } = block
        else {
            return;
        };
        let state_id = Id::unique(("flow-disclosure", self.salt, id));
        let mut open = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(state_id).unwrap_or(false));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::S2;
            let icon = if open {
                widgets::Icon::ChevronDown
            } else {
                widgets::Icon::ChevronRight
            };
            let header = ui.horizontal(|ui| {
                let r = Button::quiet(title).icon(icon).flush().show(ui);
                if !summary.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        widgets::text(ui, plain(summary), Type::Small, p.muted)
                    });
                }
                r
            });
            if header.inner.clicked() {
                open = !open;
                ui.ctx().data_mut(|d| d.insert_temp(state_id, open));
            }
            if open {
                egui::Frame::NONE
                    .fill(p.sunken)
                    .stroke(egui::Stroke::new(theme::size::BORDER, p.border))
                    .corner_radius(egui::CornerRadius::same(theme::radius::CONTROL as u8))
                    .inner_margin(egui::Margin::same(space::S3 as i8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = space::S2;
                            for line in lines {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = space::S2;
                                    if let Some(l) = line.lamp {
                                        flow_status(ui, l, &line.label);
                                    } else if !line.label.is_empty() {
                                        widgets::text(ui, &line.label, Type::Label, p.text);
                                    }
                                    if !line.value.is_empty() {
                                        let ty = if line.code { Type::Code } else { Type::Small };
                                        widgets::text(ui, plain(&line.value), ty, p.muted);
                                    }
                                });
                            }
                            if let Some(code) = code {
                                widgets::code_block(
                                    ui,
                                    Id::unique(("flow-disc-code", self.salt, id)),
                                    code,
                                );
                            }
                            if let Some(b) = b
                                && button(ui, b)
                            {
                                did.pressed = Some(b.id.clone());
                            }
                        });
                    });
            }
        });
    }

    fn block(&mut self, ui: &mut Ui, block: &Block, did: &mut Did) {
        let p = theme::palette(ui.ctx());
        match block {
            Block::Text { text, style } => {
                let text = plain(text);
                match style {
                    TextStyle::Body => widgets::sentence(ui, text),
                    TextStyle::Small => widgets::text(ui, text, Type::Small, p.muted),
                    TextStyle::Warning => widgets::text(ui, text, Type::Small, p.warning_text),
                    TextStyle::Danger => widgets::text(ui, text, Type::Small, p.danger_text),
                };
            }
            Block::Heading { text } => {
                ui.add_space(space::S2);
                widgets::section_title(ui, text);
            }
            // Drawn by `blocks`, with its content.
            Block::Step { .. } => {}
            Block::Field {
                id,
                label,
                value,
                placeholder,
                hint,
                error,
                kind,
                enabled,
                ..
            } => {
                let mut text = value.clone();
                // The column's width, as every field: its edges line up
                // with the rows and buttons around it.
                let field = if label.is_empty() {
                    widgets::Field::bare()
                } else {
                    widgets::Field::new(label)
                };
                let field = match kind {
                    FieldKind::Name => field,
                    FieldKind::Code | FieldKind::Address => field.mono(),
                    FieldKind::Secret => field.mono().password(),
                };
                let field = if hint.is_empty() {
                    field
                } else {
                    field.hint(hint)
                };
                let r = field
                    .id(Id::unique(("flow-field", self.salt, id)))
                    .placeholder(placeholder)
                    .error(error.as_deref())
                    .enabled(*enabled)
                    .show(ui, &mut text);
                if self.focus.as_deref() == Some(id.as_str()) {
                    self.focus = None;
                    r.request_focus();
                }
                if r.changed() {
                    did.texts.push((id.clone(), text));
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    did.submit = true;
                }
            }
            Block::Toggle { .. } => self.toggle_row(ui, block, did),
            Block::Code { text, look, large } => match look {
                CodeLook::Join => {
                    let layout = if self.in_step {
                        egui::Layout::top_down(egui::Align::Min)
                    } else {
                        egui::Layout::top_down(egui::Align::Center)
                    };
                    ui.with_layout(layout, |ui| {
                        ui.spacing_mut().item_spacing.y = space::S3;
                        // The code and its QR code both open large.
                        let code = ui
                            .add(
                                egui::Label::new(
                                    egui::RichText::new(text)
                                        .font(theme::font(ui.ctx(), Type::PairingCode))
                                        .color(p.text),
                                )
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        widgets::tooltip(ui, &code, widgets::VIEW_LARGER, &[]);
                        let mut open = code.clicked();
                        open |= self.qr_button(ui, text, 176.0);
                        if open && let Some(large) = large {
                            widgets::show_large(ui.ctx(), widgets::Large::from(large));
                        }
                    });
                }
                CodeLook::Secret => {
                    // A secret to write down: large print, in groups that
                    // never break.
                    if widgets::code_block_with(
                        ui,
                        Id::unique(("flow-code", self.salt, text)),
                        text,
                        large.is_some(),
                    ) && let Some(large) = large
                    {
                        widgets::show_large(ui.ctx(), widgets::Large::from(large));
                    }
                }
                CodeLook::Command => {
                    widgets::code_block(ui, Id::unique(("flow-code", self.salt, text)), text);
                }
                CodeLook::Fingerprint => {
                    widgets::fingerprint_block(
                        ui,
                        Id::unique(("flow-code", self.salt, text)),
                        text,
                    );
                }
                CodeLook::Link => self.invite_link(ui, text, large.as_ref()),
            },
            Block::Banner {
                tone,
                title,
                text,
                buttons,
            } => {
                // One button that fixes it, or an answer and its other way:
                // at the right, the main one rightmost, a pair at least
                // `BUTTON_MIN` each.
                let min = if buttons.len() > 1 {
                    size::BUTTON_MIN
                } else {
                    0.0
                };
                let button_w = (!buttons.is_empty()).then(|| {
                    buttons
                        .iter()
                        .map(|b| flow_button_widget(b).width(ui).max(min))
                        .sum::<f32>()
                        + space::S2 * (buttons.len() - 1) as f32
                });
                let mut pressed = None;
                let top = ui.cursor().top();
                widgets::banner_with_button(
                    ui,
                    banner_tone(*tone),
                    title,
                    &plain(text),
                    false,
                    button_w,
                    |ui| {
                        // Right to left: the main one at the right.
                        widgets::button_row(ui, |ui| {
                            for b in buttons {
                                if flow_button_widget(b).min_width(min).show(ui).clicked()
                                    && b.enabled
                                    && b.busy.is_none()
                                {
                                    pressed = Some(b.id.clone());
                                }
                            }
                        });
                        pressed.is_some()
                    },
                );
                if buttons.first().is_some_and(|b| self.fresh.contains(&b.id)) {
                    let mut rect = ui.min_rect();
                    rect.min.y = top;
                    ui.scroll_to_rect(rect, Some(egui::Align::Center));
                }
                if let Some(id) = pressed {
                    did.pressed = Some(id);
                }
            }
            // One status row on every platform: the name at the left, its
            // lamp (or the spinner) and word at the right, what it means
            // under them.
            Block::Status { .. } => self.status_row(ui, block),
            // The spinner in a lamp's place and what is going on, with
            // the clock when the step shows one, as on every platform.
            Block::Working { text, clock } => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S2;
                    widgets::lamp_spinner(ui);
                    widgets::text(ui, plain(text), Type::Small, p.muted);
                    if let Some(clock) = clock {
                        widgets::text(ui, clock, Type::Code, p.text);
                        // The clock runs: read it again each second.
                        ui.ctx().request_repaint_after(Duration::from_secs(1));
                    }
                });
            }
            Block::Actions { look, actions } => self.actions(ui, *look, actions, did),
            Block::Change { label, was, now } => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::S2;
                    widgets::text(ui, label, Type::Small, p.muted);
                    widgets::text(ui, was, Type::Code, p.muted);
                    widgets::text(ui, "→", Type::Small, p.muted);
                    widgets::text(ui, now, Type::Code, p.text);
                });
            }
            Block::Activity { row } => {
                activity_row(ui, row);
                ui.add_space(space::S1);
            }
            Block::RadioGroup { .. } => self.radio_group(ui, block, did),
            Block::Segmented { .. } => self.segmented(ui, block, did),
            Block::QrPair { .. } => self.pairing_card(ui, block),
            Block::Disclosure { .. } => self.disclosure(ui, block, did),
            Block::Permission { .. } => self.permission(ui, block, did),
            // A divider sets two parts apart: room on both sides of it.
            Block::Divider => {
                ui.add_space(space::S2);
                widgets::divider(ui);
                ui.add_space(space::S2);
            }
        }
    }

    /// Whether the person pressed or switched something since last asked:
    /// a new try, so what the last one failed with no longer stands.
    pub fn take_acted(&mut self) -> bool {
        std::mem::take(&mut self.acted)
    }

    /// Tells the flow what the person did.
    fn tell(&mut self, did: Did, screen: &Screen) {
        let any = !did.texts.is_empty() || !did.toggles.is_empty() || did.pressed.is_some();
        self.acted |= !did.toggles.is_empty() || did.pressed.is_some();
        for (id, text) in did.texts {
            self.flow.set_text(id, text);
        }
        for (id, on) in did.toggles {
            self.flow.set_on(id, on);
        }
        let submit = did.submit.then(|| primary_action(screen)).flatten();
        if let Some(id) = did.pressed.or(submit) {
            self.flow.press(id);
            self.touch();
        } else if any || did.submit {
            self.touch();
        }
    }

    /// The flow as a dialog: its title, its blocks, its buttons in the
    /// row at the bottom. Returns whether it stays open.
    pub fn dialog(&mut self, ui: &mut Ui) -> bool {
        self.on_page = false;
        let screen = self.screen().clone();
        let mut did = Did::default();
        self.focus_field(&screen);
        let asks: Vec<String> = screen
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Banner { buttons, .. } => buttons.first().map(|b| b.id.clone()),
                _ => None,
            })
            .collect();
        self.fresh = match &self.asks {
            Some(before) => asks
                .iter()
                .filter(|a| !before.contains(a))
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        self.asks = Some(asks);
        widgets::dialog_head(
            ui,
            &screen.title,
            Some(screen.subtitle.as_str()).filter(|s| !s.is_empty()),
        );
        self.blocks(ui, &screen.blocks, &mut did);
        // In reading order, the main one last at the right: Tab goes
        // through them as they read.
        widgets::dialog_buttons_in_order(ui, |ui| {
            for b in screen.buttons.iter().rev() {
                if button(ui, b) {
                    did.pressed = Some(b.id.clone());
                }
            }
        });
        self.tell(did, &screen);
        !screen.finished
    }

    /// The flow as a page: its title and the line under it, then its
    /// blocks. With `cards`, each section (up to the next heading) is in a
    /// card, as a page of settings is.
    pub fn page(&mut self, ui: &mut Ui, cards: bool) {
        self.on_page = true;
        let screen = self.screen().clone();
        let mut did = Did::default();
        self.focus_field(&screen);
        // The system's Back on a page: Escape, and the mouse's Back
        // button, step back where the flow says (`Screen::back`).
        if let Some(back) = &screen.back
            && ui.input(|i| {
                i.key_pressed(egui::Key::Escape)
                    || i.pointer.button_pressed(egui::PointerButton::Extra1)
            })
        {
            did.pressed = Some(back.clone());
        }
        widgets::page_title(
            ui,
            &screen.title,
            Some(screen.subtitle.as_str()).filter(|s| !s.is_empty()),
        );
        widgets::gap(ui, space::S6);
        if cards {
            let mut at = 0;
            while at < screen.blocks.len() {
                let heading = matches!(screen.blocks[at], Block::Heading { .. });
                let end = screen.blocks[at + 1..]
                    .iter()
                    .position(|b| matches!(b, Block::Heading { .. }))
                    .map_or(screen.blocks.len(), |i| at + 1 + i);
                let mut section = &screen.blocks[at..end];
                if heading {
                    // The heading, and a quiet button of its own beside
                    // it, above the card. The page head's gap is the first
                    // group's.
                    if at > 0 {
                        widgets::gap(ui, space::S6);
                    }
                    ui.horizontal(|ui| {
                        // Drawn here: a heading's space above it would be
                        // an indent in this row.
                        if let Block::Heading { text } = &section[0] {
                            widgets::section_title(ui, text);
                        }
                        section = &section[1..];
                        if let Some(next) = section.first()
                            && is_beside(next)
                        {
                            self.beside(ui, next, &mut did);
                            section = &section[1..];
                        }
                    });
                }
                if !section.is_empty() {
                    widgets::card(ui.ctx()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = space::S3;
                        self.blocks(ui, section, &mut did);
                    });
                }
                at = end;
            }
        } else {
            self.blocks(ui, &screen.blocks, &mut did);
        }
        // A page's own buttons in a row, each at least `BUTTON_MIN`, the
        // main one (listed first) last at the right of the others, as in a
        // dialog: Back, then Join.
        if !screen.buttons.is_empty() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S2;
                for b in screen.buttons.iter().rev() {
                    if flow_button_widget(b)
                        .min_width(size::BUTTON_MIN)
                        .show(ui)
                        .clicked()
                        && b.enabled
                        && b.busy.is_none()
                    {
                        did.pressed = Some(b.id.clone());
                    }
                }
            });
        }
        self.tell(did, &screen);
    }
}

/// The step's main action for Enter in a field: the first enabled Primary
/// button, or the sole enabled Primary choice when the screen has no
/// bottom Primary button (such as Setup Step 1).
fn primary_action(screen: &Screen) -> Option<String> {
    if let Some(b) = screen
        .buttons
        .iter()
        .find(|b| b.role == ButtonRole::Primary && b.enabled && b.busy.is_none())
    {
        return Some(b.id.clone());
    }
    let mut choices = screen
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Actions { actions, .. } => Some(actions),
            _ => None,
        })
        .flatten()
        .map(|a| &a.button)
        .filter(|b| b.role == ButtonRole::Primary && b.enabled && b.busy.is_none())
        .map(|b| b.id.clone());
    let first = choices.next()?;
    choices.next().is_none().then_some(first)
}

impl App {
    /// Starts a flow that shows as a dialog.
    pub fn start_flow(&mut self, kind: FlowKind) {
        let Some(device) = self.device.clone() else {
            return;
        };
        // An invite's dialog again: the walk kept listening for it stops,
        // and this one hears for it.
        if let FlowKind::InviteGuest { computer } = &kind {
            self.listening.retain(|w| {
                let same = w.invite_for.as_deref() == Some(computer.as_str());
                if same {
                    w.flow.close();
                }
                !same
            });
        }
        let walk = Walk::start(&device, kind, &self.env.ctx);
        self.close_dialog();
        self.dialog = Some(crate::app::Dialog::Flow(Box::new(walk)));
    }

    /// Starts a flow with nothing to draw (waking a computer, a change to
    /// a group): its effects say everything.
    pub fn start_quiet(&mut self, kind: FlowKind) {
        let Some(device) = self.device.clone() else {
            return;
        };
        let waking = match &kind {
            FlowKind::Wake { computer } => Some(computer.clone()),
            _ => None,
        };
        if let Some(name) = &waking
            && !self.waking.insert(name.clone())
        {
            return;
        }
        let walk = Walk::start(&device, kind, &self.env.ctx);
        self.quiet.push((waking, walk));
    }

    /// Starts whichever a menu's entry starts: a dialog, or a quiet flow.
    pub fn start_entry(&mut self, kind: FlowKind) {
        match kind {
            FlowKind::Wake { .. } | FlowKind::SetInGroup { .. } | FlowKind::ConnectAll { .. } => {
                self.start_quiet(kind)
            }
            _ => self.start_flow(kind),
        }
    }

    /// Lets go of the dialog, telling a flow it was closed.
    pub fn close_dialog(&mut self) {
        if let Some(crate::app::Dialog::Flow(walk)) = self.dialog.take() {
            self.let_go_flow(walk);
        }
    }

    /// A flow's dialog closed: it is let go, unless it still listens for
    /// something the person must answer (Invite a Guest, while an invite
    /// asks first), which it then says in a notice.
    pub fn let_go_flow(&mut self, walk: Box<Walk>) {
        if walk.flow.listens() {
            // Out of sight: what it hears is said in a notice now.
            walk.flow.set_shown(false);
            self.listening.push(*walk);
        } else {
            walk.flow.close();
        }
    }

    /// Does what the flows asked since the last frame, and lets go of
    /// those that are over.
    pub fn pump_flows(&mut self, ctx: &egui::Context) {
        let mut effects = Vec::new();
        if let Some(crate::app::Dialog::Flow(walk)) = &self.dialog {
            effects.extend(walk.flow.take_effects());
        }
        for walk in [&self.setup, &self.this_computer].into_iter().flatten() {
            effects.extend(walk.flow.take_effects());
        }
        if let Some(Some(walk)) = &self.gallery {
            effects.extend(walk.flow.take_effects());
        }
        self.listening.retain(|walk| {
            effects.extend(walk.flow.take_effects());
            let still = walk.flow.listens();
            if !still {
                walk.flow.close();
            }
            still
        });
        let mut awake = Vec::new();
        self.quiet.retain_mut(|(waking, walk)| {
            effects.extend(walk.flow.take_effects());
            let over = walk.finished();
            if over {
                walk.flow.close();
                awake.extend(waking.take());
            }
            !over
        });
        for name in awake {
            self.waking.remove(&name);
        }
        for effect in effects {
            self.effect(ctx, effect);
        }
    }

    pub fn effect(&mut self, ctx: &egui::Context, effect: Effect) {
        match effect {
            Effect::Notice { notice } => match notice.tone {
                Tone::Danger => self.fail(Problem::new(notice.title, notice.detail)),
                _ => self.show_notice(notice),
            },
            Effect::Notify { notice } => {
                let (key, title, detail) = (
                    notice.key.clone(),
                    notice.title.clone(),
                    notice.detail.clone(),
                );
                self.show_notice(notice);
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                    egui::UserAttentionType::Informational,
                ));
                send_os_notification(key, title, detail);
            }
            Effect::Withdraw { key } => {
                self.withdraw_notice(&key);
                withdraw_os_notification(key);
            }
            // A knock a check heard: kept as a dialog closed on a flow that
            // listens is, saying it in a notice.
            Effect::Listen { flow } => {
                if let Some(device) = self.device.clone() {
                    let walk = Walk::start(&device, flow, &self.env.ctx);
                    walk.flow.set_shown(false);
                    self.listening.push(walk);
                }
            }
            Effect::Reload => {
                let env = self.env.clone();
                self.rt.spawn_blocking(move || env.reload());
                self.refresh_soon(&[
                    crate::app::RefreshKind::Probe,
                    crate::app::RefreshKind::Doctor,
                    crate::app::RefreshKind::HostSettings,
                ]);
            }
            Effect::Open { computer } => {
                if let Some(member) = self.member(&computer) {
                    self.open(&member);
                }
            }
            Effect::OpenAll { computers, .. } => {
                let members: Vec<_> = computers.iter().filter_map(|c| self.member(c)).collect();
                self.open_computers(&members);
            }
            Effect::Start { flow } => self.start_flow(flow),
            Effect::OpenGuest {
                computer,
                link,
                name,
            } => self.open_guest(computer, link, name),
            Effect::OpenLink { url } => open_external_link(url),
            Effect::OpenSettings { url, .. } => open_external_link(url),
            // A computer has no prompt to raise for its own: its host's
            // are asked by the host as it shares.
            Effect::AskPermission { .. } => {}
            // A phone's share sheet: a desktop saves the file in the flow.
            Effect::Share { .. } => {}
            Effect::Copy { text } => ctx.copy_text(text),
            Effect::Reveal { path } => {
                crate::workspace::show_in_folder(std::path::Path::new(&path))
            }
            // The page keeps showing a group it showed, under its new name.
            Effect::GroupRenamed { from, to } => {
                use pace_client::home::FleetFilter;
                if self.home_group.eq_ignore_ascii_case(&from) {
                    self.home_group.clone_from(&to);
                }
                if matches!(&self.fleet_filter, FleetFilter::Group { name } if name.eq_ignore_ascii_case(&from))
                {
                    self.fleet_filter = FleetFilter::Group { name: to };
                }
            }
        }
    }
}

/// Opens an external URL or OS settings link via the platform's native
/// launcher. Only explicit allowlisted schemes are opened, and `eframe`'s
/// optional `links` feature is not required (and would reject non-http
/// macOS System Settings URIs).
fn open_external_link(url: String) {
    let allowed = !url.chars().any(char::is_control)
        && (url.starts_with("https://")
            || url.starts_with("http://")
            || (cfg!(target_os = "macos") && url.starts_with("x-apple.systempreferences:"))
            || (cfg!(windows)
                && (url.starts_with("ms-settings:") || url.starts_with("windowsdefender:"))));
    if !allowed {
        tracing::warn!("refused to open link with disallowed scheme or control characters");
        return;
    }
    #[cfg(target_os = "macos")]
    std::thread::spawn(move || {
        let _ = std::process::Command::new("/usr/bin/open")
            .args(["--", &url])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
    #[cfg(target_os = "linux")]
    std::thread::spawn(move || {
        let _ = std::process::Command::new("xdg-open")
            .arg(&url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
    #[cfg(windows)]
    std::thread::spawn(move || {
        use windows_sys::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        };
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let target: Vec<u16> = url.encode_utf16().chain([0]).collect();
        // SAFETY: `ShellExecuteW` recommends STA COM on worker threads; `op` and
        // `target` are NUL-terminated UTF-16 buffers alive across the call.
        unsafe {
            let hr = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
            if hr >= 0 {
                CoUninitialize();
            }
        }
    });
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let _ = url;
}

/// The system's numbers for the notifications sent for notices with a
/// key, so a notice taken back takes its notification with it (Linux).
#[cfg(target_os = "linux")]
static OS_NOTIFIED: std::sync::Mutex<Vec<(String, u32)>> = std::sync::Mutex::new(Vec::new());

/// A notice's key as a Windows toast's tag: short enough for any Windows.
#[cfg(windows)]
fn toast_tag(key: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Sends a best-effort native OS notification on Linux (Freedesktop D-Bus
/// Notifications), macOS (User Notifications from the app's bundle, else
/// `osascript` argv: `crate::mac_notify`), and Windows
/// (`ToastNotificationManager`).
/// `key` is the notice's, for [`withdraw_os_notification`]; empty for
/// none. Never blocks the UI thread and never interpolates untrusted text
/// into a shell or AppleScript string.
fn send_os_notification(key: String, title: String, detail: String) {
    #[cfg(target_os = "linux")]
    std::thread::spawn(move || {
        let Ok(conn) = zbus::blocking::Connection::session() else {
            return;
        };
        let actions: Vec<&str> = Vec::new();
        let hints: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
            std::collections::HashMap::new();
        let sent = conn.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "Pace Remote",
                0u32,
                "pace-remote",
                title.as_str(),
                detail.as_str(),
                actions,
                hints,
                8000i32,
            ),
        );
        if let Ok(id) = sent.and_then(|reply| reply.body().deserialize::<u32>())
            && !key.is_empty()
            && let Ok(mut sent) = OS_NOTIFIED.lock()
        {
            sent.retain(|(k, _)| *k != key);
            sent.push((key, id));
        }
    });
    #[cfg(target_os = "macos")]
    crate::mac_notify::send(key, title, detail);
    #[cfg(windows)]
    std::thread::spawn(move || {
        use windows::{
            Data::Xml::Dom::XmlDocument,
            UI::Notifications::{ToastNotification, ToastNotificationManager},
            Win32::System::Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
                RegCloseKey, RegCreateKeyExW, RegSetValueExW,
            },
            core::HSTRING,
        };
        // The notice's key as the toast's tag, before `key` names the
        // registry's below.
        let tag = (!key.is_empty()).then(|| toast_tag(&key));
        const APP_ID: &str = "PaceRemote.App";
        let escaped = |text: &str| {
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
        };
        let key_path = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{APP_ID}"));
        let mut key = HKEY::default();
        // SAFETY: opens/creates this user's own AppUserModelId registry key,
        // writes DisplayName (and optional IconUri), and closes it immediately.
        let registered = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &key_path,
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
            .is_ok()
        };
        if registered {
            let mut values = vec![("DisplayName", "Pace Remote".to_owned())];
            if let (Some(dir), Some(png)) = (dirs::cache_dir(), pace_brand::tray::png(48, false)) {
                let path = dir.join("pace-remote").join("notification-mark.png");
                let written = path
                    .parent()
                    .map(std::fs::create_dir_all)
                    .transpose()
                    .and_then(|_| std::fs::write(&path, png));
                if written.is_ok() {
                    values.push(("IconUri", path.to_string_lossy().into_owned()));
                }
            }
            // SAFETY: `key` is valid until `RegCloseKey`; UTF-16 slices live
            // across each `RegSetValueExW` call.
            unsafe {
                for (name, value) in values {
                    let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
                    let _ = RegSetValueExW(
                        key,
                        &HSTRING::from(name),
                        None,
                        REG_SZ,
                        Some(std::slice::from_raw_parts(
                            wide.as_ptr().cast::<u8>(),
                            wide.len() * 2,
                        )),
                    );
                }
                let _ = RegCloseKey(key);
            }
        }
        let xml = format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
            escaped(&title),
            escaped(&detail),
        );
        let Ok(doc) = XmlDocument::new() else { return };
        if doc.LoadXml(&HSTRING::from(xml)).is_err() {
            return;
        }
        let Ok(toast) = ToastNotification::CreateToastNotification(&doc) else {
            return;
        };
        if let Some(tag) = tag {
            let _ = toast.SetTag(&HSTRING::from(tag));
            let _ = toast.SetGroup(&HSTRING::from("pace-remote"));
        }
        if let Ok(notifier) =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))
        {
            let _ = notifier.Show(&toast);
        }
    });
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let _ = (key, title, detail);
}

/// Takes back the OS notification sent for the notice with `key`, if the
/// system still shows it. A Mac's sent by `osascript` (a build run outside
/// the app's bundle, or one the system allows none) can't be: the system
/// lists it as Script Editor's.
fn withdraw_os_notification(key: String) {
    #[cfg(target_os = "linux")]
    {
        let id = OS_NOTIFIED.lock().ok().and_then(|mut sent| {
            let at = sent.iter().position(|(k, _)| *k == key)?;
            Some(sent.remove(at).1)
        });
        let Some(id) = id else {
            return;
        };
        std::thread::spawn(move || {
            if let Ok(conn) = zbus::blocking::Connection::session() {
                let _ = conn.call_method(
                    Some("org.freedesktop.Notifications"),
                    "/org/freedesktop/Notifications",
                    Some("org.freedesktop.Notifications"),
                    "CloseNotification",
                    &(id,),
                );
            }
        });
    }
    #[cfg(windows)]
    std::thread::spawn(move || {
        use windows::{UI::Notifications::ToastNotificationManager, core::HSTRING};
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.RemoveGroupedTagWithId(
                &HSTRING::from(toast_tag(&key)),
                &HSTRING::from("pace-remote"),
                &HSTRING::from("PaceRemote.App"),
            );
        }
    });
    #[cfg(target_os = "macos")]
    crate::mac_notify::withdraw(&key);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let _ = key;
}

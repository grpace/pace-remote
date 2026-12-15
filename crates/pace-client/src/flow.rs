//! Flows: what a person walks through to change their fleet (create it,
//! join it, add a machine, remove one, use the recovery code…), each kept
//! once, here, and only drawn by the apps.
//!
//! A [`Flow`] is one walk. At any moment it has a [`Screen`]: a title,
//! blocks to draw from top to bottom (text, fields, switches, codes,
//! banners), and buttons. The app draws the screen with its own kit, tells
//! the flow what the person typed, switched and pressed, and draws again
//! when the flow says it changed. Slow work (signing, reaching a computer,
//! waiting to be added) runs on this library's threads; what the app must
//! do itself arrives as [`Effect`]s (say this, read the fleet again, open
//! that computer).
//!
//! Every word a flow shows is written in `crate::flows`: an app holds none
//! of them, so the desktop app, the iPhone and iPad app and the Android
//! app read the same, and a new step needs no change in any of them.
//! `docs/architecture.md`, "Flows", says how to add one.

use crate::Device;
use pace_network::lock::Locked;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

/// What a lamp says, as the brand kit has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LampKind {
    /// Nothing to say: off, or not known.
    Idle,
    /// Working, or in use now.
    Live,
    /// Passed or complete: quiet muted check mark, never signal green.
    Good,
    /// Working, with something to look at.
    Warning,
    /// Not working.
    Failed,
}

/// How a banner or a notice reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Tone {
    /// Something became live (joined, awake, sharing): the green lamp.
    Live,
    /// Something finished and stays done: the quiet check.
    Good,
    /// Something to look at; nothing is lost.
    Warning,
    /// Something failed, or cannot be undone.
    Danger,
    /// Still going: a spinner, until the next notice replaces it.
    Working,
}

/// How a line of text is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TextStyle {
    /// What a step says.
    Body,
    /// A quieter line under something: a hint, a caveat.
    Small,
    /// A caveat: something to look at.
    Warning,
    /// What went wrong, or what cannot be undone.
    Danger,
}

/// Where a numbered step stands in its walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum StepState {
    /// Finished: its heading stays, checked.
    Done,
    /// The one being done now.
    Current,
    /// Not reached yet.
    Later,
}

/// What a field takes. The app gives each kind its keyboard and look,
/// the same on every platform (brand/README.md, "Field"); nothing about
/// a field is guessed from its id or its placeholder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FieldKind {
    /// A name a person chooses (a device's, a group's, a guest's): the
    /// text face, words capitalized as typed, no autocorrection.
    Name,
    /// A code read off another screen (a join code, the end of a recovery
    /// code): the code face, in capitals (the flow keeps what is typed in
    /// capitals), no autocorrection.
    Code,
    /// An address or a link (a control server, a computer's address, an
    /// invite link): the code face, the keyboard with `.`, `/` and `:`,
    /// nothing changed as it is typed.
    Address,
    /// A secret (a recovery code): shown as dots, never suggested or
    /// remembered by the keyboard.
    Secret,
}

/// Scanning in place of typing, where the device has a camera: the words
/// around the camera.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Scan {
    /// The button that opens the camera, and the camera screen's title.
    pub label: String,
    /// Said over the camera when a code it read is not what the field
    /// takes.
    pub wrong_title: String,
    /// What to say under `wrong_title`.
    pub wrong_text: String,
    /// What the field takes: the app hands each code the camera reads to
    /// `scan_reads` with this, and keeps looking until one is it.
    pub takes: crate::guest::ScanKind,
}

/// How a switch is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ToggleLook {
    /// A check box with its label: one of several, or a choice in a form.
    Check,
    /// A switch at the right of a row: something on or off now.
    Switch,
}

/// How a code is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CodeLook {
    /// A join code: large, and as a QR code beside it.
    Join,
    /// A secret shown once (a recovery code): a block with Copy.
    Secret,
    /// A command to run: a block with Copy.
    Command,
    /// A link to hand to someone: as a QR code, with the link under it
    /// and Copy.
    Link,
    /// A device-key fingerprint: full-width monospace value for side-by-side comparison.
    Fingerprint,
}

/// How much a button stands out, and what pressing it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ButtonRole {
    /// The step's main action. At most one a screen.
    Primary,
    /// Another action beside the main one.
    Secondary,
    /// The least prominent: Cancel, Back, a link.
    Quiet,
    /// Something that cannot be undone, inside its confirmation: the
    /// danger fill.
    Danger,
    /// Leads to a confirmation of something that cannot be undone
    /// (Replace…): the secondary look, its label in the danger's color.
    Destructive,
    /// Leaves the flow without finishing it (Cancel, Stop Offering): a
    /// sheet puts it at its bar's left.
    Close,
    /// Leaves the flow, its work done (Done, Close): a sheet puts it at
    /// its bar's right.
    Done,
}

/// A button of a flow, as the app draws it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FlowButton {
    /// What to give [`Flow::press`].
    pub id: String,
    /// The words on it, in Title Case.
    pub label: String,
    /// How much it stands out.
    pub role: ButtonRole,
    /// Whether it can be pressed now.
    pub enabled: bool,
    /// While its work runs: the label to show with a spinner.
    pub busy: Option<String>,
    /// Why it is disabled, when that needs saying; else empty.
    pub why: String,
}

impl FlowButton {
    pub(crate) fn new(id: &str, label: impl Into<String>, role: ButtonRole) -> Self {
        Self {
            id: id.to_owned(),
            label: label.into(),
            role,
            enabled: true,
            busy: None,
            why: String::new(),
        }
    }
    pub(crate) fn primary(id: &str, label: impl Into<String>) -> Self {
        Self::new(id, label, ButtonRole::Primary)
    }
    pub(crate) fn secondary(id: &str, label: impl Into<String>) -> Self {
        Self::new(id, label, ButtonRole::Secondary)
    }
    pub(crate) fn quiet(id: &str, label: impl Into<String>) -> Self {
        Self::new(id, label, ButtonRole::Quiet)
    }
    pub(crate) fn danger(id: &str, label: impl Into<String>) -> Self {
        Self::new(id, label, ButtonRole::Danger)
    }
    /// Cancel: pressing it ends the flow without finishing it.
    pub(crate) fn close(label: impl Into<String>) -> Self {
        Self::new(CLOSE, label, ButtonRole::Close)
    }
    /// Done: pressing it ends the flow, its work done.
    pub(crate) fn done(label: impl Into<String>) -> Self {
        Self::new(CLOSE, label, ButtonRole::Done)
    }
    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    /// Says why it is disabled, while it is.
    pub(crate) fn why(mut self, why: impl Into<String>) -> Self {
        if !self.enabled {
            self.why = why.into();
        }
        self
    }
    /// Shows `saying` with a spinner while `busy`.
    pub(crate) fn busy(mut self, busy: bool, saying: impl Into<String>) -> Self {
        if busy {
            self.busy = Some(saying.into());
        }
        self
    }
}

/// The id of every button that leaves a flow.
pub(crate) const CLOSE: &str = "close";

/// How a group of actions is drawn ([`Block::Actions`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ActionsLook {
    /// Alternatives, each with what it does (Start a New Fleet, Join a
    /// Fleet, Use Recovery Code): full-width choice rows of one width,
    /// the name with its sentence under it and a chevron.
    Choices,
    /// Buttons, stacked: one width for the group (the column's on a
    /// phone and on a desktop page, the widest in a desktop dialog), each
    /// action's sentence, if any, under its button. A Quiet button here
    /// wears the Secondary's outline: standing alone, bare words read as
    /// text.
    Stack,
    /// One Quiet action that belongs to the heading or the finished step
    /// right above it (Edit Name, Change): drawn at the right of that
    /// line, not under it.
    Beside,
    /// What fixes the status just above it (Add to Launcher, Get
    /// OpenH264): on a desktop page, side by side at the right, the
    /// Settings Row's control width, with each sentence under them; on a
    /// phone, as `Stack`.
    Fix,
}

/// One action of a [`Block::Actions`]: a button, and what it does.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Action {
    /// The button.
    pub button: FlowButton,
    /// What pressing it does, in a sentence; empty for none.
    pub text: String,
}

/// A code shown in large print, to read across a desk, type on another
/// device or compare side by side: a sheet (a dialog on a desktop) with
/// the title, the sentence, the code in whole groups a line, its QR code
/// where something can scan it, and Copy.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LargeCode {
    /// What it is, as the sheet's title ("Join Code").
    pub title: String,
    /// What to do with it, in a sentence.
    pub intro: String,
    /// The code in lines of whole groups ([`crate::kit::large_print`]);
    /// empty when it is too long to read (a link), and only its QR code
    /// shows.
    pub lines: Vec<String>,
    /// What Copy puts on the clipboard.
    pub copy: String,
    /// The words on Copy.
    pub copy_label: String,
    /// What to draw as a QR code above the lines; `None` for none.
    pub qr: Option<String>,
    /// A secret: kept out of screenshots and the app switcher's picture.
    pub secret: bool,
    /// One line under the code in Small, muted, of what holds for it
    /// ("Works once, for 5 minutes"); empty for none. The large print
    /// keeps what the card it came from said of the code.
    pub note: String,
}

/// One option in a [`Block::RadioGroup`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RadioOption {
    /// Sent to [`Flow::press`] when selected.
    pub id: String,
    /// Option label, in Title Case.
    pub label: String,
    /// Optional quiet subtitle under the label; empty for none.
    pub detail: String,
    /// Optional status chip beside the label (e.g. "Recommended"); empty for none.
    pub badge: String,
    /// Whether this option can be selected now.
    pub enabled: bool,
}

/// One segment in a [`Block::Segmented`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SegmentOption {
    /// Sent to [`Flow::press`] when selected.
    pub id: String,
    /// Segment label, in Title Case.
    pub label: String,
    /// Whether this segment can be selected now.
    pub enabled: bool,
}

/// One structured row inside a [`Block::Disclosure`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DisclosureLine {
    /// Left-hand label (may be empty for plain text rows).
    pub label: String,
    /// Detail or status text.
    pub value: String,
    /// Optional status lamp beside the row.
    pub lamp: Option<LampKind>,
    /// Render `value` in the monospace code face.
    pub code: bool,
}

/// One logged action, in a computer's Recent Activity.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ActivityRow {
    /// Who did what: "laptop opened the screen".
    pub title: String,
    /// How it ended: Done (no lamp), Refused, Failed.
    pub lamp: Option<LampKind>,
    /// How it ended, as the word beside the lamp.
    pub word: String,
    /// From where: "From laptop". The app adds the time after it.
    pub from: String,
    /// When, in Unix seconds; 0 when the computer wrote no time that can
    /// be read (`time` then has what it wrote).
    pub when: u64,
    /// When, as the computer wrote it.
    pub time: String,
    /// What it ran or read, as it was written: drawn as code. Empty when
    /// the title says it all.
    pub code: String,
    /// Why it was refused or failed; empty otherwise.
    pub why: String,
    /// Said when the entry is saved in fewer places than usual; empty
    /// otherwise.
    pub kept: String,
    /// What the computer's own log says differently now.
    pub dispute: String,
}

/// One thing to draw. An app draws each kind once, with its own kit.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum Block {
    /// A line or a paragraph of text.
    Text {
        /// The words.
        text: String,
        /// How they are drawn.
        style: TextStyle,
    },
    /// A section's heading.
    Heading {
        /// The heading, in Title Case.
        text: String,
    },
    /// A numbered step's heading. The blocks after it are its content,
    /// until the next step.
    Step {
        /// Its number, from 1.
        number: u32,
        /// What the step is, in Title Case.
        title: String,
        /// Whether it is done, current or still to come.
        state: StepState,
    },
    /// A field to type in.
    Field {
        /// What to give [`Flow::set_text`].
        id: String,
        /// Its label, in Title Case.
        label: String,
        /// What it holds now.
        value: String,
        /// What it shows while empty.
        placeholder: String,
        /// A sentence under it; may be empty.
        hint: String,
        /// What is wrong with its value, when something is: shown in place of
        /// the hint.
        error: Option<String>,
        /// What it takes.
        kind: FieldKind,
        /// Whether it can be typed in now.
        enabled: bool,
        /// What the camera may read into it, where the field takes a code that
        /// is also shown as a QR code.
        scan: Option<Scan>,
        /// The field the person types in now: it takes the keyboard as its
        /// step shows. At most one a screen. A phone leaves the keyboard
        /// down for one with a `scan`, since the camera comes first there.
        focus: bool,
    },
    /// A switch or a check box.
    Toggle {
        /// What to give [`Flow::set_on`].
        id: String,
        /// Its label, in Title Case.
        label: String,
        /// The sentence beside or under it; may be empty.
        detail: String,
        /// Whether it is on.
        on: bool,
        /// Whether it can be changed now.
        enabled: bool,
        /// Why it is disabled, when that needs saying.
        why: String,
        /// A status beside it ("You're Here"); empty for none.
        badge: String,
        /// How it is drawn.
        look: ToggleLook,
        /// Its change is still being made: a spinner on it.
        pending: bool,
    },
    /// A code to read off or copy: a join code, a recovery code, a link.
    Code {
        /// The code.
        text: String,
        /// How it is drawn.
        look: CodeLook,
        /// What a tap or a click on it opens; `None`: it does not open.
        large: Option<LargeCode>,
    },
    /// A notice inside the screen: a title, a sentence, and at most one
    /// button.
    Banner {
        /// What kind of news it is.
        tone: Tone,
        /// Its title: sentence case for one that says something ("Sharing
        /// is off on this computer"), Title Case for a question that names
        /// an action ("Remove Sam?").
        title: String,
        /// What it says.
        text: String,
        /// What can be done about it: none, one, or a pair (an answer and
        /// its other way: Let In, Turn Away), the main one first. A pair
        /// shares one height and the banner's width on a phone, and sits
        /// at the banner's right, at least `size.button-min` each, on a
        /// desktop.
        buttons: Vec<FlowButton>,
    },
    /// One row of how something stands: a name at the left (may be
    /// empty), a lamp and a word, a sentence under them.
    Status {
        /// What it is the status of; may be empty.
        name: String,
        /// The lamp beside the word.
        lamp: LampKind,
        /// The status, in a word or two.
        word: String,
        /// The sentence under them; may be empty.
        text: String,
        /// Still being found out: a spinner in place of the lamp.
        working: bool,
    },
    /// A spinner and what is going on. `clock`, when given, is time left
    /// (`9:41`): the app reads the screen again each second while one
    /// shows.
    Working {
        /// What is being done.
        text: String,
        /// Time left (`9:41`), when the step shows a clock.
        clock: Option<String>,
    },
    /// Actions offered together, drawn as one group (brand/README.md,
    /// "Button Groups and Choice Rows"). The flow says how: every app
    /// draws the same look for the same group.
    Actions {
        /// How the group is drawn.
        look: ActionsLook,
        /// Its actions, in order.
        actions: Vec<Action>,
    },
    /// Something that changed, before and after (a fleet's ID).
    Change {
        /// What changed.
        label: String,
        /// What it was.
        was: String,
        /// What it is now.
        now: String,
    },
    /// One entry of a computer's Recent Activity.
    Activity {
        /// The entry.
        row: ActivityRow,
    },
    /// Mutually exclusive choices with circular radio indicators.
    /// Choosing an option calls [`Flow::press`] with that option's `id`.
    RadioGroup {
        /// Stable group identifier.
        id: String,
        /// The currently selected option's `id`.
        selected: String,
        /// The options to present, in order.
        options: Vec<RadioOption>,
    },
    /// Compact horizontal pill selector (e.g. tabs, duration, unlock window).
    /// Choosing a segment calls [`Flow::press`] with that segment's `id`.
    Segmented {
        /// Stable control identifier.
        id: String,
        /// The currently selected segment's `id`.
        selected: String,
        /// The segments to present, in order.
        options: Vec<SegmentOption>,
    },
    /// Pairing card: QR code, copyable fallback code, live status + optional countdown.
    QrPair {
        /// Full payload encoded into the QR code.
        payload: String,
        /// Human-readable fallback code shown beneath the QR with Copy.
        code: String,
        /// Live status line (e.g. "Waiting for device to scan…"); empty hides the spinner row.
        status: String,
        /// Optional countdown clock ("4:52") beside `status`; ticks every second.
        clock: Option<String>,
        /// Optional quiet note under the code.
        note: String,
        /// What a tap or a click on the QR code or the code opens.
        large: Option<LargeCode>,
    },
    /// Collapsible secondary/technical detail section (collapsed by default).
    Disclosure {
        /// Stable key so the UI remembers expanded/collapsed state across refreshes.
        id: String,
        /// Header title, in Title Case.
        title: String,
        /// Quiet summary on the header row; empty for none.
        summary: String,
        /// Structured lines shown when expanded.
        lines: Vec<DisclosureLine>,
        /// Optional copyable code/command/diagnostic block shown when expanded.
        code: Option<String>,
        /// Optional action button shown inside the expanded section.
        button: Option<FlowButton>,
    },
    /// One permission the system holds for Pace Remote, as measured: its
    /// name and whose it is, a lamp and a word, what it is for and what
    /// to do, the program to add by hand (with its own Copy), a command
    /// that fixes it, and the buttons that do.
    Permission {
        /// Its row's id; its buttons' ids start from it.
        id: String,
        /// The system's own name for it, in Title Case.
        name: String,
        /// Whose it is, when that needs saying ("System Service"); a
        /// quiet badge beside the name. Empty for none.
        holder: String,
        /// The lamp beside the word.
        lamp: LampKind,
        /// How it stands, in a word or two ("Allowed", "Not Counted").
        word: String,
        /// What it is for, and what to do about it.
        text: String,
        /// Still being measured: a spinner in place of the lamp.
        working: bool,
        /// The program to add by hand, a path drawn as code with Copy;
        /// empty for none.
        path: String,
        /// A command that fixes it, drawn as a command with Copy; empty
        /// for none.
        command: String,
        /// What fixes it: the main one first. Empty when nothing needs
        /// doing.
        buttons: Vec<FlowButton>,
    },
    /// A line between two parts of the screen.
    Divider,
}

impl Block {
    pub(crate) fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            style: TextStyle::Body,
        }
    }
    pub(crate) fn small(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            style: TextStyle::Small,
        }
    }
    pub(crate) fn warning(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            style: TextStyle::Warning,
        }
    }
    pub(crate) fn heading(text: impl Into<String>) -> Self {
        Self::Heading { text: text.into() }
    }
    pub(crate) fn step(number: u32, title: impl Into<String>, state: StepState) -> Self {
        Self::Step {
            number,
            title: title.into(),
            state,
        }
    }
    pub(crate) fn working(text: impl Into<String>) -> Self {
        Self::Working {
            text: text.into(),
            clock: None,
        }
    }
    pub(crate) fn banner(tone: Tone, title: impl Into<String>, text: impl Into<String>) -> Self {
        Self::Banner {
            tone,
            title: title.into(),
            text: text.into(),
            buttons: Vec::new(),
        }
    }
    /// A banner with what fixes it: one button, or an answer and its
    /// other way.
    pub(crate) fn banner_with(
        tone: Tone,
        title: impl Into<String>,
        text: impl Into<String>,
        buttons: impl IntoIterator<Item = FlowButton>,
    ) -> Self {
        Self::Banner {
            tone,
            title: title.into(),
            text: text.into(),
            buttons: buttons.into_iter().collect(),
        }
    }
    /// Alternatives, each with what it does: choice rows.
    pub(crate) fn choices(actions: impl IntoIterator<Item = (FlowButton, String)>) -> Self {
        Self::actions(ActionsLook::Choices, actions)
    }
    /// One button standing on its own line, with what it does under it
    /// when `text` says.
    pub(crate) fn button(button: FlowButton, text: impl Into<String>) -> Self {
        Self::actions(ActionsLook::Stack, [(button, text.into())])
    }
    /// What fixes the status just above it, with what it does.
    pub(crate) fn fix(buttons: impl IntoIterator<Item = (FlowButton, String)>) -> Self {
        Self::actions(ActionsLook::Fix, buttons)
    }
    /// Buttons stacked in one width.
    pub(crate) fn stack(buttons: impl IntoIterator<Item = FlowButton>) -> Self {
        Self::actions(
            ActionsLook::Stack,
            buttons.into_iter().map(|b| (b, String::new())),
        )
    }
    /// A Quiet action on the line of the heading or finished step above.
    pub(crate) fn beside(button: FlowButton) -> Self {
        Self::actions(ActionsLook::Beside, [(button, String::new())])
    }
    fn actions(look: ActionsLook, actions: impl IntoIterator<Item = (FlowButton, String)>) -> Self {
        Self::Actions {
            look,
            actions: actions
                .into_iter()
                .map(|(button, text)| Action { button, text })
                .collect(),
        }
    }
    /// What failed, as the banner every flow shows it in.
    pub(crate) fn problem(problem: &Problem) -> Self {
        Self::banner(Tone::Danger, &problem.title, &problem.detail)
    }
    /// A code, opening in large print as its look has it
    /// ([`crate::kit::large_for`]).
    pub(crate) fn code(text: impl Into<String>, look: CodeLook) -> Self {
        let text = text.into();
        Self::Code {
            large: crate::kit::large_for(&text, look),
            text,
            look,
        }
    }
}

/// A text field, built up: `Field::new("name", "Name").value(&self.name)`.
pub(crate) struct Field(Block);

impl Field {
    pub(crate) fn new(id: &str, label: impl Into<String>) -> Self {
        Self(Block::Field {
            id: id.to_owned(),
            label: label.into(),
            value: String::new(),
            placeholder: String::new(),
            hint: String::new(),
            error: None,
            kind: FieldKind::Name,
            enabled: true,
            scan: None,
            focus: false,
        })
    }
    fn with(mut self, set: impl FnOnce(&mut Block)) -> Self {
        set(&mut self.0);
        self
    }
    pub(crate) fn value(self, v: &str) -> Self {
        self.with(|b| {
            if let Block::Field { value, .. } = b {
                *value = v.to_owned()
            }
        })
    }
    pub(crate) fn placeholder(self, v: &str) -> Self {
        self.with(|b| {
            if let Block::Field { placeholder, .. } = b {
                *placeholder = v.to_owned()
            }
        })
    }
    pub(crate) fn hint(self, v: impl Into<String>) -> Self {
        self.with(|b| {
            if let Block::Field { hint, .. } = b {
                *hint = v.into()
            }
        })
    }
    pub(crate) fn error(self, v: Option<String>) -> Self {
        self.with(|b| {
            if let Block::Field { error, .. } = b {
                *error = v
            }
        })
    }
    pub(crate) fn kind(self, v: FieldKind) -> Self {
        self.with(|b| {
            if let Block::Field { kind, .. } = b {
                *kind = v
            }
        })
    }
    pub(crate) fn enabled(self, v: bool) -> Self {
        self.with(|b| {
            if let Block::Field { enabled, .. } = b {
                *enabled = v
            }
        })
    }
    /// The field the person types in now (see [`Block::Field`]).
    pub(crate) fn focus(self) -> Self {
        self.with(|b| {
            if let Block::Field { focus, .. } = b {
                *focus = true
            }
        })
    }
    pub(crate) fn scan(self, v: Scan) -> Self {
        self.with(|b| {
            if let Block::Field { scan, .. } = b {
                *scan = Some(v)
            }
        })
    }
    pub(crate) fn block(self) -> Block {
        self.0
    }
}

/// A check box or a switch, built up.
pub(crate) struct Toggle(Block);

impl Toggle {
    pub(crate) fn new(id: &str, label: impl Into<String>, on: bool, look: ToggleLook) -> Self {
        Self(Block::Toggle {
            id: id.to_owned(),
            label: label.into(),
            detail: String::new(),
            on,
            enabled: true,
            why: String::new(),
            badge: String::new(),
            look,
            pending: false,
        })
    }
    pub(crate) fn check(id: &str, label: impl Into<String>, on: bool) -> Self {
        Self::new(id, label, on, ToggleLook::Check)
    }
    pub(crate) fn switch(id: &str, label: impl Into<String>, on: bool) -> Self {
        Self::new(id, label, on, ToggleLook::Switch)
    }
    fn with(mut self, set: impl FnOnce(&mut Block)) -> Self {
        set(&mut self.0);
        self
    }
    pub(crate) fn detail(self, v: impl Into<String>) -> Self {
        self.with(|b| {
            if let Block::Toggle { detail, .. } = b {
                *detail = v.into()
            }
        })
    }
    pub(crate) fn enabled(self, v: bool) -> Self {
        self.with(|b| {
            if let Block::Toggle { enabled, .. } = b {
                *enabled = v
            }
        })
    }
    pub(crate) fn badge(self, v: &str) -> Self {
        self.with(|b| {
            if let Block::Toggle { badge, .. } = b {
                *badge = v.to_owned()
            }
        })
    }
    pub(crate) fn pending(self, v: bool) -> Self {
        self.with(|b| {
            if let Block::Toggle { pending, .. } = b {
                *pending = v
            }
        })
    }
    pub(crate) fn block(self) -> Block {
        self.0
    }
}

/// What a flow shows now.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct Screen {
    /// The screen's title, in Title Case.
    pub title: String,
    /// One line under the title, on a page; empty for none.
    pub subtitle: String,
    /// What it shows, top to bottom.
    pub blocks: Vec<Block>,
    /// The step's buttons, the main one first. A dialog lays them in a
    /// row; a sheet fills its width with them, and puts the one whose role
    /// is `Close` in its bar.
    pub buttons: Vec<FlowButton>,
    /// What the system's Back presses on a page (Android's Back, Escape
    /// and the mouse's Back button on a desktop): the id of the button
    /// that steps back to where the person was; `None` for none.
    pub back: Option<String>,
    /// Short enough to open a phone's sheet at half height (at most five
    /// blocks, one field, and no codes, pairing card, tabs or activity),
    /// set by the flow's machinery for every screen.
    pub compact: bool,
    /// Work is running: the app does not let the screen be dismissed.
    pub busy: bool,
    /// The flow is over: the app closes what it drew it in.
    pub finished: bool,
}

/// What the app does for a flow, beside drawing it.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum Effect {
    /// Say this where the app says what happened (a notice; a banner for
    /// `Danger`, since errors are not notices).
    Notice {
        /// What to show, and for how long.
        notice: KitNotice,
    },
    /// Take back the notice with this key, if it still shows: what it
    /// said is no longer so (a guest who asked was let in).
    Withdraw {
        /// The notice's [`KitNotice::key`].
        key: String,
    },
    /// The fleet on this device changed: read it again, and check its
    /// computers.
    Reload,
    /// Open this computer's screen.
    Open {
        /// The computer's name in the fleet.
        computer: String,
    },
    /// Open these computers together (Connect All): side by side where the
    /// app can, one after another where it shows one at a time.
    OpenAll {
        /// The group's name.
        group: String,
        /// Its computers that are ready, by their names in the fleet.
        computers: Vec<String>,
    },
    /// Walk this flow next (a new fleet's recovery code, after Create a
    /// Fleet).
    Start {
        /// The flow to walk.
        flow: FlowKind,
    },
    /// Open this page in the system's browser.
    OpenLink {
        /// The page's address.
        url: String,
    },
    /// Open the system's settings where `grant` is switched: `url` is
    /// the place (a macOS `x-apple.systempreferences:` address, a
    /// Windows `ms-settings:` one); empty means this app's own page of
    /// the system's settings (a phone's). Measure again when the app
    /// comes back.
    OpenSettings {
        /// Which permission.
        grant: crate::permissions::Grant,
        /// Where; empty for this app's own page.
        url: String,
    },
    /// Ask the system for `grant` now, with its own prompt; then measure
    /// again and hand it over (`Device::set_permissions`).
    AskPermission {
        /// Which permission.
        grant: crate::permissions::Grant,
    },
    /// Open the system's share sheet with this text, for the person to
    /// keep it (a recovery code): a password manager, Notes, Files, the
    /// printer. Only a phone or a tablet is asked; a desktop saves a file
    /// itself.
    Share {
        /// What is handed over: the secret with a line saying what it is.
        text: String,
        /// What it is, as the sheet's title where it has one.
        title: String,
    },
    /// Put this text on the clipboard (Copy for AI). What says it was
    /// copied comes as a notice of its own.
    Copy {
        /// The text.
        text: String,
    },
    /// Show this file or folder in the system's file manager.
    Reveal {
        /// Its path.
        path: String,
    },
    /// A group has a new name: a list that showed it by its old name
    /// shows it by the new one.
    GroupRenamed {
        /// Its old name.
        from: String,
        /// Its new name.
        to: String,
    },
    /// Something that needs the person now (a guest asking to be let
    /// in): the notice, which stays until it is answered, put away or
    /// withdrawn, and the system's own notification and the window's
    /// request for attention where there are such.
    Notify {
        /// What to show; its `ms` is 0.
        notice: KitNotice,
    },
    /// Keep this flow without drawing it, as a sheet closed on a flow
    /// that still listens is kept (`Flow::listens`, `Flow::set_shown`
    /// with `false`): it says what it hears in notices. A check of the
    /// computers heard a guest knock that no flow here hears yet. Let it
    /// go once it no longer listens.
    Listen {
        /// The flow to start and keep.
        flow: FlowKind,
    },
    /// This device was let in as a guest: open the computer's screen with
    /// `Device::connect_guest`, giving it `link` and `name` as they are.
    /// `computer` is what the computer calls itself, for the tab or the
    /// screen's title.
    OpenGuest {
        /// The computer's name, as the invite gives it.
        computer: String,
        /// The invite link this device was let in with.
        link: String,
        /// The name this device gave itself.
        name: String,
    },
}

/// A notice (brand/README.md, "Notice and Banner"): what it says, its
/// mark, and how long it stays, decided here once for every app.
#[derive(Debug, Clone, uniffi::Record)]
pub struct KitNotice {
    /// What kind of news it is, which is its mark.
    pub tone: Tone,
    /// Its title, one line.
    pub title: String,
    /// The sentence under it; may be empty.
    pub detail: String,
    /// How long it shows once nothing holds it, in milliseconds: as long
    /// as its words take to read ([`crate::kit::notice_ms`]). 0: it stays
    /// until it is put away, answered or withdrawn.
    pub ms: u32,
    /// What names it, so a later notice with the same key takes its place
    /// and [`Effect::Withdraw`] can take it back; empty for none.
    pub key: String,
    /// Its one action, and the flow that answers it; `None` for none.
    pub action: Option<crate::flows::FlowEntry>,
    /// What the system's own notification of it may offer beside opening
    /// the app (a guest's Let In and Turn Away): each pressed on the flow
    /// that said the notice, as its own button there would be. Empty for
    /// most notices, and where no flow said it.
    pub answers: Vec<NoticeAnswer>,
}

/// An answer a system notification offers (`KitNotice::answers`).
#[derive(Debug, Clone, uniffi::Record)]
pub struct NoticeAnswer {
    /// What the flow that said the notice is pressed with.
    pub id: String,
    /// Its button, in the kit's words.
    pub label: String,
    /// It lets someone in: a phone asks for its unlock first.
    pub unlocks: bool,
}

/// Something that failed, for a person: what happened, and what to do.
#[derive(Debug, Clone)]
pub(crate) struct Problem {
    pub title: String,
    pub detail: String,
}

impl Problem {
    /// Much of what a problem says came from another computer (a refusal,
    /// a name a peer chose): it is drawn as plain text, so nothing a peer
    /// sends draws lines of its own in a window.
    pub(crate) fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: pace_protocol::text::shown(&title.into()).into_owned(),
            detail: pace_protocol::text::shown(&detail.into()).into_owned(),
        }
    }

    pub(crate) fn notice(&self) -> Effect {
        Effect::Notice {
            notice: crate::kit::notice(Tone::Danger, self.title.clone(), self.detail.clone()),
        }
    }
}

impl From<crate::ClientError> for Problem {
    fn from(e: crate::ClientError) -> Self {
        match e {
            crate::ClientError::Failed { message } => Self::new("That didn't work", message),
            crate::ClientError::Unavailable { title, detail } => Self::new(title, detail),
            crate::ClientError::NameTaken { name, detail } => {
                Self::new(format!("Another device is called {name}"), detail)
            }
        }
    }
}

/// Told when a flow's screen changed, or it has effects to take. Called
/// on this library's threads: hop to the UI thread, then read
/// [`Flow::take_effects`] and [`Flow::screen`].
#[uniffi::export(with_foreign)]
pub trait FlowListener: Send + Sync {
    /// The flow's screen changed, or it has effects to take.
    fn changed(&self);
}

/// The flows there are. `Device::start_flow` begins one.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum FlowKind {
    /// First run, on a device in no fleet: name it, then create a fleet
    /// (its recovery code is shown once) or join one (it shows a join
    /// code, typed or scanned on an admin device). `name`: the name to
    /// offer, the device's own (`suggest_member_name`).
    Setup {
        /// The name to offer for this device.
        name: String,
    },
    /// Add: the code a new machine shows, typed or scanned.
    Add,
    /// Remove a member, asked first.
    Remove {
        /// The member's name in the fleet.
        name: String,
    },
    /// Device Access: Admin Device status, capabilities,
    /// and collapsible Technical Details for a member.
    Permissions {
        /// The member's name in the fleet.
        name: String,
    },
    /// Make Admin: offer a device of the fleet the fleet's key.
    MakeAdmin {
        /// The device's name in the fleet.
        name: String,
    },
    /// Remove Admin, or Stop Being an Admin for this device; asked first.
    RemoveAdmin {
        /// The admin device's name in the fleet.
        name: String,
    },
    /// A new recovery code for the fleet, shown once. `fresh`: the fleet
    /// was just created, and this is the step after.
    MakeRecoveryCode {
        /// The fleet was just created, and this is the step after.
        fresh: bool,
    },
    /// Use Recovery Code: replace the fleet's root key, or take the fleet
    /// back.
    UseRecoveryCode,
    /// A new group, with this computer its first.
    NewGroup {
        /// The computer's name in the fleet.
        computer: String,
    },
    /// Give a group another name.
    RenameGroup {
        /// The group's name now.
        group: String,
    },
    /// Give a computer or device of the fleet another name.
    RenameMember {
        /// Its name in the fleet now.
        name: String,
    },
    /// Delete a group. Its computers stay in the fleet.
    DeleteGroup {
        /// The group's name.
        group: String,
    },
    /// Put a computer in a group, or take it out. Nothing to draw: the
    /// effects say how it went.
    SetInGroup {
        /// The group's name.
        group: String,
        /// The computer's name in the fleet.
        computer: String,
        /// Whether it is to be in the group.
        inside: bool,
    },
    /// Connect All: open a group's computers. The app says which answer
    /// now (`ready`, by name) and which do not (`not_ready`, each as
    /// "name (offline)"); nothing to draw.
    ConnectAll {
        /// The group's name.
        group: String,
        /// Its computers that can be opened now.
        ready: Vec<String>,
        /// Those that cannot, each with why ("name (offline)").
        not_ready: Vec<String>,
    },
    /// Sign in the new key a computer's system service made, which removes
    /// the old key from the fleet; asked first.
    SignInNewKey {
        /// The computer's name in the fleet.
        computer: String,
    },
    /// A computer's Recent Activity.
    Activity {
        /// The computer's name in the fleet.
        computer: String,
    },
    /// Wake a sleeping computer. Nothing to draw: the effects say who was
    /// asked, then whether it answered.
    Wake {
        /// The computer's name in the fleet.
        computer: String,
    },
    /// This Computer: the Share switch, and what needs fixing. Only where
    /// the device can share its screen.
    ThisComputer,
    /// Tailscale, in Settings: which one this device uses for Pace Remote
    /// (the Tailscale app, or the one built in), and signing in to the
    /// one built in.
    Tailscale,
    /// Invite a Guest to one of the fleet's computers, and look after
    /// its guests: who asks to come in, what each may do, Remove.
    /// `computer` is its name in the fleet.
    InviteGuest {
        /// The computer's name in the fleet.
        computer: String,
    },
    /// Join as a Guest: an invite's link, pasted, scanned or opened (then
    /// `link` holds it; empty otherwise), and the name to give. Needs no
    /// fleet. Ends with `Effect::OpenGuest`.
    JoinAsGuest {
        /// The invite link, as it was opened or pasted.
        link: String,
    },
    /// The component gallery: every block in its states, for parity
    /// screenshots. Opened only from a debug switch, never a menu
    /// (docs/development.md, "The Component Gallery").
    Gallery,
    /// Permissions: what the system allows Pace Remote on this device,
    /// each as measured, and the one thing that fixes each. `first_run`:
    /// shown at the end of first run, with Continue in place of Done.
    SystemPermissions {
        /// Shown at the end of first run.
        first_run: bool,
    },
    /// Join a fleet from an admin device's `paceremote://pair/…` deep link (e.g.
    /// opened from the system camera). Pre-fills the code and dials the
    /// admin device immediately.
    JoinInvite {
        /// The name to offer for this device.
        name: String,
        /// The pairing code parsed from the deep link.
        code: String,
    },
}

/// One flow's steps: its state, how to draw it, and what a press does.
pub(crate) trait Steps: Send + Sized + 'static {
    fn screen(&self, device: &Arc<Device>) -> Screen;
    fn set_text(&mut self, _id: &str, _text: String) {}
    fn set_on(&mut self, _id: &str, _on: bool, _out: &mut Out<Self>) {}
    fn press(&mut self, id: &str, out: &mut Out<Self>);
    /// The app let go of the flow: stop waiting, drop what was held.
    fn closed(&mut self, _device: &Arc<Device>) {}
    /// Whether, its sheet closed, it still listens for something the
    /// person must answer (someone asking to come in with an invite).
    fn listens(&self) -> bool {
        false
    }
    /// Its sheet left the person's sight while the app keeps it
    /// listening, or came back: what it hears is said in a notice only
    /// while its sheet is not showing it.
    fn shown(&mut self, _shown: bool, _out: &mut Out<Self>) {}
}

struct Shared<S> {
    device: Arc<Device>,
    state: Mutex<S>,
    finished: AtomicBool,
    effects: Mutex<Vec<Effect>>,
    listener: Mutex<Option<Arc<dyn FlowListener>>>,
}

impl<S: Steps> Shared<S> {
    /// Runs `change` on the state, then does what it asked for: effects
    /// to the app, work on threads of its own, the listener told.
    fn apply(self: &Arc<Self>, change: impl FnOnce(&mut S, &mut Out<S>)) {
        let mut out = Out {
            device: self.device.clone(),
            me: Arc::downgrade(self),
            effects: Vec::new(),
            jobs: Vec::new(),
            finish: false,
        };
        change(&mut self.state.locked(), &mut out);
        if out.finish {
            self.finished.store(true, Ordering::Relaxed);
        }
        self.effects.locked().append(&mut out.effects);
        for job in out.jobs {
            let _ = std::thread::Builder::new()
                .name("pace-flow".into())
                .spawn(job);
        }
        let listener = self.listener.locked().clone();
        if let Some(listener) = listener {
            listener.changed();
        }
    }
}

/// What a step asks for while it handles a press or a result.
pub(crate) struct Out<S> {
    pub device: Arc<Device>,
    me: Weak<Shared<S>>,
    effects: Vec<Effect>,
    jobs: Vec<Box<dyn FnOnce() + Send>>,
    finish: bool,
}

/// A flow's own state, from the thread its work runs on.
pub(crate) struct Later<S>(Weak<Shared<S>>);

impl<S> Clone for Later<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<S: Steps> Later<S> {
    /// Changes the state (the work has news), unless the app let go of
    /// the flow meanwhile.
    pub(crate) fn then(&self, change: impl FnOnce(&mut S, &mut Out<S>)) {
        if let Some(shared) = self.0.upgrade() {
            shared.apply(change);
        }
    }

    /// Whether the flow is still there to hear.
    pub(crate) fn alive(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|s| !s.finished.load(Ordering::Relaxed))
    }
}

impl<S: Steps> Out<S> {
    pub(crate) fn effect(&mut self, effect: Effect) {
        self.effects.push(effect);
    }

    pub(crate) fn notice(
        &mut self,
        tone: Tone,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) {
        self.notice_as(tone, title, detail, "");
    }

    /// A notice with a key: it takes the place of the one before it with
    /// the same key ("Waking studio", then "studio is awake").
    pub(crate) fn notice_as(
        &mut self,
        tone: Tone,
        title: impl Into<String>,
        detail: impl Into<String>,
        key: &str,
    ) {
        let mut notice = crate::kit::notice(
            tone,
            pace_protocol::text::shown(&title.into()).into_owned(),
            pace_protocol::text::shown(&detail.into()).into_owned(),
        );
        notice.key = key.to_owned();
        self.effect(Effect::Notice { notice });
    }

    /// The flow is over.
    pub(crate) fn finish(&mut self) {
        self.finish = true;
    }

    /// Runs `work` on a thread of its own: it may block (on the network,
    /// on the person's Face ID), and reports through the [`Later`].
    pub(crate) fn work(&mut self, work: impl FnOnce(Arc<Device>, Later<S>) + Send + 'static) {
        let (device, later) = (self.device.clone(), Later(self.me.clone()));
        self.jobs.push(Box::new(move || work(device, later)));
    }

    /// [`Out::work`] for work with one result: `then` takes it on the
    /// flow's state.
    pub(crate) fn run<R: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Arc<Device>) -> R + Send + 'static,
        then: impl FnOnce(&mut S, R, &mut Out<S>) + Send + 'static,
    ) {
        self.work(move |device, later| {
            let result = work(&device);
            later.then(move |state, out| then(state, result, out));
        });
    }
}

trait Machine: Send + Sync {
    fn screen(&self) -> Screen;
    fn set_text(&self, id: &str, text: String);
    fn set_on(&self, id: &str, on: bool);
    fn press(&self, id: &str);
    fn close(&self);
    fn take_effects(&self) -> Vec<Effect>;
    fn watch(&self, listener: Option<Arc<dyn FlowListener>>);
    fn listens(&self) -> bool;
    fn shown(&self, shown: bool);
}

impl<S: Steps> Machine for Arc<Shared<S>> {
    fn screen(&self) -> Screen {
        let mut screen = self.state.locked().screen(&self.device);
        screen.finished |= self.finished.load(Ordering::Relaxed);
        screen.compact = compact(&screen.blocks);
        screen
    }

    fn set_text(&self, id: &str, text: String) {
        // A code is kept in capitals, as it is shown, however it was
        // typed or pasted: every app shows what the flow keeps.
        let code = self
            .screen()
            .blocks
            .iter()
            .any(|b| matches!(b, Block::Field { id: i, kind: FieldKind::Code, .. } if i == id));
        let text = if code { text.to_uppercase() } else { text };
        self.state.locked().set_text(id, text);
    }

    fn set_on(&self, id: &str, on: bool) {
        self.apply(|state, out| state.set_on(id, on, out));
    }

    fn press(&self, id: &str) {
        self.apply(|state, out| {
            if id == CLOSE {
                out.finish();
            }
            state.press(id, out);
        });
    }

    fn close(&self) {
        self.finished.store(true, Ordering::Relaxed);
        self.state.locked().closed(&self.device);
        *self.listener.locked() = None;
    }

    fn take_effects(&self) -> Vec<Effect> {
        std::mem::take(&mut self.effects.locked())
    }

    fn listens(&self) -> bool {
        self.state.locked().listens()
    }

    fn shown(&self, shown: bool) {
        self.apply(|state, out| state.shown(shown, out));
    }

    fn watch(&self, listener: Option<Arc<dyn FlowListener>>) {
        *self.listener.locked() = listener;
    }
}

/// Whether a screen with these blocks is short (see [`Screen::compact`]).
fn compact(blocks: &[Block]) -> bool {
    blocks.len() <= 5
        && blocks
            .iter()
            .filter(|b| matches!(b, Block::Field { .. }))
            .count()
            <= 1
        && !blocks.iter().any(|b| {
            matches!(
                b,
                Block::Activity { .. }
                    | Block::QrPair { .. }
                    | Block::Code { .. }
                    | Block::Segmented { .. }
            )
        })
}

/// One walk through a flow. See the module's words.
#[derive(uniffi::Object)]
pub struct Flow {
    machine: Box<dyn Machine>,
}

impl Flow {
    /// Begins a flow in `state`; `begin` may start its first work.
    pub(crate) fn begin<S: Steps>(
        device: Arc<Device>,
        state: S,
        begin: impl FnOnce(&mut S, &mut Out<S>),
    ) -> Arc<Self> {
        let shared = Arc::new(Shared {
            device,
            state: Mutex::new(state),
            finished: AtomicBool::new(false),
            effects: Mutex::new(Vec::new()),
            listener: Mutex::new(None),
        });
        shared.apply(begin);
        Arc::new(Self {
            machine: Box::new(shared),
        })
    }
}

#[uniffi::export]
impl Flow {
    /// What to draw now. Cheap: call it whenever the listener says the
    /// flow changed, and after telling the flow anything.
    pub fn screen(&self) -> Screen {
        self.machine.screen()
    }

    /// The person typed in the field `id`: its whole text now.
    pub fn set_text(&self, id: String, text: String) {
        self.machine.set_text(&id, text);
    }

    /// The person switched the toggle `id`.
    pub fn set_on(&self, id: String, on: bool) {
        self.machine.set_on(&id, on);
    }

    /// The person pressed the button `id`. Returns at once; slow work
    /// runs on this library's threads and the listener hears of it.
    pub fn press(&self, id: String) {
        self.machine.press(&id);
    }

    /// The app is done with the flow (its sheet or dialog closed, the app
    /// went to the background): what it waited for is stopped, and any
    /// secret it held is dropped. Safe to call twice.
    pub fn close(&self) {
        self.machine.close();
    }

    /// What the app has to do since it last asked, in order.
    pub fn take_effects(&self) -> Vec<Effect> {
        self.machine.take_effects()
    }

    /// Whether the app keeps the flow, its sheet or dialog closed, without
    /// drawing it, to do what it asks (its notices): Invite a Guest while
    /// an invite asks before letting anyone in, so a knock is heard with
    /// the sheet closed. Ask after each change; close it once false.
    pub fn listens(&self) -> bool {
        self.machine.listens()
    }

    /// Whether its sheet or dialog is in front of the person. An app that
    /// keeps a flow listening with its sheet closed says `false`: what the
    /// flow hears (a knock) is said in a notice only then, since an open
    /// sheet shows it itself. Showing it again says `true`.
    pub fn set_shown(&self, shown: bool) {
        self.machine.shown(shown);
    }

    /// Who hears that the flow changed. One listener; a new one replaces
    /// the last.
    pub fn watch(&self, listener: Arc<dyn FlowListener>) {
        self.machine.watch(Some(listener));
    }
}

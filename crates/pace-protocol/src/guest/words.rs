//! What a guest's device says, from the invite to the end of the visit:
//! one set of words for every app and for a guest in a web browser
//! (`apps/web`), which runs this crate and no other of the apps' code.
//! Only the words are here; what happens is `pace_client::guest`'s and
//! the browser page's.

use super::AWAY_SECS;
use crate::{
    control::{NoPicture, Seat, Stage},
    text::{sentence, shown},
};

/// Something said in two parts: a heading, and what happened or what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub title: String,
    pub detail: String,
}

impl Said {
    fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
        }
    }
}

/// The title of joining, on every device.
pub const JOIN_TITLE: &str = "Join as a Guest";
pub const NAME_LABEL: &str = "Your Name";
pub const NAME_PLACEHOLDER: &str = "Your name";
pub const NAME_MISSING: &str = "Type your name first.";

/// What a guest gets, under the title, once the invite is in hand:
/// `computer` is the one the link names.
pub fn have_invite(computer: Option<&str>) -> String {
    match computer {
        Some(computer) => format!(
            "Your invite to {computer} is filled in. You'll see and hear it; its owner decides \
             whether you can use a game controller, and can end your visit anytime."
        ),
        None => format!("Your invite link is filled in. {WHAT_A_GUEST_GETS}"),
    }
}

/// The same for an invite that names no computer, after what to do first.
pub const WHAT_A_GUEST_GETS: &str = "You'll see and hear that computer; its owner decides whether \
                                     you can use a game controller, and can end your visit anytime.";

/// What is said under the name: whether one is typed yet.
pub fn name_hint(typed: bool) -> &'static str {
    if typed {
        "Shown to the owner when you ask to come in."
    } else {
        "Type the name the owner knows you by. They see it when you ask to come in."
    }
}

/// While the computer is being reached.
pub fn asking(computer: Option<&str>) -> String {
    match computer {
        Some(computer) => format!("Asking {computer}…"),
        None => "Asking the computer…".to_owned(),
    }
}

/// While a person is being asked to let this device in.
pub fn waiting(computer: Option<&str>) -> String {
    let owner = match computer {
        Some(computer) => format!("{computer}'s owner"),
        None => "the owner".to_owned(),
    };
    format!("Waiting for {owner} to let you in. If nobody answers, let them know you're waiting.")
}

/// The computer said no, in its own words.
pub fn not_let_in(reason: &str) -> Said {
    Said::new("You weren't let in", sentence(reason))
}

/// What answered did not prove it made the invite.
pub fn not_the_one(reason: &str) -> Said {
    Said::new(
        "That computer isn't the one that invited you",
        sentence(reason),
    )
}

/// Why, for [`not_the_one`].
pub const NOT_PROVED: &str = "the computer that answered didn't prove it made this invite, so \
                              nothing was shown to it. Something else may be answering in its \
                              place";

/// Nothing answered at any place the link names.
pub fn no_answer() -> Said {
    Said::new(
        "The computer didn't answer",
        unreachable("the computer that invited you"),
    )
}

/// What a guest is told when nothing answers where its invite said.
pub fn unreachable(target: &str) -> String {
    format!(
        "No answer from {target}. It may be off or asleep, or out of reach from here. Join the \
         same network as the computer, or ask the person who invited you for a link that works \
         from anywhere."
    )
}

/// The connection broke before this device was let in.
pub fn connection_lost(reason: &str) -> Said {
    Said::new("The connection was lost", sentence(reason))
}

/// A link with a part missing.
pub fn damaged() -> Said {
    Said::new(
        "That invite link is incomplete",
        "Part of it is missing. Copy the whole link again, or scan its QR code.",
    )
}

/// What a guest may do, in two or three words.
pub fn seat(seat: Seat) -> &'static str {
    match (seat.controller, seat.keyboard_mouse) {
        (true, true) => "Controller, Keyboard and Mouse",
        (true, false) => "Controller",
        (false, true) => "Keyboard and Mouse",
        (false, false) => "Watching",
    }
}

/// One line for the Session Bar: "Guest · Controller".
pub fn seat_label(now: Seat) -> String {
    format!("Guest \u{b7} {}", seat(now))
}

/// What the guest can and cannot do, as a sentence.
pub fn seat_detail(seat: Seat) -> &'static str {
    match (seat.controller, seat.keyboard_mouse) {
        (true, true) => {
            "You see and hear this computer, and its owner lets you use a controller, the \
             keyboard and the mouse."
        }
        (true, false) => {
            "You see and hear this computer and can use one game controller. Its owner decides \
             whether you may use the keyboard and mouse."
        }
        (false, true) => {
            "You see and hear this computer, and its owner lets you use the keyboard and the \
             mouse."
        }
        (false, false) => {
            "You see and hear this computer. Its owner decides whether you may use anything \
             more."
        }
    }
}

/// How a visit ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisitEnd<'a> {
    /// The computer said no: removed, the invite ended, everyone
    /// disconnected.
    Refused,
    /// Anything else the session said, in its own words.
    Said(&'a str),
    /// The guest left, or lost the connection.
    Left,
}

pub const VISIT_ENDED: &str = "Your Visit Ended";
pub const JOIN_AGAIN: &str = "Join Again";

/// The page of a visit to `computer` that is over, and whether Join Again
/// is offered on it: for the while the computer waits for a guest that
/// left, never at a door that is shut.
pub fn visit_ended(computer: &str, end: VisitEnd<'_>) -> (Said, bool) {
    let computer = shown(computer);
    let (detail, again) = match end {
        VisitEnd::Refused => (
            format!(
                "{computer}'s owner ended your visit, and the invite no longer works. To watch \
                 again, ask them for a new one."
            ),
            false,
        ),
        VisitEnd::Said(said) => (sentence(said), false),
        VisitEnd::Left => (
            format!(
                "You can join {computer} again with the same invite within {} minutes. After \
                 that, ask its owner for a new one.",
                AWAY_SECS / 60
            ),
            true,
        ),
    };
    (Said::new(VISIT_ENDED, detail), again)
}

/// What a guest is told when the computer has not let it back in for a
/// while.
pub fn not_back(computer: &str) -> String {
    format!(
        "{computer} hasn't let this device back in. If it restarted, its invites ended with it: \
         ask the person who invited you for a new link."
    )
}

/// As many devices have the screen open as may.
pub fn full(computer: &str) -> Said {
    Said::new(
        format!("Couldn't join {computer}"),
        "It already has as many devices watching as it can. Try again in a while.",
    )
}

/// Over a guest's black picture, while the computer shows a screen it was
/// not invited to see: from the computer's reason.
pub fn unseen(why: &str) -> Said {
    Said::new(
        "This Screen Isn't Available",
        format!(
            "{} It comes back here when the computer shows it again.",
            sentence(why)
        ),
    )
}

/// A connection that dropped, over the last picture: since when, as the
/// person's clock reads it, and why.
pub fn reconnecting(host: &str, since: &str, reason: &str) -> Said {
    Said::new(
        format!("Reconnecting to {host}…"),
        format!("Since {since}. {}", sentence(reason)),
    )
}

/// Nothing has arrived for `seconds`: what is typed meanwhile is dropped.
pub fn quiet(host: &str, seconds: u64) -> Said {
    Said::new(
        format!("Waiting for {host}…"),
        format!(
            "Nothing has arrived from it for {seconds} s. Until it answers, what you type or \
             press is dropped, never sent late."
        ),
    )
}

/// What a close with code 0 from the host means: a host that stopped is
/// most often restarting (an update, a reboot), and the session keeps
/// trying until it is back.
pub fn stopped(target: &str, said: &str) -> String {
    match said {
        "host stopping" => format!("{target} stopped. It may be restarting or updating."),
        "" => format!("{target} closed the connection."),
        said => format!("{target} closed the connection ({said})."),
    }
}

/// The connection was given up on: nothing came for `seconds`.
pub fn timed_out(target: &str, seconds: u64) -> String {
    format!("The connection to {target} was lost: nothing arrived for {seconds} seconds.")
}

/// Why there is no picture, as the computer says (`said`), or that none
/// has come for `seconds`.
pub fn no_picture(host: &str, said: Option<&NoPicture>, seconds: u64) -> Said {
    let detail = match said {
        Some(said) => {
            let advice = match said.stage {
                Stage::Capture => format!(
                    "On {host}, This Computer in Pace Remote checks whether it can capture the \
                     screen."
                ),
                Stage::Encoder => format!(
                    "{host}'s log has the details. Changing its resolution or restarting sharing \
                     there may help."
                ),
                Stage::Other => format!("{host}'s log has the details."),
            };
            format!("{host} is connected, but {}. {advice}", shown(&said.reason))
        }
        None => format!(
            "{host} is connected, but no picture has come from it in {seconds} s. Disconnect and \
             open it again. If the screen stays black, {host}'s log may say why."
        ),
    };
    Said::new(format!("No Picture From {host}"), detail)
}

/// A controller the host takes none of, with its reason.
pub fn controller_refused(name: &str, why: &str) -> String {
    format!(
        "{} connected, but game controllers can't reach the computer: {}.",
        shown(name),
        shown(why)
    )
}

/// Why a computer turned a guest's device away, as its `bye` says it (the
/// host's `Refusal`): the same words everywhere, so a page that keeps
/// something for an invite can tell which mean it is over for this device.
pub mod refused {
    pub const OVER: &str =
        "this invite is over: it ended, or wasn't used in time. Ask for a new one";
    pub const WRONG: &str = "this invite link isn't right for this computer. Ask for it again";
    pub const OTHER_DEVICE: &str = "this invite was used by another device, and each lets one \
                                    device in. Ask for one of your own";
    pub const FULL: &str =
        "this computer has as many guests as it takes at once. Ask its owner to make room";
    pub const TURNED_AWAY: &str = "this device was turned away at the computer";
    pub const NO_ANSWER: &str = "its owner didn't answer in 2 minutes and may not have seen you \
                                 ask. Let them know you're waiting, then ask again";
    pub const TOO_MANY_ASKING: &str =
        "too many devices are asking with this link at once. Try again in a moment";

    /// Whether `reason` says the invite will never let this device in: it is
    /// over, its link is wrong, or another device holds it. Every other
    /// refusal passes (room is made, someone answers), and what a device
    /// keeps for the invite is kept for its next try.
    pub fn for_good(reason: &str) -> bool {
        [OVER, WRONG, OTHER_DEVICE].contains(&reason)
    }
}

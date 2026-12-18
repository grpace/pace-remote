//! Which pointer a phone or tablet shows over a computer's picture, the
//! Pointer setting: decided here once, drawn by each app's Settings.
//!
//! - **Computer's Pointer** (the default): the computer draws its own
//!   pointer into the picture, so the one seen is exactly the real one,
//!   where it is and as it looks, a round trip behind the finger. The
//!   device draws none of its own, unless the computer cannot draw it
//!   (`Session::pointer_drawn_here`).
//! - **Drawn Here**: the device draws the pointer's shape itself, at once,
//!   at a pointer's usual size whatever the zoom.

/// The Pointer setting's choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum PointerChoice {
    #[default]
    ComputersPointer,
    DrawnHere,
}

/// One choice as Settings shows it, and the word an app keeps it by.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PointerChoiceShown {
    pub choice: PointerChoice,
    pub name: String,
    pub key: String,
}

/// The Pointer setting as every app's Settings draws it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PointerSetting {
    pub label: String,
    pub detail: String,
    pub choices: Vec<PointerChoiceShown>,
}

const CHOICES: [(PointerChoice, &str, &str); 2] = [
    (
        PointerChoice::ComputersPointer,
        "Computer's Pointer",
        "computer",
    ),
    (PointerChoice::DrawnHere, "Drawn Here", "here"),
];

#[uniffi::export]
pub fn pointer_setting() -> PointerSetting {
    PointerSetting {
        label: "Pointer".into(),
        detail: "The computer's own pointer, exactly where it is, or one drawn on this \
                 device that moves at once."
            .into(),
        choices: CHOICES
            .iter()
            .map(|&(choice, name, key)| PointerChoiceShown {
                choice,
                name: name.into(),
                key: key.into(),
            })
            .collect(),
    }
}

/// The choice an app kept by its word (`PointerChoiceShown::key`); the
/// default for none, or for a word it does not know.
#[uniffi::export]
pub fn pointer_choice_named(key: String) -> PointerChoice {
    CHOICES
        .iter()
        .find(|(_, _, k)| *k == key)
        .map_or_else(PointerChoice::default, |&(choice, _, _)| choice)
}

/// The word an app keeps `choice` by.
#[uniffi::export]
pub fn pointer_choice_key(choice: PointerChoice) -> String {
    CHOICES
        .iter()
        .find(|(c, _, _)| *c == choice)
        .map_or("", |(_, _, k)| k)
        .into()
}

/// How many points one pixel of the pointer's image takes when it is drawn
/// here: the picture's scale fitted whole (`fitted`, points per stream
/// pixel at no zoom), held between half a point and one, so the pointer is
/// a pointer's usual size at any zoom and on any computer's screen.
#[uniffi::export]
pub fn pointer_points_per_pixel(fitted: f64) -> f64 {
    if fitted.is_finite() {
        fitted.clamp(0.5, 1.0)
    } else {
        1.0
    }
}

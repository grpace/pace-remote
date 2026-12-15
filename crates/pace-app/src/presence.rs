//! The person, asked for the fleet's passphrase.
//!
//! The fleet's root key asks for its person before it signs
//! (`pace_network::keystore`). Where the system asks (a signed copy on a
//! Mac, through its Keychain) its own dialog appears and nothing here is
//! involved. Where the key is behind a passphrase, the work that needs
//! the key runs in the background and stops here: [`AppAsker`] sends the
//! question to the interface, which draws it over whatever is open, and
//! waits for the answer. The question says which change the key is
//! wanted for, so the passphrase is typed for that change and no other.
//!
//! The passphrase goes from the field to the key store and nowhere else:
//! it is not kept, logged or shown.

use crate::{
    app::App,
    ops::Event,
    widgets::{self, Button},
};
use eframe::egui::{self, Id, Key};
use pace_network::keystore::{Ask, Asker, weak};
use std::sync::mpsc;

/// The app's way to ask: one question at a time, answered in a dialog.
pub struct AppAsker {
    pub events: mpsc::Sender<Event>,
    pub ctx: egui::Context,
    /// The interface's own thread, which cannot wait for itself.
    pub interface: std::thread::ThreadId,
}

impl Asker for AppAsker {
    fn ask(&self, ask: Ask) -> Option<String> {
        if std::thread::current().id() == self.interface {
            return None;
        }
        let (reply, answer) = mpsc::channel();
        self.events.send(Event::Ask(ask, reply)).ok()?;
        self.ctx.request_repaint();
        let wait = || answer.recv().ok().flatten();
        // The background runtime's thread stops here for as long as the
        // person takes: its other work moves to other threads.
        match tokio::runtime::Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(wait)
            }
            _ => wait(),
        }
    }
}

/// A question on the screen.
pub struct Question {
    ask: Ask,
    typed: String,
    again: String,
    reply: mpsc::Sender<Option<String>>,
    /// The field takes the keyboard when the question appears.
    focused: bool,
}

impl Question {
    pub fn new(ask: Ask, reply: mpsc::Sender<Option<String>>) -> Self {
        Self {
            ask,
            typed: String::new(),
            again: String::new(),
            reply,
            focused: false,
        }
    }
}

impl App {
    /// Draws the question the root key is waiting on, over everything.
    pub fn passphrase_question(&mut self, ctx: &egui::Context) {
        let Some(mut q) = self.question.take() else {
            return;
        };
        // What the person decided: `Some(None)` is no.
        let mut answer: Option<Option<String>> = None;
        let enter = ctx.input(|i| i.key_pressed(Key::Enter));
        let modal = widgets::dialog(ctx, Id::unique("fleet-passphrase"), false, |ui| {
            match &q.ask {
                Ask::Open { wrong, to, impact } => {
                    let wrong = *wrong;
                    widgets::dialog_title(ui, "Confirm Fleet Change");
                    widgets::sentence(ui, format!("Pace Remote is about to {to}."));
                    let fresh = *impact == pace_network::keystore::KeyImpact::Sensitive;
                    let window_note = if fresh {
                        "This change always asks for confirmation. Cancel changes nothing."
                            .to_owned()
                    } else {
                        match pace_network::keystore::unlock_window() {
                            pace_network::keystore::UnlockWindow::AskEveryTime => {
                                "Enter your admin passphrase to confirm this change. Cancel \
                                 changes nothing."
                                    .to_owned()
                            }
                            pace_network::keystore::UnlockWindow::Minutes15 => {
                                "Enter your admin passphrase to confirm. Routine fleet changes \
                                 stay unlocked for 15 minutes."
                                    .to_owned()
                            }
                            pace_network::keystore::UnlockWindow::Hour1 => {
                                "Enter your admin passphrase to confirm. Routine fleet changes \
                                 stay unlocked for 1 hour."
                                    .to_owned()
                            }
                            pace_network::keystore::UnlockWindow::UntilQuit => {
                                "Enter your admin passphrase to confirm. Routine fleet changes \
                                 stay unlocked until you lock or quit."
                                    .to_owned()
                            }
                        }
                    };
                    widgets::sentence(ui, window_note);
                    let field = widgets::Field::new("Passphrase")
                        .password()
                        .error(wrong.then_some("That's not the passphrase."))
                        .reserve()
                        .show(ui, &mut q.typed);
                    if !std::mem::replace(&mut q.focused, true) {
                        field.request_focus();
                    }
                    // Room for the field's focus ring above the buttons.
                    ui.add_space(crate::theme::space::S1);
                    widgets::dialog_buttons_in_order(ui, |ui| {
                        if Button::secondary("Cancel").show(ui).clicked() {
                            answer = Some(None);
                        }
                        let go = Button::primary("Continue")
                            .enabled(!q.typed.is_empty())
                            .show(ui);
                        if (go.clicked() || enter) && !q.typed.is_empty() {
                            answer = Some(Some(std::mem::take(&mut q.typed)));
                        }
                    });
                }
                Ask::Choose { offered, .. } => {
                    let offered = *offered;
                    widgets::dialog_title(
                        ui,
                        if offered {
                            "Take the Fleet Key"
                        } else {
                            "Protect the Fleet Key"
                        },
                    );
                    if offered {
                        widgets::sentence(
                            ui,
                            "An admin device is offering this device the fleet key, making it an \
                             admin device too. Cancel leaves the key where it is.",
                        );
                    }
                    widgets::sentence(
                        ui,
                        "Set a passphrase to confirm adding or removing devices from this \
                         computer (so SSH or another app running as you can't change your \
                         fleet), or skip it to keep the key in this computer's own key store.",
                    );
                    // The floor the key store holds a passphrase to, said
                    // here as it is typed, so the store never has to ask
                    // a second time.
                    let too_weak = (!q.typed.is_empty()).then(|| weak(&q.typed)).flatten();
                    let field = widgets::Field::new("New Passphrase")
                        .password()
                        .error(too_weak.map(|why| why.says()))
                        .reserve()
                        .show(ui, &mut q.typed);
                    if !std::mem::replace(&mut q.focused, true) {
                        field.request_focus();
                    }
                    let differ = !q.again.is_empty() && q.again != q.typed;
                    widgets::Field::new("Confirm Passphrase")
                        .password()
                        .error(differ.then_some("These two are different."))
                        .reserve()
                        .show(ui, &mut q.again);
                    let ready = !q.typed.is_empty() && too_weak.is_none() && q.typed == q.again;
                    widgets::dialog_buttons_in_order(ui, |ui| {
                        if Button::secondary("Cancel").show(ui).clicked() {
                            answer = Some(None);
                        }
                        // The person's own choice of none, said for what it is.
                        if Button::secondary("Skip (No Passphrase)")
                            .show(ui)
                            .on_hover_text(
                                "Keep the fleet key in this computer's own key store (the TPM, the keyring, \
                                 the Keychain or Windows data protection), without a passphrase.",
                            )
                            .clicked()
                        {
                            answer = Some(Some(String::new()));
                        }
                        let set = Button::primary("Set Passphrase").enabled(ready).show(ui);
                        if (set.clicked() || enter) && ready {
                            answer = Some(Some(std::mem::take(&mut q.typed)));
                        }
                    });
                }
            }
        });
        if modal.should_close() && answer.is_none() {
            answer = Some(None);
        }
        match answer {
            Some(answer) => {
                q.again.clear();
                let _ = q.reply.send(answer);
            }
            None => self.question = Some(q),
        }
    }
}

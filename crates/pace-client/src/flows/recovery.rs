//! The fleet's recovery code: making one (shown once, its end typed back
//! before it becomes the fleet's), and Use Recovery Code, `pace recover`
//! in four steps through `pace_cli::recovery`, which decides each of them
//! (whether this device replaces the key or takes the fleet back, what is
//! kept, what each computer did).
//!
//! A code is held here only while its flow is open: typed into a field
//! that shows dots, kept in memory between reading the fleet with it and
//! using it, and dropped when the flow closes. Using it makes the next
//! code, shown once and typed back before anything is signed. Neither is
//! written or logged.

use super::words::{self, This};
use crate::{
    Device,
    flow::{
        Block, CodeLook, Effect, Field, FieldKind, Flow, FlowButton, LampKind, Out, Problem,
        Screen, Steps, Toggle, Tone,
    },
    runtime,
};
use pace_cli::recovery::{self, Follows, Outcome, Prepared};
use pace_network::recovery::RecoveryCode;
use std::{collections::BTreeSet, sync::Arc};

/// A recovery code shown once, the one way the system offers to keep it
/// (Share… on a phone, Save to Downloads on a desktop, besides Copy) and
/// how that went, and the field its last four characters are typed back
/// into: a code nobody kept would lock the fleet out, and only that code
/// makes the next.
fn show_code(
    device: &Device,
    code: &RecoveryCode,
    typed: &str,
    saved: &Option<Result<String, String>>,
    busy: bool,
) -> Vec<Block> {
    let mut blocks = vec![
        Block::text(
            "If every admin device is lost or stolen, this code takes your fleet back. Keep it in \
             a password manager or on paper: it's shown only once.",
        ),
        // In capitals: the code has no O, I or L, so none can be misread
        // as 0 or 1, and it is read back in any case.
        Block::code(code.to_string().to_ascii_uppercase(), CodeLook::Secret),
        Block::stack([FlowButton::secondary(
            SAVE,
            if device.desk.is_some() {
                "Save to Downloads"
            } else {
                "Share…"
            },
        )
        .enabled(!busy)]),
    ];
    match saved {
        Some(Ok(folder)) => blocks.push(Block::small(format!(
            "Saved in {folder}, readable only by you. Once it's in a password manager or printed, \
             delete the file."
        ))),
        Some(Err(why)) => blocks.push(Block::problem(&Problem::new(
            "Couldn't save the recovery code",
            device.sentence(why),
        ))),
        None => {}
    }
    let field =
        Field::new("last4", "Last Four Characters")
            .value(typed)
            .kind(FieldKind::Code)
            .hint("Type them to show you've saved it.")
            .error((typed.trim().len() >= 4 && !kept(code, typed)).then(|| {
                "That's not how the code ends. Check its last four characters.".to_owned()
            }))
            .enabled(!busy);
    blocks.extend([
        // Copy is how most people reach a password manager, and the
        // clipboard is not nowhere: said once, beside it.
        Block::small(
            "Anyone who has it and can reach your computers can take over the fleet. If you copy \
             it, the copy stays on the clipboard until you copy something else.",
        ),
        // A desktop's keyboard covers nothing: typing and Enter go to the
        // field at once. A phone's would cover the code.
        if device.desk.is_some() {
            field.focus().block()
        } else {
            field.block()
        },
    ]);
    blocks
}

/// The button that hands the code to the system to keep.
const SAVE: &str = "save-code";

/// Share… or Save to Downloads: the code with what it is, so a note or a
/// file found years later explains itself. A phone hands it to its share
/// sheet; a desktop writes it to its Downloads folder as a new file only
/// its owner can read, and says where (`saved`).
fn save(
    device: &Device,
    code: &RecoveryCode,
    computers: &[(String, String)],
    saved: &mut Option<Result<String, String>>,
    out: &mut impl FnMut(Effect),
) {
    let mut text = format!(
        "Pace Remote recovery code\n\n{}\n\nIf every admin device of your fleet is lost or \
         stolen, this code takes the fleet back: in Pace Remote, choose Use Recovery Code. Anyone \
         who has it and can reach your computers can take over the fleet, so keep it in a \
         password manager or on paper, and nowhere else.\n",
        code.to_string().to_ascii_uppercase()
    );
    // Pace Remote looks for the computers itself; should it not find one,
    // this is what to type for it, without knowing how it is reached.
    if !computers.is_empty() {
        text.push_str(
            "\nYour computers, and what to type for one if Pace Remote asks where to find it:\n",
        );
        for (shown, address) in computers {
            text.push_str(&format!("  {shown}: {address}\n"));
        }
    }
    if device.desk.is_none() {
        out(Effect::Share {
            text,
            title: "Recovery Code".into(),
        });
        return;
    }
    let shown = |path: &std::path::Path| {
        let path = path.display().to_string();
        device
            .desk
            .as_ref()
            .map_or(path.clone(), |d| d.shown(&path))
    };
    let dir = dirs::download_dir()
        .or_else(|| {
            dirs::home_dir()
                .map(|h| h.join("Downloads"))
                .filter(|d| d.is_dir())
        })
        .or_else(dirs::home_dir)
        .unwrap_or_default();
    // Never over a file there: a second save is "… (2).txt".
    *saved = (1..100)
        .find_map(|n| {
            let name = match n {
                1 => "Pace Remote Recovery Code.txt".to_owned(),
                n => format!("Pace Remote Recovery Code ({n}).txt"),
            };
            let path = dir.join(name);
            match pace_network::write_private(&path, text.as_bytes()) {
                Ok(()) => Some(Ok(shown(&dir))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(format!("{}: {e}", shown(&dir)))),
            }
        })
        .or_else(|| {
            Some(Err(format!(
                "{} has too many recovery codes saved in it already",
                shown(&dir)
            )))
        });
}

/// Whether what was typed back is how the code ends: in any case, with
/// spaces, and O, I and L read as 0, 1 and 1, as the whole code is read.
fn kept(code: &RecoveryCode, typed: &str) -> bool {
    let read = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| match c.to_ascii_lowercase() {
                'o' => '0',
                'i' | 'l' => '1',
                c => c,
            })
            .collect()
    };
    read(typed) == read(&code.last_group())
}

// ---- Make a Recovery Code ----

struct MakeCode {
    /// The fleet was just created: this is first run's last step, and the
    /// Permissions page may follow.
    fresh: bool,
    /// Whether first run's Permissions page follows, once the host has
    /// said what it needs; `None` until then.
    wanted: Option<bool>,
    code: Result<RecoveryCode, Problem>,
    typed: String,
    /// What came of Save to Downloads, on a desktop.
    saved: Option<Result<String, String>>,
    busy: bool,
    problem: Option<Problem>,
}

pub(super) fn make_code(device: Arc<Device>, fresh: bool) -> Arc<Flow> {
    let code = RecoveryCode::generate().map_err(|e| {
        Problem::new(
            "Couldn't make a recovery code",
            device.sentence(&e.to_string()),
        )
    });
    Flow::begin(
        device,
        MakeCode {
            fresh,
            wanted: None,
            code,
            typed: String::new(),
            saved: None,
            busy: false,
            problem: None,
        },
        |me, out| {
            // While the person saves the code, the host that create
            // started says what it needs.
            if me.fresh {
                out.run(
                    |device| super::permissions::wanted_after_setup(device),
                    |me, wanted, _| me.wanted = Some(wanted),
                );
            }
        },
    )
}

impl MakeCode {
    /// First run is over, the code kept or put off: the walk's hold on the
    /// fleet key ends, and the Permissions page follows where wanted. With
    /// the host still unheard, the page opens and measures while it shows.
    fn end_walk(&mut self, out: &mut Out<Self>) {
        if !self.fresh {
            return;
        }
        self.fresh = false;
        pace_cli::end_create_walk();
        super::permissions::after_setup(self.wanted.unwrap_or(true), out);
    }
}

impl Steps for MakeCode {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let mut blocks = Vec::new();
        if self.fresh {
            // The two words a newcomer meets next, said once, here.
            blocks.push(Block::Status {
                name: String::new(),
                lamp: LampKind::Live,
                word: "Fleet Created".into(),
                text: format!(
                    "{} is its admin device, the one that adds and removes devices. While the \
                     Fleet page says Locked at its top, a change asks for you first.",
                    This::of(device).upper(),
                ),
                working: false,
            });
        }
        let ready = match &self.code {
            Ok(code) => {
                blocks.extend(show_code(device, code, &self.typed, &self.saved, self.busy));
                kept(code, &self.typed)
            }
            Err(problem) => {
                blocks.push(Block::problem(problem));
                false
            }
        };
        blocks.extend(self.problem.as_ref().map(Block::problem));
        // Setting a code is a change to the fleet's key: it asks for the
        // person every time, unlocked or not (`root_key_sensitive`).
        blocks.push(Block::small(format!(
            "{} confirms it's you before the code is saved. {}",
            This::of(device).upper(),
            if self.fresh {
                "Later throws this code away, and the Fleet page asks for one until you make it."
            } else {
                "Cancel throws this code away and changes nothing."
            }
        )));
        Screen {
            title: "Save Your Recovery Code".into(),
            blocks,
            buttons: vec![
                FlowButton::primary("kept", "I've Saved It")
                    .enabled(ready)
                    .busy(self.busy, "Saving…"),
                FlowButton::close(if self.fresh { "Later" } else { "Cancel" }).enabled(!self.busy),
            ],
            busy: self.busy,
            ..Default::default()
        }
    }

    fn set_text(&mut self, id: &str, text: String) {
        if id == "last4" {
            self.typed = text;
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        let Ok(code) = &self.code else {
            if id == crate::flow::CLOSE {
                self.end_walk(out);
            }
            return;
        };
        match id {
            SAVE => {
                let device = out.device.clone();
                let computers = device
                    .fleet_dir()
                    .load()
                    .ok()
                    .flatten()
                    .map(|f| recovery::computers_to_name(&f.roster))
                    .unwrap_or_default();
                save(&device, code, &computers, &mut self.saved, &mut |e| {
                    out.effect(e)
                });
            }
            // Later: the code goes, the fleet page asks again.
            crate::flow::CLOSE => self.end_walk(out),
            "kept" if !self.busy && kept(code, &self.typed) => {
                self.busy = true;
                self.problem = None;
                let code = code.clone();
                out.run(
                    move |device| {
                        let _key = device.key_use();
                        device.catch_up();
                        // The code goes nowhere but into the roster's first
                        // succession, as its public key.
                        recovery::set_code(&device.paths(), &code).map_err(|e| {
                            device.problem("Couldn't make the recovery code the fleet's", &e)
                        })?;
                        drop(code);
                        Ok(device.done(
                            "Your fleet has a recovery code",
                            "Use Recovery Code takes the fleet back from any device, or cuts off \
                             a stolen admin device.",
                            device.spread(None),
                        ))
                    },
                    |me, result: Result<_, Problem>, out| {
                        me.busy = false;
                        out.effect(Effect::Reload);
                        match result {
                            Ok(done) => {
                                out.effect(done.notice(Tone::Good));
                                me.end_walk(out);
                                out.finish();
                            }
                            Err(problem) => me.problem = Some(problem),
                        }
                    },
                );
            }
            _ => {}
        }
    }

    /// The sheet closed another way (swiped down): the code is thrown away,
    /// and the walk's hold on the key ends.
    fn closed(&mut self, _device: &Arc<Device>) {
        if self.fresh {
            self.fresh = false;
            pace_cli::end_create_walk();
        }
    }
}

// ---- Use Recovery Code ----

enum Step {
    /// The code (and, for a device in no fleet, where to ask).
    Code,
    /// Who stays, and this device's name when it takes the fleet back.
    Choose(Box<Held>),
    /// The next code, kept before anything is signed.
    Keep(Box<Held>),
    /// How it went.
    Done(Box<Outcome>),
}

/// The code and what it read, between reading and using it.
#[derive(Clone)]
struct Held {
    code: RecoveryCode,
    prepared: Prepared,
    /// Members to take out, by name.
    remove: BTreeSet<String>,
    /// The code from now on, and what the person typed back of it.
    next: RecoveryCode,
    typed: String,
    /// What came of Save to Downloads, on a desktop.
    saved: Option<Result<String, String>>,
}

struct UseCode {
    step: Step,
    code: String,
    computer: String,
    /// A device in no fleet looked for its computers and found none: the
    /// field to name one shows.
    looked: bool,
    name: String,
    problem: Option<Problem>,
    busy: bool,
}

pub(super) fn use_code(device: Arc<Device>) -> Arc<Flow> {
    // The name as the person reads it: theirs in the fleet, else the one
    // they gave this device last (first run's step 1), else the system's.
    let own = device.fleet_name();
    let name = if !own.is_empty() {
        device.shown_name(own)
    } else if let Some(chosen) = device.chosen_name() {
        chosen
    } else {
        match device.desk {
            Some(_) => pace_cli::hostname(),
            None => String::new(),
        }
    };
    Flow::begin(
        device,
        UseCode {
            step: Step::Code,
            code: String::new(),
            computer: String::new(),
            looked: false,
            name,
            problem: None,
            busy: false,
        },
        |_, _| {},
    )
}

fn in_fleet(device: &Device) -> bool {
    device.fleet_dir().load().ok().flatten().is_some()
}

/// Why reading the fleet failed: in words, and whether it was a device in
/// no fleet finding none of its computers (the person names one then).
struct NotRead(Problem, bool);

impl From<Problem> for NotRead {
    fn from(problem: Problem) -> Self {
        Self(problem, false)
    }
}

/// Reads the fleet with the code.
fn read(device: &Arc<Device>, code: &RecoveryCode, computer: &str) -> Result<Prepared, NotRead> {
    let said = |title: &str, e: anyhow::Error| {
        Problem::new(title, device.sentence(&recovery::said_of_code(&e)))
    };
    let paths = device.paths();
    let resolver = device.resolver();
    runtime().block_on(async {
        let target = if computer.is_empty() {
            None
        } else {
            // As typed, else as the fleet names it ("Mom's PC" is
            // moms-pc), which is its name on a tailnet Pace Remote set up.
            let first = resolver(computer.to_owned()).await;
            let found = match (first, crate::fleet::member_name(computer)) {
                (Ok(t), _) => Ok(t),
                (Err(e), Some(slug)) if !slug.eq_ignore_ascii_case(computer) => {
                    resolver(slug).await.map_err(|_| e)
                }
                (Err(e), _) => Err(e),
            };
            Some(found.map_err(|e| NotRead::from(said("Couldn't reach that computer", e)))?)
        };
        // Named, there is nowhere else to look.
        let peers = match (&target, &device.desk) {
            (Some(_), _) => Vec::new(),
            (None, Some(desk)) => desk.tailnet_peers().await,
            (None, None) => recovery::own_tailnet_peers().await,
        };
        recovery::prepare(
            &paths,
            code,
            target.as_ref().map(|t| (computer, t)),
            resolver.clone(),
            peers,
        )
        .await
        .map_err(|e| match e.downcast_ref::<recovery::NotFound>() {
            Some(recovery::NotFound::NoneFound { .. }) => NotRead(
                Problem::new(
                    "Couldn't find your computers",
                    "Pace Remote looked on your tailnet and this network, and none answered with \
                     your fleet. Check that one of them is on and sharing, or name one below.",
                ),
                true,
            ),
            _ => said("Couldn't read the fleet", e).into(),
        })
    })
}

/// Why this device cannot take the fleet over as `name`: a member that
/// stays has the name already, and is not this device.
fn name_clash(device: &Device, held: &Held, name: &str) -> Option<String> {
    let own = device.own_keys();
    held.prepared
        .found
        .roster
        .member(name.trim())
        .filter(|m| {
            !held.remove.iter().any(|r| r.eq_ignore_ascii_case(&m.name))
                && !m.keys().iter().any(|k| own.contains(k))
        })
        .map(|m| {
            format!(
                "{} is already in your fleet. Uncheck it if it's the device that was lost, or \
                 choose another name.",
                m.shown()
            )
        })
}

/// Does it, then hands the new key to every computer. The name is checked
/// first, before anything is let go: a device the fleet removed keeps its
/// fleet, its key and the code it was given, and chooses another name.
fn finish(
    device: &Arc<Device>,
    held: &Held,
    name: &str,
    label: Option<&str>,
) -> Result<Outcome, Problem> {
    let prepared = &held.prepared;
    let nothing = |e: anyhow::Error| device.problem("Nothing was changed", &e);
    if prepared.taking_over {
        if !pace_network::fleet::valid_name(name) {
            return Err(Problem::new("That name can't be used", words::NAME_RULE));
        }
        if let Some(clash) = name_clash(device, held, name) {
            return Err(Problem::new("That name is taken", clash));
        }
    }
    let _key = device.key_use();
    let remove: Vec<String> = held.remove.iter().cloned().collect();
    let rotated = if prepared.taking_over {
        // A key the fleet removed is never let in again: this device's
        // keys are set aside first, as Join Again does.
        if prepared.removed_here {
            device.set_aside().map_err(Problem::from)?;
        }
        recovery::take_over(
            &device.paths(),
            &held.code,
            &held.next,
            &prepared.found,
            name,
            label,
            &remove,
        )
    } else {
        recovery::rotate(&device.paths(), &held.code, &held.next, &remove)
    }
    .map_err(nothing)?;
    for member in &rotated.removed {
        device.tell_removed(member);
    }
    let following = runtime()
        .block_on(recovery::followed(
            &device.paths(),
            Some(&held.code),
            device.resolver(),
        ))
        .map_err(|e| device.problem("The key is replaced, but your computers weren't told", &e))?;
    Ok(recovery::outcome(&rotated, following, prepared.taking_over))
}

impl UseCode {
    fn code_step(&self, device: &Arc<Device>) -> Screen {
        let in_fleet = in_fleet(device);
        let mut blocks = vec![
            Block::text(
                "For an admin device that's lost or stolen, or when none is left. The code \
                 replaces the fleet key, so a lost device can't change the fleet again.",
            ),
            Field::new("code", "Recovery Code")
                .value(&self.code)
                .placeholder("XXXX-XXXX-XXXX-…")
                .kind(FieldKind::Secret)
                .hint("Type or paste it, in any case, with or without dashes. It isn't saved.")
                .enabled(!self.busy)
                .focus()
                .block(),
        ];
        // What went wrong first: it says to name a computer below.
        blocks.extend(self.problem.as_ref().map(Block::problem));
        // A device in no fleet looks for its computers itself; only when
        // none answered is the person asked where one is.
        if !in_fleet && self.looked {
            let (placeholder, hint) = if device.tailnet_ip().is_some() {
                (
                    "Mom's PC",
                    "Its name, or its address. The file your code was saved in lists them.",
                )
            } else {
                (
                    "192.168.1.20",
                    "Its address on this network. The file your code was saved in lists it.",
                )
            };
            blocks.push(
                Field::new("computer", "One of Your Computers")
                    .value(&self.computer)
                    .placeholder(placeholder)
                    .kind(FieldKind::Address)
                    .hint(hint)
                    .enabled(!self.busy)
                    .block(),
            );
        }
        let ready = !self.code.trim().is_empty();
        Screen {
            title: "Use Recovery Code".into(),
            blocks,
            buttons: vec![
                FlowButton::primary("read", "Next").enabled(ready).busy(
                    self.busy,
                    if in_fleet || !self.computer.trim().is_empty() {
                        "Asking the fleet…"
                    } else {
                        "Looking for your computers…"
                    },
                ),
                FlowButton::close("Cancel").enabled(!self.busy),
            ],
            busy: self.busy,
            ..Default::default()
        }
    }

    fn choose_step(&self, device: &Arc<Device>, held: &Held) -> Screen {
        let this = This::of(device);
        let prepared = &held.prepared;
        let mut blocks = vec![Block::text(if prepared.taking_over {
            format!(
                "That's your fleet's code. {} takes the fleet back as its admin device, with a \
                 new fleet key.",
                this.upper()
            )
        } else {
            format!(
                "That's your fleet's code. {} replaces the fleet key and stays its admin device. \
                 Every other copy of the old key, including a stolen device's, stops working.",
                this.upper()
            )
        })];
        for (name, said) in &prepared.asked {
            blocks.push(Block::small(format!("{name}: {}", device.sentence(said))));
        }
        if prepared.removed_here {
            blocks.push(Block::banner(
                Tone::Warning,
                format!("{} Joins With New Keys", this.titled()),
                format!(
                    "The fleet removed {}, and a removed key never works again. It takes the \
                     fleet back with new keys.",
                    this.lower()
                ),
            ));
        }
        blocks.push(Block::heading("Who Stays"));
        blocks.push(Block::text(
            "Check each device you still have. An unchecked one is removed: it can't open your \
             computers again, and you add it back with a new join code. A lost device left \
             checked can still open them.",
        ));
        let own = device.own_keys();
        for m in &prepared.found.roster.members {
            let here = m.keys().iter().any(|k| own.contains(k));
            blocks.push(
                Toggle::check(
                    &format!("stay:{}", m.name),
                    m.shown(),
                    !held.remove.contains(&m.name),
                )
                .detail(if m.host.is_some_and(|h| prepared.seen.contains(&h)) {
                    format!("{}. Answered just now.", words::what(m))
                } else {
                    words::what(m).to_owned()
                })
                .enabled(!here)
                .badge(if here { "You're Here" } else { "" })
                .block(),
            );
        }
        let mut ready = true;
        if prepared.taking_over {
            let name = crate::fleet::member_name(&self.name).unwrap_or_default();
            let clash = name_clash(device, held, &name);
            let (hint, error) = words::name_note(&self.name, "How your fleet will show it.");
            ready = clash.is_none() && !name.is_empty();
            blocks.push(
                Field::new("name", format!("{}'s Name", this.titled()))
                    .value(&self.name)
                    .placeholder(&words::name_placeholder(device))
                    .error(clash.or(error))
                    .hint(hint)
                    .block(),
            );
        }
        blocks.extend(self.problem.as_ref().map(Block::problem));
        Screen {
            title: "Use Recovery Code".into(),
            blocks,
            buttons: vec![
                FlowButton::primary("keep", "Next").enabled(ready),
                FlowButton::close("Cancel"),
            ],
            ..Default::default()
        }
    }

    /// The code from now on: the one just used names nothing after, since
    /// it may have been kept on the very device that was lost.
    fn keep_step(&self, device: &Arc<Device>, held: &Held) -> Screen {
        let mut blocks = show_code(device, &held.next, &held.typed, &held.saved, self.busy);
        blocks.push(Block::text(
            "Using a recovery code replaces it. The one you typed stops working.",
        ));
        blocks.extend(self.problem.as_ref().map(Block::problem));
        Screen {
            title: "Your New Recovery Code".into(),
            blocks,
            buttons: vec![
                FlowButton::primary(
                    "finish",
                    if held.prepared.taking_over {
                        "Take the Fleet Back"
                    } else {
                        "Replace the Key"
                    },
                )
                .enabled(kept(&held.next, &held.typed))
                .busy(self.busy, "Saving…"),
                FlowButton::secondary("back", "Back").enabled(!self.busy),
                FlowButton::close("Cancel").enabled(!self.busy),
            ],
            busy: self.busy,
            ..Default::default()
        }
    }
}

/// How it went: what changed, then each computer with its lamp.
fn done_step(outcome: &Outcome) -> Screen {
    let mut blocks: Vec<Block> = outcome.lines.iter().map(Block::text).collect();
    if !outcome.computers.is_empty() {
        blocks.push(Block::heading("Computers"));
        for (name, follows) in &outcome.computers {
            blocks.push(Block::Status {
                name: String::new(),
                lamp: match follows {
                    Follows::Yes => LampKind::Live,
                    Follows::NotReached(_) => LampKind::Warning,
                    Follows::Refused => LampKind::Failed,
                },
                word: pace_protocol::text::shown(name).into_owned(),
                text: pace_protocol::text::shown(&recovery::follows_words(follows)).into_owned(),
                working: false,
            });
        }
    }
    Screen {
        title: outcome.title.clone(),
        blocks,
        buttons: vec![FlowButton::done("Done")],
        ..Default::default()
    }
}

impl Steps for UseCode {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        match &self.step {
            Step::Code => self.code_step(device),
            Step::Choose(held) => self.choose_step(device, held),
            Step::Keep(held) => self.keep_step(device, held),
            Step::Done(outcome) => done_step(outcome),
        }
    }

    fn set_text(&mut self, id: &str, text: String) {
        match (id, &mut self.step) {
            ("code", _) => self.code = text,
            ("computer", _) => self.computer = text,
            ("name", _) => self.name = text,
            ("last4", Step::Keep(held)) => held.typed = text,
            _ => {}
        }
    }

    fn set_on(&mut self, id: &str, on: bool, _out: &mut Out<Self>) {
        if let (Some(name), Step::Choose(held)) = (id.strip_prefix("stay:"), &mut self.step) {
            if on {
                held.remove.remove(name);
            } else {
                held.remove.insert(name.to_owned());
            }
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        if self.busy {
            return;
        }
        match (id, &self.step) {
            ("read", Step::Code) => {
                let code = match RecoveryCode::parse(&self.code) {
                    Ok(code) => code,
                    Err(e) => {
                        self.problem = Some(Problem::new(
                            "That isn't the code",
                            out.device.sentence(&recovery::said_of_code(&e.into())),
                        ));
                        return;
                    }
                };
                self.busy = true;
                self.problem = None;
                let computer = self.computer.trim().to_owned();
                out.run(
                    move |device| {
                        let prepared = read(device, &code, &computer)?;
                        let next = RecoveryCode::generate().map_err(|e| {
                            NotRead::from(Problem::new(
                                "Couldn't make the next code",
                                device.sentence(&e.to_string()),
                            ))
                        })?;
                        // Each device that can open the computers is asked
                        // about: unchecked until the person says it's theirs.
                        let own = device.own_keys();
                        let remove = prepared
                            .found
                            .roster
                            .members
                            .iter()
                            .filter(|m| {
                                let here = m.keys().iter().any(|k| own.contains(k));
                                !recovery::stays_unasked(m, here, &prepared.seen)
                            })
                            .map(|m| m.name.clone())
                            .collect();
                        Ok(Box::new(Held {
                            code,
                            prepared,
                            remove,
                            next,
                            typed: String::new(),
                            saved: None,
                        }))
                    },
                    |me, result: Result<_, NotRead>, _| {
                        me.busy = false;
                        match result {
                            Ok(held) => {
                                // The typed code is not needed again: it
                                // goes now.
                                me.code.clear();
                                me.step = Step::Choose(held);
                            }
                            Err(NotRead(problem, none_found)) => {
                                me.looked |= none_found;
                                me.problem = Some(problem);
                            }
                        }
                    },
                );
            }
            ("keep", Step::Choose(_)) => {
                self.problem = None;
                if let Step::Choose(held) = std::mem::replace(&mut self.step, Step::Code) {
                    self.step = Step::Keep(held);
                }
            }
            (SAVE, Step::Keep(_)) => {
                let device = out.device.clone();
                if let Step::Keep(held) = &mut self.step {
                    let computers = recovery::computers_to_name(&held.prepared.found.roster);
                    save(&device, &held.next, &computers, &mut held.saved, &mut |e| {
                        out.effect(e)
                    });
                }
            }
            ("back", Step::Keep(_)) => {
                self.problem = None;
                if let Step::Keep(held) = std::mem::replace(&mut self.step, Step::Code) {
                    self.step = Step::Choose(held);
                }
            }
            ("finish", Step::Keep(held)) if kept(&held.next, &held.typed) => {
                self.busy = true;
                self.problem = None;
                // A copy of the codes and what was read go with the work;
                // the flow drops its own when it closes.
                let (held, (name, label)) = (
                    (**held).clone(),
                    pace_cli::named(Some(self.name.clone())).unwrap_or_default(),
                );
                out.run(
                    move |device| finish(device, &held, &name, label.as_deref()),
                    |me, result, out| {
                        me.busy = false;
                        out.effect(Effect::Reload);
                        match result {
                            Ok(outcome) => me.step = Step::Done(Box::new(outcome)),
                            Err(problem) => me.problem = Some(problem),
                        }
                    },
                );
            }
            _ => {}
        }
    }

    /// The person gave up: the code and what it read are dropped.
    fn closed(&mut self, _device: &Arc<Device>) {
        self.code.clear();
        if !matches!(self.step, Step::Done(_)) {
            self.step = Step::Code;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manage::tests::Fixed;
    use std::sync::Mutex;

    /// A name another member keeps is refused before anything is let go:
    /// a device the fleet removed keeps its fleet, its key and the code it
    /// was given, and chooses another name.
    #[test]
    fn a_taken_name_changes_nothing_on_this_device() {
        let dir = std::env::temp_dir().join(format!("pace-client-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let device = Device::open(dir.to_string_lossy().into_owned()).unwrap();
        device.set_root_store(Arc::new(Fixed(Mutex::new(None))));
        pace_cli::init_at(&device.paths(), Some("phone".into()), None).unwrap();
        let own = device.identity().fingerprint();
        let fleet = device.fleet_dir().load().unwrap().unwrap();
        // The fleet as a computer holds it: someone else is "laptop".
        let mut roster = fleet.roster.clone();
        roster
            .enroll(
                "laptop",
                pace_network::fleet::Role::Viewer,
                pace_network::Identity::generate().unwrap().fingerprint(),
                None,
                0,
            )
            .unwrap();
        let held = Held {
            code: RecoveryCode::from_secret([7; 18]),
            next: RecoveryCode::from_secret([8; 18]),
            prepared: Prepared {
                taking_over: true,
                found: recovery::Found {
                    signed: fleet.signed.clone(),
                    rivals: fleet.rivals.clone(),
                    roster,
                    host: None,
                },
                asked: Vec::new(),
                removed_here: true,
                seen: Vec::new(),
            },
            remove: BTreeSet::new(),
            typed: String::new(),
            saved: None,
        };
        assert!(finish(&device, &held, "laptop", None).is_err());
        // Nothing let go: the fleet and this device's key.
        assert!(device.fleet_dir().load().unwrap().is_some());
        assert_eq!(device.identity().fingerprint(), own);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The code is checked as it is read back: the last four in any case
    /// and with look-alikes, and the whole code with no dashes, in
    /// capitals, with O for 0, as a person copies it from paper.
    #[test]
    fn a_kept_code_reads_back_however_it_is_typed() {
        let code = RecoveryCode::from_secret([42; 18]);
        let shown = code.to_string().to_ascii_uppercase();
        let last = &shown[shown.len() - 4..];
        assert!(kept(&code, last));
        assert!(kept(&code, &format!(" {} ", last.to_ascii_lowercase())));
        let swapped: String = last
            .chars()
            .map(|c| match c {
                '0' => 'O',
                '1' => 'l',
                c => c,
            })
            .collect();
        assert!(kept(&code, &swapped));
        assert!(!kept(&code, "zzzz"));
        let sloppy: String = shown
            .chars()
            .filter(|c| *c != '-')
            .map(|c| if c == '0' { 'O' } else { c })
            .collect();
        assert_eq!(RecoveryCode::parse(&sloppy), Ok(code.clone()));
        assert_eq!(RecoveryCode::parse(&shown), Ok(code));
    }
}

//! Tailscale, in Settings: which one this device uses for Pace Remote,
//! and signing in to the one built into it.
//!
//! The Tailscale app is used wherever it is installed and connected, and
//! nothing here touches it. The built-in one is for a device without the
//! app (or whose person wants Pace Remote to be a tailnet device of its
//! own): it is signed in here, on the page Tailscale gives, which the app
//! opens only when its person presses the button.

use crate::{
    Device,
    flow::{
        Block, CodeLook, DisclosureLine, Effect, Field, FieldKind, Flow, FlowButton, LampKind, Out,
        Problem, RadioOption, Screen, Steps, Tone,
    },
    runtime,
};
use pace_cli::tailnet::{self, SignIn, Standing};
use pace_network::{reach::Way, tailnet::Use};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// What is being done now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Doing {
    SigningIn,
    SigningOut,
    Choosing,
}

struct Tailnet {
    standing: Option<Standing>,
    doing: Option<Doing>,
    /// Sign-in URL returned directly by `tailnet::sign_in()`, kept until
    /// connected or signed out so the clickable fallback button never vanishes
    /// under `Use::Auto`.
    sign_in_url: Option<String>,
    /// The control server as the field has it, once touched.
    control: Option<String>,
    /// The control server's field is shown: asked for, or one is set.
    own_server: bool,
    problem: Option<Problem>,
    /// Set when the app lets go: the watching stops.
    gone: Arc<AtomicBool>,
    /// The built-in one was just signed out, as this name, on Tailscale's
    /// own service: it stays listed in the admin console.
    signed_out: Option<String>,
    /// Set while a user-initiated action (sign-in, sign-out, mode switch) is
    /// running so background polling pauses instead of fighting for the node.
    mutating: Arc<AtomicBool>,
}

/// Longest a look at how things stand may take: it asks the Tailscale app
/// and the built-in node, either of which may have stopped answering.
const LOOK: Duration = Duration::from_secs(10);

/// How things stand, or `None` when finding out took longer than [`LOOK`]:
/// the screen then keeps what it showed rather than waiting.
fn standing_now(device: &Device) -> Option<Standing> {
    runtime().block_on(async {
        tokio::time::timeout(LOOK, tailnet::standing(&device.paths()))
            .await
            .ok()
    })
}

pub(super) fn start(device: Arc<Device>) -> Arc<Flow> {
    let gone = Arc::new(AtomicBool::new(false));
    let mutating = Arc::new(AtomicBool::new(false));
    let poll_mutating = mutating.clone();
    Flow::begin(
        device,
        Tailnet {
            standing: None,
            doing: None,
            own_server: false,
            sign_in_url: None,
            control: None,
            problem: None,
            signed_out: None,
            gone: gone.clone(),
            mutating,
        },
        move |_, out| {
            // Watched for as long as the screen shows: signing in ends in
            // a browser, and this screen notices by itself.
            out.work(move |device, later| {
                while !gone.load(Ordering::Relaxed) && later.alive() {
                    if !poll_mutating.load(Ordering::Relaxed)
                        && let Some(now) = standing_now(&device)
                        && !poll_mutating.load(Ordering::Relaxed)
                    {
                        later.then(|me, out| {
                            let was_connected =
                                me.standing.as_ref().is_some_and(|s| s.built_in.connected);
                            if now.built_in.connected {
                                me.sign_in_url = None;
                            } else if let Some(url) = &now.sign_in_url {
                                me.sign_in_url = Some(url.clone());
                            }
                            let became_connected = !was_connected && now.built_in.connected;
                            me.standing = Some(now);
                            if became_connected {
                                out.effect(Effect::Reload);
                            }
                        });
                    }
                    std::thread::sleep(Duration::from_millis(1500));
                }
            });
        },
    )
}

fn side_words(side: &tailnet::Side) -> String {
    // Its tailnet address is for typing elsewhere, and the account under
    // Account, out of the way: neither is for reading here.
    format!("Connected as {}.", side.name)
}

/// Who it is signed in as, kept within reach and out of the way.
fn account(side: &tailnet::Side) -> Option<Block> {
    (!side.login.is_empty()).then(|| Block::Disclosure {
        id: "tailnet-account".into(),
        title: "Account".into(),
        summary: String::new(),
        lines: vec![DisclosureLine {
            label: "Signed In As".into(),
            value: side.login.clone(),
            lamp: None,
            code: false,
        }],
        code: None,
        button: None,
    })
}

/// Tailscale's admin console: its list of the tailnet's devices.
const ADMIN: &str = "https://login.tailscale.com/admin/machines";

/// The admin console at this device, by its tailnet address, or the list.
pub(super) fn admin_page(address: Option<&str>) -> String {
    match address.filter(|a| !a.is_empty()) {
        Some(at) => format!("{ADMIN}/{at}"),
        None => ADMIN.to_owned(),
    }
}

/// The id of the button that opens the admin console at this computer.
pub(super) const KEY_EXPIRY: &str = "key-expiry";

/// Key expiry on a computer that others open: decided here once, for the
/// Tailscale sheet and for first run. `expires` is when its key does
/// (`None`: it is off); `own_server`: a control server of the person's
/// own, which has no Tailscale admin console.
pub(super) fn key_expiry(expires: Option<u64>, own_server: bool) -> Vec<Block> {
    let Some(at) = expires else {
        return vec![Block::small(
            "Key expiry: off. This computer stays reachable.",
        )];
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = at.saturating_sub(now) / 86_400;
    let when = match days {
        0 => "within a day".to_owned(),
        1 => "in a day".to_owned(),
        n => format!("in {n} days"),
    };
    let mut out = vec![Block::Status {
        name: "Key Expiry".into(),
        lamp: LampKind::Warning,
        word: "On".into(),
        text: format!(
            "Turn off key expiry if you want this computer to stay reachable. Otherwise \
             Tailscale signs it out {when}, and someone must sign it in again at the computer."
        ),
        working: false,
    }];
    out.push(if own_server {
        Block::small("Turn it off for this computer in your control server.")
    } else {
        Block::fix([(
            FlowButton::secondary(KEY_EXPIRY, "Open Tailscale Admin"),
            "In this computer's menu there, choose Disable Key Expiry.".to_owned(),
        )])
    });
    out
}

/// This device's own name in its fleet, as a tailnet name must be: what
/// the built-in Tailscale registers as, on every platform.
fn own_name(device: &Device) -> Option<String> {
    let fleet = device.fleet_dir().load().ok().flatten()?;
    let own = device.own_keys();
    fleet
        .roster
        .members
        .iter()
        .find(|m| m.keys().iter().any(|k| own.contains(k)))
        .map(|m| m.name.clone())
}

impl Tailnet {
    fn save_control(&mut self, device: &Device) -> Result<(), Problem> {
        let Some(url) = self.control.take() else {
            return Ok(());
        };
        tailnet::set_control(
            &device.paths(),
            Some(url.as_str()).filter(|u| !u.trim().is_empty()),
        )
        .map_err(|e| device.problem("Couldn't use that control server", &e))
    }
}

impl Tailnet {
    fn choose_use(&mut self, choice: Use, out: &mut Out<Self>) {
        if matches!(self.doing, Some(Doing::SigningIn | Doing::SigningOut)) {
            return;
        }
        if let Some(s) = &mut self.standing {
            if s.choice == choice {
                return;
            }
            s.choice = choice;
        }
        self.problem = None;
        self.doing = Some(Doing::Choosing);
        self.mutating.store(true, Ordering::Relaxed);
        out.run(
            move |device| {
                // The choice is saved first; what takes longer than a look
                // is putting it to use, which the screen's watching finishes.
                runtime()
                    .block_on(async {
                        tokio::time::timeout(LOOK, tailnet::set_use(&device.paths(), choice))
                            .await
                            .unwrap_or(Ok(()))
                    })
                    .map_err(|e| device.problem("Couldn't change that", &e))?;
                Ok(standing_now(device))
            },
            |me, result: Result<Option<Standing>, Problem>, out| {
                if me.doing == Some(Doing::Choosing) {
                    me.doing = None;
                }
                me.mutating.store(false, Ordering::Relaxed);
                match result {
                    Ok(now) => me.standing = now.or(me.standing.take()),
                    Err(problem) => me.problem = Some(problem),
                }
                out.effect(Effect::Reload);
            },
        );
    }
}

impl Tailnet {
    /// "Which One to Use": the Tailscale app, the built-in one, or the
    /// first that works.
    fn which_one(&self, s: &Standing, phone_app: bool, sign_busy: bool, blocks: &mut Vec<Block>) {
        let phone_app_ip = phone_app.then_some(());
        blocks.push(Block::Divider);
        blocks.push(Block::heading("Which One to Use"));
        let using = match s.in_use {
            Some(Way::BuiltIn) => "Now: the built-in one.",
            Some(_) => "Now: the Tailscale app.",
            None if phone_app_ip.is_some() && s.choice != Use::BuiltIn => "Now: the Tailscale app.",
            None => {
                "Neither is connected, so Pace Remote opens computers on your local network only."
            }
        };
        blocks.push(Block::small(using));
        let selected_use = match s.choice {
            Use::Auto => "use-auto",
            Use::App => "use-app",
            Use::BuiltIn => "use-built-in",
        };
        blocks.push(Block::RadioGroup {
            id: "tailnet-use".into(),
            selected: selected_use.into(),
            options: vec![
                RadioOption {
                    id: "use-auto".into(),
                    label: "Automatic".into(),
                    detail: "The Tailscale app when it is connected, else the built-in one once \
                             it is signed in."
                        .into(),
                    badge: String::new(),
                    enabled: !sign_busy,
                },
                RadioOption {
                    id: "use-app".into(),
                    label: "The Tailscale App".into(),
                    detail: "Only the Tailscale app, even once the built-in one is signed in."
                        .into(),
                    badge: String::new(),
                    enabled: !sign_busy,
                },
                RadioOption {
                    id: "use-built-in".into(),
                    label: "The Built-In One".into(),
                    detail: "Even where the Tailscale app is connected.".into(),
                    badge: String::new(),
                    enabled: !sign_busy,
                },
            ],
        });
    }
}

impl Steps for Tailnet {
    fn screen(&self, device: &Arc<Device>) -> Screen {
        let mut blocks = Vec::new();
        let Some(s) = &self.standing else {
            return Screen {
                title: "Tailscale".into(),
                blocks: vec![Block::working("Checking Tailscale…")],
                buttons: vec![FlowButton::done("Done")],
                ..Default::default()
            };
        };
        blocks.push(Block::text(
            "Tailscale is a free account that lets your devices reach each other privately, from \
             anywhere. Use the Tailscale app, or sign in to the one built into Pace Remote.",
        ));
        blocks.extend(self.problem.as_ref().map(Block::problem));

        // The Tailscale app, which nothing here changes. On a phone or tablet,
        // the Tailscale app has no local daemon socket we can query, so fall
        // back to detecting its VPN interface IP (`hosts::own_tailnet_ip`),
        // matching Setup and Settings.
        let phone_app_ip = if !s.app.connected && device.desk.is_none() {
            crate::hosts::own_tailnet_ip()
        } else {
            None
        };
        let (lamp, word, text) = if s.app.connected {
            (LampKind::Live, "Connected", side_words(&s.app))
        } else if phone_app_ip.is_some() {
            (
                LampKind::Live,
                "Connected",
                "Connected through the Tailscale app.".to_owned(),
            )
        } else if s.app.present && device.desk.is_some() {
            (
                LampKind::Idle,
                "Not Connected",
                "Installed, not connected. Open the Tailscale app to connect.".to_owned(),
            )
        } else if device.desk.is_some() {
            (
                LampKind::Idle,
                "Not Installed",
                "Not on this computer. The built-in one works without it.".to_owned(),
            )
        } else {
            (
                LampKind::Idle,
                "Not Connected",
                "Not connected or not installed. The built-in one works without it.".to_owned(),
            )
        };
        blocks.push(Block::Status {
            name: "Tailscale App".into(),
            lamp,
            word: word.into(),
            text,
            working: false,
        });

        // The one built in.
        let sign_busy = matches!(self.doing, Some(Doing::SigningIn | Doing::SigningOut));
        let active_sign_in_url = s.sign_in_url.as_ref().or(self.sign_in_url.as_ref());
        let waiting = active_sign_in_url.is_some() && !s.built_in.connected;
        let (lamp, word, text) = if s.built_in.connected {
            (LampKind::Live, "Connected", side_words(&s.built_in))
        } else if waiting {
            (
                LampKind::Warning,
                "Waiting for You",
                "Sign in on the page below. This screen updates when you have.".to_owned(),
            )
        } else if !s.built_in.present {
            (
                LampKind::Idle,
                "Not Installed",
                "This copy of Pace Remote came without it.".to_owned(),
            )
        } else if s.signed_in {
            (
                LampKind::Idle,
                "Signed In, Not in Use",
                "Signed in earlier. It waits until it's needed.".to_owned(),
            )
        } else {
            (
                LampKind::Idle,
                "Not Signed In",
                "Sign in with a free Tailscale account. Pace Remote joins it as a device of its \
                 own, carrying only Pace Remote and sending Tailscale no logs."
                    .to_owned(),
            )
        };
        blocks.push(Block::Status {
            name: "Built-In Tailscale".into(),
            lamp,
            word: word.into(),
            text,
            working: self.doing == Some(Doing::SigningIn),
        });
        if let Some(url) = active_sign_in_url.filter(|_| waiting) {
            blocks.push(Block::code(url, CodeLook::Command));
            blocks.push(Block::button(
                FlowButton::primary("open-page", "Open the Sign-In Page"),
                "Or open that address on any device you are signed in to Tailscale on.",
            ));
            if !s.by_service {
                blocks.push(Block::button(
                    FlowButton::quiet("sign-out", "Stop Signing In").enabled(!sign_busy),
                    "",
                ));
            }
        } else if s.built_in.connected && s.by_service {
            blocks.push(Block::small(
                "This computer's system service keeps it, so it stays connected with nobody \
                 signed in to the computer. Only an administrator of this computer can sign it \
                 out.",
            ));
        } else if s.built_in.connected {
            blocks.extend(account(&s.built_in));
            blocks.push(Block::button(
                FlowButton::quiet("sign-out", "Sign Out")
                    .enabled(!sign_busy)
                    .busy(self.doing == Some(Doing::SigningOut), "Signing Out…"),
                "",
            ));
        } else if s.built_in.present {
            // With the Tailscale app connected, the built-in one is a spare.
            let app_on = s.app.connected || phone_app_ip.is_some();
            let sign_in = if app_on {
                FlowButton::secondary("sign-in", "Sign In With Tailscale")
            } else {
                FlowButton::primary("sign-in", "Sign In With Tailscale")
            };
            blocks.push(Block::button(
                sign_in
                    .enabled(!sign_busy)
                    .busy(self.doing == Some(Doing::SigningIn), "Starting…"),
                if app_on {
                    "Not needed while the Tailscale app is connected."
                } else {
                    ""
                },
            ));
        }

        if let Some(name) = &self.signed_out {
            blocks.push(Block::banner_with(
                Tone::Warning,
                "Still listed in Tailscale",
                format!(
                    "{name} stays in your Tailscale admin console after signing out. Remove it \
                     there if you won't sign it in again."
                ),
                [FlowButton::secondary("admin", "Open Tailscale Admin")],
            ));
        }
        // On a computer others open, whichever Tailscale carries it: its
        // key expiry, which drops it off the tailnet unless it is off.
        if device.desk.is_some() {
            let side = if s.built_in.connected {
                Some((&s.built_in, s.control_url.is_some()))
            } else if s.app.connected {
                Some((&s.app, false))
            } else {
                None
            };
            if let Some((side, own_server)) = side {
                blocks.push(Block::Divider);
                blocks.extend(key_expiry(side.key_expires, own_server));
            }
        }

        // Which one Pace Remote uses: a choice only once both could be
        // used, or one was chosen; otherwise the one that works is used.
        let app_on = s.app.connected || phone_app_ip.is_some();
        let both = app_on && (s.signed_in || s.built_in.connected);
        if both || s.choice != Use::Auto {
            self.which_one(s, phone_app_ip.is_some(), sign_busy, &mut blocks);
        }
        // A tailnet its person hosts: out of the way until asked for, or
        // while one is set.
        blocks.push(Block::Divider);
        let shown = self
            .control
            .clone()
            .or_else(|| s.control_url.clone())
            .unwrap_or_default();
        if self.own_server || !shown.trim().is_empty() {
            blocks.push(
                Field::new("control", "Control Server")
                    .value(&shown)
                    .placeholder("https://")
                    .hint("Its web address. Used from the next sign-in.")
                    .kind(FieldKind::Address)
                    .enabled(!sign_busy)
                    .block(),
            );
        } else {
            blocks.push(Block::button(
                FlowButton::quiet("own-server", "Use Your Own Control Server").enabled(!sign_busy),
                "Only for a tailnet you run yourself, such as with headscale.",
            ));
        }
        Screen {
            title: "Tailscale".into(),
            blocks,
            buttons: vec![FlowButton::done("Done")],
            busy: sign_busy,
            ..Default::default()
        }
    }

    fn set_text(&mut self, id: &str, text: String) {
        if id == "control" {
            self.own_server = true;
            self.control = Some(text);
        }
    }

    fn press(&mut self, id: &str, out: &mut Out<Self>) {
        match id {
            "own-server" => self.own_server = true,
            "use-auto" => self.choose_use(Use::Auto, out),
            "use-app" => self.choose_use(Use::App, out),
            "use-built-in" => self.choose_use(Use::BuiltIn, out),
            "sign-in" if !matches!(self.doing, Some(Doing::SigningIn | Doing::SigningOut)) => {
                self.problem = None;
                if let Err(problem) = self.save_control(&out.device) {
                    self.problem = Some(problem);
                    return;
                }
                self.doing = Some(Doing::SigningIn);
                self.mutating.store(true, Ordering::Relaxed);
                self.signed_out = None;
                out.run(
                    |device| {
                        // It registers as this device's name in the fleet,
                        // as typed there, unless a name was chosen for it.
                        if let Some(name) = own_name(device) {
                            let home = device.paths().tailnet_home();
                            let mut settings = pace_network::tailnet::Settings::load(&home);
                            if settings.hostname.is_none() {
                                settings.hostname = Some(name);
                                let _ = settings.save(&home);
                            }
                        }
                        let signed = runtime().block_on(tailnet::sign_in(&device.paths(), None));
                        let now = standing_now(device);
                        (
                            signed.map_err(|e| device.problem("Couldn't sign in", &e)),
                            now,
                        )
                    },
                    |me, (signed, now), out| {
                        me.doing = None;
                        me.mutating.store(false, Ordering::Relaxed);
                        me.standing = now.or(me.standing.take());
                        match signed {
                            Ok(SignIn::Connected { name, address }) => {
                                me.sign_in_url = None;
                                out.notice(
                                    Tone::Live,
                                    "The built-in Tailscale is connected",
                                    format!("This device is {name} ({address}) on your tailnet."),
                                );
                                out.effect(Effect::Reload);
                            }
                            // Open the sign-in page immediately AND keep the
                            // URL in flow state so the clickable fallback
                            // button stays visible even under Use::Auto.
                            Ok(SignIn::Page(url)) => {
                                me.sign_in_url = Some(url.clone());
                                out.effect(Effect::OpenLink { url });
                            }
                            Err(problem) => me.problem = Some(problem),
                        }
                    },
                );
            }
            "open-page" => {
                if let Some(url) = self
                    .standing
                    .as_ref()
                    .and_then(|s| s.sign_in_url.clone())
                    .or_else(|| self.sign_in_url.clone())
                {
                    out.effect(Effect::OpenLink { url });
                }
            }
            "admin" => out.effect(Effect::OpenLink {
                url: ADMIN.to_owned(),
            }),
            KEY_EXPIRY => {
                let at = self.standing.as_ref().and_then(|s| {
                    [&s.built_in, &s.app]
                        .into_iter()
                        .find(|side| side.connected)
                        .map(|side| side.address.clone())
                });
                out.effect(Effect::OpenLink {
                    url: admin_page(at.as_deref()),
                });
            }
            "sign-out" if !matches!(self.doing, Some(Doing::SigningIn | Doing::SigningOut)) => {
                self.problem = None;
                self.sign_in_url = None;
                self.doing = Some(Doing::SigningOut);
                self.mutating.store(true, Ordering::Relaxed);
                out.run(
                    |device| {
                        let done = runtime().block_on(tailnet::sign_out(&device.paths()));
                        let now = standing_now(device);
                        (
                            done.map_err(|e| device.problem("Couldn't sign out", &e)),
                            now,
                        )
                    },
                    |me, (done, now), out| {
                        me.doing = None;
                        me.mutating.store(false, Ordering::Relaxed);
                        // Tailscale keeps a device that signed out in its
                        // list: on its own service, say so, and where.
                        let was = me
                            .standing
                            .as_ref()
                            .filter(|s| s.control_url.is_none())
                            .map(|s| s.built_in.name.clone())
                            .filter(|n| !n.is_empty());
                        me.standing = now.or(me.standing.take());
                        match done {
                            Err(problem) => me.problem = Some(problem),
                            Ok(()) => {
                                me.signed_out =
                                    was.map(|n| n.split('.').next().unwrap_or(&n).to_owned());
                            }
                        }
                        out.effect(Effect::Reload);
                    },
                );
            }
            // Done: what was typed for the control server is kept.
            crate::flow::CLOSE => {
                if let Err(problem) = self.save_control(&out.device) {
                    out.effect(problem.notice());
                }
            }
            _ => {}
        }
    }

    fn closed(&mut self, _device: &Arc<Device>) {
        self.gone.store(true, Ordering::Relaxed);
    }
}

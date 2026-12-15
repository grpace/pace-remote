//! The tray icon (the menu bar's on a Mac). Closing the window keeps the
//! app running there, with a menu of your computers. Settings can hide the
//! icon: the app then runs with none, and opening Pace Remote again brings
//! the window back ([`answer_again`]).
//!
//! While someone is connected to this computer the same icon says so: the
//! p's counter lights and the menu names them, with Disconnect. The host's
//! sign hands that to this icon over [`pace_sign::link`], and shows its
//! own again if the app quits, hangs or hides its icon.
//!
//! Linux shows it through StatusNotifierItem, which KDE Plasma, most
//! other desktops and GNOME's AppIndicator extension host; a desktop with
//! no host gets no icon, and closing the window quits as before.

use crate::ops::Env;
use pace_sign::{END_PREFIX, Line, Row, link::Carrier};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

/// What was chosen in the tray, or by opening the app a second time.
#[derive(Debug, Clone)]
pub enum Choice {
    Show,
    /// A computer, by name: open it, or focus or wake it.
    Open(String),
    /// Open Add a Device (QR / Code).
    AddDevice,
    /// Open Invite a Guest for a computer.
    InviteGuest(String),
    /// Toggle sharing on This Computer.
    ToggleSharing,
    /// Explicitly start (`true`) or stop (`false`) sharing on This Computer
    /// (carried across Wayland close-to-tray restore on Linux).
    #[cfg(target_os = "linux")]
    SetSharing(bool),
    /// Open Settings page.
    OpenSettings,
    /// Disconnect someone, by the sign's id.
    End(String),
    /// The app was opened with a link (an invite to be someone's guest).
    Link(String),
    Quit,
}

/// Snapshot of fleet & sharing state rendered in the tray menu.
#[derive(Clone, Default, PartialEq)]
pub struct TrayState {
    pub items: Vec<Item>,
    /// `Some(true)` = sharing active, `Some(false)` = sharing off, `None` = not a host.
    pub sharing: Option<bool>,
    /// Whether this device can manage the fleet (shows Add a Device…).
    pub can_manage: bool,
    /// This computer's name in the fleet when it is a host (for Invite a Guest…).
    pub self_host: Option<String>,
}

/// A computer as the tray's menu lists it.
#[derive(Clone, PartialEq)]
pub struct Item {
    pub name: String,
    /// Its status, as its card says it.
    pub word: String,
    pub enabled: bool,
}

pub struct Tray {
    icon: TrayIcon,
    state: Option<TrayState>,
    /// The host's sign, while this icon carries it.
    link: Option<Carrier>,
    /// Who is connected to this computer.
    people: Vec<Line>,
    /// Tries left to bring the icon out of Windows 11's overflow.
    #[cfg(windows)]
    to_promote: u32,
}

impl Tray {
    /// The icon, or none where the desktop has nowhere to show one.
    pub fn new(env: &Env) -> Option<Self> {
        if !host_present() {
            return None;
        }
        let send = {
            let lifecycle = env.lifecycle.clone();
            move |choice: Choice| lifecycle.dispatch(choice)
        };
        let on_menu = send.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let choice = match e.id.0.as_str() {
                "show" => Choice::Show,
                "add" => Choice::AddDevice,
                "toggle-share" => Choice::ToggleSharing,
                "settings" => Choice::OpenSettings,
                "quit" => Choice::Quit,
                id => {
                    if let Some(name) = id.strip_prefix("open:") {
                        Choice::Open(name.to_owned())
                    } else if let Some(name) = id.strip_prefix("guest:") {
                        Choice::InviteGuest(name.to_owned())
                    } else if let Some(end) = id.strip_prefix(END_PREFIX) {
                        Choice::End(end.to_owned())
                    } else {
                        return;
                    }
                }
            };
            on_menu(choice);
        }));
        // A click on the icon shows the window; the menu is on the other
        // button. A Mac's menu bar opens the menu on any click.
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                send(Choice::Show);
            }
        }));
        let builder = TrayIconBuilder::new()
            .with_id("pace-remote")
            .with_tooltip("Pace Remote")
            .with_menu(Box::new(menu(&TrayState::default(), &[])))
            .with_menu_on_left_click(cfg!(target_os = "macos"));
        // The item's name, for the panels that list it. A Mac's menu bar
        // would print it beside the mark.
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_title("Pace Remote");
        match pace_sign::mark::attach(builder, false).build() {
            Ok(icon) => {
                pace_sign::mark::finish(&icon, false);
                let ctx = env.ctx.clone();
                Some(Self {
                    icon,
                    state: None,
                    link: Carrier::start(move || ctx.request_repaint()),
                    people: Vec::new(),
                    #[cfg(windows)]
                    to_promote: 0,
                })
            }
            Err(e) => {
                tracing::warn!("no tray icon: {e}");
                None
            }
        }
    }

    /// Updates the tray menu when the fleet or sharing state changes.
    pub fn set_state(&mut self, state: TrayState) {
        if self.state.as_ref() != Some(&state) {
            self.icon
                .set_menu(Some(Box::new(menu(&state, &self.people))));
            self.state = Some(state);
        }
    }

    /// Takes up what the host's sign says, and confirms it once the icon
    /// shows it: an unconfirmed list makes the sign show itself again.
    pub fn follow_sign(&mut self) {
        let Some(now) = self.link.as_mut().and_then(Carrier::poll) else {
            #[cfg(windows)]
            if self.to_promote > 0 {
                self.to_promote = if pace_sign::promote_icon() {
                    0
                } else {
                    self.to_promote - 1
                };
            }
            return;
        };
        if now != self.people {
            let (was, is) = (!self.people.is_empty(), !now.is_empty());
            self.people = now;
            let state = self.state.clone().unwrap_or_default();
            self.icon
                .set_menu(Some(Box::new(menu(&state, &self.people))));
            let tooltip = if is {
                pace_sign::tooltip(self.people.iter().map(|line| {
                    if line.note.is_empty() {
                        line.label.as_str()
                    } else {
                        line.note.as_str()
                    }
                }))
            } else {
                "Pace Remote".to_owned()
            };
            let _ = self.icon.set_tooltip(Some(tooltip));
            if was != is {
                pace_sign::mark::show(&self.icon, is);
            }
            // Windows 11 keeps a new icon behind the overflow arrow, where
            // a sign is no sign.
            #[cfg(windows)]
            if is {
                self.to_promote = 40;
            }
        }
        if let Some(link) = &self.link {
            link.carried();
        }
    }

    /// The person chose Disconnect in this icon's menu.
    pub fn end(&self, id: String) {
        if let Some(link) = &self.link {
            link.end(id);
        }
    }

    /// Last known sharing state for this computer (used while hidden on Wayland).
    #[cfg(target_os = "linux")]
    pub fn sharing(&self) -> Option<bool> {
        self.state.as_ref().and_then(|s| s.sharing)
    }

    /// Updates this computer's sharing state in the tray menu without waking the window.
    #[cfg(target_os = "linux")]
    pub fn set_sharing(&mut self, sharing: bool) {
        if let Some(mut state) = self.state.clone() {
            state.sharing = Some(sharing);
            self.set_state(state);
        }
    }
}

fn menu(state: &TrayState, people: &[Line]) -> Menu {
    let menu = Menu::new();
    if !people.is_empty() {
        for row in pace_sign::rows(people) {
            let _ = match row {
                Row::Words(words) => menu.append(&MenuItem::new(words, false, None)),
                Row::Item { id, label } => menu.append(&MenuItem::with_id(
                    format!("{END_PREFIX}{id}"),
                    label,
                    true,
                    None,
                )),
                Row::Separator => menu.append(&PredefinedMenuItem::separator()),
            };
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    if let Some(sharing) = state.sharing {
        let status = if sharing {
            "This Computer \u{2014} Sharing Active"
        } else {
            "This Computer \u{2014} Sharing Off"
        };
        let _ = menu.append(&MenuItem::new(status, false, None));
        let toggle = if sharing {
            "Stop Sharing"
        } else {
            "Start Sharing"
        };
        let _ = menu.append(&MenuItem::with_id("toggle-share", toggle, true, None));
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    if !state.items.is_empty() {
        for item in &state.items {
            let label = format!("{} \u{2014} {}", item.name, item.word);
            let _ = menu.append(&MenuItem::with_id(
                format!("open:{}", item.name),
                label,
                item.enabled,
                None,
            ));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    if state.can_manage {
        let _ = menu.append(&MenuItem::with_id(
            "add",
            format!("{}…", crate::fleet::ADD_A_DEVICE),
            true,
            None,
        ));
    }
    if let Some(host) = &state.self_host {
        let _ = menu.append(&MenuItem::with_id(
            format!("guest:{host}"),
            "Invite a Guest…",
            true,
            None,
        ));
    }
    if state.can_manage || state.self_host.is_some() {
        let _ = menu.append(&PredefinedMenuItem::separator());
    }
    let _ = menu.append(&MenuItem::with_id("show", "Open Pace Remote", true, None));
    let _ = menu.append(&MenuItem::with_id("settings", "Settings", true, None));
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id("quit", "Quit Pace Remote", true, None));
    menu
}

/// Whether the desktop shows tray icons. Linux: whether a
/// StatusNotifierItem host is running (KDE Plasma's panel, or GNOME with
/// the AppIndicator extension).
#[cfg(target_os = "linux")]
fn host_present() -> bool {
    let asked = zbus::blocking::Connection::session().and_then(|c| {
        c.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &("org.kde.StatusNotifierWatcher",),
        )?
        .body()
        .deserialize::<bool>()
    });
    asked.unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
fn host_present() -> bool {
    true
}

/// The file where a running app says which port it answers on, and the
/// token a caller must give: readable only by this account, so only this
/// account's own launches can ask anything of it.
fn port_file(app_dir: &Path) -> PathBuf {
    app_dir.join("window.port")
}

/// Writes `port` and `token` to the port file, readable only by this
/// account (mode 0600, or on Windows an access list naming this account
/// alone, whatever the folder would hand down): a new file of its own,
/// moved over the old one.
fn write_port_file(app_dir: &Path, port: u16, token: &str) -> std::io::Result<()> {
    let file = port_file(app_dir);
    let fresh = app_dir.join(format!("window.port.{}", std::process::id()));
    let _ = std::fs::remove_file(&fresh);
    pace_network::write_private(&fresh, format!("{port} {token}\n").as_bytes())?;
    std::fs::rename(&fresh, &file)
}

/// Asks an app already running from `app_dir` to show its window. True
/// when one did, and this launch has nothing more to do.
pub fn show_running(app_dir: &Path, link: Option<&str>) -> bool {
    let Some((port, token)) = std::fs::read_to_string(port_file(app_dir))
        .ok()
        .and_then(|said| {
            let mut words = said.split_whitespace();
            let port = words.next()?.parse::<u16>().ok()?;
            Some((port, words.next()?.to_owned()))
        })
    else {
        return false;
    };
    let asked = (|| -> std::io::Result<bool> {
        let mut stream = TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(500),
        )?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        // A link this copy was opened with goes to the one that runs.
        match link {
            Some(link) if !link.contains(['\n', '\r']) => {
                stream.write_all(format!("{token} link {link}\n").as_bytes())?
            }
            _ => stream.write_all(format!("{token} show\n").as_bytes())?,
        }
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply)?;
        Ok(reply.trim() == "pace-remote")
    })();
    asked.unwrap_or(false)
}

/// Listens for a second launch of the app from the same folder, which
/// asks this one to show its window instead of opening another. Only on
/// this computer's loopback, and only with the token in the port file;
/// all a caller can ask is that.
pub fn answer_again(env: &Env, app_dir: &Path) {
    if !env.lifecycle.claim_listener() {
        return;
    }
    let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) else {
        return;
    };
    let Ok(port) = listener.local_addr().map(|a| a.port()) else {
        return;
    };
    let _ = std::fs::create_dir_all(app_dir);
    let token = pace_network::node::relay_token();
    if write_port_file(app_dir, port, &token).is_err() {
        return;
    }
    let lifecycle = env.lifecycle.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            let mut reader = BufReader::new(&stream);
            // All a caller on this computer can ask: show the window,
            // and take a link, which opens nothing by itself (an invite
            // asks for a name, and then the other computer's owner).
            // Only from this account: another account on this computer
            // reaches the port but cannot read the token.
            if (&mut reader).take(4096).read_line(&mut line).is_err() {
                continue;
            }
            let Some(asked) = line
                .trim()
                .strip_prefix(token.as_str())
                .and_then(|rest| rest.strip_prefix(' '))
            else {
                continue;
            };
            let link = asked.strip_prefix("link ").map(str::to_owned);
            if asked == "show" || link.is_some() {
                let _ = (&stream).write_all(b"pace-remote\n");
                if let Some(link) = link {
                    lifecycle.dispatch(Choice::Link(link));
                } else {
                    lifecycle.dispatch(Choice::Show);
                }
            }
        }
    });
}

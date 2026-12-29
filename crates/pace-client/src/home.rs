//! What the app's pages show of the fleet, one answer for every platform:
//! Home (the lead card, the others, the group chips, Open All), the
//! sidebar's computers, and the Fleet table with its filters. Each app
//! draws these and decides none of it: not which computer leads, not the
//! order, not what a press does, not a word.
//!
//! All of it is worked out from the fleet's devices and how each stands
//! (`crate::status`): no I/O, so an app may ask at every redraw.
//!
//! The order never follows a check: a card a finger is on its way to stays
//! where it was. Only what the person does (opening a computer, which
//! makes it the lead) moves one.

use crate::{
    DeviceKind, DeviceNow, DeviceStatus, FleetDevice, FleetRole, LastPicture, OfflineBanner, Shown,
    empty_fleet_words,
    flow::{FlowKind, LampKind},
    offline_banner,
    phone_video::TailnetKeyWarning,
    status::{find, host_only_here, statuses},
};

/// The most devices, or computers on Home, a page shows without a search
/// field, and the Fleet table without filters.
const MANY: usize = 6;

/// What a press on a card, a row or one of its buttons does. The app does
/// it: nothing here is a flow but what `Wake` names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CardAct {
    /// Opens the computer's screen.
    OpenScreen,
    /// Brings what is open on it to the front.
    Show,
    /// Opens a terminal on it, at this SSH port (0 for the usual one).
    OpenTerminal { port: u16 },
    /// Opens its files, at this SSH port (0 for the usual one).
    BrowseFiles { port: u16 },
    /// Wakes it: `FlowKind::Wake` with its name.
    Wake,
    /// It can't be opened now: say why.
    Explain { title: String, text: String },
    /// Nothing: it is under way, or it opens nothing.
    Nothing,
}

/// A button on a computer's card.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CardButton {
    pub act: CardAct,
    /// The word on it: "Open Screen", "Terminal", "Wake".
    pub label: String,
    /// Its whole name, for a screen reader, and for the tooltip where it is
    /// an icon alone: "Open Terminal on studio".
    pub name: String,
    pub enabled: bool,
    /// Why not, when it is disabled.
    pub why: String,
    /// What it asks for is under way: the spinner, and no press.
    pub busy: bool,
}

/// A computer on Home. The app adds its menu (More).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ComputerCard {
    /// Its name in the fleet.
    pub name: String,
    /// What a person reads as its name.
    pub label: String,
    pub kind: DeviceKind,
    /// Its last picture; the drawing of its kind goes in its place.
    pub picture: Option<LastPicture>,
    pub lamp: LampKind,
    /// Something is under way: the spinner in the lamp's place.
    pub working: bool,
    /// Its one status: "Ready", "Open on laptop", "Asleep".
    pub status: String,
    /// The delay beside a live status, "2 ms", or empty.
    pub delay: String,
    /// The line of what it is, in parts, the first ones first to stay: a
    /// narrow card drops whole parts from the end.
    pub line: Vec<String>,
    /// What a press anywhere on the card does.
    pub press: CardAct,
    /// The card as a screen reader says it: "Open studio, Ready".
    pub spoken: String,
    /// The lead card's one main button. The other cards draw none: their
    /// press does it.
    pub main: CardButton,
    /// The lead card's buttons beside the main one, with their words; the
    /// other cards' at their foot, as icons, but `Wake`, and `Nothing`
    /// while it wakes, which keep their word.
    pub buttons: Vec<CardButton>,
}

/// A filter's choice above the cards: every computer, or a group's.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GroupChip {
    /// The group's name; empty for every computer.
    pub group: String,
    pub label: String,
    pub chosen: bool,
}

/// Open All, for the computers the chips show.
#[derive(Debug, Clone, uniffi::Record)]
pub struct OpenAll {
    pub label: String,
    /// What it starts (`Device::start_flow`).
    pub flow: FlowKind,
}

/// What a page says in place of what it has nothing of.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EmptyPage {
    pub title: String,
    pub text: String,
    /// Offer Add a Device under it (`FleetMenu::add`).
    pub add: bool,
}

/// What the person chose on Home, and what the app can do.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct HomeChoice {
    /// The group chosen among the chips; empty for every computer. One the
    /// fleet no longer has shows every computer.
    #[uniffi(default = "")]
    pub group: String,
    /// What is typed in the search field.
    #[uniffi(default = "")]
    pub search: String,
    /// This device can add computers.
    #[uniffi(default = false)]
    pub manages: bool,
    /// A press still tries a computer the last check found silent: a phone
    /// or a tablet, whose check can be minutes old.
    #[uniffi(default = false)]
    pub tries: bool,
}

/// Home, ready to draw from top to bottom.
#[derive(Debug, Clone, uniffi::Record)]
pub struct HomePage {
    pub title: String,
    /// Offer the search field: there are too many to see at once.
    pub search: bool,
    /// None of them answers: this device's network, most likely.
    pub offline: Option<OfflineBanner>,
    /// Empty where the fleet has no group with a computer to open.
    pub chips: Vec<GroupChip>,
    /// Shown for two or more that can be opened.
    pub open_all: Option<OpenAll>,
    /// The computer used last, with an open one before any other. None
    /// while something is searched for.
    pub lead: Option<ComputerCard>,
    pub cards: Vec<ComputerCard>,
    /// There is no computer to open.
    pub empty: Option<EmptyPage>,
    /// Said in the cards' place when the search finds none; else empty.
    pub none_found: String,
}

/// The computers of a page, each with how it stands.
fn shown<'a>(
    devices: &'a [FleetDevice],
    now: &'a [DeviceNow],
    tries: bool,
) -> impl Iterator<Item = Shown<'a>> {
    static UNKNOWN: std::sync::LazyLock<DeviceNow> = std::sync::LazyLock::new(|| DeviceNow::of(""));
    let barred = host_only(devices);
    devices
        .iter()
        .zip(statuses(devices, now))
        .map(move |(device, status)| Shown {
            device,
            now: find(now, &device.name).unwrap_or(&UNKNOWN),
            status,
            barred,
            tries,
        })
}

/// This device is a computer the others open and that opens none.
fn host_only(devices: &[FleetDevice]) -> bool {
    devices
        .iter()
        .any(|d| d.this_device && d.role == FleetRole::HostOnly)
}

/// By name, as a person reads it.
fn by_name(a: &FleetDevice, b: &FleetDevice) -> std::cmp::Ordering {
    let key = |d: &FleetDevice| (d.label.to_lowercase(), d.name.to_lowercase());
    key(a).cmp(&key(b))
}

/// The groups that have one of these computers, each once, in the order the
/// fleet's list has them.
fn groups_of<'a>(computers: &[Shown<'a>], order: &'a [String]) -> Vec<&'a String> {
    order
        .iter()
        .filter(|g| computers.iter().any(|c| c.device.groups.contains(g)))
        .collect()
}

/// Home for these devices. `groups`: the fleet's, in its list's order
/// (`Device::fleet_groups`).
#[uniffi::export]
pub fn home_page(
    devices: Vec<FleetDevice>,
    now: Vec<DeviceNow>,
    groups: Vec<String>,
    view: HomeChoice,
) -> HomePage {
    home(&devices, &now, &groups, &view)
}

/// [`home_page`], for a caller in Rust.
pub fn home(
    devices: &[FleetDevice],
    now: &[DeviceNow],
    groups: &[String],
    view: &HomeChoice,
) -> HomePage {
    let mut page = HomePage {
        title: place_words().home,
        search: false,
        offline: None,
        chips: Vec::new(),
        open_all: None,
        lead: None,
        cards: Vec::new(),
        empty: None,
        none_found: String::new(),
    };
    if host_only(devices) {
        let (title, text) = host_only_here();
        page.empty = Some(EmptyPage {
            title,
            text,
            add: false,
        });
        return page;
    }
    let mut all: Vec<Shown> = shown(devices, now, view.tries)
        .filter(Shown::openable)
        .collect();
    if all.is_empty() {
        let words = empty_fleet_words(view.manages);
        page.empty = Some(EmptyPage {
            title: words.title,
            text: words.text,
            add: view.manages,
        });
        return page;
    }
    all.sort_by(|a, b| by_name(a.device, b.device));
    let query = view.search.trim().to_lowercase();
    page.search = all.len() > MANY || !query.is_empty();
    let silent = all.iter().filter(|c| c.status.out_of_reach());
    page.offline = offline_banner(
        silent.map(|c| c.device.label.clone()).collect(),
        all.len() as u32,
    );

    let named = groups_of(&all, groups);
    let chosen = named
        .iter()
        .find(|g| !view.group.is_empty() && g.eq_ignore_ascii_case(&view.group))
        .copied();
    if !named.is_empty() {
        let chip = |group: &str, label: &str, chosen| GroupChip {
            group: group.into(),
            label: label.into(),
            chosen,
        };
        page.chips.push(chip("", ALL, chosen.is_none()));
        page.chips
            .extend(named.iter().map(|g| chip(g, g, chosen == Some(*g))));
    }
    if let Some(group) = chosen {
        all.retain(|c| c.device.groups.contains(group));
    }
    page.open_all = open_all(&all, chosen);

    if !query.is_empty() {
        all.retain(|c| c.found_by(&query));
        if all.is_empty() {
            page.none_found = "No computer has that name.".into();
        }
        page.open_all = None;
        page.cards = all.iter().map(|c| card(c, false)).collect();
        return page;
    }
    let lead = (0..all.len()).max_by_key(|&i| {
        let c = &all[i];
        // The first by name among those that tie.
        (
            c.status.in_session() || c.now.open,
            c.device.opened,
            c.status.answers(),
            std::cmp::Reverse(i),
        )
    });
    if let Some(at) = lead {
        page.lead = Some(card(&all.remove(at), true));
    }
    page.cards = all.iter().map(|c| card(c, false)).collect();
    page
}

/// The filters' word for no filter.
const ALL: &str = "All";
/// The button that opens every computer a group, or Home, shows.
pub(crate) const OPEN_ALL: &str = "Open All";

fn open_all(computers: &[Shown], group: Option<&String>) -> Option<OpenAll> {
    let ready = |c: &&Shown| c.opens() || c.status.in_session();
    let names: Vec<String> = computers
        .iter()
        .filter(ready)
        .map(|c| c.device.name.clone())
        .collect();
    if names.len() < 2 {
        return None;
    }
    let not_ready = match group {
        // A group is opened as a set, so what is missing from it is said.
        Some(_) => computers
            .iter()
            .filter(|c| !ready(c))
            .map(|c| format!("{} ({})", c.device.label, c.word(false).1.to_lowercase()))
            .collect(),
        // Every computer there is: the cards say which are not on.
        None => Vec::new(),
    };
    Some(OpenAll {
        label: OPEN_ALL.into(),
        flow: FlowKind::ConnectAll {
            group: group.map_or_else(|| "your computers".into(), Clone::clone),
            ready: names,
            not_ready,
        },
    })
}

fn card(c: &Shown, lead: bool) -> ComputerCard {
    let (lamp, status) = c.word(false);
    let press = c.press();
    let name = &c.device.label;
    let verb = match press {
        CardAct::OpenScreen => "Open ",
        CardAct::Show => "Show ",
        CardAct::OpenTerminal { .. } => "Open Terminal on ",
        CardAct::Wake => "Wake ",
        _ => "",
    };
    let role = c.device.role;
    let mut spoken = format!("{verb}{name}, {status}");
    if role != FleetRole::Standard {
        spoken = format!("{spoken}, {}", role.label());
    }
    let (main, buttons) = buttons(c, lead);
    ComputerCard {
        name: c.device.name.clone(),
        label: name.clone(),
        kind: c.device.kind,
        picture: c.device.picture.clone(),
        lamp,
        working: c.status.working(),
        delay: c.delay(),
        line: c.line(false),
        press,
        spoken,
        main,
        buttons,
        status,
    }
}

/// A card's main button and the others. A computer that needs waking has
/// that one act: its terminal and files wait for it.
fn buttons(c: &Shown, lead: bool) -> (CardButton, Vec<CardButton>) {
    let alone = |main: CardButton| {
        let others = if lead { Vec::new() } else { vec![main.clone()] };
        (main, others)
    };
    let name = &c.device.label;
    let button = |act, label: &str, whole: String, why: String| CardButton {
        act,
        label: label.into(),
        name: whole,
        enabled: why.is_empty(),
        why,
        busy: false,
    };
    let port = c.port();
    let can_open = c.status.answers() || c.status.in_session() || c.tries;
    let screen = button(
        CardAct::OpenScreen,
        "Open Screen",
        format!("Open {name}'s Screen"),
        if can_open { String::new() } else { c.why_not() },
    );
    let no_shell = c.why_no_shell();
    let terminal = button(
        CardAct::OpenTerminal { port },
        "Terminal",
        format!("Open Terminal on {name}"),
        no_shell.clone(),
    );
    let files = button(
        CardAct::BrowseFiles { port },
        "Files",
        format!("Browse Files on {name}"),
        no_shell,
    );
    if c.can_wake() {
        return alone(button(
            CardAct::Wake,
            "Wake",
            format!("Wake {name}"),
            String::new(),
        ));
    }
    if c.status == DeviceStatus::Waking {
        return alone(CardButton {
            busy: true,
            ..button(
                CardAct::Nothing,
                "Waking…",
                format!("Waking {name}"),
                String::new(),
            )
        });
    }
    let main = if c.status.in_session() {
        button(
            CardAct::Show,
            "Show Screen",
            format!("Show {name}'s Screen"),
            String::new(),
        )
    } else if c.terminal_first() {
        CardButton {
            label: "Open Terminal".into(),
            ..terminal.clone()
        }
    } else {
        screen.clone()
    };
    let beside = if c.terminal_first() && !c.status.in_session() {
        let screen = CardButton {
            label: "Screen".into(),
            ..screen
        };
        vec![screen, files]
    } else {
        vec![terminal, files]
    };
    // What can't be reached now has nothing to press but its menu; what
    // merely has SSH off keeps its buttons, with why.
    let beside = if can_open { beside } else { Vec::new() };
    (main, beside)
}

/// A computer in the sidebar, or its picture in the rail.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SidebarRow {
    pub name: String,
    pub label: String,
    pub kind: DeviceKind,
    pub picture: Option<LastPicture>,
    pub lamp: LampKind,
    pub working: bool,
    pub status: String,
    /// Something on it is open here: the rail shows its lamp.
    pub open: bool,
    /// What is in front is on it: the row is the chosen one.
    pub front: bool,
    /// What a press does: `Show` brings back what was last in front there.
    pub press: CardAct,
    /// The row as a screen reader says it, and the rail's tooltip.
    pub spoken: String,
}

/// The computers of one group in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SidebarSection {
    /// The group's name; empty where the fleet has no groups, and the
    /// computers stand under the list's own heading alone.
    pub title: String,
    pub rows: Vec<SidebarRow>,
}

/// The sidebar's Computers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SidebarList {
    pub title: String,
    /// The entry that shows the open screens side by side, while two or
    /// more are open; else empty.
    pub side_by_side: String,
    /// Each computer once: in its first group, by name, then those in none.
    pub sections: Vec<SidebarSection>,
}

/// The sidebar's computers. Their order is fixed, so none moves under a
/// pointer: the groups as the fleet's list has them, each by name.
#[uniffi::export]
pub fn sidebar_list(
    devices: Vec<FleetDevice>,
    now: Vec<DeviceNow>,
    groups: Vec<String>,
    tries: bool,
) -> SidebarList {
    sidebar(&devices, &now, &groups, tries)
}

/// [`sidebar_list`], for a caller in Rust.
pub fn sidebar(
    devices: &[FleetDevice],
    now: &[DeviceNow],
    groups: &[String],
    tries: bool,
) -> SidebarList {
    let words = place_words();
    let mut all: Vec<Shown> = shown(devices, now, tries)
        .filter(|c| c.openable() && !c.barred)
        .collect();
    all.sort_by(|a, b| by_name(a.device, b.device));
    let screens = all.iter().filter(|c| c.status.in_session()).count();
    let named = groups_of(&all, groups);
    let mut sections: Vec<SidebarSection> = named
        .iter()
        .map(|g| SidebarSection {
            title: (*g).clone(),
            rows: Vec::new(),
        })
        .collect();
    sections.push(SidebarSection {
        title: if named.is_empty() {
            String::new()
        } else {
            "Other Computers".into()
        },
        rows: Vec::new(),
    });
    for c in &all {
        let at = named
            .iter()
            .position(|g| c.device.groups.contains(g))
            .unwrap_or(named.len());
        sections[at].rows.push(sidebar_row(c));
    }
    sections.retain(|s| !s.rows.is_empty());
    SidebarList {
        title: words.computers,
        side_by_side: if screens >= 2 {
            words.side_by_side
        } else {
            String::new()
        },
        sections,
    }
}

fn sidebar_row(c: &Shown) -> SidebarRow {
    let (lamp, status) = c.word(false);
    SidebarRow {
        name: c.device.name.clone(),
        label: c.device.label.clone(),
        kind: c.device.kind,
        picture: c.device.picture.clone(),
        lamp,
        working: c.status.working(),
        open: c.now.open || c.status.in_session(),
        front: c.now.front,
        press: if c.now.open || c.status.in_session() {
            CardAct::Show
        } else {
            c.press()
        },
        spoken: format!("{}, {status}", c.device.label),
        status,
    }
}

/// A filter of the Fleet table.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FleetFilter {
    #[default]
    All,
    /// Everything that is no phone and no tablet.
    Computers,
    PhonesAndTablets,
    Group {
        name: String,
    },
}

/// One of the Fleet table's filters.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FleetChip {
    pub filter: FleetFilter,
    pub label: String,
    pub chosen: bool,
}

/// A device in the Fleet table: a row under a pointer, a card's worth of
/// lines on a phone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FleetRow {
    pub name: String,
    pub label: String,
    pub computer: bool,
    pub this_device: bool,
    pub kind: DeviceKind,
    pub picture: Option<LastPicture>,
    /// "Linux desktop", "iPhone".
    pub device: String,
    /// More of what is known of it, the first parts first to stay: how old
    /// that is, how it is reached, its version. Under the row's name on a
    /// phone, in the device column's tooltip on a desktop.
    pub line: Vec<String>,
    pub role: FleetRole,
    pub role_label: String,
    pub lamp: LampKind,
    pub working: bool,
    /// Empty where nothing honest can be said: no lamp then either.
    pub status: String,
    /// What a press on the row does; a device that opens nothing opens its
    /// menu.
    pub press: CardAct,
    pub spoken: String,
}

/// What the person chose on the Fleet page, and what the app can do.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FleetChoice {
    pub filter: FleetFilter,
    #[uniffi(default = "")]
    pub search: String,
    /// As `HomeChoice::tries`.
    #[uniffi(default = false)]
    pub tries: bool,
}

/// The Fleet page's table.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FleetTable {
    pub title: String,
    pub search: bool,
    /// Shown for more than six devices, or once there is a group.
    pub chips: Vec<FleetChip>,
    /// The columns' heads: name, device, role, status.
    pub columns: Vec<String>,
    pub rows: Vec<FleetRow>,
    pub none_found: String,
}

/// Every device of the fleet: the computers, then what only opens them,
/// each by name.
#[uniffi::export]
pub fn fleet_table(
    devices: Vec<FleetDevice>,
    now: Vec<DeviceNow>,
    groups: Vec<String>,
    view: FleetChoice,
) -> FleetTable {
    table(&devices, &now, &groups, &view)
}

/// [`fleet_table`], for a caller in Rust.
pub fn table(
    devices: &[FleetDevice],
    now: &[DeviceNow],
    groups: &[String],
    view: &FleetChoice,
) -> FleetTable {
    let mut all: Vec<Shown> = shown(devices, now, view.tries).collect();
    all.sort_by(|a, b| {
        b.device
            .computer
            .cmp(&a.device.computer)
            .then_with(|| by_name(a.device, b.device))
    });
    let query = view.search.trim().to_lowercase();
    let search = all.len() > MANY || !query.is_empty();
    let named = groups_of(&all, groups);
    let handhelds = all.iter().any(|c| c.device.kind.handheld());
    let mut filters = Vec::new();
    if all.len() > MANY || !named.is_empty() {
        filters.push((FleetFilter::All, ALL.to_owned()));
        // Two filters that show the same rows are none.
        if handhelds {
            filters.push((FleetFilter::Computers, "Computers".into()));
            filters.push((FleetFilter::PhonesAndTablets, "Phones and Tablets".into()));
        }
        filters.extend(
            named
                .iter()
                .map(|g| (FleetFilter::Group { name: (*g).clone() }, (*g).clone())),
        );
    }
    // A filter that is gone (a group deleted elsewhere) filters nothing.
    let filter = filters
        .iter()
        .map(|(f, _)| f)
        .find(|f| **f == view.filter)
        .cloned()
        .unwrap_or_default();
    all.retain(|c| match &filter {
        FleetFilter::All => true,
        FleetFilter::Computers => !c.device.kind.handheld(),
        FleetFilter::PhonesAndTablets => c.device.kind.handheld(),
        FleetFilter::Group { name } => c.device.groups.contains(name),
    });
    all.retain(|c| query.is_empty() || c.found_by(&query));
    FleetTable {
        title: place_words().fleet,
        search,
        chips: filters
            .into_iter()
            .map(|(f, label)| FleetChip {
                chosen: f == filter,
                filter: f,
                label,
            })
            .collect(),
        columns: ["Name", "Device", "Role", "Status"]
            .map(String::from)
            .into(),
        none_found: if all.is_empty() {
            "No device has that name.".into()
        } else {
            String::new()
        },
        rows: all.iter().map(fleet_row).collect(),
    }
}

fn fleet_row(c: &Shown) -> FleetRow {
    let (lamp, status) = c.word(true);
    let d = c.device;
    let said: Vec<String> = [
        d.label.clone(),
        c.about(),
        d.role.label().into(),
        status.clone(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect();
    FleetRow {
        name: d.name.clone(),
        label: d.label.clone(),
        computer: d.computer,
        this_device: d.this_device,
        kind: d.kind,
        picture: d.picture.clone(),
        device: c.about(),
        line: c.line(true),
        role: d.role,
        role_label: d.role.label().into(),
        lamp,
        working: c.status.working(),
        status,
        press: c.press(),
        spoken: said.join(", "),
    }
}

/// The words of the app's places and what stands around them, the same on
/// every platform.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlaceWords {
    pub home: String,
    pub fleet: String,
    pub this_computer: String,
    pub settings: String,
    /// The heading over the sidebar's computers, and its entry for the
    /// open screens shown together.
    pub computers: String,
    pub side_by_side: String,
    /// The sidebar's search field, which opens the palette.
    pub find: String,
    /// A phone's button that opens its search field, and that field.
    pub search: String,
    pub search_computers: String,
    pub search_devices: String,
    /// Under This Computer.
    pub sharing: String,
    pub not_sharing: String,
    /// The button that folds the sidebar into the rail, and back.
    pub fold_sidebar: String,
    pub unfold_sidebar: String,
    /// The plus after a computer's tabs, and a card's menu.
    pub open_more: String,
    pub more: String,
}

/// The words of the app's places.
#[uniffi::export]
pub fn place_words() -> PlaceWords {
    PlaceWords {
        home: "Home".into(),
        fleet: "Fleet".into(),
        this_computer: "This Computer".into(),
        settings: "Settings".into(),
        computers: "Computers".into(),
        side_by_side: "Side by Side".into(),
        find: "Find or Do Anything".into(),
        search: "Search".into(),
        search_computers: "Find a computer".into(),
        search_devices: "Find a device".into(),
        sharing: "Sharing".into(),
        not_sharing: "Not Sharing".into(),
        fold_sidebar: "Fold the Sidebar".into(),
        unfold_sidebar: "Unfold the Sidebar".into(),
        open_more: "Open Another".into(),
        more: "More".into(),
    }
}

/// Tailscale at the sidebar's foot, which opens its own screen
/// (`FlowKind::Tailscale`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TailscaleRow {
    pub lamp: LampKind,
    pub word: String,
}

/// The sidebar's Tailscale row: there only while Tailscale needs the
/// person. `off`: it is set up here and is not connected; `key`: its key
/// expires soon or has (`Device::tailnet_key_warning`).
#[uniffi::export]
pub fn tailscale_row(off: bool, key: Option<TailnetKeyWarning>) -> Option<TailscaleRow> {
    let (lamp, word) = match key {
        Some(key) if key.expired => (LampKind::Failed, "Tailscale Key Expired"),
        _ if off => (LampKind::Warning, "Tailscale Off"),
        Some(_) => (LampKind::Warning, "Tailscale Key Expiring"),
        None => return None,
    };
    Some(TailscaleRow {
        lamp,
        word: word.into(),
    })
}

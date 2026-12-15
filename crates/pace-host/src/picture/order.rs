//! The monitors as a viewer hears of them: the main one first, the rest in
//! the order they stand on the desk, and each with a name a person can
//! tell from the others'.
//!
//! Every capture lists its monitors in its own system's order (the
//! compositor's, the graphics driver's) and names them as the system
//! does. Two monitors of one model then share a name, or differ only by a
//! serial number nobody knows (KDE), and the next-monitor shortcut steps
//! through them in an order that is not the desk's. This puts that right
//! once, for every system, where the list leaves for the viewers, and
//! names each monitor as a person reads it, so the viewers, the connected
//! sign, `pace guest` and a guest's invite all say one name.
//!
//! The main monitor is Monitor 1, as it is in KDE's priorities and as
//! Windows and a Mac start their own lists; the rest are numbered left to
//! right. No system lets a program read the numbers its own settings show
//! beside each monitor but GNOME (a laptop's own panel first, then
//! Mutter's order), and that order is not the desk's either.

use pace_protocol::monitor::{Monitor, Monitors};

/// The list with the main monitor first and the rest in screen order (left
/// to right, and top to bottom where two start at one column), with
/// monitors of the same model told apart by
/// where they are: "Left" and "Right", "Top" and "Bottom", or a number in
/// screen order past three, and each name read as a person reads it
/// ([`pace_protocol::monitor::shown_name`]: "Monitor 2" for a port's name
/// such as `DP-2`). Their IDs, which viewers remember, are left as they
/// are.
pub fn tidy(mut list: Monitors) -> Monitors {
    let monitors = &mut list.monitors;
    monitors.sort_by_key(|m| (!m.primary, m.x, m.y));
    let models: Vec<String> = monitors.iter().map(|m| model(&m.name)).collect();
    for i in 0..monitors.len() {
        let same: Vec<usize> = (0..monitors.len())
            .filter(|&j| models[j] == models[i])
            .collect();
        if same.len() < 2 || same[0] != i {
            continue;
        }
        let places = places(&same.iter().map(|&j| &monitors[j]).collect::<Vec<_>>());
        for (&j, place) in same.iter().zip(places) {
            monitors[j].name = format!("{} ({place})", models[j]);
        }
    }
    for (i, m) in monitors.iter_mut().enumerate() {
        m.name = pace_protocol::monitor::shown_name(&m.name, i);
    }
    list
}

/// The names the monitors were told under while One Screen was off, by id:
/// while it is on, the one kept keeps the name it had among them all
/// ("Monitor 2", "DELL U2720Q (Left)"), rather than the one it would have
/// alone ("Monitor 1", "DELL U2720Q").
#[derive(Default)]
pub struct Named(Vec<(String, String)>);

impl Named {
    /// `list` tidied ([`tidy`]), and with One Screen on, under the names
    /// last told without it: a port's name is numbered by its place in the
    /// whole list, not in a list of one.
    pub fn tidy(&mut self, list: Monitors) -> Monitors {
        let mut list = tidy(list);
        if list.one_screen_on() {
            for m in &mut list.monitors {
                if let Some((_, name)) = self.0.iter().find(|(id, _)| *id == m.id) {
                    m.name = name.clone();
                }
            }
        } else {
            self.0 = list
                .monitors
                .iter()
                .map(|m| (m.id.clone(), m.name.clone()))
                .collect();
        }
        list
    }
}

/// A monitor's name without what only tells one of a model from another:
/// a serial number at its end (KDE's "LG Electronics 27GL650F 23790") or
/// the number macOS adds ("LG UltraFine (2)").
fn model(name: &str) -> String {
    let name = name.trim();
    let cut = match name.rsplit_once(' ') {
        Some((rest, last))
            if !rest.is_empty()
                && (last.len() >= 3 && last.bytes().all(|b| b.is_ascii_digit())
                    || last.len() >= 3
                        && last.starts_with('(')
                        && last.ends_with(')')
                        && last[1..last.len() - 1].bytes().all(|b| b.is_ascii_digit())) =>
        {
            rest
        }
        _ => name,
    };
    cut.trim().to_owned()
}

/// Where each of several monitors of one model is, among themselves, in
/// screen order: along the way they spread most.
fn places(group: &[&Monitor]) -> Vec<String> {
    let center = |m: &Monitor| {
        (
            m.x as i64 * 2 + m.width as i64,
            m.y as i64 * 2 + m.height as i64,
        )
    };
    let spread = |f: fn((i64, i64)) -> i64| {
        let along: Vec<i64> = group.iter().map(|m| f(center(m))).collect();
        along.iter().max().unwrap_or(&0) - along.iter().min().unwrap_or(&0)
    };
    let across = spread(|c| c.0) >= spread(|c| c.1);
    let mut order: Vec<usize> = (0..group.len()).collect();
    order.sort_by_key(|&i| {
        let c = center(group[i]);
        if across { (c.0, c.1) } else { (c.1, c.0) }
    });
    let words: &[&str] = match (group.len(), across) {
        (2, true) => &["Left", "Right"],
        (3, true) => &["Left", "Center", "Right"],
        (2, false) => &["Top", "Bottom"],
        (3, false) => &["Top", "Middle", "Bottom"],
        _ => &[],
    };
    let mut out = vec![String::new(); group.len()];
    for (rank, &i) in order.iter().enumerate() {
        out[i] = words
            .get(rank)
            .map_or_else(|| (rank + 1).to_string(), |w| (*w).to_owned());
    }
    out
}

//! What a Wayland desktop does for a made screen beyond making it, each
//! through the desktop's own way in:
//!
//! - **KDE Plasma:** `kscreen-doctor`, which ships with it and is the one
//!   program KWin lets change outputs. It sets the made screen's scale and
//!   turns the computer's own outputs off and on.
//! - **GNOME:** Mutter's `org.gnome.Mutter.DisplayConfig` on the session
//!   bus, which reads the monitor layout and applies another for as long
//!   as it is wanted (never saved).
//! - **Sway and Hyprland:** `swaymsg` and `hyprctl`. Their portal makes no
//!   screens, so here the headless output itself is made too (`Headless`),
//!   and the monitors' power is switched.
//!
//! The privacy screen turns the computer's own outputs off rather than
//! dimming them: a Wayland compositor gives a program no brightness table
//! to set, and monitors put to sleep wake at the next key, the viewer's
//! included. An output that is off takes its windows to the made screen,
//! which is where the viewer works.

use super::{
    Fit,
    guard::{Guard, Undo},
};
use crate::wayland::Desktop;
use anyhow::{Context, bail};
use pace_protocol::monitor::Offer;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    process::Command,
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedValue, Value},
};

/// Runs one of the desktop's own commands and returns what it printed.
pub fn run(command: &[String]) -> anyhow::Result<String> {
    let (program, args) = command.split_first().context("no command")?;
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("cannot run {program}"))?;
    if !out.status.success() {
        bail!(
            "{} failed: {}",
            command.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let printed = String::from_utf8_lossy(&out.stdout).into_owned();
    // hyprctl says a refusal on its standard output and exits 0.
    if program == "hyprctl" {
        let said = printed.trim_start();
        if said.starts_with("error") || said.starts_with("unknown request") {
            bail!("{} failed: {}", command.join(" "), said.trim_end());
        }
    }
    Ok(printed)
}

/// Whether this Hyprland takes Lua (0.55 and later), whose `dispatch`
/// no longer takes the older dispatcher names.
fn hyprland_lua() -> bool {
    run(&words(&["hyprctl", "eval", "return 1"])).is_ok()
}

/// `text` as a quoted Lua string.
fn lua_text(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// `hyprctl` running one Lua statement.
fn hypr_eval(code: String) -> Vec<String> {
    vec!["hyprctl".to_owned(), "eval".to_owned(), code]
}

fn words(command: &[&str]) -> Vec<String> {
    command.iter().map(|s| (*s).to_owned()).collect()
}

/// Whether `program` is on the PATH.
fn installed(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// Sway or Hyprland, by the socket each tells its programs about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tiling {
    Sway,
    Hyprland,
}

pub fn tiling() -> Option<Tiling> {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if set("SWAYSOCK") && installed("swaymsg") {
        Some(Tiling::Sway)
    } else if set("HYPRLAND_INSTANCE_SIGNATURE") && installed("hyprctl") {
        Some(Tiling::Hyprland)
    } else {
        None
    }
}

/// Whether Hyprland is set to refuse the screen to programs it was not told
/// to allow (`ecosystem:enforce_permissions`).
pub fn hyprland_gates_capture() -> bool {
    if tiling() != Some(Tiling::Hyprland) {
        return false;
    }
    run(&words(&[
        "hyprctl",
        "-j",
        "getoption",
        "ecosystem:enforce_permissions",
    ]))
    .ok()
    .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
    .is_some_and(|v| {
        v.get("bool").and_then(|b| b.as_bool()) == Some(true)
            || v.get("int")
                .and_then(|i| i.as_i64())
                .is_some_and(|i| i != 0)
    })
}

/// The desktop's outputs that are on, by name.
pub fn outputs_on(desktop: Desktop) -> anyhow::Result<Vec<String>> {
    let named = |json: &str, list: &str, on: &str| -> anyhow::Result<Vec<String>> {
        let value: serde_json::Value = serde_json::from_str(json)?;
        let list = if list.is_empty() {
            value.as_array()
        } else {
            value.get(list).and_then(|l| l.as_array())
        };
        Ok(list
            .context("no list of outputs")?
            .iter()
            .filter(|o| on.is_empty() || o.get(on).and_then(|e| e.as_bool()).unwrap_or(true))
            .filter_map(|o| o.get("name")?.as_str().map(str::to_owned))
            .collect())
    };
    match desktop {
        Desktop::Kde => named(
            &run(&words(&["kscreen-doctor", "-j"]))?,
            "outputs",
            "enabled",
        ),
        Desktop::Gnome => Ok(gnome_state()?
            .layout
            .logical
            .into_iter()
            .flat_map(|l| l.monitors.into_iter().map(|(connector, _)| connector))
            .collect()),
        Desktop::Wlroots => match tiling() {
            Some(Tiling::Sway) => named(
                &run(&words(&["swaymsg", "-t", "get_outputs", "-r"]))?,
                "",
                "active",
            ),
            Some(Tiling::Hyprland) => named(&run(&words(&["hyprctl", "-j", "monitors"]))?, "", ""),
            None => bail!("this desktop has no command that lists its outputs"),
        },
        Desktop::Other => bail!("this desktop has no command that lists its outputs"),
    }
}

/// A connector, its corner, its size in the desktop's layout units (as it
/// stands, turned), how the desktop turned it (quarter turns as Wayland's
/// `wl_output` counts them: 1 is KDE's and GNOME's "left"), and whether it
/// is the desktop's primary output (KDE's priority 1, GNOME's primary).
pub type OutputPlace = (String, i32, i32, u32, u32, u8, bool);

/// Where the desktop has put each of its outputs that is on: the connector,
/// the corner and the size in the desktop's own layout units.
pub fn places(desktop: Desktop) -> anyhow::Result<Vec<OutputPlace>> {
    let number = |v: &serde_json::Value, name: &str| v.get(name).and_then(|n| n.as_f64());
    let list = |json: &str, key: &str| -> anyhow::Result<Vec<serde_json::Value>> {
        let value: serde_json::Value = serde_json::from_str(json)?;
        let list = if key.is_empty() {
            value.as_array()
        } else {
            value.get(key).and_then(|l| l.as_array())
        };
        Ok(list.context("no list of outputs")?.clone())
    };
    let named = |o: &serde_json::Value| o.get("name")?.as_str().map(str::to_owned);
    match desktop {
        Desktop::Kde => Ok(list(&run(&words(&["kscreen-doctor", "-j"]))?, "outputs")?
            .iter()
            .filter(|o| o.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true))
            .filter_map(|o| {
                let (pos, size) = (o.get("pos")?, o.get("size")?);
                let scale = number(o, "scale").filter(|s| *s > 0.0).unwrap_or(1.0);
                // KScreen's size is already turned; its rotation is a bit
                // each: none, left, inverted, right.
                let turn = match number(o, "rotation").unwrap_or(1.0) as u32 {
                    2 => 1,
                    4 => 2,
                    8 => 3,
                    _ => 0,
                };
                Some((
                    named(o)?,
                    number(pos, "x")? as i32,
                    number(pos, "y")? as i32,
                    (number(size, "width")? / scale).round() as u32,
                    (number(size, "height")? / scale).round() as u32,
                    turn,
                    number(o, "priority") == Some(1.0),
                ))
            })
            .collect()),
        Desktop::Gnome => Ok(gnome_state()?.places()),
        Desktop::Wlroots => match tiling() {
            Some(Tiling::Sway) => Ok(list(
                &run(&words(&["swaymsg", "-t", "get_outputs", "-r"]))?,
                "",
            )?
            .iter()
            .filter(|o| o.get("active").and_then(|e| e.as_bool()).unwrap_or(true))
            .filter_map(|o| {
                let rect = o.get("rect")?;
                // Sway's rect is already turned.
                let turn = match o.get("transform").and_then(|t| t.as_str()) {
                    Some("90" | "flipped-90") => 1,
                    Some("180" | "flipped-180") => 2,
                    Some("270" | "flipped-270") => 3,
                    _ => 0,
                };
                Some((
                    named(o)?,
                    number(rect, "x")? as i32,
                    number(rect, "y")? as i32,
                    number(rect, "width")? as u32,
                    number(rect, "height")? as u32,
                    turn,
                    // Sway has no primary output.
                    false,
                ))
            })
            .collect()),
            Some(Tiling::Hyprland) => Ok(list(&run(&words(&["hyprctl", "-j", "monitors"]))?, "")?
                .iter()
                .filter_map(|o| {
                    let scale = number(o, "scale").filter(|s| *s > 0.0).unwrap_or(1.0);
                    // Hyprland's size is the mode's, before its transform
                    // (Wayland's numbers, flipped ones from 4).
                    let turn = (number(o, "transform").unwrap_or(0.0) as u32 % 4) as u8;
                    let (width, height) = (number(o, "width")?, number(o, "height")?);
                    let (width, height) = if turn % 2 == 1 {
                        (height, width)
                    } else {
                        (width, height)
                    };
                    Some((
                        named(o)?,
                        number(o, "x")? as i32,
                        number(o, "y")? as i32,
                        (width / scale).round() as u32,
                        (height / scale).round() as u32,
                        turn,
                        // Nor has Hyprland.
                        false,
                    ))
                })
                .collect()),
            None => bail!("this desktop has no command that lists its outputs"),
        },
        Desktop::Other => bail!("this desktop has no command that lists its outputs"),
    }
}

/// Where the desktop has put one output, or `None` where it cannot say.
pub fn place_of(desktop: Desktop, output: &str) -> Option<pace_protocol::monitor::Area> {
    places(desktop)
        .ok()?
        .into_iter()
        .find(|(name, ..)| name == output)
        .map(
            |(_, x, y, width, height, ..)| pace_protocol::monitor::Area {
                x,
                y,
                width,
                height,
            },
        )
}

/// Gives the made screen `output` the viewer's display scale. A desktop
/// that will not is left at its own: the screen still has the viewer's
/// pixels, and only text comes out smaller.
pub fn set_scale(desktop: Desktop, output: &str, scale: u32) -> anyhow::Result<()> {
    let factor = format!("{}", scale as f64 / 100.0);
    match desktop {
        Desktop::Kde => run(&[
            "kscreen-doctor".to_owned(),
            format!("output.{output}.scale.{factor}"),
        ])
        .map(drop),
        Desktop::Gnome => {
            let GnomeState {
                monitors,
                mut layout,
                ..
            } = gnome_state()?;
            for logical in &mut layout.logical {
                if !logical.monitors.iter().any(|(c, _)| made_by_gnome(c)) {
                    continue;
                }
                // The nearest scale Mutter takes for this monitor's mode.
                let allowed = monitors
                    .iter()
                    .find(|m| made_by_gnome(&m.connector))
                    .map(|m| m.scales.clone())
                    .unwrap_or_default();
                let wanted = scale as f64 / 100.0;
                logical.scale = allowed
                    .into_iter()
                    .min_by(|a, b| (a - wanted).abs().total_cmp(&(b - wanted).abs()))
                    .unwrap_or(logical.scale);
            }
            gnome_apply(&layout)
        }
        Desktop::Wlroots | Desktop::Other => Ok(()),
    }
}

/// A virtual monitor of Mutter's, by its connector's name.
pub fn made_by_gnome(connector: &str) -> bool {
    connector.starts_with("Meta-")
}

/// Whether this desktop can turn the computer's own outputs off while a
/// made screen stays on.
pub fn can_blank(desktop: Desktop) -> Result<(), String> {
    match desktop {
        Desktop::Kde if installed("kscreen-doctor") => Ok(()),
        Desktop::Kde => Err(
            "KDE's kscreen-doctor, which turns outputs off, is not installed \
                             on it"
                .to_owned(),
        ),
        Desktop::Gnome => Ok(()),
        Desktop::Wlroots if tiling().is_some() => Ok(()),
        Desktop::Wlroots | Desktop::Other => {
            Err("its desktop has no command that turns a monitor off".to_owned())
        }
    }
}

/// The computer's own outputs turned off, until dropped.
pub struct Off {
    undo: Undo,
    guard: Option<Guard>,
}

impl Drop for Off {
    fn drop(&mut self) {
        match self.undo.run() {
            Ok(()) => {
                tracing::info!("the monitors are as they were");
                if let Some(guard) = self.guard.take() {
                    guard.disarm();
                }
            }
            // The watcher still holds the way back, and takes it when its
            // pipe closes with this.
            Err(e) => tracing::warn!("could not turn the monitors on again here: {e:#}"),
        }
    }
}

/// Turns off every output that is on but `keep` (the made screen), until
/// what it returns is dropped.
pub fn blank(desktop: Desktop, keep: &str) -> anyhow::Result<Off> {
    let off = others_off(desktop, keep)?;
    tracing::info!("the privacy screen is on");
    Ok(off)
}

/// One Screen (`crate::display::one`): every output but `keep` off, and
/// with `sized` (the viewer's pixels) `keep` in the mode nearest that
/// shape, until what it returns is dropped. Outputs made for viewers stay
/// as they are. A desktop with nothing else on changes nothing.
pub fn one_screen(
    desktop: Desktop,
    keep: &str,
    sized: Option<(u32, u32)>,
) -> anyhow::Result<(Vec<Off>, Option<super::one::Sized>)> {
    let mut held = Vec::new();
    // GNOME's way back is a whole layout: every way back holds the one
    // from before any of it, so whichever is taken last (the watchers of a
    // host that died take theirs in no order) leaves the desk as it was.
    let original = (desktop == Desktop::Gnome)
        .then(gnome_state)
        .transpose()?
        .map(|s| s.layout);
    match others_off(desktop, keep) {
        Ok(off) => held.push(off),
        Err(e) if e.downcast_ref::<NothingElse>().is_some() => {}
        Err(e) => return Err(e),
    }
    let Some(viewer) = sized else {
        return Ok((held, None));
    };
    // The size is asked for apart: a desktop that will not take the mode
    // keeps its monitors off all the same, and the viewer is told why.
    let sized = match sized_mode(desktop, keep, viewer, original) {
        // First in the list, so it is put back first, as it was done last:
        // GNOME's way back from it is the layout with the others off.
        Ok(Ok((off, size))) => {
            held.insert(0, off);
            Ok(size)
        }
        Ok(Err(why)) => Err(why.to_owned()),
        Err(e) => {
            tracing::warn!("One Screen keeps {keep}'s size: {e:#}");
            Err(format!("its size stays: {e:#}"))
        }
    };
    Ok((held, Some(sized)))
}

/// Why One Screen did not go on when the monitor to keep went away.
const GONE: &str = "the monitor shown went away before the others were turned off";

/// Nothing but the screen kept is on.
#[derive(Debug)]
struct NothingElse;

impl std::fmt::Display for NothingElse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no other monitor is on")
    }
}

impl std::error::Error for NothingElse {}

/// A mode taken, until its handle is dropped, and its size; or why none
/// was (`one::nearest_mode`).
type Taken = Result<(Off, (u32, u32)), &'static str>;

/// `keep` switched to the mode nearest `viewer`'s shape, until dropped,
/// or why it was left as it is.
fn sized_mode(
    desktop: Desktop,
    keep: &str,
    viewer: (u32, u32),
    original: Option<GnomeLayout>,
) -> anyhow::Result<Taken> {
    use super::one::{Mode, nearest_mode};
    match desktop {
        Desktop::Kde => {
            let all: serde_json::Value =
                serde_json::from_str(&run(&words(&["kscreen-doctor", "-j"]))?)?;
            let output = all
                .get("outputs")
                .and_then(|o| o.as_array())
                .and_then(|o| {
                    o.iter()
                        .find(|o| o.get("name").and_then(|n| n.as_str()) == Some(keep))
                })
                .with_context(|| format!("KDE lists no output {keep}"))?;
            let number = |v: &serde_json::Value| -> Option<u32> {
                v.as_u64()
                    .map(|n| n as u32)
                    .or_else(|| v.as_str()?.parse().ok())
            };
            let current = output
                .get("currentModeId")
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| Some(v.to_string()))
                })
                .context("KDE says no mode for it")?;
            // KScreen's rotation, as `places` reads it: a monitor on its
            // side shows its modes the other way round.
            let side = matches!(output.get("rotation").and_then(|r| r.as_u64()), Some(2 | 8));
            let modes: Vec<Mode<String>> = output
                .get("modes")
                .and_then(|m| m.as_array())
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    let id = m.get("id")?;
                    let id = id
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| id.to_string());
                    let size = m.get("size")?;
                    let (w, h) = (number(size.get("width")?)?, number(size.get("height")?)?);
                    let (width, height) = if side { (h, w) } else { (w, h) };
                    Some(Mode { id, width, height })
                })
                .collect();
            let now = modes
                .iter()
                .find(|m| m.id == current)
                .map(|m| (m.width, m.height))
                .context("KDE's current mode is not among its modes")?;
            let mode = match nearest_mode(&modes, now, viewer) {
                Ok(mode) => mode,
                Err(why) => return Ok(Err(why)),
            };
            let undo = Undo::Commands(vec![vec![
                "kscreen-doctor".to_owned(),
                format!("output.{keep}.mode.{current}"),
            ]]);
            let guard = Some(Guard::arm(&undo)?);
            let off = Off { undo, guard };
            run(&[
                "kscreen-doctor".to_owned(),
                format!("output.{keep}.mode.{}", mode.id),
            ])?;
            Ok(Ok((off, (mode.width, mode.height))))
        }
        Desktop::Gnome => {
            let state = gnome_state()?;
            let monitor = state
                .monitors
                .iter()
                .find(|m| m.connector == keep)
                .with_context(|| format!("GNOME lists no monitor {keep}"))?;
            let logical = state
                .layout
                .logical
                .iter()
                .find(|l| l.monitors.iter().any(|(c, _)| c == keep))
                .with_context(|| format!("{keep} is not on"))?;
            let side = logical.transform % 2 == 1;
            let modes: Vec<Mode<String>> = monitor
                .modes
                .iter()
                .map(|m| {
                    let (w, h) = (m.width.max(0) as u32, m.height.max(0) as u32);
                    let (width, height) = if side { (h, w) } else { (w, h) };
                    Mode {
                        id: m.id.clone(),
                        width,
                        height,
                    }
                })
                .collect();
            let current = monitor.mode.clone().context("GNOME says no mode for it")?;
            let now = modes
                .iter()
                .find(|m| m.id == current)
                .map(|m| (m.width, m.height))
                .context("GNOME's current mode is not among its modes")?;
            let mode = match nearest_mode(&modes, now, viewer) {
                Ok(mode) => mode,
                Err(why) => return Ok(Err(why)),
            };
            let before = original.unwrap_or_else(|| state.layout.clone());
            let mut after = state.layout.clone();
            for l in &mut after.logical {
                for (connector, id) in &mut l.monitors {
                    if connector == keep {
                        *id = mode.id.clone();
                    }
                }
            }
            let guard = Some(Guard::arm(&Undo::Gnome(before.clone()))?);
            let off = Off {
                undo: Undo::Gnome(before),
                guard,
            };
            gnome_apply(&after)?;
            Ok(Ok((off, (mode.width, mode.height))))
        }
        Desktop::Wlroots | Desktop::Other => {
            bail!("this desktop's monitors keep their own modes here")
        }
    }
}

/// The output the desktop calls its primary monitor, by connector name:
/// KDE's output of priority 1, GNOME's primary logical monitor. `None`
/// where the desktop has no such idea (Sway, Hyprland) or would not say;
/// the first monitor in screen order then counts as the main one.
pub fn primary_output(desktop: Desktop) -> Option<String> {
    match desktop {
        Desktop::Kde => {
            let all: serde_json::Value =
                serde_json::from_str(&run(&words(&["kscreen-doctor", "-j"])).ok()?).ok()?;
            all.get("outputs")?.as_array()?.iter().find_map(|output| {
                let on = output.get("enabled").and_then(|e| e.as_bool()) == Some(true);
                let first = output.get("priority").and_then(|p| p.as_u64()) == Some(1);
                (on && first)
                    .then(|| output.get("name")?.as_str().map(str::to_owned))
                    .flatten()
            })
        }
        Desktop::Gnome => gnome_state()
            .ok()?
            .layout
            .logical
            .into_iter()
            .find(|l| l.primary)?
            .monitors
            .into_iter()
            .next()
            .map(|(connector, _)| connector),
        Desktop::Wlroots | Desktop::Other => None,
    }
}

/// One `kscreen-doctor` command that gives each output that is on the
/// priority it has now (1 is the primary), or `None` when KDE says none.
fn kde_priorities() -> Option<Vec<String>> {
    let all: serde_json::Value =
        serde_json::from_str(&run(&words(&["kscreen-doctor", "-j"])).ok()?).ok()?;
    let mut command = vec!["kscreen-doctor".to_owned()];
    for output in all.get("outputs")?.as_array()? {
        let on = output.get("enabled").and_then(|e| e.as_bool()) == Some(true);
        let name = output.get("name").and_then(|n| n.as_str());
        let priority = output.get("priority").and_then(|p| p.as_u64());
        if let (true, Some(name), Some(priority)) = (on, name, priority)
            && !made_here(name)
        {
            command.push(format!("output.{name}.priority.{priority}"));
        }
    }
    (command.len() > 1).then_some(command)
}

/// Turns off every output that is on but `keep`, until what it returns is
/// dropped. Outputs made for viewers stay on.
fn others_off(desktop: Desktop, keep: &str) -> anyhow::Result<Off> {
    let others: Vec<String> = outputs_on(desktop)?
        .into_iter()
        .filter(|name| {
            name != keep
                && !made_here(name)
                && !(desktop == Desktop::Gnome && made_by_gnome(name))
                // Another device's second screen is its own.
                && !super::made::ids().contains(name)
        })
        .collect();
    if others.is_empty() {
        return Err(anyhow::Error::new(NothingElse).context(
            "the screen made for the viewer is the only one on, so there is no monitor to blank",
        ));
    }
    // The way back is in the watcher's hands before anything goes off.
    let each = |off: &dyn Fn(&str) -> Vec<String>,
                on: &dyn Fn(&str) -> Vec<String>,
                then: Option<Vec<String>>| {
        let mut back: Vec<Vec<String>> = others.iter().map(|o| on(o)).collect();
        back.extend(then);
        let undo = Undo::Commands(back);
        let guard =
            Some(Guard::arm(&undo).context(super::one::Why(super::one::SAFETY_NET.to_owned()))?);
        let mut failed = None;
        for output in &others {
            if let Err(e) = run(&off(output)) {
                failed.get_or_insert(e);
            }
        }
        anyhow::Ok((Off { undo, guard }, failed))
    };
    let (off, failed) = match desktop {
        Desktop::Kde => each(
            &|o| vec!["kscreen-doctor".to_owned(), format!("output.{o}.disable")],
            &|o| vec!["kscreen-doctor".to_owned(), format!("output.{o}.enable")],
            // KWin numbers outputs in the order they come back on, which
            // would swap the others' order (the primary aside): each gets
            // its own number back.
            kde_priorities(),
        )?,
        Desktop::Gnome => {
            let before = gnome_state()?.layout;
            let mut only = before.clone();
            // The screen kept: for the privacy screen the made one,
            // whatever GNOME named it.
            only.logical.retain(|l| {
                l.monitors
                    .iter()
                    .any(|(c, _)| c == keep || (made_by_gnome(keep) && made_by_gnome(c)))
            });
            if only.logical.is_empty() {
                return Err(anyhow::anyhow!("GNOME lists no screen {keep} to keep on")
                    .context(super::one::Why(GONE.to_owned())));
            }
            // The made screen alone, at the desktop's corner.
            let (x, y) = (only.logical[0].x, only.logical[0].y);
            for (i, logical) in only.logical.iter_mut().enumerate() {
                (logical.x, logical.y) = (logical.x - x, logical.y - y);
                logical.primary = i == 0;
            }
            // A host that dies takes its made screen with it, so the
            // watcher's layout is the computer's own monitors alone. While
            // the host lives, ending the privacy screen keeps the made one.
            let mut own = before.clone();
            own.logical
                .retain(|l| !l.monitors.iter().any(|(c, _)| made_by_gnome(c)));
            let guard = Some(
                Guard::arm(&Undo::Gnome(own))
                    .context(super::one::Why(super::one::SAFETY_NET.to_owned()))?,
            );
            let undo = Undo::Gnome(before);
            (Off { undo, guard }, gnome_apply(&only).err())
        }
        Desktop::Wlroots => {
            let kind = tiling().context("this desktop has no command that turns a monitor off")?;
            // A monitor that is off keeps its windows on these desktops, out
            // of the viewer's reach: its workspaces move to the made screen
            // first, and back afterwards.
            let Spaces {
                all: spaces,
                visible,
                focused,
            } = workspaces(kind, &others)?;
            let mut forth = Vec::new();
            let mut back: Vec<Vec<String>> = others.iter().map(|o| power(kind, o, true)).collect();
            for (space, output) in &spaces {
                forth.push(move_workspace(kind, space, keep));
                back.push(move_workspace(kind, space, output));
            }
            forth.extend(others.iter().map(|o| power(kind, o, false)));
            // Each monitor comes back showing what it showed, and the
            // workspace that had the focus has it again.
            back.extend(visible.iter().map(|space| focus_workspace(kind, space)));
            if let Some(space) = &focused {
                forth.push(focus_workspace(kind, space));
                back.push(focus_workspace(kind, space));
            }
            let undo = Undo::Commands(back);
            let guard = Some(
                Guard::arm(&undo).context(super::one::Why(super::one::SAFETY_NET.to_owned()))?,
            );
            let mut failed = None;
            for command in &forth {
                if let Err(e) = run(command) {
                    failed.get_or_insert(e);
                }
            }
            (Off { undo, guard }, failed)
        }
        Desktop::Other => bail!("this desktop has no command that turns a monitor off"),
    };
    if let Some(e) = failed {
        // Whatever did go off comes back on, as `off` is dropped.
        return Err(e.context("the desktop would not turn its monitors off"));
    }
    tracing::info!(
        "{} turned off",
        pace_protocol::text::count(others.len(), "monitor")
    );
    Ok(off)
}

/// Which ways a made screen can join this desktop: as its main screen, and
/// beside its monitors.
pub fn join_offers(desktop: Desktop) -> (Offer, Offer) {
    let main = match desktop {
        Desktop::Kde if installed("kscreen-doctor") => Offer::Yes,
        Desktop::Kde => Offer::No(
            "KDE's kscreen-doctor, which orders its screens, is not installed on it".to_owned(),
        ),
        Desktop::Gnome => Offer::Yes,
        Desktop::Wlroots => {
            Offer::No("this desktop has no main screen: every screen is equal".to_owned())
        }
        Desktop::Other => Offer::No("this desktop has no way to choose a main screen".to_owned()),
    };
    (main, Offer::Yes)
}

/// A made screen as the desktop's main one, until dropped.
pub struct MainOutput {
    undo: Undo,
    guard: Option<Guard>,
}

impl Drop for MainOutput {
    fn drop(&mut self) {
        match self.undo.run() {
            Ok(()) => {
                if let Some(guard) = self.guard.take() {
                    guard.disarm();
                }
            }
            // The watcher still holds the way back.
            Err(e) => tracing::warn!("could not put the main screen back: {e:#}"),
        }
    }
}

/// Makes `output` the desktop's main screen: KDE's first in priority,
/// GNOME's primary monitor.
pub fn make_main(desktop: Desktop, output: &str) -> anyhow::Result<MainOutput> {
    match desktop {
        Desktop::Kde => {
            let json: serde_json::Value =
                serde_json::from_str(&run(&words(&["kscreen-doctor", "-j"]))?)?;
            let mut own: Vec<(u64, String)> = json
                .get("outputs")
                .and_then(|l| l.as_array())
                .context("no list of outputs")?
                .iter()
                .filter(|o| o.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true))
                .filter_map(|o| {
                    let name = o.get("name")?.as_str()?;
                    let priority = o.get("priority").and_then(|p| p.as_u64()).unwrap_or(99);
                    (name != output).then(|| (priority, name.to_owned()))
                })
                .collect();
            own.sort();
            // The computer's own, in their order: the made screen falls
            // behind them, and needs no line of its own when it is gone.
            let mut back = vec!["kscreen-doctor".to_owned()];
            back.extend(
                own.iter()
                    .enumerate()
                    .map(|(i, (_, name))| format!("output.{name}.priority.{}", i + 1)),
            );
            let undo = Undo::Commands(vec![back]);
            let guard = Some(Guard::arm(&undo)?);
            let held = MainOutput { undo, guard };
            run(&[
                "kscreen-doctor".to_owned(),
                format!("output.{output}.priority.1"),
            ])
            .context("KDE would not make it the main screen")?;
            Ok(held)
        }
        Desktop::Gnome => {
            let before = gnome_state()?.layout;
            let mut main = before.clone();
            let shows = |l: &GnomeLogical| {
                l.monitors
                    .iter()
                    .any(|(c, _)| c == output || made_by_gnome(c))
            };
            if !main.logical.iter().any(shows) {
                bail!("GNOME does not list the screen made for the viewer");
            }
            for logical in &mut main.logical {
                logical.primary = shows(logical);
            }
            let mut own = before.clone();
            own.logical.retain(|l| !shows(l));
            let guard = Some(Guard::arm(&Undo::Gnome(own))?);
            let held = MainOutput {
                undo: Undo::Gnome(before),
                guard,
            };
            gnome_apply(&main).context("GNOME would not make it the main screen")?;
            Ok(held)
        }
        Desktop::Wlroots | Desktop::Other => bail!("this desktop has no main screen"),
    }
}

/// Sway's or Hyprland's outputs that exist but are powered off.
fn outputs_off(kind: Tiling) -> anyhow::Result<(Vec<String>, usize)> {
    let (json, field) = match kind {
        Tiling::Sway => (
            run(&words(&["swaymsg", "-t", "get_outputs", "-r"]))?,
            "power",
        ),
        Tiling::Hyprland => (run(&words(&["hyprctl", "-j", "monitors"]))?, "dpmsStatus"),
    };
    let list: Vec<serde_json::Value> = serde_json::from_str(&json)?;
    let off = list
        .iter()
        .filter(|o| o.get(field).and_then(|p| p.as_bool()) == Some(false))
        .filter_map(|o| o.get("name")?.as_str().map(str::to_owned))
        .collect();
    Ok((off, list.len()))
}

/// Turns on every output that is asleep: someone is connecting, as if a
/// mouse had moved.
pub fn wake_outputs() {
    let Some(kind) = tiling() else { return };
    for output in outputs_off(kind).map(|(off, _)| off).unwrap_or_default() {
        if let Err(e) = run(&power(kind, &output, true)) {
            tracing::warn!("could not wake {output}: {e:#}");
        }
    }
}

/// Whether every output there is, is asleep.
pub fn outputs_asleep() -> bool {
    tiling()
        .and_then(|kind| outputs_off(kind).ok())
        .is_some_and(|(off, all)| all > 0 && off.len() == all)
}

/// The command that turns a Sway or Hyprland output on or off.
fn power(kind: Tiling, output: &str, on: bool) -> Vec<String> {
    let state = if on { "on" } else { "off" };
    match kind {
        Tiling::Sway => words(&["swaymsg", "--", "output", output, "power", state]),
        Tiling::Hyprland if hyprland_lua() => hypr_eval(format!(
            "hl.dispatch(hl.dsp.dpms({{ action = \"{state}\", monitor = {} }}))",
            lua_text(output)
        )),
        Tiling::Hyprland => words(&["hyprctl", "dispatch", "dpms", state, output]),
    }
}

/// The command that moves a workspace to an output.
fn move_workspace(kind: Tiling, space: &str, output: &str) -> Vec<String> {
    match kind {
        Tiling::Sway => vec![
            "swaymsg".to_owned(),
            "--".to_owned(),
            format!("workspace \"{space}\"; move workspace to output \"{output}\""),
        ],
        Tiling::Hyprland if hyprland_lua() => hypr_eval(format!(
            "hl.dispatch(hl.dsp.workspace.move({{ workspace = {space}, monitor = {} }}))",
            lua_text(output)
        )),
        Tiling::Hyprland => words(&[
            "hyprctl",
            "dispatch",
            "moveworkspacetomonitor",
            space,
            output,
        ]),
    }
}

fn focus_workspace(kind: Tiling, space: &str) -> Vec<String> {
    match kind {
        Tiling::Sway => vec![
            "swaymsg".to_owned(),
            "--".to_owned(),
            format!("workspace \"{space}\""),
        ],
        Tiling::Hyprland if hyprland_lua() => hypr_eval(format!(
            "hl.dispatch(hl.dsp.focus({{ workspace = {space} }}))"
        )),
        Tiling::Hyprland => words(&["hyprctl", "dispatch", "workspace", space]),
    }
}

/// Workspaces on the outputs being turned off.
struct Spaces {
    /// Each workspace with the output it is on, by the name the desktop's
    /// commands take.
    all: Vec<(String, String)>,
    /// Those showing on their outputs now.
    visible: Vec<String>,
    /// The one with the focus, wherever it is.
    focused: Option<String>,
}

/// The workspaces on `outputs`.
fn workspaces(kind: Tiling, outputs: &[String]) -> anyhow::Result<Spaces> {
    let on = |output: &str| outputs.iter().any(|o| o == output);
    let text = |v: &serde_json::Value, key: &str| v.get(key)?.as_str().map(str::to_owned);
    match kind {
        Tiling::Sway => {
            let json = run(&words(&["swaymsg", "-t", "get_workspaces", "-r"]))?;
            let list: Vec<serde_json::Value> = serde_json::from_str(&json)?;
            let focused = list
                .iter()
                .find(|w| w.get("focused").and_then(|f| f.as_bool()) == Some(true))
                .and_then(|w| text(w, "name"));
            let spaces = list
                .iter()
                .filter_map(|w| Some((text(w, "name")?, text(w, "output")?)))
                .filter(|(_, output)| on(output))
                .collect();
            let visible = list
                .iter()
                .filter(|w| w.get("visible").and_then(|v| v.as_bool()) == Some(true))
                .filter(|w| text(w, "output").is_some_and(|o| on(&o)))
                .filter_map(|w| text(w, "name"))
                .collect();
            Ok(Spaces {
                all: spaces,
                visible,
                focused,
            })
        }
        Tiling::Hyprland => {
            let json = run(&words(&["hyprctl", "-j", "workspaces"]))?;
            let list: Vec<serde_json::Value> = serde_json::from_str(&json)?;
            let active = run(&words(&["hyprctl", "-j", "activeworkspace"]))?;
            let active: serde_json::Value = serde_json::from_str(&active)?;
            let id = |w: &serde_json::Value| w.get("id")?.as_i64().map(|n| n.to_string());
            let spaces = list
                .iter()
                // Special workspaces (negative ids) belong to no monitor.
                .filter(|w| w.get("id").and_then(|n| n.as_i64()).is_some_and(|n| n > 0))
                .filter_map(|w| Some((id(w)?, text(w, "monitor")?)))
                .filter(|(_, output)| on(output))
                .collect();
            let monitors = run(&words(&["hyprctl", "-j", "monitors"]))?;
            let monitors: Vec<serde_json::Value> = serde_json::from_str(&monitors)?;
            let visible = monitors
                .iter()
                .filter(|m| text(m, "name").is_some_and(|n| on(&n)))
                .filter_map(|m| id(m.get("activeWorkspace")?))
                .collect();
            Ok(Spaces {
                all: spaces,
                visible,
                focused: id(&active),
            })
        }
    }
}

/// Puts the computer's own outputs back as they were (`were`, read before
/// a screen was made for a viewer): on, and where they stood. KWin
/// remembers a layout for each set of outputs, so a made screen that comes
/// back brings back the layout it was last seen in: monitors off (a host
/// that died with the privacy screen on leaves that behind), or moved to
/// where they stood the last time though the person has arranged them
/// since. Nothing but the privacy switch should turn a monitor off, and
/// nothing a viewer does should move one. The made screen `made` keeps
/// the place KWin remembers for it, unless that place now overlaps a
/// monitor: then it goes to the right of them all, top-aligned, as a
/// screen joined beside them is.
pub fn heal(desktop: Desktop, were: &[OutputPlace], made: Option<&str>) {
    if desktop != Desktop::Kde || were.is_empty() {
        return;
    }
    let Ok(now) = places(desktop) else {
        return;
    };
    let mut asks = Vec::new();
    for (name, x, y, ..) in were {
        match now.iter().find(|(n, ..)| n == name) {
            None => {
                tracing::info!(
                    "turning {name} back on: it went off when the viewer's screen appeared"
                );
                asks.push(format!("output.{name}.enable"));
                asks.push(format!("output.{name}.position.{x},{y}"));
            }
            Some((_, nx, ny, ..)) if (nx, ny) != (x, y) => {
                tracing::info!(
                    "putting {name} back at {x},{y}: the desktop moved it to {nx},{ny} when \
                     the viewer's screen appeared"
                );
                asks.push(format!("output.{name}.position.{x},{y}"));
            }
            Some(_) => {}
        }
    }
    let area = |(_, x, y, width, height, ..): &OutputPlace| pace_protocol::monitor::Area {
        x: *x,
        y: *y,
        width: *width,
        height: *height,
    };
    let overlap = |a: &pace_protocol::monitor::Area, b: &pace_protocol::monitor::Area| {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    };
    if let Some(made) = made
        && let Some(placed) = now.iter().find(|(n, ..)| n == made).map(area)
        && were.iter().map(area).any(|own| overlap(&own, &placed))
    {
        let own = pace_protocol::monitor::Area::bounding(were.iter().map(area));
        let (x, y) = (own.right(), own.y);
        tracing::info!("putting the viewer's screen at {x},{y}, to the right of the monitors");
        asks.push(format!("output.{made}.position.{x},{y}"));
    }
    if asks.is_empty() {
        return;
    }
    // One command, so KWin takes the layout whole.
    let mut command = vec!["kscreen-doctor".to_owned()];
    command.extend(asks);
    if let Err(e) = run(&command) {
        tracing::warn!("the monitors could not be put back as they were: {e:#}");
    }
}

/// The outputs this host made for its viewers, which are not the
/// computer's own monitors.
static MADE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Whether this host made the output `name` for a viewer.
pub fn made_here(name: &str) -> bool {
    MADE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|n| n == name)
}

/// A headless output of Sway or Hyprland, made for a viewer and removed
/// when dropped.
pub struct Headless {
    pub name: String,
    kind: Tiling,
    /// Takes the output away if the host dies first: windows could
    /// otherwise wander onto a screen nobody can see.
    guard: Option<Guard>,
}

/// The command that removes a made output.
fn unplug(kind: Tiling, name: &str) -> Vec<String> {
    match kind {
        Tiling::Sway => words(&["swaymsg", "--", "output", name, "unplug"]),
        Tiling::Hyprland => words(&["hyprctl", "output", "remove", name]),
    }
}

impl Headless {
    pub fn make(fit: Fit) -> anyhow::Result<Self> {
        let kind = tiling().context(
            "only Sway and Hyprland have a command that makes an output, and neither is running",
        )?;
        let list = || match kind {
            Tiling::Sway => outputs_named(&run(&words(&["swaymsg", "-t", "get_outputs", "-r"]))?),
            Tiling::Hyprland => outputs_named(&run(&words(&["hyprctl", "-j", "monitors", "all"]))?),
        };
        let before = list()?;
        match kind {
            Tiling::Sway => run(&words(&["swaymsg", "create_output"]))?,
            Tiling::Hyprland => run(&words(&["hyprctl", "output", "create", "headless"]))?,
        };
        let name = list()?
            .into_iter()
            .find(|name| !before.contains(name))
            .context("the desktop made no new output")?;
        MADE.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(name.clone());
        // Dropped on an error, which takes the output away again.
        let mut made = Self {
            name,
            kind,
            guard: None,
        };
        made.guard = Some(Guard::arm(&Undo::Commands(vec![unplug(kind, &made.name)]))?);
        made.resize(fit)?;
        Ok(made)
    }

    pub fn resize(&self, fit: Fit) -> anyhow::Result<()> {
        let scale = format!("{}", fit.scale as f64 / 100.0);
        match self.kind {
            // `--` because swaymsg would take `--custom` for its own option.
            Tiling::Sway => run(&[
                "swaymsg".to_owned(),
                "--".to_owned(),
                "output".to_owned(),
                self.name.clone(),
                "mode".to_owned(),
                "--custom".to_owned(),
                format!("{}x{}@60Hz", fit.width, fit.height),
                "scale".to_owned(),
                scale,
            ]),
            Tiling::Hyprland if hyprland_lua() => run(&hypr_eval(format!(
                "hl.monitor({{ output = {}, mode = \"{}x{}@60\", position = \"auto-right\", \
                 scale = {scale} }})",
                lua_text(&self.name),
                fit.width,
                fit.height
            ))),
            Tiling::Hyprland => run(&[
                "hyprctl".to_owned(),
                "keyword".to_owned(),
                "monitor".to_owned(),
                format!(
                    "{},{}x{}@60,auto-right,{scale}",
                    self.name, fit.width, fit.height
                ),
            ]),
        }
        .map(drop)
    }
}

impl Drop for Headless {
    fn drop(&mut self) {
        MADE.lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|n| n != &self.name);
        match run(&unplug(self.kind, &self.name)) {
            Ok(_) => {
                if let Some(guard) = self.guard.take() {
                    guard.disarm();
                }
            }
            // The watcher tries again as its pipe closes with this.
            Err(e) => tracing::warn!("could not remove the output made for the viewer: {e:#}"),
        }
    }
}

fn outputs_named(json: &str) -> anyhow::Result<Vec<String>> {
    let value: serde_json::Value = serde_json::from_str(json)?;
    Ok(value
        .as_array()
        .context("no list of outputs")?
        .iter()
        .filter_map(|o| o.get("name")?.as_str().map(str::to_owned))
        .collect())
}

/// GNOME's monitor layout, as `ApplyMonitorsConfig` takes it: each logical
/// monitor with the connectors it shows and the mode each is in.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GnomeLayout {
    pub logical: Vec<GnomeLogical>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GnomeLogical {
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    pub transform: u32,
    pub primary: bool,
    /// Connector and mode ID.
    pub monitors: Vec<(String, String)>,
}

/// One monitor as Mutter lists it.
pub struct GnomeMonitor {
    pub connector: String,
    /// The mode it is in, if it is on.
    pub mode: Option<String>,
    /// The scales Mutter takes for that mode.
    pub scales: Vec<f64>,
    /// Every mode it has.
    modes: Vec<GnomeMode>,
}

struct GnomeMode {
    id: String,
    width: i32,
    height: i32,
    preferred: bool,
}

/// What Mutter says of its monitors now.
pub struct GnomeState {
    serial: u32,
    pub monitors: Vec<GnomeMonitor>,
    pub layout: GnomeLayout,
    /// Whether a logical monitor's size is its mode divided by its scale
    /// (Mutter's logical layout mode) rather than the mode itself.
    scaled: bool,
}

type Spec = (String, String, String, String);
type Mode = (
    String,
    i32,
    i32,
    f64,
    f64,
    Vec<f64>,
    HashMap<String, OwnedValue>,
);
type Monitor = (Spec, Vec<Mode>, HashMap<String, OwnedValue>);
type Logical = (
    i32,
    i32,
    f64,
    u32,
    bool,
    Vec<Spec>,
    HashMap<String, OwnedValue>,
);
type State = (u32, Vec<Monitor>, Vec<Logical>, HashMap<String, OwnedValue>);

impl GnomeState {
    /// Each monitor that is on: its connector, corner, and size in the
    /// units Mutter lays the desktop out in.
    fn places(&self) -> Vec<OutputPlace> {
        let mut places = Vec::new();
        for logical in &self.layout.logical {
            let by = if self.scaled && logical.scale > 0.0 {
                logical.scale
            } else {
                1.0
            };
            for (connector, mode) in &logical.monitors {
                let found = self
                    .monitors
                    .iter()
                    .find(|m| &m.connector == connector)
                    .and_then(|m| m.modes.iter().find(|candidate| &candidate.id == mode));
                if let Some(mode) = found {
                    // Mutter's odd transforms are the quarter turns, and
                    // its modes are the monitor's own, unturned.
                    let (width, height) = if logical.transform % 2 == 1 {
                        (mode.height, mode.width)
                    } else {
                        (mode.width, mode.height)
                    };
                    places.push((
                        connector.clone(),
                        logical.x,
                        logical.y,
                        (width as f64 / by).round() as u32,
                        (height as f64 / by).round() as u32,
                        (logical.transform % 4) as u8,
                        logical.primary,
                    ));
                }
            }
        }
        places
    }
}

fn mutter(conn: &Connection) -> anyhow::Result<Proxy<'_>> {
    Ok(Proxy::new(
        conn,
        "org.gnome.Mutter.DisplayConfig",
        "/org/gnome/Mutter/DisplayConfig",
        "org.gnome.Mutter.DisplayConfig",
    )?)
}

/// Mutter's serial, its monitors and the layout they are in now.
pub fn gnome_state() -> anyhow::Result<GnomeState> {
    let conn = Connection::session().context("cannot reach the desktop session's D-Bus")?;
    read_gnome(&mutter(&conn)?)
}

fn read_gnome(proxy: &Proxy<'_>) -> anyhow::Result<GnomeState> {
    /// Mutter's `layout-mode` for sizes in logical pixels.
    const LOGICAL: u32 = 1;
    let flag = |properties: &HashMap<String, OwnedValue>, name: &str| {
        properties
            .get(name)
            .and_then(|v| bool::try_from(v).ok())
            .unwrap_or(false)
    };
    let (serial, monitors, logical, properties): State = proxy
        .call("GetCurrentState", &())
        .context("GNOME would not say how its monitors are laid out")?;
    let scaled = properties
        .get("layout-mode")
        .and_then(|v| u32::try_from(v).ok())
        .is_none_or(|mode| mode == LOGICAL);
    let monitors: Vec<GnomeMonitor> = monitors
        .into_iter()
        .map(|((connector, ..), modes, _)| {
            let list = modes
                .iter()
                .map(|mode| GnomeMode {
                    id: mode.0.clone(),
                    width: mode.1,
                    height: mode.2,
                    preferred: flag(&mode.6, "is-preferred"),
                })
                .collect();
            let current = modes.into_iter().find(|mode| flag(&mode.6, "is-current"));
            GnomeMonitor {
                connector,
                scales: current.as_ref().map(|m| m.5.clone()).unwrap_or_default(),
                mode: current.map(|m| m.0),
                modes: list,
            }
        })
        .collect();
    let mode_of = |connector: &str| {
        monitors
            .iter()
            .find(|m| m.connector == connector)
            .and_then(|m| m.mode.clone())
    };
    let logical = logical
        .into_iter()
        .map(|(x, y, scale, transform, primary, shown, _)| GnomeLogical {
            x,
            y,
            scale,
            transform,
            primary,
            monitors: shown
                .into_iter()
                .filter_map(|(connector, ..)| {
                    let mode = mode_of(&connector)?;
                    Some((connector, mode))
                })
                .collect(),
        })
        .collect();
    Ok(GnomeState {
        serial,
        monitors,
        layout: GnomeLayout { logical },
        scaled,
    })
}

/// `layout` as Mutter will take it from the monitors there are now. A
/// layout saved earlier can name a connector that has gone (the virtual
/// monitor of a session that ended, a monitor unplugged), and Mutter
/// refuses the whole of a layout that does, or one with no primary, one
/// not starting at the corner, or with a gap where the missing one was.
fn gnome_fitted(layout: &GnomeLayout, now: &GnomeState) -> GnomeLayout {
    let mut logical: Vec<GnomeLogical> = layout
        .logical
        .iter()
        .filter_map(|l| {
            let monitors: Vec<(String, String)> = l
                .monitors
                .iter()
                .filter_map(|(connector, mode)| {
                    let monitor = now.monitors.iter().find(|m| m.connector == *connector)?;
                    let mode = if monitor.modes.iter().any(|m| m.id == *mode) {
                        mode.clone()
                    } else {
                        monitor
                            .modes
                            .iter()
                            .find(|m| m.preferred)
                            .or(monitor.modes.first())?
                            .id
                            .clone()
                    };
                    Some((connector.clone(), mode))
                })
                .collect();
            (!monitors.is_empty()).then(|| GnomeLogical {
                monitors,
                ..l.clone()
            })
        })
        .collect();
    let primary = logical.iter().position(|l| l.primary).unwrap_or(0);
    for (i, l) in logical.iter_mut().enumerate() {
        l.primary = i == primary;
    }
    let extent = |l: &GnomeLogical| {
        let (connector, id) = &l.monitors[0];
        let (mut w, mut h) = now
            .monitors
            .iter()
            .find(|m| m.connector == *connector)
            .and_then(|m| m.modes.iter().find(|mode| mode.id == *id))
            .map_or((0, 0), |mode| (mode.width, mode.height));
        // Mutter's odd transforms are the quarter turns.
        if l.transform % 2 == 1 {
            (w, h) = (h, w);
        }
        if now.scaled {
            w = (w as f64 / l.scale).round() as i32;
            h = (h as f64 / l.scale).round() as i32;
        }
        (w, h)
    };
    let touching = |a: &GnomeLogical, b: &GnomeLogical| {
        let ((aw, ah), (bw, bh)) = (extent(a), extent(b));
        let across = a.x < b.x + bw && b.x < a.x + aw;
        let along = a.y < b.y + bh && b.y < a.y + ah;
        (across && (a.y + ah == b.y || b.y + bh == a.y))
            || (along && (a.x + aw == b.x || b.x + bw == a.x))
    };
    let joined = logical.len() < 2
        || logical.iter().enumerate().all(|(i, a)| {
            logical
                .iter()
                .enumerate()
                .any(|(j, b)| i != j && touching(a, b))
        });
    if joined {
        let x = logical.iter().map(|l| l.x).min().unwrap_or(0);
        let y = logical.iter().map(|l| l.y).min().unwrap_or(0);
        for l in &mut logical {
            (l.x, l.y) = (l.x - x, l.y - y);
        }
    } else {
        // What held them together is gone: side by side, left to right
        // as they were.
        logical.sort_by_key(|l| (l.x, l.y));
        let mut x = 0;
        for l in &mut logical {
            let width = extent(l).0;
            (l.x, l.y) = (x, 0);
            x += width;
        }
    }
    GnomeLayout { logical }
}

/// Lays GNOME's monitors out as `layout` says, for now (Mutter's
/// "temporary" method: nothing is written to its saved layouts), leaving
/// out what is no longer there.
pub fn gnome_apply(layout: &GnomeLayout) -> anyhow::Result<()> {
    const TEMPORARY: u32 = 1;
    let conn = Connection::session().context("cannot reach the desktop session's D-Bus")?;
    let proxy = mutter(&conn)?;
    let now = read_gnome(&proxy)?;
    let layout = gnome_fitted(layout, &now);
    if layout.logical.is_empty() {
        bail!("GNOME no longer has any of the monitors in that layout");
    }
    type Shown<'a> = (String, String, HashMap<&'a str, Value<'a>>);
    let logical: Vec<(i32, i32, f64, u32, bool, Vec<Shown<'_>>)> = layout
        .logical
        .iter()
        .map(|l| {
            (
                l.x,
                l.y,
                l.scale,
                l.transform,
                l.primary,
                l.monitors
                    .iter()
                    .map(|(connector, mode)| (connector.clone(), mode.clone(), HashMap::new()))
                    .collect(),
            )
        })
        .collect();
    let properties: HashMap<&str, Value<'_>> = HashMap::new();
    proxy
        .call::<_, _, ()>(
            "ApplyMonitorsConfig",
            &(now.serial, TEMPORARY, logical, properties),
        )
        .context("GNOME would not take the monitor layout")
}

/// Puts a layout back after the host died, once Mutter has finished with
/// what died with it.
///
/// The portal's virtual monitor goes as the host does, and Mutter then
/// lays out what is left by itself, usually lighting the monitors again.
/// A layout sent in that moment can crash GNOME Shell (Mutter 51 follows a
/// monitor with no logical monitor yet), which ends the whole session, so
/// this waits for the monitors to hold still and sends nothing if they
/// are already back.
pub fn gnome_restore(layout: &GnomeLayout) -> anyhow::Result<()> {
    const STILL: Duration = Duration::from_millis(600);
    const LONGEST: Duration = Duration::from_secs(5);
    let conn = Connection::session().context("cannot reach the desktop session's D-Bus")?;
    let proxy = mutter(&conn)?;
    let started = Instant::now();
    let (mut seen, mut since) = (None, Instant::now());
    while started.elapsed() < LONGEST {
        let now = read_gnome(&proxy)?;
        let made = now.monitors.iter().any(|m| made_by_gnome(&m.connector));
        if seen != Some(now.serial) {
            (seen, since) = (Some(now.serial), Instant::now());
        }
        if !made && since.elapsed() >= STILL {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut last = None;
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(STILL);
        }
        let now = read_gnome(&proxy)?;
        let lit: Vec<&str> = now
            .layout
            .logical
            .iter()
            .flat_map(|l| l.monitors.iter().map(|(c, _)| c.as_str()))
            .collect();
        let wanted = gnome_fitted(layout, &now);
        if wanted
            .logical
            .iter()
            .flat_map(|l| &l.monitors)
            .all(|(c, _)| lit.contains(&c.as_str()))
        {
            return Ok(());
        }
        match gnome_apply(layout) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("it was tried"))
}

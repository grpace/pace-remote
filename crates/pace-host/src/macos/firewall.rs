//! The macOS application firewall, as `socketfilterfw` reports it to any
//! user: whether it is on, blocks everything, or has a rule for this
//! program.

use std::process::Command;

/// What the firewall does with incoming connections to this program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Off: nothing is blocked.
    Off,
    /// On, and blocking every incoming connection.
    BlockAll,
    /// On, and this program may accept incoming connections.
    Allowed,
    /// On, and this program is blocked.
    Blocked,
    /// On, and this program has no rule: macOS asks the person at the
    /// first incoming connection.
    NoRule,
    /// `socketfilterfw` did not answer.
    Unknown,
}

const TOOL: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";

fn ask(arg: &str) -> Option<String> {
    Command::new(TOOL)
        .arg(arg)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// What the firewall does with this program's incoming connections now.
pub fn state() -> State {
    let Some(global) = ask("--getglobalstate") else {
        return State::Unknown;
    };
    if !global.contains("enabled") {
        return State::Off;
    }
    if ask("--getblockall").is_some_and(|s| s.contains("enabled")) {
        return State::BlockAll;
    }
    let program = std::env::current_exe().unwrap_or_default();
    let program = program.to_string_lossy();
    // `--listapps` prints each program on one line and its rule on the next.
    let apps = ask("--listapps").unwrap_or_default();
    let mut lines = apps.lines();
    while let Some(line) = lines.next() {
        if line.trim_end().ends_with(program.as_ref()) {
            return match lines.next() {
                Some(rule) if rule.contains("Allow") => State::Allowed,
                Some(_) => State::Blocked,
                None => State::NoRule,
            };
        }
    }
    State::NoRule
}

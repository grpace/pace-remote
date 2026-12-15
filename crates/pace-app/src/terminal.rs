//! Finding the system's terminal program to run a command in, such as
//! `pace ssh desk`. On Linux there is no single answer: `$TERMINAL` when
//! it is set, else the first of the common ones on the `PATH`. Windows
//! Terminal, else a console window, on Windows; Terminal on macOS.
//!
//! When the command fails (SSH turned off there, say), the window stays
//! open until a key is pressed, so its message can be read.

use std::{ffi::OsString, path::PathBuf, process::Command};

/// A terminal program, and how it is told the command to run.
#[cfg(all(unix, not(target_os = "macos")))]
const KNOWN: &[(&str, &[&str])] = &[
    ("x-terminal-emulator", &["-e"]),
    ("gnome-terminal", &["--"]),
    ("konsole", &["-e"]),
    ("xfce4-terminal", &["-x"]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("wezterm", &["start", "--"]),
    ("foot", &[]),
    ("xterm", &["-e"]),
];

/// The program named, if it is on the PATH (or is a path that exists).
/// macOS always uses Terminal, so it never looks.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn find(program: &str) -> Option<PathBuf> {
    let direct = PathBuf::from(program);
    if direct.components().count() > 1 {
        return direct.is_file().then_some(direct);
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(format!("{program}{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
}

/// A command that opens a terminal window running `words` (a program
/// and its arguments), or `None` when no terminal program was found.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn command(words: &[OsString]) -> Option<Command> {
    // Keep the window open after a failure, with the reason on screen.
    let mut wrapped: Vec<OsString> = vec![
        "sh".into(),
        "-c".into(),
        r#""$@" || { echo; printf 'Press Enter to close. '; read _; }"#.into(),
        "sh".into(),
    ];
    wrapped.extend(words.iter().cloned());

    let chosen = std::env::var("TERMINAL")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .and_then(|t| find(t.trim()).map(|p| (p, &["-e"][..])))
        .or_else(|| {
            KNOWN
                .iter()
                .find_map(|(name, flag)| find(name).map(|p| (p, *flag)))
        })?;
    let mut cmd = Command::new(chosen.0);
    cmd.args(chosen.1).args(wrapped);
    Some(cmd)
}

#[cfg(target_os = "macos")]
pub fn command(words: &[OsString]) -> Option<Command> {
    // Terminal runs a shell line; each word is quoted for it.
    let line = words
        .iter()
        .map(|w| format!("'{}'", w.to_string_lossy().replace('\'', r"'\''")))
        .collect::<Vec<_>>()
        .join(" ");
    let script = format!(
        "tell application \"Terminal\"\n  activate\n  do script \"{}\"\nend tell",
        line.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let mut cmd = Command::new("osascript");
    cmd.args(["-e", &script]);
    Some(cmd)
}

#[cfg(windows)]
pub fn command(words: &[OsString]) -> Option<Command> {
    // Windows Terminal keeps a tab open when its command fails.
    if let Some(wt) = find("wt") {
        let mut cmd = Command::new(wt);
        cmd.arg("--").args(words);
        return Some(cmd);
    }
    // A console window of its own; /k keeps it open afterwards.
    let mut cmd = Command::new("cmd");
    cmd.args(["/c", "start", "Pace Remote", "cmd", "/k"])
        .args(words);
    Some(cmd)
}

#[cfg(not(any(unix, windows)))]
pub fn command(_words: &[OsString]) -> Option<Command> {
    None
}

//! Running a program as an administrator: the system asks for approval
//! once, in its own prompt (User Account Control on Windows, macOS' dialog,
//! polkit on Linux), and the command ends when the program does.

use std::{path::Path, process::Command};

/// The exit code of a Windows prompt that was refused: Windows' own code
/// for a canceled operation.
pub const DECLINED: i32 = 1223;

/// One argument as Windows programs parse their command line, in double
/// quotes: a backslash doubles only before a quote.
#[cfg(windows)]
fn windows_argument(text: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in text.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                slashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', slashes));
                slashes = 0;
            }
        }
        if c != '\\' {
            out.push(c);
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

/// The command that runs `program` with `args` as an administrator.
///
/// On Windows it exits with the program's code, or [`DECLINED`], and what
/// the program prints is not seen. On a Mac and on Linux what it prints
/// comes back.
#[cfg(windows)]
pub fn command(program: &Path, args: &[&str]) -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // PowerShell's Start-Process is the one built-in way to ask for
    // elevation and wait. Each argument is a single-quoted PowerShell
    // string holding a double-quoted argument. Refused at the prompt,
    // Start-Process only writes an error and leaves `$p` empty, and `exit
    // $null` is a success: the refusal is caught and ends with DECLINED.
    let single = |text: &str| format!("'{}'", text.replace('\'', "''"));
    let list = args
        .iter()
        .map(|a| single(&windows_argument(a)))
        .collect::<Vec<_>>()
        .join(",");
    // Start-Process refuses an empty list.
    let list = if list.is_empty() {
        String::new()
    } else {
        format!("-ArgumentList {list} ")
    };
    let script = format!(
        "try {{ $p = Start-Process -FilePath {} {list}-Verb RunAs -Wait -PassThru -WindowStyle \
         Hidden -ErrorAction Stop }} catch {{ exit {DECLINED} }}; exit $p.ExitCode",
        single(&program.display().to_string()),
    );
    let mut cmd = Command::new("powershell");
    cmd.creation_flags(CREATE_NO_WINDOW).args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &script,
    ]);
    cmd
}

/// The command that runs `program` with `args` as an administrator,
/// through the system's own prompt. What the program prints comes back.
#[cfg(target_os = "macos")]
pub fn command(program: &Path, args: &[&str]) -> Command {
    // AppleScript's own way to ask: each word quoted for the shell, then
    // the whole line quoted for AppleScript.
    let quote = |word: &str| format!("'{}'", word.replace('\'', "'\\''"));
    let line = std::iter::once(program.display().to_string())
        .chain(args.iter().map(|a| (*a).to_owned()))
        .map(|w| quote(&w))
        .collect::<Vec<_>>()
        .join(" ");
    let script = format!(
        "do shell script \"{}\" with administrator privileges",
        line.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args(["-e", &script]);
    cmd
}

/// The command that runs `program` with `args` as an administrator,
/// through `pkexec`. What the program prints comes back.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn command(program: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("pkexec");
    cmd.arg(program).args(args);
    cmd
}

/// Whether the person turned the system's prompt down, from how
/// [`command`] ended and what it printed. What the prompt's own program
/// says then ("This incident has been reported") is not for them.
#[cfg(unix)]
pub fn declined(code: Option<i32>, stderr: &str) -> bool {
    if cfg!(target_os = "macos") {
        // AppleScript's "User canceled".
        stderr.contains("(-128)")
    } else {
        // pkexec: 126 for a dismissed dialog, 127 for no authorization.
        code == Some(126) || (code == Some(127) && stderr.contains("Not authorized"))
    }
}

//! Asking the person at a command's terminal.
//!
//! The question goes to the terminal the command was started from
//! (`/dev/tty`; the console on Windows), never to standard input or
//! output: a passphrase cannot be piped in, and a command whose output is
//! redirected still asks. A command with no terminal (a script, a
//! service, a program started by another program without one) can ask
//! nobody, and [`Terminal::open`] says so by returning `None`.
//!
//! A program that runs `pace` in a terminal of its own gets the question
//! there. It can answer only if it knows the passphrase.
//!
//! The question says what the key is wanted for, so that the person who
//! types the passphrase reads the change they are letting through.

use super::presence::{Ask, Asker, weak};
use std::io::{BufRead, BufReader, Read, Write};

/// The terminal this command was started from.
pub struct Terminal;

impl Terminal {
    /// The asker for this command, when it has a terminal.
    pub fn open() -> Option<Self> {
        streams().map(|_| Self)
    }
}

const WHY: &str = "The fleet key is what changes your fleet: who is in it. This device asks for \
                   you before the key signs, so that nothing running as you can change the fleet \
                   by itself.";

impl Asker for Terminal {
    fn ask(&self, ask: Ask) -> Option<String> {
        let (mut input, mut output) = streams()?;
        match ask {
            Ask::Open { wrong, to, .. } => {
                if wrong {
                    writeln!(output, "That isn't the passphrase.").ok()?;
                } else {
                    writeln!(output, "This device is about to {to}.").ok()?;
                }
                hidden(&mut input, &mut output, "Passphrase for the fleet key: ")
            }
            Ask::Choose {
                offered,
                weak: before,
            } => {
                // Asked again only when the one chosen was not taken, which
                // this asker has said already and does not let through.
                if let Some(why) = before {
                    writeln!(output, "{}", why.says()).ok()?;
                }
                if offered {
                    writeln!(
                        output,
                        "An admin device is offering this device the fleet key, which makes it an \
                         admin device too."
                    )
                    .ok()?;
                }
                writeln!(output, "{WHY}").ok()?;
                writeln!(
                    output,
                    "Choose a passphrase for it, of at least {} characters. It's asked for each \
                     time you change the fleet from this device.\n\
                     Save it in your password manager, or somewhere else as safe, before you go \
                     on. Nobody can recover it for you, Pace Remote included: with it lost, \
                     only the fleet's recovery code gets the fleet back.",
                    super::presence::SHORTEST
                )
                .ok()?;
                writeln!(
                    output,
                    "Leave it empty to keep the key without one. Anything running as you on \
                     this device, an AI agent included, can then change your fleet."
                )
                .ok()?;
                for _ in 0..3 {
                    let first = hidden(&mut input, &mut output, "New passphrase: ")?;
                    if first.is_empty() {
                        return Some(first);
                    }
                    if let Some(why) = weak(&first) {
                        writeln!(output, "{}", why.says()).ok()?;
                        continue;
                    }
                    let again = hidden(&mut input, &mut output, "The same again: ")?;
                    if first == again {
                        return Some(first);
                    }
                    writeln!(output, "Those two were different.").ok()?;
                }
                None
            }
        }
    }
}

/// Asks at this command's terminal with its echo off, for something that
/// must not stay on the screen or in a recording of it: a recovery code.
/// `None` when there is no terminal, or it closed without an answer.
pub fn ask_hidden(prompt: &str) -> Option<String> {
    let (mut input, mut output) = streams()?;
    hidden(&mut input, &mut output, prompt)
}

/// Writes `prompt` and reads one line with the terminal's echo off.
fn hidden(input: &mut Input, output: &mut impl Write, prompt: &str) -> Option<String> {
    write!(output, "{prompt}").ok()?;
    output.flush().ok()?;
    let quiet = input.quiet();
    let mut line = String::new();
    let read = BufReader::new(&mut *input).read_line(&mut line);
    drop(quiet);
    writeln!(output).ok()?;
    match read {
        // The terminal closed: nobody answered.
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim_end_matches(['\r', '\n']).to_owned()),
    }
}

#[cfg(unix)]
mod os {
    use std::{fs, os::fd::AsRawFd};

    pub struct Input(pub fs::File);

    /// The terminal's settings as they were, put back when dropped.
    pub struct Quiet {
        fd: i32,
        was: libc::termios,
    }

    impl Input {
        pub fn quiet(&self) -> Option<Quiet> {
            let fd = self.0.as_raw_fd();
            // SAFETY: a zeroed termios is a valid value to be filled in,
            // and `fd` is this open file's for the length of both calls.
            unsafe {
                let mut was: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(fd, &mut was) != 0 {
                    return None;
                }
                let mut now = was;
                now.c_lflag &= !(libc::ECHO | libc::ECHONL);
                libc::tcsetattr(fd, libc::TCSAFLUSH, &now);
                Some(Quiet { fd, was })
            }
        }
    }

    impl Drop for Quiet {
        fn drop(&mut self) {
            // SAFETY: the file is still open (the guard is dropped before
            // its `Input`), and `was` is what the terminal gave.
            unsafe { libc::tcsetattr(self.fd, libc::TCSAFLUSH, &self.was) };
        }
    }

    pub fn streams() -> Option<(Input, fs::File)> {
        let open = || {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/tty")
        };
        Some((Input(open().ok()?), open().ok()?))
    }
}

#[cfg(windows)]
mod os {
    use std::{fs, os::windows::io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        System::Console::{
            CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
            GetConsoleMode, SetConsoleMode,
        },
    };

    pub struct Input(pub fs::File);

    pub struct Quiet {
        handle: HANDLE,
        was: CONSOLE_MODE,
    }

    impl Input {
        pub fn quiet(&self) -> Option<Quiet> {
            let handle = HANDLE(self.0.as_raw_handle());
            let mut was = CONSOLE_MODE::default();
            // SAFETY: the console's own handle, open for both calls, and
            // an out-value of the type the call fills in.
            unsafe {
                GetConsoleMode(handle, &mut was).ok()?;
                let _ = SetConsoleMode(
                    handle,
                    (was & !ENABLE_ECHO_INPUT) | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT,
                );
            }
            Some(Quiet { handle, was })
        }
    }

    impl Drop for Quiet {
        fn drop(&mut self) {
            // SAFETY: the handle is still open (the guard is dropped
            // before its `Input`).
            let _ = unsafe { SetConsoleMode(self.handle, self.was) };
        }
    }

    pub fn streams() -> Option<(Input, fs::File)> {
        let input = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("CONIN$")
            .ok()?;
        let output = fs::OpenOptions::new().write(true).open("CONOUT$").ok()?;
        Some((Input(input), output))
    }
}

#[cfg(not(any(unix, windows)))]
mod os {
    pub struct Input(pub std::io::Empty);
    pub struct Quiet;
    impl Input {
        pub fn quiet(&self) -> Option<Quiet> {
            None
        }
    }
    pub fn streams() -> Option<(Input, std::io::Sink)> {
        None
    }
}

use os::{Input, streams};

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

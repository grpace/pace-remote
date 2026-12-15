//! What `pace` hands to its engines: `pace share`, `open`, `doctor`,
//! `update` and `activity --here` run `pace-host` or `pace-viewer`, the
//! programs beside this one, with the person's options passed through.
//! A person only ever types `pace`.

use anyhow::Context;
use std::ffi::OsString;

/// Options passed through to an engine as they were typed. `--help`
/// included: the engine's own help is shown under `pace`'s name.
#[derive(clap::Args)]
#[command(disable_help_flag = true)]
pub struct Pass {
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "OPTIONS"
    )]
    pub args: Vec<OsString>,
}

/// One run of an engine program.
pub struct Run<'a> {
    /// `pace-host` or `pace-viewer`.
    pub program: &'static str,
    /// The engine's own options that point it at this machine's folders.
    pub places: Vec<OsString>,
    /// Its subcommand, such as `["service", "install"]`.
    pub words: &'a [&'a str],
    /// What the person typed for it, such as `pace share on`.
    pub shown: &'a str,
}

impl Run<'_> {
    fn command(&self, args: impl IntoIterator<Item = OsString>) -> std::process::Command {
        let mut cmd = std::process::Command::new(pace_cli::engine_program(self.program));
        cmd.args(&self.places).args(self.words).args(args);
        // Its errors name the program the person typed.
        cmd.env("PACE_CALLED_AS", "pace");
        cmd
    }

    /// Runs it in this terminal and ends this process with its exit
    /// status.
    pub fn hand_over(self, args: Vec<OsString>) -> anyhow::Result<()> {
        let help = args
            .iter()
            .take_while(|a| *a != "--")
            .any(|a| a == "-h" || a == "--help");
        if help {
            return self.help(args);
        }
        let mut cmd = self.command(args);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Replaced by it: signals, the terminal and the exit status
            // are its own.
            let e = cmd.exec();
            Err(e).with_context(|| self.missing())
        }
        #[cfg(not(unix))]
        {
            // Ctrl+C reaches both: this one waits for the engine to stop.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let _held = runtime.block_on(async { tokio::signal::windows::ctrl_c() })?;
            let status = cmd.status().with_context(|| self.missing())?;
            std::process::exit(status.code().unwrap_or(1));
        }
    }

    /// Starts it beside this one, sharing this terminal, for one of
    /// several running at once.
    pub fn spawn(&self, args: Vec<OsString>) -> anyhow::Result<std::process::Child> {
        self.command(args).spawn().with_context(|| self.missing())
    }

    /// Runs it and waits, for one of several steps.
    pub fn step(&self, args: &[&str]) -> anyhow::Result<bool> {
        Ok(self
            .command(args.iter().map(OsString::from))
            .status()
            .with_context(|| self.missing())?
            .success())
    }

    /// The engine's help, under the name the person typed.
    fn help(self, args: Vec<OsString>) -> anyhow::Result<()> {
        let out = self
            .command(args)
            .output()
            .with_context(|| self.missing())?;
        let text = String::from_utf8_lossy(&out.stdout);
        let engine = format!("{} {}", self.program, self.words.join(" "));
        let exe = format!(
            "{}{} {}",
            self.program,
            std::env::consts::EXE_SUFFIX,
            self.words.join(" ")
        );
        let text = text.replace(&exe, self.shown).replace(&engine, self.shown);
        let (text, had_places) = without_places(&text);
        print!("{text}");
        if had_places {
            println!(
                "\nTo use another device's folders: pace --data-dir DIR {}",
                self.shown.strip_prefix("pace ").unwrap_or(self.shown)
            );
        }
        eprint!("{}", String::from_utf8_lossy(&out.stderr));
        std::process::exit(out.status.code().unwrap_or(1));
    }

    fn missing(&self) -> String {
        format!(
            "can't start {}, which `{}` runs: it belongs beside `pace`. Install Pace Remote again",
            self.program, self.shown
        )
    }
}

/// An engine's help without its `--data-dir` and `--fleet-dir`: those name
/// the engine's own folders, where `pace --data-dir` names the machine's.
/// Also says whether they were there.
fn without_places(help: &str) -> (String, bool) {
    let indent = |l: &str| l.len() - l.trim_start().len();
    let mut out = String::with_capacity(help.len());
    let mut had = false;
    let mut lines = help.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        let word = line.trim_start();
        if !(word.starts_with("--data-dir") || word.starts_with("--fleet-dir")) {
            out.push_str(line);
            continue;
        }
        had = true;
        // Its description: the lines indented past it, and the blank
        // line after them in the long form of the help.
        let mut long = false;
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() {
                if long {
                    lines.next();
                }
                break;
            }
            if indent(next) <= indent(line) {
                break;
            }
            long = true;
            lines.next();
        }
    }
    (out, had)
}

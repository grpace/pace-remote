//! `pace recover --new-code` and `pace recover`: the recovery code made, and
//! used (`pace_cli::recovery` decides each step).
//!
//! One command uses the code, whatever happened: on an admin device it
//! replaces the root key and cuts off a stolen device; anywhere else it
//! takes the fleet back. Every use makes the next code, since the one
//! typed may have been kept on the very device that was lost.
//!
//! A code is shown once, on the terminal or in a file the person names,
//! and read back from the terminal or such a file: never from the command
//! line, where other users of the machine could see it.

use anyhow::{Context, bail};
use pace_cli::{
    Paths, fleet_resolver,
    recovery::{self, Follows, Rotated},
};
use pace_network::{fleet::Roster, recovery::RecoveryCode};
use std::{
    io::{BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
};

fn ask(question: &str) -> anyhow::Result<String> {
    eprint!("{question}");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

/// [`ask`], for a recovery code or part of one: at a terminal it is not
/// shown as it is typed, so it stays off the screen, its scrollback and any
/// recording of them. Piped in, there is nothing to hide it from.
fn ask_secret(question: &str) -> anyhow::Result<String> {
    if !std::io::stdin().is_terminal() {
        return ask(question);
    }
    pace_network::keystore::ask_hidden(question)
        .map(|answer| answer.trim().to_owned())
        .context("nothing was typed: the terminal closed, or this command can't open it")
}

/// The code a person gives: from `file`, or typed at a prompt.
fn read_code(file: Option<&Path>) -> anyhow::Result<RecoveryCode> {
    let text = match file {
        Some(path) => std::fs::read_to_string(path)
            .with_context(|| format!("can't read {}", path.display()))?,
        None => ask_secret("Recovery code (not shown as you type): ")?,
    };
    Ok(RecoveryCode::parse(&text)?)
}

/// Makes a code and has the person keep it: written to `out`, a new file
/// only they can read, or shown here and its last group typed back.
/// Nothing is signed until this returns.
fn new_code(out: Option<&Path>) -> anyhow::Result<RecoveryCode> {
    let code = RecoveryCode::generate()?;
    match out {
        Some(path) => {
            pace_network::write_private(path, format!("{code}\n").as_bytes()).with_context(
                || {
                    format!(
                        "can't write the recovery code to {} (a file that exists is never written \
                     over)",
                        path.display()
                    )
                },
            )?;
            println!(
                "The recovery code is in {}, readable only by you. Move it off this \
                 computer: into a password manager, or onto paper.",
                path.display()
            );
        }
        None => {
            println!("Your fleet's recovery code. It's shown once, and kept nowhere:");
            println!();
            println!("    {code}");
            println!();
            println!(
                "Keep it somewhere safe, off your devices: in a password manager, or printed. \
                 It gets the fleet back if every admin device is lost, and cuts off one that is \
                 stolen. Anyone who has it, and a device on your tailnet, can take the fleet \
                 over."
            );
            let typed =
                ask_secret("Type its last four characters to show you have kept it (not shown): ")?;
            anyhow::ensure!(
                typed.eq_ignore_ascii_case(&code.last_group()),
                "That isn't how it ends. Nothing was changed, and that code is gone: run this \
                 again for another."
            );
        }
    }
    Ok(code)
}

/// Gives a new fleet its code (`pace create`): shown once and typed back,
/// or written to `out`. With nobody at a terminal to keep it, none is made.
pub async fn at_creation(paths: &Paths, out: Option<PathBuf>) -> anyhow::Result<()> {
    if out.is_none() && !std::io::stdin().is_terminal() {
        println!(
            "No recovery code was made: there is no terminal to show it on. Make one with \
             `pace recover --new-code`."
        );
        return Ok(());
    }
    println!();
    let code = match new_code(out.as_deref()) {
        Ok(code) => code,
        Err(e) => {
            println!("{e:#}");
            println!("The fleet has no recovery code yet: `pace recover --new-code` makes one.");
            return Ok(());
        }
    };
    recovery::set_code(paths, &code)?;
    println!("Your fleet has a recovery code.");
    Ok(())
}

/// `pace recover --new-code`: for a fleet made without one.
pub async fn recovery_code(paths: &Paths, out: Option<PathBuf>) -> anyhow::Result<()> {
    let fleet = paths.fleet()?;
    anyhow::ensure!(
        paths.holds_root_key(),
        "this device isn't an admin device of its fleet: run this on an admin device"
    );
    if fleet.roster.recovery().is_some() {
        bail!(
            "this fleet has a recovery code already, and only that code can make a new one: \
             every use of it (`pace recover`) makes the next. If an admin device could make \
             one, so could whoever stole it"
        );
    }
    // Two codes fork a fleet: each computer pins whichever reaches it
    // first and refuses the other's rosters from then on.
    if fleet.roster.members.iter().filter(|m| m.admin).count() > 1 {
        println!(
            "Other devices manage this fleet too. Make the code here only, and let it reach \
             the computers (this does that) before any of the others makes one: two codes \
             would split the fleet in two."
        );
        println!();
    }
    let code = new_code(out.as_deref())?;
    let fleet = recovery::set_code(paths, &code)?;
    println!(
        "Fleet {} has a recovery code now (list version {}).",
        fleet.id(),
        fleet.roster.version
    );
    crate::push(paths, None).await;
    Ok(())
}

fn print_members(roster: &Roster) {
    println!("{:<20} {:<16} {:<6}", "NAME", "ROLE", "ADMIN");
    for m in &roster.members {
        println!(
            "{:<20} {:<16} {:<6}",
            m.name,
            m.role(),
            if m.admin { "yes" } else { "" },
        );
    }
}

fn print_rotated(rotated: &Rotated, outcome: &recovery::Outcome) {
    println!(
        "Fleet {} is fleet {} now (the ID is the fleet key's), list version {}.",
        rotated.was,
        rotated.fleet.id(),
        rotated.fleet.roster.version
    );
    for line in &outcome.lines {
        println!("{line}");
    }
}

/// `pace recover`: the recovery code
/// used, whatever happened.
pub async fn recover(
    paths: &Paths,
    computer: Option<String>,
    code_file: Option<PathBuf>,
    name: Option<String>,
    remove: Vec<String>,
    out: Option<PathBuf>,
    yes: bool,
) -> anyhow::Result<()> {
    let code = read_code(code_file.as_deref())?;
    let target = match &computer {
        Some(computer) => Some(pace_cli::resolve(computer).await?),
        None => None,
    };
    let peers = match &target {
        Some(_) => Vec::new(),
        None => recovery::own_tailnet_peers().await,
    };
    let prepared = match recovery::prepare(
        paths,
        &code,
        computer.as_deref().zip(target.as_ref()),
        fleet_resolver(paths),
        peers,
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(e) => {
            // The app's words: what each computer said is for a person who
            // can act on it, and a used code is simply not this fleet's.
            if matches!(
                e.downcast_ref::<recovery::NotFound>(),
                Some(recovery::NotFound::NoneAnswered { .. })
            ) {
                bail!("{}", recovery::said_of_code(&e));
            }
            if e.downcast_ref::<recovery::NotFound>().is_some() {
                bail!("{e}: `pace recover <computer>`");
            }
            return Err(e);
        }
    };
    for (name, why) in &prepared.asked {
        println!("  {name}: {why}");
    }
    let roster = &prepared.found.roster;
    println!(
        "{} Every device that held the old fleet key loses its power. In the fleet now:",
        if prepared.taking_over {
            format!(
                "That's fleet {}'s code. This device takes the fleet back as its only admin \
                 device, with a new fleet key.",
                roster.fleet
            )
        } else {
            format!(
                "That's fleet {}'s code. This device replaces the fleet key and stays its only \
                 admin device.",
                roster.fleet
            )
        }
    );
    println!();
    print_members(roster);
    println!();
    // The one question: who is cut off. Using the code is what a person
    // does after losing a device, so each one that can open the computers
    // is asked about, and goes unless it is named as still theirs; this
    // device and a computer that only shares stay (`stays_unasked`).
    let mut remove = remove;
    if remove.is_empty() && !yes {
        let own = [
            paths.viewer().ok().map(|v| v.fingerprint()),
            paths.host_fingerprint().ok().flatten(),
        ];
        let asked: Vec<&str> = roster
            .members
            .iter()
            .filter(|m| {
                let here = m.keys().iter().any(|k| own.contains(&Some(*k)));
                !recovery::stays_unasked(m, here, &prepared.seen)
            })
            .map(|m| m.name.as_str())
            .collect();
        if !asked.is_empty() {
            println!(
                "These can open your computers: {}. Each one you don't name is removed, so a lost \
                 one can't open them again; you add a removed one back with a new join code.",
                asked.join(", ")
            );
            let answer =
                ask("Which do you still have? (names, separated by spaces; Enter for none): ")?;
            let kept: Vec<String> = answer.split_whitespace().map(str::to_lowercase).collect();
            for name in &kept {
                anyhow::ensure!(
                    asked.iter().any(|a| a.eq_ignore_ascii_case(name)),
                    "{name} isn't one of {}. Nothing was changed",
                    asked.join(", ")
                );
            }
            remove = asked
                .iter()
                .filter(|a| !kept.iter().any(|k| k.eq_ignore_ascii_case(a)))
                .map(|a| (*a).to_owned())
                .collect();
        }
    }
    for name in &remove {
        anyhow::ensure!(
            roster.member(name).is_some(),
            "no device is called {name}. Nothing was changed"
        );
    }
    let name = if prepared.taking_over {
        let (name, label) = pace_cli::named(name)?;
        let own = paths.viewer()?.fingerprint();
        // Before anything is set aside or signed.
        if let Some(taken) = roster.member(&name)
            && !remove.iter().any(|r| r.eq_ignore_ascii_case(&taken.name))
            && !taken.keys().contains(&own)
        {
            bail!(
                "a device is called {} already. Nothing was changed. If it is the device that was \
                 lost, take it out with `--remove {}`; otherwise give this one another name \
                 (`--name`)",
                taken.name,
                taken.name
            );
        }
        Some((name, label))
    } else {
        None
    };
    // The code just typed works once; this is the one from now on.
    println!();
    println!("Using the code replaces it.");
    let next = new_code(out.as_deref())?;
    // A key the fleet removed is never let in again: the old one is set
    // aside, and this machine takes the fleet over with a new one.
    if prepared.removed_here {
        let aside = pace_cli::leave(paths)?;
        println!(
            "This device's keys were removed from the fleet: they are set aside in {}, and it \
             takes the fleet back with new ones.",
            aside.display()
        );
    }
    let rotated = match &name {
        Some((name, label)) => recovery::take_over(
            paths,
            &code,
            &next,
            &prepared.found,
            name,
            label.as_deref(),
            &remove,
        )?,
        None => recovery::rotate(paths, &code, &next, &remove)?,
    };
    for member in &rotated.removed {
        crate::tell(paths, member).await;
    }
    // With the code just used, which the computers still hold to: one
    // that does not know this device yet takes the roster from it alone.
    let following = recovery::followed(paths, Some(&code), fleet_resolver(paths)).await?;
    let outcome = recovery::outcome(&rotated, following, prepared.taking_over);
    println!();
    print_rotated(&rotated, &outcome);
    println!();
    println!("Computers:");
    for (name, follows) in &outcome.computers {
        let word = match follows {
            Follows::Yes => "follows the new key".to_owned(),
            other => recovery::follows_words(other),
        };
        println!("  {name}: {word}");
    }
    Ok(())
}

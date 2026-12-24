//! Who is in the fleet: starting one, joining, the status, leaving, and
//! adding, renaming, removing, promoting and demoting devices.

use super::*;

pub(super) fn init(
    paths: &Paths,
    name: Option<String>,
    tailnet: Option<std::net::IpAddr>,
) -> anyhow::Result<()> {
    // The answer that keeps the new key covers the walk that follows at
    // this terminal, the recovery code (`main`'s `Create`), as it does
    // in the app.
    let fleet = pace_cli::init_for_walk(paths, name, tailnet)?;
    let name = &fleet.roster.members[0].name;
    println!(
        "Created fleet {} with this device ({name}) as its first admin.",
        fleet.id()
    );
    if let Some(standing) = paths.root_key_standing() {
        println!("{}", standing.says());
        if let Some(command) = standing.command() {
            println!("{command}");
        }
    }
    println!();
    println!(
        "Add a device: on it, `pace join` (`--share` for a computer to open), or Join a Fleet in \
         the app; here, `pace add` and type the code it shows."
    );
    Ok(())
}

/// A computer about to share with no tailnet in use is reached by nobody
/// until another way is on: the host engine turns Local Network on, and
/// says so. Never in the way of what was asked for.
fn local_network_without_tailnet(paths: &Paths) {
    let run = engine::Run {
        program: "pace-host",
        places: paths.program_args(&paths.host_key),
        words: &["settings", "without-tailnet"],
        shown: "pace share",
    };
    if let Err(e) = run.step(&[]) {
        eprintln!("Couldn't check for a way in without Tailscale: {e:#}");
    }
}

pub(super) async fn join(
    paths: &Paths,
    name: Option<String>,
    share: bool,
    host_address: Option<String>,
    listen: Option<std::net::SocketAddr>,
    timeout: u64,
) -> anyhow::Result<()> {
    let share = match (share, host_address) {
        (false, _) => None,
        (true, Some(at)) => Some(pace_cli::with_port(&at)),
        (true, None) => Some(pace_cli::own_host_address().await),
    };
    let waiting = pace_cli::wait_to_join(paths, name, share.clone(), listen).await?;
    let code = waiting.code().to_string();
    println!("{}", pace_cli::qr_text(&code)?);
    println!(
        "Waiting to join a fleet as {}{}.",
        waiting.name(),
        if share.is_some() {
            ", sharing this computer's screen"
        } else {
            ""
        }
    );
    println!();
    println!("    {code}");
    println!();
    println!(
        "On an admin device, choose Add a Device, then Enter Join Code, in Pace Remote and type \
         this code (a phone can scan the QR code), or run `pace add` and type it there. It works \
         for {}.",
        how_long(timeout)
    );
    let ran_out = std::sync::atomic::AtomicBool::new(false);
    let stop = async {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            () = tokio::time::sleep(std::time::Duration::from_secs(timeout)) => {
                ran_out.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
    };
    let joined = waiting
        .wait(stop, |news| match news {
            pace_cli::WaitNews::CodeAccepted => eprintln!("The code was accepted: joining…"),
            pace_cli::WaitNews::WrongCode { left } => eprintln!(
                "Someone typed a wrong code: {left} more {} before this one stops working.",
                if left == 1 { "try" } else { "tries" }
            ),
            news => eprintln!("Turned away: {news}"),
        })
        .await?;
    let Some(joined) = joined else {
        if ran_out.load(std::sync::atomic::Ordering::Relaxed) {
            bail!(
                "no admin device typed the code within {}, so this device stopped waiting and \
                 joined nothing. Run `pace join` again for a new code",
                how_long(timeout)
            );
        }
        bail!("stopped before joining a fleet");
    };
    println!(
        "Joined fleet {} as {} (list version {}).",
        joined.fleet.id(),
        joined.name,
        joined.fleet.roster.version
    );
    if !joined.name.eq_ignore_ascii_case(&joined.asked) {
        println!(
            "It asked for {}; the device that added it named it {}, which is its name in the \
             fleet.",
            joined.asked, joined.name
        );
    }
    if joined.shares && paths.system_service().is_some() {
        println!(
            "This computer's system service takes this fleet within a few seconds, as an \
             administrator approved, and its screen can then be opened from the fleet's devices."
        );
    } else if joined.shares {
        local_network_without_tailnet(paths);
        println!(
            "Its screen can be opened from the fleet's devices once it is shared: `pace share \
             on` shares it now and from each sign-in."
        );
    }
    if let Some(why) = &joined.key_not_kept {
        println!(
            "It was made an admin device, and couldn't keep the fleet key: {}. Make it one again \
             from an admin device (`pace admin add {}`).",
            pace_protocol::text::shown(why),
            joined.name
        );
    }
    if joined.shares && !joined.views {
        println!(
            "It joined as host only: the fleet's devices open it, and it can't open them or change \
             the fleet. An admin device can change that (`pace role {} standard`).",
            joined.name
        );
    }
    if joined.admin {
        println!(
            "This device is an admin device: it holds the fleet key, and can add and remove \
             devices and set which computers each may open. If it is lost or stolen, remove it \
             from another admin device (`pace remove`)."
        );
    }
    Ok(())
}

/// A wait in words: whole minutes, or seconds under two minutes.
fn how_long(seconds: u64) -> String {
    if seconds < 120 {
        pace_protocol::text::count(seconds, "second")
    } else {
        pace_protocol::text::count(seconds / 60, "minute")
    }
}

pub(super) fn status(paths: &Paths) -> anyhow::Result<()> {
    let Some(fleet) = paths.fleet.load()? else {
        println!(
            "Not in a fleet, so this device opens nothing and admits nobody. Create one with \
             `pace create`, or join one with `pace join`."
        );
        return Ok(());
    };
    let viewer = paths.viewer()?.fingerprint();
    let host = paths.host_fingerprint()?;
    let admin = paths.fleet.has_root_key();
    println!(
        "Fleet {}, list version {}",
        fleet.id(),
        fleet.roster.version
    );
    let mut keys = vec![viewer];
    keys.extend(host);
    if let Some(pace_network::fleet::Standing::Removed(removal)) = paths.fleet.standing(&keys)? {
        println!();
        println!("THIS DEVICE IS NO LONGER IN THIS FLEET.");
        println!(
            "{}. Its keys no longer open or share anything in that fleet: every device turns them \
             away.",
            ops_sentence(&removal.words())
        );
        if let Some(taken) = &removal.taken_over {
            // Checked through the chain from the root key held here: only
            // the recovery code makes one.
            println!(
                "The recovery code named a new fleet key, so only someone with that code did \
                    this. The fleet is {} now.",
                taken.fleet
            );
            println!();
            println!(
                "{}",
                if taken.new_code {
                    "If it wasn't you, the code is in other hands, and a new one was made in the same step: the code you have no longer takes the fleet back. Start a new fleet."
                } else {
                    "If it wasn't you, the code is in other hands too. It still takes the fleet \
                        back: `pace recover <computer>` makes this device its admin device, \
                        under another new key."
                }
            );
        } else if admin {
            println!(
                "It still holds the fleet key, which can sign any list: removing it can't take \
                 that back. If it was removed because it may be in the wrong hands, use the \
                 recovery code on an admin device (`pace recover`)."
            );
        }
        if removal.taken_over.is_none() {
            // The apps' Removed page says the same under If It Wasn't You.
            println!();
            println!(
                "If it wasn't you: only a device with the fleet key can remove one. If none of \
                 yours did, someone else has that key. `pace recover` here takes the fleet back \
                 with the recovery code and a new fleet key, and the old key stops working."
            );
        }
        println!();
        println!(
            "To come back, join as a new device: run `pace leave`, then `pace join` (with \
             `--share` to be opened too), and type its code on an admin device. Or leave the \
             fleet's files behind with `pace leave` alone."
        );
        return Ok(());
    }
    let me = fleet
        .roster
        .member_holding(&viewer)
        .or_else(|| host.and_then(|h| fleet.roster.member_with(&h)));
    println!(
        "This device: {}{}",
        me.map_or("not listed in the fleet's list", |m| m.name.as_str()),
        if fleet.host_only(Some(viewer), host) {
            ", host only: your other devices open it, and it opens none of them"
        } else if admin {
            ", admin (holds the fleet key)"
        } else {
            ""
        }
    );
    // Where this device's own key is kept, read without opening it.
    if let Some(store) = pace_network::keystore::kept_at(&paths.viewer_key) {
        println!("This device's key is kept {}.", store.says());
    }
    if let Some(standing) = paths.root_key_standing() {
        println!("{}", standing.says());
        if let Some(command) = standing.command() {
            println!("{command}");
        }
    }
    if paths.fleet.holds_replaced_key() {
        println!(
            "This device was an admin device under a fleet key that has been replaced, and no \
             longer does. The device that replaced it can hand this one the new key: `pace \
             promote` there."
        );
    }
    let way_back = pace_cli::recovery::WayBack::of(&fleet);
    match (way_back.code, fleet.roster.replaced_root()) {
        (true, Some((at, times))) => println!(
            "Recovery code: yes. Fleet key replaced {}, last on {}.",
            pace_protocol::text::count(times, "time"),
            date(at)
        ),
        (true, None) => println!("Recovery code: yes."),
        (false, _) => println!("Recovery code: none."),
    }
    if admin && way_back.none() {
        println!();
        println!(
            "NO WAY BACK: this is the only admin device, and the fleet has \
             no recovery code. If this device is lost or breaks, every computer has to be \
             added to a new fleet by hand. `pace recover --new-code` makes a code to keep in a \
             password manager or on paper; with it, any device can take the fleet back \
             (`pace recover`)."
        );
    }
    println!();
    println!(
        "{:<20} {:<9} {:<10} {:<11} ADDRESS",
        "NAME", "KIND", "ROLE", "ADDED"
    );
    for m in &fleet.roster.members {
        println!(
            "{:<20} {:<9} {:<10} {:<11} {}",
            m.name,
            m.kind(),
            m.role(),
            date(m.added),
            m.address.as_deref().unwrap_or("")
        );
    }
    if !fleet.roster.groups.is_empty() {
        println!();
        for g in &fleet.roster.groups {
            let names: Vec<String> = fleet
                .roster
                .in_group(g)
                .iter()
                .map(|m| m.name.clone())
                .collect();
            println!("Group {}: {}", g.name, names.join(", "));
        }
    }
    if !fleet.roster.removed.is_empty() {
        println!();
        println!(
            "{} refused everywhere.",
            match fleet.roster.removed.len() {
                1 => "1 removed key is".to_owned(),
                n => format!("{n} removed keys are"),
            }
        );
    }
    let runs_commands = pace_cli::host_runs_commands(paths);
    // A key that asks for its person is not theirs to take by reading
    // files: the warning is for one that signs unasked.
    let unasked = paths.root_key_standing().is_some_and(|s| s.unasked());
    if admin && unasked && host.is_some() && !runs_commands.is_empty() {
        println!();
        println!(
            "WARNING: this device holds the fleet key and has {} on. Anyone who can run commands \
             here as this user (over SSH) can read the key and take over the fleet. Manage the \
             fleet from a device that doesn't share, or keep SSH off here (`pace share`).",
            runs_commands.join(" and ")
        );
    }
    // A computer that joined before one code admitted both its keys
    // cannot view until its viewer key is added too.
    if fleet.roster.member_holding(&viewer).is_none()
        && !fleet.roster.is_removed(&viewer)
        && me.is_some()
    {
        println!();
        println!(
            "To view other devices from this one, run `pace join --share` here and type its code \
             on an admin device."
        );
    }
    Ok(())
}

/// "Studio was removed…" from "studio was removed…": a capital for the
/// start of a printed sentence, unless it starts with a name.
fn ops_sentence(text: &str) -> String {
    match text.strip_prefix("this device") {
        Some(rest) => format!("This device{rest}"),
        None => text.to_owned(),
    }
}

pub(super) fn leave(paths: &Paths) -> anyhow::Result<()> {
    let removed = {
        let mut keys = vec![paths.viewer()?.fingerprint()];
        keys.extend(paths.host_fingerprint()?);
        matches!(
            paths.fleet.standing(&keys)?,
            Some(pace_network::fleet::Standing::Removed(_))
        )
    };
    let had_root = paths.fleet.has_root_key();
    let aside = pace_cli::leave(paths)?;
    println!(
        "This device is in no fleet now. Its fleet files, device keys and audit log are set aside \
         in {}; it makes new keys the next time it needs them, and joins with those (a fleet never \
         admits a key it removed again). Its audit log starts again with the next fleet.",
        aside.display()
    );
    if had_root {
        println!(
            "That folder holds the fleet key: keep it safe, or delete it if the fleet has another \
             admin."
        );
    }
    if !removed {
        println!(
            "The fleet still lists this device: remove it on an admin device (`pace remove`) so \
             its keys stop working there too."
        );
    }
    println!(
        "To join a fleet again: `pace join` (with `--share` to be opened too). If this computer \
         shares through a service, stop it first: `pace share off`."
    );
    Ok(())
}

pub(super) async fn add(paths: &Paths, choices: pace_network::join::Choices) -> anyhow::Result<()> {
    paths.fleet()?;
    anyhow::ensure!(
        paths.holds_root_key(),
        "this device isn't an admin device of its fleet: run this on an admin device"
    );
    if choices.no_admin && !choices.replace {
        paths.root_key(&pace_cli::adding(choices.name.as_deref()))?;
    }
    // Read from the terminal (or standard input), never from the command
    // line, where other users could see it.
    eprint!("Code shown on the new device: ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let code = pace_network::join::JoinCode::parse(&line)?;

    let before = paths.fleet()?.roster;
    let added = pace_cli::add(paths, &code, &choices).await?;
    let what = if added.host.is_some() && added.viewer.is_none() {
        "as host only: your devices can open it, and it can't open them"
    } else if added.host.is_some() {
        "as a computer the fleet can open"
    } else if added.admin {
        "as an admin device: it holds the fleet key"
    } else {
        "as a viewing device"
    };
    let key = added
        .host
        .or(added.viewer)
        .map(|k| k.to_string())
        .unwrap_or_default();
    println!(
        "Added {} {what} ({key}). List version {}.",
        added.name, added.fleet.roster.version
    );
    if let (Some(_), Some(viewer)) = (added.host, added.viewer) {
        println!(
            "It views with {viewer}, which it proved it holds: it can open the fleet's computers too."
        );
    }
    if let Some(old) = &added.replaced {
        println!(
            "It replaced the {} {} had. The old ones are refused, which ends that device's \
             sessions once a computer has this list.",
            old.keys(),
            old.name
        );
    } else if choices.replace {
        println!("Nothing was replaced: no other device had that name.");
    }
    if let Some(old) = added.replaced.as_ref().and_then(|c| before.member(&c.name)) {
        tell(paths, old).await;
    }
    // The new machine already has this roster; the others are told now.
    push(paths, added.host).await;
    Ok(())
}

/// Where and how long an admin device offers the fleet key.
pub(super) struct Offer {
    pub(super) listen: Option<std::net::SocketAddr>,
    pub(super) minutes: u64,
}

/// Offers the fleet key to the device `name` and waits for it to come.
async fn offer_and_wait(paths: &Paths, name: &str, offer: Offer) -> anyhow::Result<()> {
    let open = pace_cli::offer_root_key(
        paths,
        name,
        offer.listen,
        std::time::Duration::from_secs(offer.minutes.max(1) * 60),
        Some(pace_cli::fleet_resolver(paths)),
    )
    .await?;
    println!(
        "Offering the fleet key to {name} at {}, for {}, so it becomes an admin device. Waiting \
         for it: on {name}, run `pace status --sync` (Pace Remote takes it by itself). Ctrl+C \
         stops offering; {name} then stays a viewing device only, and `pace admin add {name}` \
         offers it again.",
        open.addr(),
        pace_protocol::text::count(offer.minutes.max(1), "minute")
    );
    let stop = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let handed = open
        .wait(stop, |why| {
            eprintln!("Turned away: {}", pace_protocol::text::shown(why))
        })
        .await?;
    match handed {
        Some(handed) => {
            println!(
                "{name} took the fleet key: it is an admin device. List version {}.",
                handed.fleet.roster.version
            );
            if let Some(why) = &handed.unfinished {
                println!(
                    "But it may not hold the key: {}. `pace admin add {name}` offers it again.",
                    pace_protocol::text::shown(why)
                );
            }
        }
        None => println!(
            "{name} didn't come for the fleet key: it is a viewing device only. `pace admin add \
             {name}` offers it again."
        ),
    }
    Ok(())
}

pub(super) async fn rename(paths: &Paths, name: &str, to: &str) -> anyhow::Result<()> {
    let fleet = pace_cli::rename_member(paths, name, to)?;
    println!(
        "{name} is called {} now (list version {}).",
        to.trim(),
        fleet.roster.version
    );
    for report in pace_cli::sync_hosts(paths, None, pace_cli::fleet_resolver(paths)).await? {
        match report.result {
            Ok(_) => println!("  {}: has it", report.name),
            Err(e) => println!(
                "  {}: not reached, it hears at the next sync: {}",
                report.name,
                pace_protocol::text::shown(&format!("{e:#}"))
            ),
        }
    }
    Ok(())
}

pub(super) async fn remove(paths: &Paths, name: &str) -> anyhow::Result<()> {
    let pace_cli::Removed { member, fleet } = pace_cli::remove(paths, name)?;
    let removed = &member.name;
    let version = fleet.roster.version;
    println!(
        "Removed {removed} ({}) from the fleet's list, version {version}. A computer refuses its \
         keys and ends its open sessions once it has this list.",
        member.kind()
    );
    println!();
    tell(paths, &member).await;
    println!();
    println!("Computers:");
    if paths
        .host()
        .ok()
        .flatten()
        .is_some_and(|h| fleet.roster.member_with(&h.fingerprint()).is_some())
    {
        println!("  this computer: has it (it reads this list)");
    }
    let reports = pace_cli::sync_hosts(paths, None, pace_cli::fleet_resolver(paths)).await?;
    left_behind(paths, &fleet.id(), true)?;
    let mut behind = Vec::new();
    for report in reports {
        match report.result {
            Ok(pace_cli::Synced { host_version, .. }) if host_version >= version => {
                println!("  {}: has it (list version {host_version})", report.name)
            }
            Ok(pace_cli::Synced { host_version, .. }) => {
                println!(
                    "  {}: NOT reached: it still holds list version {host_version}",
                    report.name
                );
                behind.push(report.name);
            }
            Err(e) => {
                // How it failed can hold the computer's own closing words.
                println!(
                    "  {}: NOT reached: {}",
                    report.name,
                    pace_protocol::text::shown(&format!("{e:#}"))
                );
                behind.push(report.name);
            }
        }
    }
    println!();
    if behind.is_empty() {
        println!("Every computer in the fleet's list has the removal.");
    } else {
        println!(
            "STILL ADMITTING {removed}: {}. Until they get this list they let {removed} connect \
             as before. Run `pace status --sync` when they are online, or turn them off.",
            behind.join(", ")
        );
    }
    Ok(())
}

/// Tells a device taken out of the fleet, through its host, and says
/// how that went.
pub(super) async fn tell(paths: &Paths, old: &pace_network::fleet::Member) {
    let name = &old.name;
    let (Some(host), Some(address)) = (old.host, old.address.as_deref()) else {
        println!(
            "{name} isn't sharing, so it can't be told: it learns it was removed the next time it \
             connects to one of the fleet's computers."
        );
        return;
    };
    match pace_cli::tell_removed(paths, host, address, pace_cli::fleet_resolver(paths)).await {
        Ok(true) => println!(
            "{name} was told: it holds the fleet's signed statement of its removal, and nothing \
             else of the fleet."
        ),
        Ok(false) => println!(
            "{name} wasn't told with proof: the fleet's list has no statement of its removal yet. \
             It's turned away all the same."
        ),
        Err(e) => println!(
            "{name} wasn't told ({e:#}): it learns the next time it connects to one of the \
             fleet's computers, or one connects to it."
        ),
    }
}

pub(super) async fn promote(paths: &Paths, name: &str, offer: Offer) -> anyhow::Result<()> {
    let current = paths.fleet()?;
    let member = current
        .roster
        .member(name)
        .with_context(|| format!("no device is called {name}; see `pace status`"))?
        .clone();
    // The device takes the key on its own: the program that takes it there
    // is one that can ask its person how it is to be protected
    // (`pace_network::keystore`).
    offer_and_wait(paths, &member.name, offer).await
}

/// `pace role NAME ROLE`: gives a device its role, through the change that
/// makes it so.
pub(super) async fn role(
    paths: &Paths,
    name: &str,
    to: super::args::RoleWord,
    offer: Offer,
) -> anyhow::Result<()> {
    use super::args::RoleWord;
    let fleet = paths.fleet()?;
    let member = fleet
        .roster
        .member(name)
        .with_context(|| format!("no device is called {name}; see `pace status`"))?
        .clone();
    let name = &member.name;
    if member.role() == to.word() {
        println!("{name}'s role is {} already.", to.word());
        return Ok(());
    }
    match to {
        RoleWord::HostOnly => {
            let fleet = pace_cli::set_host_only(paths, name, true)?;
            println!(
                "{name} is host only now (list version {}). Your devices can open it. It can't \
                 open them or change your fleet, and what it has open ends once each computer has \
                 this list.",
                fleet.roster.version
            );
            push(paths, None).await;
        }
        RoleWord::Standard if member.is_host_only() => {
            open_others(paths, name).await?;
        }
        RoleWord::Standard => demote(paths, name).await?,
        RoleWord::Admin => {
            if member.is_host_only() {
                open_others(paths, name).await?;
            }
            promote(paths, name, offer).await?;
        }
    }
    Ok(())
}

/// Lets a host-only computer open the others again.
async fn open_others(paths: &Paths, name: &str) -> anyhow::Result<()> {
    let fleet = pace_cli::set_host_only(paths, name, false)?;
    println!(
        "{name} can open your other computers again (list version {}).",
        fleet.roster.version
    );
    push(paths, None).await;
    Ok(())
}

pub(super) async fn demote(paths: &Paths, name: &str) -> anyhow::Result<()> {
    let own = paths.viewer()?.fingerprint();
    let fleet = pace_cli::stop_admin(paths, name)?;
    let member = fleet.roster.member(name).map_or(name, |m| m.name.as_str());
    if fleet.roster.member(name).and_then(|m| m.viewer) == Some(own) {
        println!(
            "This device ({member}) is no longer an admin device: its copy of the fleet key is \
             deleted. List version {}.",
            fleet.roster.version
        );
    } else {
        println!(
            "{member} is no longer an admin device. List version {}. It deletes its copy of the \
             fleet key the next time it updates its list. If it may be in the wrong hands, that \
             isn't enough: use the recovery code (`pace recover --remove {member}`).",
            fleet.roster.version
        );
    }
    push(paths, None).await;
    Ok(())
}

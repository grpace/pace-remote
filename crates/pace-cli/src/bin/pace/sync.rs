//! Passing the roster on: to every host after a change, `pace sync`, and a
//! host's new key.

use super::*;

/// After a change: pass it on to every host now (but `skip`), saying how
/// it went.
pub(crate) async fn push(paths: &Paths, skip: Option<Fingerprint>) {
    if let Err(e) = sync_except(paths, skip).await {
        eprintln!("{e:#}");
    }
}

/// Exchanges rosters with every host in the fleet's list that has an address,
/// all at once. Returns how many were reached.
/// `pace status --sync`, then the fleet key brought in line with the fleet's list.
pub(super) async fn sync_and_settle(paths: &Paths) -> anyhow::Result<()> {
    sync(paths).await?;
    match pace_cli::settle_root_key(paths).await {
        Ok(Some(pace_cli::KeySettled::Taken { by })) => println!(
            "Took the fleet key from {by}: this device is an admin device. It can add and remove \
             devices and set which computers each may open. If it is lost or stolen, remove it \
             from another admin device (`pace remove`)."
        ),
        Ok(Some(pace_cli::KeySettled::Dropped)) => println!(
            "The fleet's list no longer makes this device an admin device: its copy of the fleet \
             key is deleted."
        ),
        Ok(None) => {}
        Err(e) => println!(
            "The fleet key is offered to this device, and it couldn't take it: {}",
            pace_protocol::text::shown(&format!("{e:#}"))
        ),
    }
    Ok(())
}

pub(super) async fn sync(paths: &Paths) -> anyhow::Result<usize> {
    // Signed on the newest roster the computers hold, as any change is.
    pace_cli::catch_up(paths, pace_cli::fleet_resolver(paths)).await;
    // An admin keeps its own tailnet address in the roster, so the fleet's
    // other devices find it in Tailscale's list by more than its name. It
    // is noted here when it was not known as the fleet was made, or has
    // changed.
    if let Some(ip) = pace_cli::own_tailnet_ip().await
        && let Ok(true) = pace_cli::note_own_tailnet(paths, ip)
    {
        println!("Noted this device's tailnet address ({ip}) in the fleet's list.");
    }
    sync_except(paths, None).await
}

/// What a sync found when the fleet key was replaced since this
/// device last heard (`was`, the fleet's ID before): its computers
/// answered with the fleet's list the new key signed, and this device follows
/// it. an admin  (`managed`) is told plainly, and
/// stopped: whatever it signed with the old key was taken nowhere.
pub(super) fn left_behind(paths: &Paths, was: &str, managed: bool) -> anyhow::Result<()> {
    let now = paths.fleet()?;
    if now.id() == was {
        return Ok(());
    }
    if !managed {
        println!(
            "The fleet key was replaced with its recovery code: it was fleet {was}, and is fleet \
             {} now. This device follows the new key.",
            now.id()
        );
        return Ok(());
    }
    bail!(
        "THE CHANGE WAS NOT TAKEN ANYWHERE. The fleet key was replaced with its recovery code (it \
         is fleet {} now, list version {}), and the computers answered with that list instead of \
         taking this device's. What this device signed, it signed with the old key, which counts \
         nowhere now. This device is no longer an admin device: `pace status`",
        now.id(),
        now.roster.version
    )
}

pub(super) async fn rekey(paths: &Paths, name: Option<&str>) -> anyhow::Result<()> {
    let done = pace_cli::rekey(paths, name, pace_cli::fleet_resolver(paths)).await?;
    if done.is_empty() {
        println!(
            "{} no new key waiting to be approved.",
            name.map_or_else(
                || "The computers reached have".to_owned(),
                |n| format!("{n} has")
            )
        );
        return Ok(());
    }
    for changed in &done {
        println!(
            "{}: approved its new key {}. Its old key {} stops working, and it restarts with the \
             new one in a few seconds.",
            changed.name, changed.new, changed.old
        );
    }
    if let Some(first) = done.first()
        && !first.not_told.is_empty()
    {
        println!(
            "Not reached, and still trusting the old key until they hear: {}. Run `pace status \
             --sync` when they are online.",
            first.not_told.join(", ")
        );
    }
    Ok(())
}

async fn sync_except(paths: &Paths, skip: Option<Fingerprint>) -> anyhow::Result<usize> {
    let (was, managed) = (paths.fleet()?.id(), paths.fleet.has_root_key());
    let reports = pace_cli::sync_hosts(paths, skip, pace_cli::fleet_resolver(paths)).await?;
    left_behind(paths, &was, managed)?;
    if reports.is_empty() {
        println!("No computers to sync with.");
        return Ok(0);
    }
    let mut reached = 0;
    for report in reports {
        let (name, address) = (report.name, report.address);
        match report.result {
            Ok(pace_cli::Synced {
                host_version,
                host_fleet,
                updated,
                key_change,
                ..
            }) => {
                reached += 1;
                if key_change.is_some() {
                    println!(
                        "{name} ({address}): has a new key waiting to be approved. Until it is, a \
                         copy of its old key still works: run `pace rekey {name}` on an admin \
                         device"
                    );
                }
                let ours = paths.fleet()?.id();
                if let Some(theirs) = host_fleet.filter(|id| *id != ours) {
                    println!(
                        "{name} ({address}): follows another fleet key (fleet {theirs}), so it \
                         refused this device's list. The fleet key was replaced with a recovery \
                         code, and either {name} or this device didn't follow; or the two hold \
                         different recovery codes"
                    );
                    continue;
                }
                if let Some(v) = updated {
                    println!("{name} ({address}): had a newer list; this device took version {v}");
                }
                println!("{name} ({address}): list version {host_version}");
            }
            Err(e) => println!("{name} ({address}): not synced: {e:#}"),
        }
    }
    let now = paths.fleet()?;
    println!(
        "Reached {}. This device's list: version {}.",
        pace_protocol::text::count(reached, "computer"),
        now.roster.version
    );
    Ok(reached)
}

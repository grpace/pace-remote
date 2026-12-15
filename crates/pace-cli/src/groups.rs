//! Naming devices and groups of computers.

use super::*;

/// Puts the computers `computers` in the group `group` (made when there is
/// none by that name), or takes them out (`inside` false; a group left
/// with no computers is gone). An admin device's change like any other:
/// signed by the root key, which asks for its person, once. `None` when it
/// changed nothing, and nothing was signed.
pub fn set_in_group(
    paths: &Paths,
    group: &str,
    computers: &[&str],
    inside: bool,
) -> anyhow::Result<Option<Fleet>> {
    let to = format!("change the computers in the group {group}");
    let change = |roster: &mut Roster| -> anyhow::Result<bool> {
        let mut changed = false;
        for computer in computers {
            changed |= roster.set_in_group(group, computer, inside)?;
        }
        Ok(changed)
    };
    // Checked, and said, before the root key asks for anyone.
    if !change(&mut paths.fleet()?.roster.clone())? {
        return Ok(None);
    }
    Ok(Some(resign(paths, &to, |r| change(r).map(|_| ()))?))
}

/// Gives the member `name` the name `to`, keeping its keys, its groups and
/// where it is reached. The roster still has to reach the fleet
/// ([`sync_hosts`]).
/// `to` is what the person typed ("Family PC"): the member's name is made
/// from it (family-pc) and it keeps the words as typed to show.
pub fn rename_member(paths: &Paths, name: &str, to: &str) -> anyhow::Result<Fleet> {
    let (to, label) = crate::named(Some(to.to_owned()))?;
    let fleet = paths.fleet()?;
    // Said before the root key asks for anyone.
    fleet.roster.clone().rename(name, &to, label.as_deref())?;
    let what = format!("rename {name} to {to} in your fleet");
    let fleet = resign(paths, &what, |r| {
        r.rename(name, &to, label.as_deref())?;
        Ok(())
    })?;
    // What this device set for reaching it goes with it.
    crate::resolve::renamed_set_address(paths, &fleet, name, &to);
    Ok(fleet)
}

/// Gives the group `name` the name `to`.
pub fn rename_group(paths: &Paths, name: &str, to: &str) -> anyhow::Result<Fleet> {
    let fleet = paths.fleet()?;
    // Said before the root key asks for anyone.
    fleet.roster.clone().rename_group(name, to)?;
    let what = format!("rename the group {name} to {to}");
    resign(paths, &what, |r| Ok(r.rename_group(name, to)?))
}

/// Deletes the group `name`; its computers stay in the fleet.
pub fn delete_group(paths: &Paths, name: &str) -> anyhow::Result<Fleet> {
    let fleet = paths.fleet()?;
    anyhow::ensure!(
        fleet.roster.group(name).is_some(),
        "no group is called {name}; `pace group` lists them"
    );
    resign(paths, &format!("delete the group {name}"), |r| {
        r.delete_group(name);
        Ok(())
    })
}

/// The computers of the group `name`, by name, for opening them all.
pub fn group_computers(fleet: &Fleet, name: &str) -> anyhow::Result<(String, Vec<Member>)> {
    let group = fleet.roster.group(name).with_context(|| {
        let known: Vec<&str> = fleet
            .roster
            .groups
            .iter()
            .map(|g| g.name.as_str())
            .collect();
        if known.is_empty() {
            format!("no group is called {name}: your fleet has no groups yet")
        } else {
            format!(
                "no group is called {name}; your groups: {}",
                known.join(", ")
            )
        }
    })?;
    Ok((
        group.name.clone(),
        fleet.roster.in_group(group).into_iter().cloned().collect(),
    ))
}

//! Starting a fleet on this device, and leaving one.

use super::*;

/// Sets this device's fleet aside: its directory is renamed beside itself
/// (`fleet-left-<fleet id>-<date>`), so the machine is in no fleet and can
/// join one again, and nothing is deleted. Its device keys (the viewing
/// key, and the host key if it has one) go into that folder too, so the
/// machine comes back with new ones: a fleet never admits a key it removed
/// again. So does the host's record of that fleet (`set_record_aside`).
/// Returns where it went.
pub fn leave(paths: &Paths) -> anyhow::Result<PathBuf> {
    let dir = paths.fleet.path().to_path_buf();
    let fleet = paths.fleet.load()?;
    let id = fleet.as_ref().map_or_else(String::new, Fleet::id);
    anyhow::ensure!(
        fleet.is_some(),
        "this device isn't in a fleet: there is nothing to leave"
    );
    // This device's ssh_config stops including the fleet's computers.
    if let Err(e) = ssh_setup::remove(paths) {
        tracing::warn!("could not take the fleet out of your ssh_config: {e:#}");
    }
    let parent = dir.parent().unwrap_or(Path::new("."));
    let stem = dir
        .file_name()
        .map_or_else(|| "fleet".into(), |n| n.to_string_lossy().into_owned());
    let mut aside = parent.join(format!("{stem}-left-{id}-{}", date(now_secs())));
    let mut n = 2;
    while aside.exists() {
        aside = parent.join(format!("{stem}-left-{id}-{}-{n}", date(now_secs())));
        n += 1;
    }
    std::fs::rename(&dir, &aside).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied && paths.system_service().is_some() {
            anyhow::anyhow!(
                "this computer's fleet is kept by its system service: run `pace share off` from \
                 an administrator's prompt, then leave"
            )
        } else {
            anyhow::Error::new(e).context(format!("can't move {} aside", dir.display()))
        }
    })?;
    for (key, kept) in [
        (&paths.viewer_key, "viewer-device-key.pem"),
        (&paths.host_key, "host-device-key.pem"),
    ] {
        // Its file, or the note of where it is kept: the key itself
        // stays in its store, for whoever is asked for it again.
        pace_network::keystore::move_to(key, &aside.join(kept))
            .with_context(|| format!("can't move {} aside", key.display()))?;
    }
    set_record_aside(paths, &aside)?;
    // What its computers' screens showed is deleted, not set aside.
    crate::pictures::Pictures::of(paths)
        .clear()
        .context("this device left the fleet, but the last pictures of its computers are still in its data folder")?;
    Ok(aside)
}

/// Moves this computer's record of the fleet it left into `aside`, beside
/// the key that signed it: its audit log (`host-audit.jsonl`, with any
/// earlier copy a system service left beside it) and the copies of the
/// other computers' logs it kept as their witness (`host-witness`).
///
/// Every line of a host's log must carry the signature of the key the
/// fleet gives that host, and nothing the next fleet signs names the key
/// set aside: left in place, the old lines would read as a log written
/// over. So the log is the record of one key in one fleet, and the next
/// join starts a new one at entry 1 (docs/security.md, "The Audit Log").
fn set_record_aside(paths: &Paths, aside: &Path) -> anyhow::Result<()> {
    let Some(host) = paths.host_key.parent() else {
        return Ok(());
    };
    let dir = pace_network::machine::service_dir(host);
    let Ok(names) = std::fs::read_dir(&dir) else {
        return Ok(());
    };
    for entry in names.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != pace_network::witness::STORE && !name.starts_with(pace_network::witness::LOG) {
            continue;
        }
        let from = entry.path();
        std::fs::rename(&from, aside.join(format!("host-{name}")))
            .with_context(|| format!("can't move {} aside", from.display()))?;
    }
    Ok(())
}

/// Creates a fleet with this device as its first admin, noting its tailnet
/// address when it has one. Returns it.
pub fn init(paths: &Paths, name: Option<String>) -> anyhow::Result<Fleet> {
    init_at(paths, name, None)
}

/// [`init`], with this device's tailnet address.
pub fn init_at(
    paths: &Paths,
    name: Option<String>,
    tailnet: Option<std::net::IpAddr>,
) -> anyhow::Result<Fleet> {
    init_keeping(paths, name, tailnet).map(|(fleet, _)| fleet)
}

/// [`init_at`] for a person walking through Create a Fleet: the one answer
/// they gave covers the walk's other steps (signing this computer in, the
/// recovery code, its own service's key), until [`end_create_walk`]. A
/// phone's store asks for itself, so nothing is held there.
pub fn init_for_walk(
    paths: &Paths,
    name: Option<String>,
    tailnet: Option<std::net::IpAddr>,
) -> anyhow::Result<Fleet> {
    let (fleet, root) = init_keeping(paths, name, tailnet)?;
    if paths.root_store.is_none() {
        pace_network::keystore::hold_for_walk(root.pkcs8())?;
    }
    Ok(fleet)
}

/// Whether this failure is the person's own Cancel at the question about
/// the fleet key: nothing went wrong, and nothing was made.
pub fn was_declined(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<pace_network::keystore::KeyError>(),
            Some(pace_network::keystore::KeyError::Declined(_))
        ) || matches!(
            cause.downcast_ref::<pace_network::fleet::FleetError>(),
            Some(pace_network::fleet::FleetError::Key(
                pace_network::keystore::KeyError::Declined(_)
            ))
        )
    })
}

/// The walk of creating a fleet is over: the fleet key asks for its person
/// again.
pub fn end_create_walk() {
    pace_network::keystore::let_go();
}

fn init_keeping(
    paths: &Paths,
    name: Option<String>,
    tailnet: Option<std::net::IpAddr>,
) -> anyhow::Result<(Fleet, RootKey)> {
    if let Some(fleet) = paths.fleet.load()? {
        bail!("this device is already in fleet {}", fleet.id());
    }
    let (name, label) = crate::named(name)?;
    let viewer = paths.viewer()?;
    let root = RootKey::generate()?;
    let mut roster = Roster::new();
    roster.version = 1;
    roster.enroll(&name, Role::Viewer, viewer.fingerprint(), None, now_secs())?;
    roster.set_label(&name, label.as_deref())?;
    // A system service's key is signed in when this computer is shared,
    // with an administrator's approval: it is not this account's to name.
    if paths.system_service().is_none()
        && let Some(host) = paths.host()?
    {
        roster.enroll(&name, Role::Host, host.fingerprint(), None, now_secs())?;
    }
    roster.members[0].admin = true;
    roster.members[0].tailnet = tailnet;
    // On a phone or tablet, save the root key behind biometrics/PIN BEFORE
    // writing the fleet roster to disk. Otherwise, when the system prompt
    // dismisses and the app's resume lifecycle reloads immediately, it can see
    // the roster before the encrypted key file finishes renaming and falsely
    // conclude the key is missing (closing Setup prematurely).
    if let Some(store) = &paths.root_store {
        store.0.save(root.pkcs8())?;
        let fleet = match paths.fleet.create(&root.public(), &root.sign(&roster)?) {
            Ok(fleet) => fleet,
            Err(e) => {
                store.0.delete();
                return Err(e.into());
            }
        };
        if let Err(e) = paths.fleet.note_kept_root(&fleet.root) {
            store.0.delete();
            let _ = std::fs::remove_dir_all(paths.fleet.path());
            return Err(e.into());
        }
        return Ok((fleet, root));
    }
    // Asked first: a person who cancels here has made no fleet.
    paths.fleet.prepare_new_root_key()?;
    let fleet = paths.fleet.create(&root.public(), &root.sign(&roster)?)?;
    if let Err(e) = paths.save_root_key(&root) {
        // A fleet whose key could not be kept is no fleet, and nothing
        // could ever change it: take it back, so the person can try again.
        let _ = std::fs::remove_dir_all(paths.fleet.path());
        return Err(e);
    }
    Ok((fleet, root))
}

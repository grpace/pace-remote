use super::*;

/// The program the service runs: this one, where the package put it,
/// which must be root's alone.
pub fn program(exe: &Path) -> anyhow::Result<PathBuf> {
    if let Err(why) = roots_alone(exe) {
        bail!(
            "the system service runs only programs that are root's alone, and this one \
             is not ({why}). A service started from a folder another account can write \
             would hand that account the service. Install the .rpm or .deb package and \
             run this from there; an AppImage or a build folder shares the screen only \
             after you sign in"
        );
    }
    Ok(exe.to_path_buf())
}

pub fn service_account() -> anyhow::Result<(u32, u32)> {
    super::super::keeper::ids_of(ACCOUNT).with_context(|| {
        format!(
            "this computer has no account named {ACCOUNT}, which the .rpm and the .deb \
             make: install the package first"
        )
    })
}

fn systemctl(args: &[&str]) -> anyhow::Result<String> {
    run("systemctl", args)
}

fn as_owner_manager(owner: &Account, args: &[&str]) -> bool {
    let machine = format!("--machine={}@.host", owner.name);
    let mut all = vec!["--user", machine.as_str()];
    all.extend(args);
    systemctl(&all).is_ok() || as_owner_systemctl(owner, args)
}

/// `systemctl --user` run as the owner, at the socket of the owner's
/// own service manager. Root reaching into that manager from outside
/// (`--machine=`) is refused where this runs from a package's removal
/// script, which left the owner's helper running after the package
/// was gone (seen in a virtual machine); the owner's own call is not.
fn as_owner_systemctl(owner: &Account, args: &[&str]) -> bool {
    use std::os::unix::process::CommandExt;
    let runtime = format!("/run/user/{}", owner.uid);
    if !Path::new(&runtime).join("systemd/private").exists() {
        return false;
    }
    Command::new("systemctl")
        .arg("--user")
        .args(args)
        .env_clear()
        .env("HOME", &owner.home)
        .env("USER", &owner.name)
        .env("LOGNAME", &owner.name)
        .env("PATH", "/usr/bin:/bin")
        .env("XDG_RUNTIME_DIR", &runtime)
        .current_dir("/")
        .uid(owner.uid)
        .gid(owner.gid)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Stops the host the owner runs as their own service, which holds
/// the key and the port the system service takes over.
pub fn stop_owner_host(owner: &Account) -> Option<String> {
    let _ = as_owner_manager(owner, &["disable", "--now", "pace-host.service"]);
    // The unit's file goes too: left behind, it reads as a host still
    // set to start by itself.
    let mut command = as_account(owner, &["service", "uninstall", "--keep-shells"]).ok()?;
    command.env("XDG_RUNTIME_DIR", format!("/run/user/{}", owner.uid));
    owner_service_removed(owner, command)
}

pub fn running() -> bool {
    systemctl(&["is-active", SERVICE_UNIT]).is_ok_and(|s| s == "active")
}

pub fn turn_on(
    places: &Places,
    owner: &Account,
    _service_uid: u32,
    _service_gid: u32,
) -> anyhow::Result<Vec<String>> {
    let mut said = Vec::new();
    systemctl(&["cat", SERVICE_UNIT]).with_context(|| {
        format!(
            "the system service's units are not installed ({SERVICE_UNIT}): they come \
             with the .rpm and the .deb package"
        )
    })?;
    // The folder the owner's helper listens in: the owner's, so that
    // no other account can listen there first, and open to the
    // service's account alone. Made at every start of the computer.
    let conf = "/etc/tmpfiles.d/pace-remote-owner.conf";
    std::fs::write(
        conf,
        format!(
            "# Written by `pace share on --system`; removed by `pace share \
             off`.\nd {} 0750 {} {ACCOUNT} -\n",
            places.owner_dir().display(),
            owner.uid
        ),
    )
    .with_context(|| format!("cannot write {conf}"))?;
    run("systemd-tmpfiles", &["--create", conf])?;
    // The owner's helper starts with the computer, so a shell and
    // files are there before anyone has signed in to a desktop.
    let lingered = run(
        "loginctl",
        &["show-user", &owner.name, "--property=Linger", "--value"],
    )
    .is_ok_and(|v| v == "yes");
    if !lingered {
        run("loginctl", &["enable-linger", &owner.name])?;
        let _ = std::fs::write(places.state().join("linger-was-off"), "");
        said.push(format!(
            "Turned on lingering for {} (`loginctl enable-linger`), so their helper \
             starts with the computer.",
            owner.name
        ));
    }
    key_store_drop_ins()?;
    said.extend(seal_keys(places)?);
    systemctl(&["daemon-reload"])?;
    systemctl(&["--global", "enable", HELPER_UNIT])?;
    systemctl(&["enable", "--now", KEEPER_SOCKET])?;
    systemctl(&["enable", SERVICE_UNIT])?;
    systemctl(&["restart", SERVICE_UNIT])?;
    said.push(format!(
        "Turned on {SERVICE_UNIT} (the host, as the account {ACCOUNT}) and {KEEPER_SOCKET} \
         (the root helper that reads the screen and types at it, with no network). They \
         start with the computer."
    ));
    let started = as_owner_manager(owner, &["daemon-reload"])
        && as_owner_manager(owner, &["restart", HELPER_UNIT]);
    said.push(if started {
        format!(
            "Started {}'s helper ({HELPER_UNIT}, a user service): their shells, files, \
             clipboard and sound.",
            owner.name
        )
    } else {
        format!(
            "{}'s helper ({HELPER_UNIT}) starts when they next sign in, or now with \
             `systemctl --user start {HELPER_UNIT}` as them.",
            owner.name
        )
    });
    Ok(said)
}

/// The drop-in that has systemd open the sealed keys for the service.
const SEALED_DROP_IN: &str = "/etc/systemd/system/pace-host-system.service.d/sealed-key.conf";

/// The service's keys, in the order they are named in its folder.
const KEY_NAMES: [&str; 2] = ["device-key", "device-key-next"];

/// Runs `systemd-creds`, with `input` on its standard input.
fn creds(args: &[&str], input: Option<&str>) -> Result<String, String> {
    let mut child = Command::new("systemd-creds")
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run systemd-creds: {e}"))?;
    if let Some(text) = input {
        child
            .stdin
            .take()
            .expect("piped")
            .write_all(text.as_bytes())
            .map_err(|e| format!("cannot talk to systemd-creds: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("systemd-creds did not finish: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Opens a credential the TPM sealed, as root.
pub fn unseal(path: &Path, name: &str) -> Result<String, String> {
    let path = path.to_string_lossy();
    creds(&["decrypt", &format!("--name={name}"), &path, "-"], None)
}

/// Seals the service's keys with the TPM, through systemd's encrypted
/// credentials: the service's account stays out of the TPM's group,
/// whose members can clear it, and systemd opens them for it at each
/// start. Each is opened again before its file is deleted. If the TPM
/// will not seal them, they stay files, and this says so.
fn seal_keys(places: &Places) -> anyhow::Result<Vec<String>> {
    if pace_network::keystore::choice() == Some("file") {
        return Ok(Vec::new());
    }
    if !KEY_NAMES.iter().any(|name| {
        std::fs::symlink_metadata(places.state().join("host").join(format!("{name}.pem"))).is_ok()
    }) {
        return Ok(Vec::new());
    }
    // Trying is the test: `has-tpm2` says no on a computer whose firmware
    // does not report the TPM, where sealing works.
    let uid = service_account()?.0;
    let mut files = Vec::new();
    for name in KEY_NAMES {
        let file = places.state().join("host").join(format!("{name}.pem"));
        // Read here and handed over on a pipe: root never gives a tool
        // a path in a folder the service's account can write.
        let Some(text) = plain_of(&file, uid) else {
            continue;
        };
        let sealed = places.credential(name);
        let temp = sealed.with_extension("cred.new");
        let _ = std::fs::remove_file(&temp);
        let written = creds(
            &[
                "encrypt",
                "--with-key=tpm2",
                &format!("--name={name}"),
                "-",
                &temp.to_string_lossy(),
            ],
            Some(&text),
        )
        .and_then(|_| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("cannot make it root's alone: {e}"))
        })
        .and_then(|()| unseal(&temp, name))
        .and_then(|back| {
            if back == text {
                Ok(())
            } else {
                Err("the sealed key did not read back the same".to_owned())
            }
        });
        if let Err(why) = written {
            let _ = std::fs::remove_file(&temp);
            for (_, done) in &files {
                let _ = std::fs::remove_file(done);
            }
            return Ok(vec![format!(
                "This computer's key stays a file only the service's account can read: \
                 the TPM would not seal it ({why})."
            )]);
        }
        std::fs::rename(&temp, &sealed)
            .with_context(|| format!("cannot write {}", sealed.display()))?;
        files.push((file, sealed));
    }
    let mut conf = String::from("# Written by `pace share on --system`.\n[Service]\n");
    for name in KEY_NAMES {
        let sealed = places.credential(name);
        if sealed.exists() {
            conf.push_str(&format!(
                "LoadCredentialEncrypted={name}:{}\n",
                sealed.display()
            ));
        }
    }
    let drop_in = Path::new(SEALED_DROP_IN);
    let dir = drop_in.parent().expect("a drop-in has a folder");
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    std::fs::write(drop_in, conf).with_context(|| format!("cannot write {SEALED_DROP_IN}"))?;
    for (file, _) in &files {
        std::fs::remove_file(file).with_context(|| format!("cannot delete {}", file.display()))?;
    }
    Ok(vec![
        "Sealed this computer's key with its TPM: a copy of the disk does not carry it.".to_owned(),
    ])
}

/// The drop-ins that carry the administrator's choice of key store
/// (`PACE_KEY_STORE`) to the service and the owner's helper, which
/// start with none of this process's environment.
fn key_store_files() -> [PathBuf; 2] {
    [
        format!("/etc/systemd/system/{SERVICE_UNIT}.d/key-store.conf").into(),
        format!("/etc/systemd/user/{HELPER_UNIT}.d/key-store.conf").into(),
    ]
}

fn key_store_drop_ins() -> anyhow::Result<()> {
    for file in key_store_files() {
        match pace_network::keystore::choice() {
            Some(store) => {
                let dir = file.parent().expect("a drop-in has a folder");
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("cannot create {}", dir.display()))?;
                std::fs::write(
                    &file,
                    format!(
                        "# Written by `pace share on --system`.\n[Service]\n\
                         Environment={}={store}\n",
                        pace_network::keystore::VARIABLE
                    ),
                )
                .with_context(|| format!("cannot write {}", file.display()))?;
            }
            None => remove_drop_in(&file),
        }
    }
    Ok(())
}

/// Removes a drop-in, and its folder once nothing else is in it.
fn remove_drop_in(file: &Path) {
    let _ = std::fs::remove_file(file);
    if let Some(dir) = file.parent() {
        let _ = std::fs::remove_dir(dir);
    }
}

/// Stops the service and the owner's helper, and changes nothing else.
pub fn stop(marker: Option<&Marker>) -> Vec<String> {
    let _ = systemctl(&["stop", SERVICE_UNIT]);
    let _ = systemctl(&["stop", KEEPER_SOCKET]);
    let _ = systemctl(&["stop", KEEPER_UNIT]);
    if let Some(owner) = marker.and_then(|m| account_of(m.owner_uid)) {
        let _ = as_owner_manager(&owner, &["stop", HELPER_UNIT]);
    }
    vec![format!("Stopped {SERVICE_UNIT} and {KEEPER_SOCKET}.")]
}

/// Undoes [`stop`], after a hand-back that failed.
pub fn start_again(marker: Option<&Marker>) -> anyhow::Result<()> {
    systemctl(&["start", KEEPER_SOCKET])?;
    systemctl(&["start", SERVICE_UNIT])?;
    if let Some(owner) = marker.and_then(|m| account_of(m.owner_uid)) {
        let _ = as_owner_manager(&owner, &["start", HELPER_UNIT]);
    }
    Ok(())
}

/// Turns off what [`stop`] stopped, for good.
pub fn remove(places: &Places, marker: Option<&Marker>) -> Vec<String> {
    let mut said = Vec::new();
    let _ = systemctl(&["disable", SERVICE_UNIT]);
    let _ = systemctl(&["disable", KEEPER_SOCKET]);
    let _ = systemctl(&["--global", "disable", HELPER_UNIT]);
    said.push(format!("Turned off {SERVICE_UNIT} and {KEEPER_SOCKET}."));
    if let Some(owner) = marker.and_then(|m| account_of(m.owner_uid))
        && places.state().join("linger-was-off").exists()
        && run("loginctl", &["disable-linger", &owner.name]).is_ok()
    {
        said.push(format!(
            "Turned lingering for {} off again, as it was.",
            owner.name
        ));
    }
    for file in key_store_files() {
        remove_drop_in(&file);
    }
    remove_drop_in(Path::new(SEALED_DROP_IN));
    for name in KEY_NAMES {
        let _ = std::fs::remove_file(places.credential(name));
    }
    let _ = systemctl(&["daemon-reload"]);
    let _ = std::fs::remove_file("/etc/tmpfiles.d/pace-remote-owner.conf");
    let _ = std::fs::remove_dir_all(places.owner_dir());
    said
}

//! A desktop for a Linux computer with no display server: `pace share
//! headless`.
//!
//! A server has no monitor, no display manager and often no desktop, so
//! there is no screen for a host to share. This starts one that needs no
//! graphics hardware: a virtual X server (`Xvfb`, which opens no network
//! port and draws into memory) with a desktop session on it, as a systemd
//! user service of its own.
//!
//! It then does what a desktop session does at a sign-in: it puts `DISPLAY`
//! and `XAUTHORITY` in the service manager's environment, where the host's
//! supervisor already looks for them (`crate::service`). So the host needs
//! nothing special, and a screen made for a viewer works as it does on any
//! computer with a virtual X server (`crate::display::x11`).

use anyhow::{Context, bail};
use std::{
    fs,
    io::Read,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub const UNIT: &str = "pace-desktop.service";

#[derive(Debug, clap::Args)]
pub struct HeadlessArgs {
    /// The desktop's size. A viewer that adds a screen still
    /// gets a screen of its own size.
    #[arg(long, default_value = "1920x1080", value_parser = parse_size)]
    size: (u32, u32),
    /// Install what is missing (a virtual X server, the Xfce desktop) with
    /// the system's package manager, through sudo.
    #[arg(long, conflicts_with = "off")]
    install: bool,
    /// Stop the desktop and remove it. Sharing stays on.
    #[arg(long)]
    off: bool,
    /// What the service runs: the desktop itself.
    #[arg(long, hide = true)]
    serve: bool,
}

fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let wrong = || format!("{text} is not a size: write it like 1920x1080");
    let (w, h) = text.split_once('x').ok_or_else(wrong)?;
    let (w, h): (u32, u32) = (
        w.parse().map_err(|_| wrong())?,
        h.parse().map_err(|_| wrong())?,
    );
    if !(320..=7680).contains(&w) || !(200..=4320).contains(&h) {
        return Err(format!(
            "{text} is outside what a desktop here can be: 320x200 to 7680x4320"
        ));
    }
    Ok((w, h))
}

/// A desktop session this can start, best first: the program, and the name
/// it goes by in `XDG_CURRENT_DESKTOP`.
const SESSIONS: [(&str, &str); 7] = [
    ("xfce4-session", "XFCE"),
    ("mate-session", "MATE"),
    ("lxqt-session", "LXQt"),
    ("startplasma-x11", "KDE"),
    ("openbox-session", "Openbox"),
    ("icewm-session", "IceWM"),
    ("fluxbox", "Fluxbox"),
];

/// How each package manager installs what a desktop here needs.
struct Packager {
    tool: &'static str,
    install: &'static [&'static str],
    server: &'static str,
    desktop: &'static [&'static str],
}

const PACKAGERS: [Packager; 4] = [
    Packager {
        tool: "dnf",
        install: &["install", "-y"],
        server: "xorg-x11-server-Xvfb",
        desktop: &[
            "xfce4-session",
            "xfwm4",
            "xfce4-panel",
            "xfdesktop",
            "xfce4-settings",
            "xfce4-terminal",
            "dbus-x11",
        ],
    },
    Packager {
        tool: "apt-get",
        install: &["install", "-y", "--no-install-recommends"],
        server: "xvfb",
        desktop: &["xfce4", "xfce4-terminal", "dbus-x11"],
    },
    Packager {
        tool: "pacman",
        install: &["-S", "--noconfirm", "--needed"],
        server: "xorg-server-xvfb",
        desktop: &["xfce4"],
    },
    Packager {
        tool: "zypper",
        install: &["--non-interactive", "install"],
        server: "xorg-x11-server-Xvfb",
        desktop: &[
            "xfce4-session",
            "xfwm4",
            "xfce4-panel",
            "xfdesktop",
            "xfce4-terminal",
            "dbus-1-x11",
        ],
    },
];

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            fs::metadata(dir.join(program))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

fn session_here() -> Option<(&'static str, &'static str)> {
    SESSIONS.into_iter().find(|(program, _)| on_path(program))
}

/// The packages missing here, as one package manager names them.
fn missing(packager: &Packager) -> Vec<&'static str> {
    let mut wanted = Vec::new();
    if !on_path("Xvfb") {
        wanted.push(packager.server);
    }
    if session_here().is_none() {
        wanted.extend(packager.desktop);
    }
    wanted
}

fn systemctl(args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .context("cannot run systemctl (is this a systemd system?)")?;
    if !out.status.success() {
        bail!(
            "systemctl --user {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn unit_path() -> anyhow::Result<PathBuf> {
    Ok(dirs::config_dir()
        .context("cannot find the user's configuration directory")?
        .join("systemd/user")
        .join(UNIT))
}

/// Points the headless desktop's unit at this copy of Pace Remote, when
/// it starts another (`crate::service::follow`), from its next start: a
/// desktop running now is not ended for it.
pub fn follow(here: &pace_update::appimage::Lasting) {
    let Ok(path) = unit_path() else {
        return;
    };
    let Ok(unit) = fs::read_to_string(&path) else {
        return;
    };
    let Some(line) = unit.lines().find_map(|l| l.strip_prefix("ExecStart=")) else {
        return;
    };
    let words = crate::service::unquote(line);
    let Some(split) = words
        .iter()
        .position(|w| matches!(w.as_str(), "--data-dir" | "--fleet-dir" | "headless"))
    else {
        return;
    };
    let own: Vec<String> = here
        .words()
        .iter()
        .map(|w| w.to_string_lossy().into_owned())
        .collect();
    if words[..split] == own[..] {
        return;
    }
    let now = own
        .iter()
        .chain(&words[split..])
        .map(|w| crate::service::quote(w))
        .collect::<Vec<_>>()
        .join(" ");
    let unit = unit.replacen(&format!("ExecStart={line}"), &format!("ExecStart={now}"), 1);
    if fs::write(&path, unit).is_ok() {
        let _ = systemctl(&["daemon-reload"]);
        tracing::info!("the headless desktop starts this copy of Pace Remote from now on");
    }
}

/// Whether this computer has its headless desktop set up.
pub fn installed() -> bool {
    unit_path().is_ok_and(|path| path.exists())
}

fn manager_var(name: &str) -> Option<String> {
    systemctl(&["show-environment"])
        .ok()?
        .lines()
        .find_map(|l| {
            l.strip_prefix(name)?
                .strip_prefix('=')
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        })
}

/// What already draws this computer's screen, in words, if anything does.
fn desktop_already() -> Option<String> {
    let manager = Command::new("systemctl")
        .args(["is-active", "--quiet", "display-manager.service"])
        .status()
        .is_ok_and(|status| status.success());
    if manager {
        return Some("a display manager is running".to_owned());
    }
    if installed() {
        return None;
    }
    ["WAYLAND_DISPLAY", "DISPLAY"]
        .into_iter()
        .find_map(manager_var)
        .map(|display| format!("your session has the display {display}"))
}

pub fn command(
    args: HeadlessArgs,
    data_dir_arg: Option<&Path>,
    fleet_dir_arg: Option<&Path>,
    data_dir: &Path,
) -> anyhow::Result<()> {
    pace_network::standin::named(
        "start a desktop in your own session",
        "A stand-in machine has a display of its own: `scripts/standin.sh up`.",
    )?;
    if args.serve {
        return serve(args.size);
    }
    if args.off {
        if remove() {
            println!("Stopped the headless desktop and removed it. Sharing is still on.");
        } else {
            println!("This computer has no headless desktop.");
        }
        return Ok(());
    }
    if crate::system::my_uid() == 0 {
        bail!(
            "run this without sudo, as the account whose desktop it is: it asks for sudo itself \
             if it has something to install"
        );
    }
    if let Some(marker) = crate::system::installed() {
        bail!(
            "this computer's host is a system service (installed for {}), which shows the \
             computer's own screens. For a headless desktop, remove it first: sudo pace share \
             off",
            marker.owner
        );
    }
    if let Some(what) = desktop_already() {
        bail!(
            "this computer already has a desktop ({what}), so it needs no headless one: `pace \
             share on` shares it"
        );
    }
    get_what_is_missing(args.install)?;
    let (session, _) = session_here().context("no desktop session was found after installing")?;

    let size = format!("{}x{}", args.size.0, args.size.1);
    let command = crate::service::unit_command(
        data_dir_arg,
        fleet_dir_arg,
        &["headless", "--serve", "--size", &size],
    )?;
    let path = unit_path()?;
    fs::create_dir_all(path.parent().expect("the unit path has a parent"))
        .with_context(|| format!("cannot create {}", path.display()))?;
    let unit = format!(
        "[Unit]\n\
         Description=Pace Remote desktop: a screen for a computer with no display server\n\
         StartLimitIntervalSec=0\n\
         \n\
         [Service]\n\
         ExecStart={command}\n\
         # What a session leaves in the service manager goes with it, so the\n\
         # host stops looking for this screen.\n\
         ExecStopPost=-/usr/bin/env systemctl --user unset-environment DISPLAY XAUTHORITY \
         XDG_CURRENT_DESKTOP XDG_SESSION_TYPE\n\
         Restart=always\n\
         RestartSec=2\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    );
    fs::write(&path, unit).with_context(|| format!("cannot write {}", path.display()))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", UNIT])?;
    systemctl(&["restart", UNIT])?;
    let display = wait_for_display().with_context(|| {
        format!("the desktop did not start. Its log: journalctl --user -u {UNIT}")
    })?;
    println!("Started a {size} desktop ({session}) on display {display}.");

    // A server is rarely signed in to: it has to run without anyone.
    let user = std::env::var("USER").unwrap_or_default();
    let lingers = Command::new("loginctl")
        .args(["enable-linger", &user])
        .status()
        .is_ok_and(|status| status.success());
    if !lingers {
        println!(
            "To keep it running with nobody signed in, and start it at boot:\n  sudo loginctl \
             enable-linger {user}"
        );
    }
    if crate::service::installed() {
        println!("The host already running here shares it.");
    } else {
        crate::service::command(
            crate::service::ServiceCommand::Install {
                system: false,
                owner: None,
                run_args: Vec::new(),
            },
            data_dir_arg,
            fleet_dir_arg,
            data_dir,
        )?;
    }
    println!("Remove the desktop with `pace share headless --off`.");
    Ok(())
}

/// Installs what is missing when asked to, and otherwise says how.
fn get_what_is_missing(install: bool) -> anyhow::Result<()> {
    if on_path("Xvfb") && session_here().is_some() {
        return Ok(());
    }
    let Some(packager) = PACKAGERS.iter().find(|p| on_path(p.tool)) else {
        bail!(
            "this computer needs a virtual X server (Xvfb) and a desktop (Xfce, for one), and \
             this does not know its package manager. Install those, then run this again"
        );
    };
    let packages = missing(packager);
    let typed = format!(
        "sudo {} {} {}",
        packager.tool,
        packager.install.join(" "),
        packages.join(" ")
    );
    if !install {
        bail!(
            "this computer needs a virtual X server and a desktop to share. Run this again with \
             --install to install them, or install them yourself:\n  {typed}"
        );
    }
    println!("Installing: {}", packages.join(" "));
    let status = Command::new("sudo")
        .arg(packager.tool)
        .args(packager.install)
        .args(&packages)
        .status()
        .context("cannot run sudo")?;
    if !status.success() {
        bail!("the install failed ({status}). The command was:\n  {typed}");
    }
    if !on_path("Xvfb") || session_here().is_none() {
        bail!("the install finished, but Xvfb or a desktop is still missing");
    }
    Ok(())
}

/// Waits for the service to say which display it made.
fn wait_for_display() -> anyhow::Result<String> {
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        if let Some(display) = manager_var("DISPLAY") {
            return Ok(display);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    bail!("no display after 20 seconds")
}

/// Stops the desktop and removes its service. Whether there was one.
pub fn remove() -> bool {
    let Ok(path) = unit_path() else {
        return false;
    };
    if !path.exists() {
        return false;
    }
    let _ = systemctl(&["disable", "--now", UNIT]);
    let _ = fs::remove_file(&path);
    let _ = systemctl(&["daemon-reload"]);
    true
}

/// Writes an X authority file for display `number`: one fresh cookie, which
/// only this account can read.
fn write_cookie(path: &Path, number: u32) -> anyhow::Result<()> {
    use std::io::Write;
    let mut cookie = [0u8; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut cookie))
        .context("cannot read random bytes")?;
    let mut entry = Vec::with_capacity(64);
    // Any address: the server listens on its local socket alone.
    entry.extend(0xffffu16.to_be_bytes());
    let number = number.to_string();
    for field in [
        &b""[..],
        number.as_bytes(),
        &b"MIT-MAGIC-COOKIE-1"[..],
        &cookie[..],
    ] {
        entry.extend((field.len() as u16).to_be_bytes());
        entry.extend(field);
    }
    let _ = fs::remove_file(path);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(&entry))
        .with_context(|| format!("cannot write {}", path.display()))
}

/// Starts the virtual X server on the first free display from :90.
fn start_server(size: (u32, u32), auth: &Path) -> anyhow::Result<(Child, u32)> {
    for number in 90..=130u32 {
        let socket = PathBuf::from(format!("/tmp/.X11-unix/X{number}"));
        if socket.exists() || Path::new(&format!("/tmp/.X{number}-lock")).exists() {
            continue;
        }
        write_cookie(auth, number)?;
        let mut server = Command::new("Xvfb")
            .arg(format!(":{number}"))
            .args(["-screen", "0"])
            .arg(format!("{}x{}x24", size.0, size.1))
            .arg("-auth")
            .arg(auth)
            .args(["-nolisten", "tcp", "-noreset", "+extension", "RANDR"])
            .stdout(Stdio::null())
            .spawn()
            .context("cannot start Xvfb")?;
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if server.try_wait()?.is_some() {
                break;
            }
            if socket.exists() {
                return Ok((server, number));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = server.kill();
        let _ = server.wait();
    }
    bail!("Xvfb did not start on any display from :90 to :130")
}

/// The service: the X server, the session on it, and what tells the host.
/// Everything here ends with the service, as systemd ends all of it.
fn serve(size: (u32, u32)) -> anyhow::Result<()> {
    let (program, name) = session_here().context("no desktop session is installed")?;
    let folder = dirs::runtime_dir()
        .context("this session has no runtime folder")?
        .join("pace-remote-desktop");
    fs::create_dir_all(&folder)?;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    let auth = folder.join("Xauthority");
    let (mut server, number) = start_server(size, &auth)?;
    let display = format!(":{number}");
    let start_session = || -> anyhow::Result<Child> {
        Command::new(program)
            .env("DISPLAY", &display)
            .env("XAUTHORITY", &auth)
            .env("XDG_SESSION_TYPE", "x11")
            .env("XDG_CURRENT_DESKTOP", name)
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::null())
            .spawn()
            .with_context(|| format!("cannot start {program}"))
    };
    let mut session = start_session()?;
    systemctl(&[
        "set-environment",
        &format!("DISPLAY={display}"),
        &format!("XAUTHORITY={}", auth.display()),
        "XDG_SESSION_TYPE=x11",
        &format!("XDG_CURRENT_DESKTOP={name}"),
    ])?;
    tracing::info!("a {}x{} desktop ({name}) on :{number}", size.0, size.1);
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if let Some(status) = server.try_wait()? {
            bail!("the virtual X server ended ({status})");
        }
        // Someone logged out of it: a server's desktop comes straight back.
        if let Some(status) = session.try_wait()? {
            tracing::info!("the desktop session ended ({status}): starting it again");
            std::thread::sleep(Duration::from_secs(2));
            session = start_session()?;
        }
    }
}

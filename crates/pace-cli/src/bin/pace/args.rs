//! The `pace` command line: its commands and their options.

use super::*;

#[derive(Parser)]
#[command(version = pace_update::version_line(), about = "Pace Remote from the command line: your fleet of devices, sharing this computer, and opening the others' screens and shells")]
pub(super) struct Cli {
    /// This device's Pace Remote folder, holding `fleet`, `viewer` and
    /// `host`. By default your own data folder's `pace-remote`.
    #[arg(long, global = true)]
    pub(super) data_dir: Option<PathBuf>,
    #[command(subcommand)]
    pub(super) command: Command,
}

#[derive(Subcommand)]
pub(super) enum TailnetCommand {
    /// Sign the built-in Tailscale in to your tailnet.
    ///
    /// Prints the page to open in a browser, and waits for you to finish
    /// there. With a key from your tailnet's admin console in a file,
    /// signs in with no page, for a computer nobody sits at.
    SignIn {
        /// A file holding a Tailscale auth key, read once. The key is
        /// never given on the command line.
        #[arg(long, value_name = "FILE")]
        auth_key_file: Option<PathBuf>,
    },
    /// Sign the built-in Tailscale out. It stays the same device when
    /// signed in again.
    SignOut,
    /// Delete the built-in Tailscale's identity, so the next sign-in is a
    /// new device: for one whose key your tailnet revoked.
    Forget,
    /// Choose which Tailscale this device uses: `auto` (the app when it is
    /// connected, else the built-in one once signed in), `app`, or
    /// `built-in`.
    Use {
        #[arg(value_parser = ["auto", "app", "built-in"])]
        which: String,
    },
    /// Name the control server the built-in Tailscale signs in to, for a
    /// self-hosted one (headscale): its address, or `default` for
    /// Tailscale's own.
    Control { url: String },
}

#[derive(Subcommand)]
pub(super) enum Command {
    /// Create a fleet, with this device as its first admin device.
    Create {
        /// This device's name in the fleet. By default its host name.
        #[arg(long)]
        name: Option<String>,
        /// Write the fleet's recovery code to this new file, readable only
        /// by you, instead of showing it.
        #[arg(long, value_name = "FILE")]
        recovery_out: Option<PathBuf>,
    },
    /// Join a fleet: shows a code to type on an admin device.
    ///
    /// The code (and its QR code) goes into Add in the app, or `pace add`,
    /// on an admin device; this waits until then.
    ///
    /// With `--share`, this computer joins as one the fleet can open, and
    /// views with the same code. Without it, as a device that opens the
    /// fleet's computers, which the admin device makes an admin device too
    /// unless told not to. After three wrong codes it stops; run it again
    /// for a new code.
    Join {
        /// This device's name in the fleet. By default its host name.
        #[arg(long)]
        name: Option<String>,
        /// Join as a computer the fleet's devices can open (then `pace
        /// share on` shares it from each sign-in).
        #[arg(long)]
        share: bool,
        /// Where this computer is found, with `--share`. By default its
        /// tailnet name, port 47600. For a computer opened to the
        /// internet: its public address or a name that leads there.
        #[arg(long, requires = "share", value_name = "HOST:PORT")]
        host_address: Option<String>,
        /// Address to wait on. By default this device's tailnet address
        /// (the Tailscale app's or the built-in one's), and with no
        /// tailnet its address on the local network; port 47602.
        #[arg(long)]
        listen: Option<std::net::SocketAddr>,
        /// How long to wait for an admin device to type the code, in
        /// seconds. The code stops working then.
        #[arg(
            long,
            value_name = "SECONDS",
            default_value_t = pace_cli::JOIN_CODE_LIFETIME.as_secs(),
            value_parser = clap::value_parser!(u64).range(1..=86_400)
        )]
        timeout: u64,
    },
    /// Add a device to the fleet by the code it shows.
    ///
    /// The device shows it with `pace join`, or Join a Fleet in the app.
    /// This asks for the code.
    ///
    /// A computer that shares its screen is added as one the fleet can
    /// open. A device that does not is added as an admin device, handed
    /// the fleet key, unless `--no-admin`.
    Add {
        /// Its name in the fleet. By default the name it asks for.
        #[arg(long)]
        name: Option<String>,
        /// Replace the device that already has this name: its old keys are
        /// refused from now on, which ends its sessions. Without it, a name
        /// in use is refused, and the device keeps waiting with the same
        /// code.
        #[arg(long)]
        replace: bool,
        /// Add it as a viewing device only, not an admin device.
        #[arg(long)]
        no_admin: bool,
        /// Add a computer as host only: your devices open it, and it can't
        /// open them, change your fleet, or be an admin device. `pace
        /// role NAME standard` changes it later.
        #[arg(long)]
        host_only: bool,
        /// Where this device answers for the fleet's list, for a device
        /// added before the fleet has a computer. By default its tailnet
        /// address, port 47604.
        #[arg(long, value_name = "ADDRESS")]
        door: Option<std::net::SocketAddr>,
    },
    /// Change what a device may do in the fleet: admin, standard or
    /// host-only.
    ///
    /// An admin opens your computers and changes your fleet: who is in it,
    /// their names, roles and groups. A standard device opens your
    /// computers. A host-only computer is opened by your devices and opens
    /// none of them, not for an AI agent on it either, which suits one that
    /// other people use; what it has open ends as it becomes one.
    ///
    /// Run this on an admin device. Making a device an admin offers it the
    /// fleet key and waits for it, as `pace admin add` does.
    Role {
        /// The device's name, as `pace status` shows it.
        name: String,
        /// What it may do.
        role: RoleWord,
        /// For `admin`: address to offer the fleet key on. By default this
        /// device's tailnet address, port 47602.
        #[arg(long)]
        listen: Option<std::net::SocketAddr>,
        /// For `admin`: minutes the offer stays open.
        #[arg(long, default_value_t = 10)]
        minutes: u64,
    },
    /// Hand the fleet's list to its devices until Ctrl+C.
    ///
    /// A device added before the fleet had any computer has none to ask,
    /// so it asks the admin device that added it. The app and a shared
    /// computer answer while they run; this does it with neither.
    Door,
    /// Give a computer or device of the fleet another name.
    ///
    /// Its keys, its groups and where it is reached stay as they are.
    /// Runs on an admin device.
    Rename {
        /// The device's name, as `pace status` shows it.
        name: String,
        /// 1 to 32 letters, digits, `.`, `-` or `_`.
        new_name: String,
    },
    /// Remove a device from the fleet.
    ///
    /// Every computer refuses it once it has the fleet's new list. This
    /// passes it to every computer it can reach now.
    Remove {
        /// The device's name, as `pace status` shows it.
        name: String,
    },
    /// Sign in the new key of a computer whose system service took its
    /// key over.
    ///
    /// A service makes a new key when it is turned on, because a program
    /// could have copied the old one, and uses the old one until this runs
    /// on an admin device. The old key is refused from then on. With no
    /// name, every computer that has a new key waiting.
    Rekey {
        /// The computer's name, as `pace status` shows it.
        name: Option<String>,
    },
    /// Name groups of computers (Home, Lab) and put computers in them.
    ///
    /// Groups are in the fleet's list, so every device of the fleet shows them;
    /// changing one is an admin device's change. With no word, lists them.
    /// `pace open --group NAME` opens every computer of one.
    #[command(subcommand_required = false)]
    Group {
        #[command(subcommand)]
        what: Option<GroupCommand>,
    },
    /// Show the fleet, its devices, and this device's place in it.
    Status {
        /// First pass the newest list between this device and every
        /// computer it can reach, take the fleet key when an admin device
        /// is offering it here, and let go of it when the fleet's list no longer
        /// makes this an admin device.
        #[arg(long)]
        sync: bool,
    },
    /// Which Tailscale this device uses, and the one built into Pace Remote.
    ///
    /// With no word, says how each stands. The Tailscale app is used when
    /// it is installed and connected. Without it, `pace tailnet sign-in`
    /// signs in the Tailscale built into Pace Remote: a device of its own
    /// on your tailnet that carries only Pace Remote. Neither is needed on
    /// one local network (`pace share set local-network on`).
    #[command(subcommand_required = false)]
    Tailnet {
        #[command(subcommand)]
        what: Option<TailnetCommand>,
    },
    /// Share this computer's screen, shells and files with your fleet.
    ///
    /// With no word, says whether it is shared, how the service that
    /// shares it stands, and its settings.
    #[command(subcommand_required = false)]
    Share {
        #[command(subcommand)]
        what: Option<ShareCommand>,
    },
    /// Open a computer's screen in a window: `pace open desk`.
    ///
    /// `pace open --group Lab` opens every computer of a group, each in
    /// its own window. `pace open --guest LINK` opens a computer someone
    /// invited you to, as their guest (`--as NAME` is the name they see;
    /// this needs no fleet). `pace open --help` lists the viewer's
    /// options.
    Open(Pass),
    /// Save a picture of a computer's screen, sized for an AI model:
    /// `pace look desk`.
    ///
    /// For an agent or a script on this device, which uses this device's
    /// access. Its pixels are what `pace click`, `move`, `drag` and
    /// `scroll` take. `--monitors` lists the computer's monitors, and
    /// `--monitor` chooses one, or `all`.
    Look(Pass),
    /// Click on a computer's screen, at a point of `pace look`'s picture:
    /// `pace click desk 640 400`.
    Click(Pass),
    /// Move the pointer on a computer's screen: `pace move desk 640 400`.
    Move(Pass),
    /// Drag on a computer's screen: `pace drag desk X Y TO_X TO_Y`.
    Drag(Pass),
    /// Scroll on a computer's screen: `pace scroll desk 640 400 down`.
    Scroll(Pass),
    /// Type text on a computer, where its keyboard focus is: `pace type
    /// desk "Hello"`.
    Type(Pass),
    /// Press keys on a computer: `pace key desk ctrl+l`, `pace key desk
    /// Return`.
    Key(Pass),
    /// Serve computer use to an AI agent over MCP, on standard input and
    /// output.
    ///
    /// The agent sees and drives the fleet's computers with this device's
    /// access: `claude mcp add pace -- pace mcp` adds it to Claude Code.
    /// See docs/agents.md.
    Mcp(Pass),
    /// Invite a guest to one of your computers, and look after its guests.
    ///
    /// A guest is someone outside your fleet: one device, let in to one
    /// computer by a link for as long as you let them stay, to see and hear it and use one
    /// game controller. `pace guest invite` makes the link; `pace guest
    /// list` shows who asks and who is in; `pace guest allow` lets a
    /// device in and decides what it may do; `pace guest end` ends it.
    Guest {
        #[command(subcommand)]
        what: GuestCommand,
    },
    /// Open a shell on a computer of the fleet, or run a command there.
    ///
    /// Uses the system's ssh: `pace ssh desk` for a shell, `pace ssh desk
    /// uname -a` for a command. `pace ssh --setup` writes an ssh_config
    /// for the fleet, so plain `ssh desk`, `scp`, `rsync`, Git and
    /// editors' remote folders reach them too.
    Ssh(ssh::SshArgs),
    /// Wake a sleeping computer of the fleet.
    ///
    /// The fleet's computers that are awake on its network send it a
    /// Wake-on-LAN packet (this device does too, when it is on that
    /// network), then this waits for it to answer.
    Wake {
        /// The device's name, as `pace status` shows it.
        name: String,
        /// How long to wait for it to answer, in seconds.
        #[arg(long, default_value_t = 120)]
        wait: u64,
    },
    /// Show which devices opened each computer, or logged in with SSH.
    ///
    /// Newest first, from the audit log of each computer this device can
    /// reach. Runs on an admin device.
    Activity {
        /// Only this device's actions.
        #[arg(long, conflicts_with = "here")]
        device: Option<String>,
        /// How many actions to show.
        #[arg(long, default_value_t = 50, conflicts_with = "here")]
        limit: usize,
        /// This computer's own log, all of it, checked for changes.
        #[arg(long)]
        here: bool,
        /// With --here: as JSON lines.
        #[arg(long, requires = "here")]
        json: bool,
    },
    /// Use the fleet's recovery code, after a device is lost or stolen.
    ///
    /// It cuts off a stolen admin device, or takes the fleet back when
    /// every admin device is gone.
    ///
    /// On an admin device, the fleet key is replaced here: every
    /// other copy of it (the stolen device's) signs nothing that counts
    /// after. On any other device, this one takes the fleet back as its
    /// admin device. Either way the code is used up, and a new one is shown
    /// to keep. `--new-code` makes the first code, for a fleet made
    /// without one.
    Recover {
        /// A computer of the fleet, by tailnet name or address: where to
        /// ask, for a device in no fleet.
        computer: Option<String>,
        /// Make the fleet's recovery code, on an admin device of a fleet
        /// that has none yet. It is shown once and kept off every device.
        #[arg(long, conflicts_with_all = ["computer", "code_file", "name", "remove", "yes"])]
        new_code: bool,
        /// Read the recovery code from this file instead of asking.
        #[arg(long, value_name = "FILE")]
        code_file: Option<PathBuf>,
        /// This device's name in the fleet, when it takes the fleet back
        /// (its hostname unless given).
        #[arg(long)]
        name: Option<String>,
        /// Take this device out: the lost or stolen device. May be given
        /// more than once; asked for when not given.
        #[arg(long, value_name = "NAME")]
        remove: Vec<String>,
        /// Write the new recovery code to this new file, readable only by
        /// you, instead of showing it.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// Do not ask who to take out: only the devices named with
        /// `--remove` go.
        #[arg(long)]
        yes: bool,
    },
    /// Make a device an admin device, or stop it being one.
    ///
    /// Admin devices hold the fleet key, which changes who is in
    /// the fleet. `pace admin protect` puts this device's copy behind you.
    Admin {
        #[command(subcommand)]
        what: AdminCommand,
    },
    /// Check what this computer needs, and say what to fix.
    ///
    /// `pace doctor bench` times screen capture and encoding here, with
    /// no network or viewer. `pace doctor focus` prints where the
    /// keyboard's focus moves, as a phone hears it. `pace doctor wake`
    /// wakes this computer's display and holds it awake, as a session
    /// does when someone opens it. `sudo pace doctor console` (Linux)
    /// says what the system service can read of the sign-in and lock
    /// screens. `pace doctor reset-permissions` (macOS) clears Pace Remote's own Screen Recording and Accessibility
    /// entries and restarts sharing, so macOS asks again.
    Doctor(Pass),
    /// Update this device's programs.
    ///
    /// From its channel (stable or nightly), checked before it is
    /// installed; the previous version comes back if the new one does not
    /// come up. `pace update --check` only says what would happen.
    Update(Pass),
    /// List the keys Pace Remote keeps in this account's stores, and take
    /// out those no folder uses any more.
    ///
    /// A keyring (Linux), Windows' key store and the Keychain (macOS) each
    /// keep an entry of their own, which a folder deleted by hand leaves
    /// behind. A key in a file, the TPM or the Secure Enclave leaves
    /// nothing there.
    Keys {
        /// Take out every entry that no note in Pace Remote's folders names.
        #[arg(long)]
        remove_unused: bool,
    },
    /// Leave the fleet on this device, to join one again with new keys.
    ///
    /// Its fleet files, device keys and the computer's audit log are set
    /// aside (moved, not deleted). For a device the fleet removed or
    /// replaced; an admin's fleet key goes aside with them.
    Leave,
    /// Add this copy of Pace Remote to your app launcher, or take it out.
    ///
    /// For an AppImage, or a folder of the programs unpacked from one,
    /// which no package installed. `add` writes the launcher entry (which
    /// opens paceremote:// links), its icon and the commands in
    /// ~/.local/bin; after the file was moved, it points them and the
    /// sharing service at where the file is now. With no word, says how
    /// things stand.
    #[cfg(target_os = "linux")]
    Launcher {
        #[arg(value_enum)]
        action: Option<LauncherAction>,
    },
    /// Serve the ssh-agent that signs with this device's key. Started on
    /// demand by `pace ssh` and the written ssh_config.
    #[command(hide = true)]
    SshAgent(ssh::AgentArgs),
    /// Carry an ssh connection to a fleet host (ssh_config ProxyCommand).
    #[command(hide = true)]
    SshProxy(ssh::ProxyArgs),
    /// Vouch for a host key the fleet's list gives (ssh_config KnownHostsCommand).
    #[command(hide = true)]
    SshKnownHosts(ssh::KnownHostsArgs),
}

/// `pace share`'s words. Each passes its options to the host engine;
/// `--help` after one lists them.
#[derive(Subcommand)]
pub(super) enum ShareCommand {
    /// Share from each sign-in from now on, and start sharing now.
    ///
    /// `--system` (with sudo, Linux and macOS) shares from when the
    /// computer starts, the sign-in and lock screens too. On Windows, from
    /// an administrator's prompt it does that by itself.
    On(Pass),
    /// Give a computer with no display server a desktop and share it
    /// (`--install` gets what it needs, `--size 2560x1440`, `--off`).
    #[cfg(target_os = "linux")]
    Headless(Pass),
    /// Stop sharing, and stop sharing from each sign-in.
    Off(Pass),
    /// Share in this terminal until Ctrl+C, with options for this run
    /// only (`--fps 120`, `--display :2`).
    Now(Pass),
    /// Change a setting: `pace share set ssh off`. `pace share` lists
    /// them.
    Set(Pass),
    /// Put a setting back to its default.
    Unset(Pass),
    /// Get Cisco's OpenH264 (`install`), the software encoder used when no
    /// GPU encoder works, remove it, or say which one is used (`status`).
    Openh264(Pass),
    /// Let your fleet through Windows Firewall (`--add`), or stop
    /// (`--remove`). Needs an administrator's prompt.
    #[cfg(windows)]
    Firewall(Pass),
    /// Add Pace Remote's display driver to this computer (`--install`), so a
    /// device can be given a screen of its own, or remove it (`--remove`).
    /// Needs an administrator's prompt.
    #[cfg(windows)]
    Screens(Pass),
    /// Let whoever is signed in here create virtual controllers, so a
    /// host that is not the system service offers viewers' controllers to
    /// games: `on` (with sudo), `off`, or `status`.
    #[cfg(target_os = "linux")]
    Controllers(Pass),
    /// Give this Mac a microphone whose sound is a viewer's, so a call or
    /// a recording here hears the device that has Use My Microphone on:
    /// `on` (with sudo), `off`, or `status`.
    #[cfg(target_os = "macos")]
    Microphone(Pass),
    /// Ask this desktop's portal now to allow sharing, so nobody has to
    /// answer a dialog here while you are away. Only for a KDE Plasma or
    /// GNOME desktop the host cannot reach directly; `pace doctor` says
    /// which. Run it at the computer.
    #[cfg(target_os = "linux")]
    Consent(Pass),
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum Switch {
    On,
    Off,
}

#[derive(Subcommand)]
pub(super) enum GuestCommand {
    /// Make an invite: a link, and its QR code, that lets one device in.
    ///
    /// The link works for 15 minutes, for the first device you let in,
    /// which then sees and hears the computer until you end the invite or
    /// it leaves (the invite waits 15 minutes for it to come back). Send it
    /// only to the person you mean.
    Invite {
        /// The computer the guest is for, as `pace status` names it. By
        /// default this one.
        computer: Option<String>,
        /// Let the first device that uses the link in without asking
        /// anyone. Only for a link nobody else can see.
        #[arg(long)]
        no_ask: bool,
        /// Stay, and ask here when a device uses the link: for a computer
        /// nobody sits at, over SSH.
        #[arg(long, conflicts_with = "no_ask")]
        wait: bool,
        /// The guest is elsewhere on the internet: asks the computer's
        /// router to open the guest port for as long as this invite lives,
        /// and puts the public address in the link.
        #[arg(long)]
        elsewhere: bool,
        /// Which of the computer's screens the guest may see: `main` (its
        /// main monitor alone), `all`, or one monitor by its name or ID,
        /// as `pace guest list` shows them. Needed for a computer with more
        /// than one monitor, so the guest is never shown one by accident.
        #[arg(long, value_name = "main|all|MONITOR")]
        screen: Option<String>,
    },
    /// List a computer's invites: who is asking, who is in, what each may
    /// do and how long each has left.
    List {
        /// The computer, as `pace status` names it. By default this one.
        computer: Option<String>,
    },
    /// Let in a device that is asking, or change what a guest may do.
    ///
    /// `pace guest allow sam` lets the device called Sam in. With
    /// `--keyboard-mouse on` the guest may type and click on the computer:
    /// that is your hands there, its files, a terminal and your other
    /// computers from it. `off` takes it back at once.
    Allow {
        /// The guest: the name it gave (its first word is enough), or the
        /// invite's number, as `pace guest list` shows them.
        guest: String,
        /// The computer, as `pace status` names it. By default this one.
        #[arg(long, value_name = "COMPUTER")]
        on: Option<String>,
        /// The keyboard and the mouse.
        #[arg(long, value_enum, value_name = "on|off")]
        keyboard_mouse: Option<Switch>,
        /// One game controller.
        #[arg(long, value_enum, value_name = "on|off")]
        controller: Option<Switch>,
        /// Which of the computer's screens the guest sees from now on:
        /// `main`, `all`, or one monitor by its name or ID.
        #[arg(long, value_name = "main|all|MONITOR")]
        screen: Option<String>,
        /// Turn the device away instead: the invite stays open for the
        /// right one.
        #[arg(long, conflicts_with_all = ["keyboard_mouse", "controller", "screen"])]
        turn_away: bool,
    },
    /// End an invite. Its guest's session ends with it, and the link
    /// opens nothing again.
    End {
        /// The guest's name, the invite's number, or `all`.
        guest: String,
        /// The computer, as `pace status` names it. By default this one.
        #[arg(long, value_name = "COMPUTER")]
        on: Option<String>,
    },
}

#[derive(Subcommand)]
pub(super) enum GroupCommand {
    /// List the groups and their computers.
    List,
    /// Put computers in a group, making the group if there is none by
    /// that name: `pace group add Lab desk studio`.
    Add {
        /// The group's name. Quote one with a space: "Render Farm".
        group: String,
        /// The computers, as `pace status` names them.
        #[arg(required = true)]
        computers: Vec<String>,
    },
    /// Take computers out of a group. A group left with none is gone.
    Remove {
        group: String,
        #[arg(required = true)]
        computers: Vec<String>,
    },
    /// Give a group another name.
    Rename { group: String, new_name: String },
    /// Delete a group. Its computers stay in the fleet.
    Delete { group: String },
}

/// The roles `pace role` gives, by the words `pace status` shows.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum RoleWord {
    Admin,
    Standard,
    HostOnly,
}

impl RoleWord {
    /// As the fleet's list says it (`Member::role`).
    pub(super) fn word(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Standard => "standard",
            Self::HostOnly => "host-only",
        }
    }
}

#[derive(Subcommand)]
pub(super) enum AdminCommand {
    /// Make another device an admin device by handing it the fleet key.
    ///
    /// The device is offered it here, and takes it the next time it takes the fleet's list
    /// (`pace status --sync` on it, or Pace Remote by itself).
    Add {
        /// The device's name.
        name: String,
        /// Address to offer the fleet key on. By default this device's tailnet address, port 47602.
        #[arg(long)]
        listen: Option<std::net::SocketAddr>,
        /// Minutes the offer stays open.
        #[arg(long, default_value_t = 10)]
        minutes: u64,
    },
    /// Make a device stop being an admin device.
    ///
    /// The fleet's list says so at once. On this device, its copy of the root
    /// key is deleted; another device deletes its copy the next time it
    /// takes the fleet's list. A device that may be in the wrong hands keeps
    /// what it holds: use the recovery code instead (`pace recover`). The
    /// last admin device is refused.
    Remove {
        /// The device's name, as `pace status` shows it.
        name: String,
    },
    /// Put the fleet key on this device behind you.
    ///
    /// The fleet key changes the fleet: who is in it. It asks for you before
    /// it signs, with a passphrase you choose here (ten characters or
    /// more), typed at the terminal or in the app each time; a signed copy
    /// of Pace Remote on a Mac keeps the key in the Keychain instead,
    /// behind Touch ID or your password. Run this for a key that was kept
    /// where nobody could be asked, and to change the passphrase.
    Protect,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, clap::ValueEnum)]
pub(super) enum LauncherAction {
    Add,
    Remove,
}

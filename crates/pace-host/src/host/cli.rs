//! The `pace-host` command line: its commands and their options.

use super::*;

#[derive(Parser)]
#[command(version = pace_update::version_line(), about = "Share this computer's screen with your own devices")]
pub(super) struct Cli {
    /// Where the host keeps its key, settings and audit log.
    #[arg(long, global = true)]
    pub(super) data_dir: Option<PathBuf>,
    /// Where this computer's fleet files (roster, and root key if it
    /// has one) are kept, shared with the app and the viewer. By
    /// default `pace-remote/fleet` in your local data folder.
    #[arg(long, global = true)]
    pub(super) fleet_dir: Option<PathBuf>,
    #[command(subcommand)]
    pub(super) command: Command,
}

#[derive(Subcommand)]
pub(super) enum Command {
    /// Share this computer until stopped (Ctrl+C).
    Run {
        /// Address to listen on. By default this machine's tailnet
        /// address when Tailscale is running, and loopback otherwise.
        /// Never a public address.
        #[arg(long)]
        listen: Option<SocketAddr>,
        /// UDP port the screen is served on, on the tailnet, the local
        /// network and the open port alike (47600).
        #[arg(long)]
        port: Option<u16>,
        /// UDP port guests are heard on, and only while this computer
        /// holds an invite (47603).
        #[arg(long)]
        guest_port: Option<u16>,
        /// Also listen on this machine's local network, where the
        /// fleet's devices find it by themselves. A caller there is
        /// asked for its key and that its address is a local one.
        #[arg(long)]
        local_network: bool,
        /// Listen on every address, for a port forwarded from a
        /// router: anyone can knock, only the fleet's keys get in,
        /// and Tailscale is not asked who is calling.
        #[arg(long)]
        open_to_internet: bool,
        #[command(flatten)]
        screen: Screen,
        /// Highest frame rate a viewer may ask for (60 unless the
        /// settings say otherwise). Each flag below wins over the
        /// settings file (`pace share`) for this run.
        #[arg(long)]
        fps: Option<u32>,
        /// Highest video bitrate, in kilobits per second. Without it, what
        /// the picture's size and frame rate need.
        #[arg(long)]
        bitrate: Option<u32>,
        /// Lowest video bitrate the stream drops to on a slow network,
        /// in kilobits per second (300).
        #[arg(long)]
        min_bitrate: Option<u32>,
        /// Hold the bitrate and frame rate where they start instead of
        /// following the network.
        #[arg(long)]
        no_adaptive: bool,
        /// Video encoder: the first GPU encoder that starts and passes
        /// its trial, software otherwise (auto), or only the one named.
        #[arg(long, value_enum)]
        encoder: Option<EncoderChoice>,
        /// How long the GPU encoder may work on a frame: p1 is the
        /// fastest (NVENC's auto); p2 and p3 spend more GPU time for
        /// fewer bits on still and text content. The other GPU encoders
        /// follow p1 to p3 with their nearest setting, and auto leaves
        /// each at its own.
        #[arg(long, value_enum)]
        encoder_preset: Option<PresetChoice>,
        /// Video codec: the best both ends do in hardware for this link,
        /// changing with the network (auto), or only the one named. A
        /// viewer that cannot decode a forced codec is turned away with
        /// the reason.
        #[arg(long, value_enum)]
        codec: Option<CodecChoice>,
        /// Chroma sampling. auto takes 4:4:4, which keeps colored text
        /// sharp, while the link has bits to spare and both ends do it in
        /// hardware (HEVC only). 444 asks for it whatever the link; 420
        /// never uses it.
        #[arg(long, value_enum)]
        chroma: Option<ChromaChoice>,
        /// Parity added to each video frame, as a percentage of its
        /// packets, so the viewer can rebuild lost packets without
        /// asking. 0 turns it off; lost packets are then only resent.
        #[arg(long, value_parser = clap::value_parser!(u8).range(0..=100))]
        fec: Option<u8>,
        #[command(flatten)]
        ssh: pace_ssh::SshArgs,
        #[command(flatten)]
        share: crate::share::ShareArgs,
        #[command(flatten)]
        audio: crate::audio::AudioArgs,
        #[command(flatten)]
        gamepads: crate::gamepad::GamepadArgs,
        /// How Windows' service manager starts the host: as the system
        /// account, reaching the screen through helpers in the
        /// console session. Installed by `pace share on`.
        #[cfg(windows)]
        #[arg(long, hide = true)]
        as_service: bool,
        /// Run as this computer's system service, which starts before
        /// anyone signs in and shows the sign-in and lock screens.
        /// The service manager starts it this way once `pace share on
        /// --system` has turned it on; not for running by hand.
        #[cfg(unix)]
        #[arg(long)]
        system: bool,
        /// Keep the system service's files under this folder instead
        /// of the system's own places: for a trial run.
        #[cfg(unix)]
        #[arg(long, hide = true, requires = "system")]
        system_root: Option<PathBuf>,
    },
    /// Print the host's settings, where each comes from (flag, file,
    /// default), or change one: `pace share set ssh on`.
    Settings {
        #[command(subcommand)]
        command: Option<crate::settings::SettingsCommand>,
        /// Print them as JSON, for the app and scripts.
        #[arg(long)]
        json: bool,
    },
    /// Print this host's log of which devices opened it, and check
    /// that none of it was changed.
    Audit {
        /// Print the entries as JSON lines.
        #[arg(long)]
        json: bool,
    },
    /// Install, remove or check the service that starts the host by
    /// itself.
    Service {
        #[command(subcommand)]
        command: crate::service::ServiceCommand,
    },
    /// Give a computer with no display server a desktop to share: a
    /// virtual screen and a desktop session, started with the computer.
    #[cfg(target_os = "linux")]
    Headless(crate::headless::HeadlessArgs),
    /// Get, remove or check Cisco's OpenH264, the software encoder
    /// the host uses when no GPU encoder works. Cisco's license lets
    /// no package carry it, so it is downloaded from Cisco.
    Openh264 {
        #[command(subcommand)]
        command: crate::codec::CodecCommand,
    },
    /// Update this machine's programs from its channel (stable or
    /// nightly): download, verify, install, restart the service, and
    /// put the previous version back if the new one does not come up.
    Update(crate::update::UpdateArgs),
    /// Holds this account's kept shells, apart from the host, so they
    /// outlive its restarts. Started by the host when a kept shell is
    /// first asked for; of no use by hand.
    #[command(hide = true)]
    Shells {
        /// Where the host reaches it: a socket, or on Windows a
        /// named pipe.
        #[arg(long, value_name = "PLACE", required_unless_present = "end")]
        at: Option<PathBuf>,
        /// End every kept shell this account has on this computer,
        /// and what holds them: what removing Pace Remote runs.
        #[arg(long, conflicts_with = "at")]
        end: bool,
        /// The scheduled task this runs as (Windows, when the host
        /// may not start it any other way), removed when it ends.
        #[arg(long, hide = true)]
        task: Option<String>,
    },
    /// Check everything the host needs and say what to fix.
    Doctor {
        #[command(flatten)]
        screen: Screen,
        /// Print the result as JSON, for scripts and agents.
        #[arg(long)]
        json: bool,
        /// Print what is wrong in plain words with no names, addresses or
        /// keys in them, to paste into an AI assistant or a bug report.
        #[arg(long, conflicts_with_all = ["json", "permissions"])]
        for_ai: bool,
        /// Only the permissions sharing needs now, each as the program
        /// that holds it found it, as JSON: what the app's Permissions
        /// page shows.
        #[arg(long)]
        permissions: bool,
    },
    /// Watch where the keyboard's focus is for a while and print each
    /// change, as a phone would hear it: what focus hints can tell on
    /// this desktop. Prints no text of any field.
    Focus {
        #[command(flatten)]
        screen: Screen,
        /// How long to watch.
        #[arg(long, default_value_t = 20)]
        seconds: u64,
    },
    /// Make a screen as a viewer of this size would get (A Screen My
    /// Size), hold it for a few seconds and put everything back,
    /// saying what happened: what `pace doctor` only reads, tried.
    Screen {
        #[command(flatten)]
        screen: Screen,
        /// The viewer's screen, as WIDTHxHEIGHT in pixels.
        #[arg(long, value_parser = parse_size, default_value = "1920x1080")]
        size: (u32, u32),
        /// The viewer's display scale, in percent.
        #[arg(long, default_value_t = 100)]
        scale: u32,
        /// Also blank this computer's own monitors meanwhile.
        #[arg(long)]
        privacy: bool,
        /// How long to hold it.
        #[arg(long, default_value_t = 10)]
        seconds: u64,
        /// Then give it this size, as WIDTHxHEIGHT, as a viewer whose
        /// screen turned or changed size would (`--size 2420x1668
        /// --then 1668x2420` turns a tablet upright), and hold it as
        /// long again.
        #[arg(long, value_parser = parse_size)]
        then: Option<(u32, u32)>,
        /// Also read the made screen's picture as a session would, for
        /// as long as it is held, and write the last one to this PNG file:
        /// says whether a picture came and whether it is all black.
        #[arg(long)]
        shot: Option<PathBuf>,
    },
    /// Wake this computer's display as a session does when someone opens
    /// it, and hold it awake for a while, saying what was found: whether
    /// the display was asleep or showed a screen saver, and how it stands
    /// after. A locked computer stays locked.
    Wake {
        #[command(flatten)]
        screen: Screen,
        /// Wait this many seconds first, for you to turn the display off
        /// or start its screen saver.
        #[arg(long, default_value_t = 0, value_name = "SECONDS")]
        after: u64,
        /// How long to hold it awake.
        #[arg(long, default_value_t = 10)]
        seconds: u64,
        /// Do it as the service does: in a helper in the console session,
        /// which only the system account can start (run it from a SYSTEM
        /// prompt).
        #[cfg(windows)]
        #[arg(long)]
        through_helper: bool,
    },
    /// Time screen capture and encoding, with no network or viewer:
    /// with every encoder this computer has, one after another, or
    /// with the one named by --encoder in more detail. The report is
    /// short enough to paste into an issue.
    Bench {
        #[command(flatten)]
        screen: Screen,
        /// Frames to time with each encoder.
        #[arg(long, default_value_t = 300)]
        frames: u32,
        /// Video bitrate, in kilobits per second.
        #[arg(long, default_value_t = 20_000)]
        bitrate: u32,
        /// Grab the whole screen every frame, as full-screen video
        /// would, instead of only what changed.
        #[arg(long)]
        full: bool,
        /// Do not page-lock the capture buffer (to measure what
        /// locking is worth).
        #[cfg(target_os = "linux")]
        #[arg(long)]
        no_pin: bool,
        /// The one encoder to time, in detail. Without it, every
        /// encoder found is timed.
        #[arg(long, value_enum)]
        encoder: Option<EncoderChoice>,
        /// The GPU encoder's preset to time: p1 its fastest, p3 its best
        /// picture.
        #[arg(long, value_enum, default_value_t)]
        encoder_preset: PresetChoice,
        /// Codec to time; auto takes the best the encoder makes.
        #[arg(long, value_enum, default_value_t)]
        codec: CodecChoice,
        /// Chroma sampling to time.
        #[arg(long, value_enum, default_value_t)]
        chroma: ChromaChoice,
        /// Scale to fit a viewer's screen of this size, WIDTHxHEIGHT,
        /// as a session would, where the capture can.
        #[arg(long, value_parser = parse_size)]
        fit: Option<(u32, u32)>,
        /// Capture and encode as the service does: in a helper in the
        /// console session, which only the system account can start
        /// (run it from a SYSTEM prompt). Each frame waits for a change
        /// first, as a session's does.
        #[cfg(windows)]
        #[arg(long)]
        through_helper: bool,
        /// Read the screen as the system service reads the computer's
        /// own console, from a stand-in screen of WIDTHxHEIGHT painted on
        /// this computer's GPU with motion over all of it, a frame at a
        /// time as a desktop flips: nobody's screen is read, and no root
        /// is needed. Each frame waits for the next flip, and the report
        /// adds the frame rate reached and what it cost the processor.
        #[cfg(target_os = "linux")]
        #[arg(long, value_parser = parse_size)]
        console_test: Option<(u32, u32)>,
        /// The stand-in screen's pixel format, as DRM names it: XR24 (8
        /// bits a color), AR30 or XR30 (10 bits, as a desktop set to
        /// 10-bit color draws), AB4H (half floats, as HDR draws).
        #[cfg(target_os = "linux")]
        #[arg(long, default_value = "XR24", requires = "console_test")]
        console_format: String,
        /// The stand-in screen's refresh rate: how often it flips.
        #[cfg(target_os = "linux")]
        #[arg(long, default_value_t = 60, requires = "console_test")]
        console_fps: u32,
    },
    /// Add Pace Remote's display driver to this computer, so a viewer can
    /// be given a screen of its own, or remove it. With neither flag,
    /// says how it stands. Changing it needs an administrator.
    #[cfg(windows)]
    Screens {
        /// Install the driver, after saying what that means.
        #[arg(long, conflicts_with = "remove")]
        install: bool,
        /// Remove the driver and anything it left.
        #[arg(long)]
        remove: bool,
        /// Don't ask before installing.
        #[arg(long, requires = "install")]
        yes: bool,
    },
    /// Let your devices through Windows Firewall, or stop letting
    /// them. Needs an administrator's command prompt.
    #[cfg(windows)]
    Firewall {
        /// Add the rules: UDP to this program, on --port, from tailnet
        /// addresses only. Replaces earlier rules of the same names.
        #[arg(long, conflicts_with = "remove", required_unless_present = "remove")]
        add: bool,
        /// Remove the rules.
        #[arg(long)]
        remove: bool,
        /// The port the host listens on. By default, its setting.
        #[arg(long)]
        port: Option<u16>,
        /// Also add SSH's rule (for `pace share now --ssh`): TCP to this
        /// program, on --ssh-port, from tailnet addresses only.
        #[arg(long, requires = "add")]
        ssh: bool,
        /// The port guests are heard on, whose rule lets in the
        /// tailnet and this computer's local networks. By default,
        /// its setting.
        #[arg(long)]
        guest_port: Option<u16>,
        /// The port SSH listens on. By default, its setting.
        #[arg(long)]
        ssh_port: Option<u16>,
        /// Also let callers from anywhere reach the guest port, for
        /// guests elsewhere on the internet. The host listens there
        /// only while an invite lives.
        #[arg(long, requires = "add")]
        guests_elsewhere: bool,
        /// Only Local Network's rules: the stream and, where SSH is on,
        /// SSH, from this computer's own subnets.
        #[arg(long)]
        local_network: bool,
        /// Only Open to the Internet's rules: the stream and, where SSH
        /// is on, SSH, from any address.
        #[arg(long)]
        open_to_internet: bool,
    },
    /// The connected sign: who has this computer open, with Disconnect.
    /// The host starts it in the session of the person at the
    /// computer; `--example` shows it by hand, to check this desktop.
    Sign {
        /// Show an example device for 20 seconds and say where the
        /// sign appeared.
        #[arg(long)]
        example: bool,
    },
    /// One job the Windows service has done in the console session.
    /// Started by the service, which talks to it over its standard
    /// input and output; of no use by hand.
    #[cfg(windows)]
    #[command(hide = true)]
    Helper {
        #[arg(value_enum)]
        job: crate::windows::helper::HelperJob,
    },
    #[cfg(windows)]
    #[command(flatten)]
    Test(crate::windows::cli::TestCommand),
    /// The owner's side of the system service: their shells and
    /// files, clipboard and sound, done as them. Started by each
    /// person's own service manager, and it stays only for the
    /// account the service was installed for; of no use by hand.
    #[cfg(unix)]
    #[command(hide = true)]
    Helper {
        #[arg(long)]
        system_root: Option<PathBuf>,
        /// The helper macOS starts as root while the login window is
        /// on the screen: reads it and types at it, for the service.
        #[cfg(target_os = "macos")]
        #[arg(long)]
        login_window: bool,
    },
    /// One job of the owner's helper on the owner's desktop, in a
    /// process of its own, answered over standard input and output.
    #[cfg(unix)]
    #[command(hide = true)]
    HelperJob {
        #[arg(value_enum)]
        job: crate::system::jobs::Desk,
    },
    /// Read this computer's own screens once, as the system service
    /// does for the sign-in and lock screens, and say whether each
    /// can be shown. Needs root: `sudo pace doctor console`.
    #[cfg(target_os = "linux")]
    Console {
        /// Also save what each screen shows as a PNG.
        #[arg(long, value_name = "FILE")]
        shot: Option<PathBuf>,
    },
    /// Let whoever is signed in at this computer create virtual
    /// controllers (`on`, with sudo), so a host that is not the system
    /// service offers viewers' controllers to games; `off` takes it
    /// away, `status` says how it stands.
    #[cfg(target_os = "linux")]
    Controllers {
        #[arg(value_enum)]
        switch: crate::seat_rule::Switch,
        /// Write the rule into this folder instead of the system's, and
        /// change nothing else: for a trial.
        #[arg(long, hide = true, value_name = "DIR")]
        rules_dir: Option<PathBuf>,
    },
    /// Give this Mac a microphone whose sound is a viewer's (`on`, with
    /// sudo): Pace Remote Microphone, which programs here record from
    /// while a device has Use My Microphone on. `off` removes it,
    /// `status` says how it stands.
    #[cfg(target_os = "macos")]
    Microphone {
        #[arg(value_enum)]
        switch: crate::macos::microphone_driver::Switch,
        /// Write the plug-in and its keys into this folder instead of
        /// the system's, and change nothing else: for a trial.
        #[arg(long, hide = true, value_name = "DIR")]
        trial_dir: Option<PathBuf>,
    },
    /// Test: One Screen as a viewer would turn it on, on displays made
    /// for the check alone: makes `--made` displays, keeps the first,
    /// mirrors the others onto it (never a display of the Mac's own),
    /// holds, and puts it back, saying every display before, during and
    /// after. With `--die`, the process ends without putting anything
    /// back, as a crash would, and macOS has to.
    #[cfg(target_os = "macos")]
    OneScreenTest {
        /// The displays to make, as WxH each, the kept one first.
        #[arg(long, value_parser = parse_size, num_args = 1.., default_values = ["1920x1080", "1280x800"])]
        made: Vec<(u32, u32)>,
        /// The viewer's screen, as WxH, whose shape the kept one takes.
        #[arg(long, value_parser = parse_size)]
        sized: Option<(u32, u32)>,
        #[arg(long, default_value_t = 5)]
        seconds: u64,
        #[arg(long)]
        die: bool,
        /// Make the displays and say what would mirror what, and change
        /// nothing more; the displays are held for `--seconds` first, for
        /// a second check to use (`--use`).
        #[arg(long)]
        dry_run: bool,
        /// Use these displays (IDs, the kept one first) instead of making
        /// any: only displays Pace Remote made for a viewer are taken, so
        /// a check that is killed shows macOS putting back displays that
        /// outlive it.
        #[arg(long, value_delimiter = ',', num_args = 1..)]
        r#use: Vec<u32>,
        /// Only say every display, and end.
        #[arg(long)]
        list: bool,
    },
    /// Clear Pace Remote's own entries in Screen Recording and
    /// Accessibility (switches an earlier copy left count for nothing),
    /// forget that this build asked, and restart sharing, so macOS asks
    /// again. Touches no other app's entries.
    #[cfg(target_os = "macos")]
    ResetPermissions,
    /// Ask this desktop now to allow sharing, so nobody has to answer
    /// a dialog here while you are away (KDE Plasma and GNOME).
    #[cfg(target_os = "linux")]
    Consent {
        /// Only if the host has not asked by itself before.
        #[arg(long, hide = true)]
        once: bool,
    },
    /// Watches over monitors the privacy screen blanked, and puts
    /// them back if the host dies before it does. Started by the
    /// host; of no use by hand.
    #[cfg(any(target_os = "linux", windows))]
    #[command(hide = true)]
    DisplayGuard,
    /// The part of the system service that is root: hands the
    /// service the framebuffers the screen is showing and a handle
    /// to /dev/uinput, and nothing else. Started by its systemd
    /// socket; of no use by hand.
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    Keeper {
        /// Where to listen, when systemd did not pass a socket.
        #[arg(long)]
        socket: Option<PathBuf>,
        /// The only user answered. By default the service's account.
        #[arg(long)]
        allow_uid: Option<u32>,
    },
}

/// A size as WIDTHxHEIGHT.
fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let (w, h) = text
        .split_once(['x', 'X'])
        .ok_or("expected WIDTHxHEIGHT, such as 1920x1080")?;
    match (w.parse::<u32>(), h.parse::<u32>()) {
        (Ok(w), Ok(h)) if w >= 64 && h >= 64 => Ok((w, h)),
        _ => Err("expected WIDTHxHEIGHT of at least 64x64".to_owned()),
    }
}

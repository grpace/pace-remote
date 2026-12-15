//! `pace share microphone on|off|status`: Pace Remote Microphone, the audio
//! server plug-in that gives a Mac a microphone whose sound is a viewer's
//! (docs/macos.md, "A Viewer's Microphone").
//!
//! macOS has no way for a program to add a microphone by itself. What it
//! has is the audio server plug-in: a bundle in
//! `/Library/Audio/Plug-Ins/HAL`, which `coreaudiod` loads into a sandboxed
//! helper in user space. That folder is the administrator's, so adding one
//! takes `sudo`, once; it takes nothing from Apple (no kernel extension, no
//! driver extension, no entitlement). This program carries the plug-in
//! (`shim/microphone_driver.c`, built with it) and writes it there.
//!
//! **Who may speak into it.** A microphone any program could play into
//! would let any account on the Mac, or any sandboxed app, put words in a
//! call. So the plug-in takes sound only from a process that showed it a
//! key, and `on` makes the keys: one for each account it is run for (the
//! account that ran `sudo`, and root, for the system service), 32 random
//! bytes in a file only that account reads, under a folder only root
//! writes. The plug-in holds each key's SHA-256 hash in its Info.plist,
//! which it reads from its own bundle (the one place its sandbox lets it
//! read) and which gives nothing away. A host reads its account's key and
//! shows it when a viewer turns Use My Microphone on (`shim/
//! macos_microphone.c`).
//!
//! The bundle is made for this Mac (its Info.plist names this Mac's keys),
//! so it is signed here, ad hoc, with the system's own `codesign`: the
//! audio server refuses a bundle whose signature does not match its
//! Info.plist, and asks nothing of who signed it.

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The plug-in's program, as `build.rs` linked it.
const DRIVER: &[u8] = include_bytes!(env!("PACE_MICROPHONE_DRIVER"));

const BUNDLE_NAME: &str = "PaceRemoteMicrophone.driver";
const PROGRAM_NAME: &str = "PaceRemoteMicrophone";
const HAL: &str = "/Library/Audio/Plug-Ins/HAL";
/// Root's folder for the keys: `<uid>.key` in it is that account's alone.
const KEYS: &str = "/Library/Application Support/Pace Remote/microphone";
pub const KEY_BYTES: usize = 32;
/// The factory the bundle's Info.plist names, and the plug-in type macOS
/// looks for (`kAudioServerPlugInTypeUUID`).
const FACTORY: &str = "6C0F1B7C-3B0E-4A53-9D0F-52A7C2A1E0B4";
const PLUGIN_TYPE: &str = "443ABAB8-E7B3-491A-B985-BEB9187030DB";

unsafe extern "C" {
    fn pace_mic_loaded() -> i32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Switch {
    /// Add the microphone to this Mac, for this account.
    On,
    /// Remove it.
    Off,
    /// Say whether it is installed, loaded, and this account's to use.
    Status,
}

/// A stand-in machine shares its Mac's sound with whoever is using it, so
/// it plays into no microphone unless a test in a Mac of its own asks.
pub fn allowed() -> bool {
    std::env::var_os("PACE_STANDIN_ONLY").is_none()
        || std::env::var_os("PACE_STANDIN_MICROPHONE").is_some()
}

/// Where the plug-in and the keys go: the system's folders, or the two
/// folders a trial makes under the one it names.
struct Places {
    bundle: PathBuf,
    keys: PathBuf,
    real: bool,
}

fn places(trial: Option<&Path>, changes: bool) -> anyhow::Result<Places> {
    match trial {
        Some(dir) => Ok(Places {
            bundle: dir.join(BUNDLE_NAME),
            keys: dir.join("keys"),
            real: false,
        }),
        None if changes && std::env::var_os("PACE_STANDIN_ONLY").is_some() => bail!(
            "refused with PACE_STANDIN_ONLY set: this changes the Mac's own sound devices. For a \
             trial, name a folder with --trial-dir"
        ),
        None => Ok(Places {
            bundle: Path::new(HAL).join(BUNDLE_NAME),
            keys: PathBuf::from(KEYS),
            real: true,
        }),
    }
}

fn hash(key: &[u8]) -> String {
    hex::encode(Sha256::digest(key))
}

/// What marks one build of the plug-in from another: an update's `on` puts
/// the new one in.
fn build() -> String {
    hash(DRIVER)
}

/// The bundle's Info.plist: what macOS needs to load the plug-in, and the
/// hashes of the keys it lets in.
fn info_plist(hashes: &[String]) -> String {
    let keys: String = hashes
        .iter()
        .map(|h| format!("        <string>{h}</string>\n"))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleExecutable</key>
    <string>{PROGRAM_NAME}</string>
    <key>CFBundleIdentifier</key>
    <string>com.paceremote.microphone</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Pace Remote Microphone</string>
    <key>CFBundlePackageType</key>
    <string>BNDL</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>CFBundleSupportedPlatforms</key>
    <array>
        <string>MacOSX</string>
    </array>
    <key>NSHumanReadableCopyright</key>
    <string>Apache License 2.0</string>
    <key>CFPlugInFactories</key>
    <dict>
        <key>{FACTORY}</key>
        <string>PaceRemoteMicrophone_Create</string>
    </dict>
    <key>CFPlugInTypes</key>
    <dict>
        <key>{PLUGIN_TYPE}</key>
        <array>
            <string>{FACTORY}</string>
        </array>
    </dict>
    <key>PaceDriverBuild</key>
    <string>{build}</string>
    <key>PaceFeedKeys</key>
    <array>
{keys}    </array>
</dict>
</plist>
"#,
        version = env!("CARGO_PKG_VERSION").split('-').next().unwrap_or("0"),
        build = build(),
    )
}

/// What an installed bundle's Info.plist says: the build it holds, and the
/// key hashes it lets in. It is this module's own file, read back as
/// written.
struct Installed {
    build: String,
    hashes: Vec<String>,
}

fn installed(bundle: &Path) -> Option<Installed> {
    let text = std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok()?;
    let strings_after = |key: &str, until: &str| -> Vec<String> {
        let Some(at) = text.find(&format!("<key>{key}</key>")) else {
            return Vec::new();
        };
        let rest = &text[at..];
        let rest = &rest[..rest.find(until).map_or(rest.len(), |end| end + until.len())];
        rest.split("<string>")
            .skip(1)
            .filter_map(|s| s.split("</string>").next())
            .map(str::to_owned)
            .collect()
    };
    Some(Installed {
        build: strings_after("PaceDriverBuild", "</string>")
            .into_iter()
            .next()
            .unwrap_or_default(),
        hashes: strings_after("PaceFeedKeys", "</array>"),
    })
}

fn key_path(keys: &Path, uid: u32) -> PathBuf {
    keys.join(format!("{uid}.key"))
}

fn read_key(path: &Path) -> std::io::Result<[u8; KEY_BYTES]> {
    let bytes = std::fs::read(path)?;
    bytes.as_slice().try_into().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "it is not a microphone key",
        )
    })
}

/// How to turn the microphone on, for whoever is told it is off.
const TURN_ON: &str = "At the Mac, an administrator runs `sudo pace share microphone on`";

/// This account's key, or why it has none, in words for the person at the
/// viewer.
pub fn my_key() -> anyhow::Result<[u8; KEY_BYTES]> {
    let uid = crate::system::my_uid();
    match read_key(&key_path(Path::new(KEYS), uid)) {
        Ok(key) => Ok(key),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if Path::new(HAL).join(BUNDLE_NAME).exists() {
                bail!(
                    "this Mac's microphone for viewers is not turned on for this account. \
                     {TURN_ON} as this account"
                )
            }
            bail!("this Mac has no microphone for viewers yet. {TURN_ON}")
        }
        Err(e) => bail!("this Mac's microphone key can't be read ({e}). {TURN_ON} again"),
    }
}

/// Why the feed could not be opened, by the shim's reason and its words.
pub fn why_not(why: i32, said: &str) -> String {
    match why {
        1 => format!(
            "this Mac's microphone for viewers is installed, but macOS has not loaded it. \
             Restart the Mac, or run `sudo pace share microphone on` again ({said})"
        ),
        2 => format!(
            "{said}: `sudo pace share microphone on` at the Mac puts this version's in its place"
        ),
        3 => format!(
            "this Mac's microphone for viewers does not know this account's key. {TURN_ON} as \
             this account ({said})"
        ),
        _ => format!("this Mac could not open its microphone for viewers: {said}"),
    }
}

/// How the microphone stands on this Mac, for `status` and `pace doctor`.
pub struct Status {
    pub installed: bool,
    /// The installed plug-in is the one this program carries.
    pub current: bool,
    /// What macOS has loaded: `pace_mic_loaded`'s answer.
    pub loaded: i32,
    /// This account has a key, and the installed plug-in lets it in.
    pub mine: bool,
}

impl Status {
    pub fn ready(&self) -> bool {
        self.installed && self.current && self.loaded > 0 && self.mine
    }

    /// One line, as `pace doctor` and `status` say it.
    pub fn words(&self) -> String {
        if !self.installed {
            return "not installed: this Mac takes no viewer's microphone".to_owned();
        }
        if !self.current {
            return "installed, from another version of Pace Remote".to_owned();
        }
        match (self.loaded, self.mine) {
            (0, _) => "installed, but macOS has not loaded it".to_owned(),
            (n, _) if n < 0 => "installed, but macOS has another version loaded".to_owned(),
            (_, false) => "installed and loaded, but not turned on for this account".to_owned(),
            (2, true) => "on, and a device's microphone is playing into it now".to_owned(),
            (_, true) => "on: Pace Remote Microphone appears while a device has Use My \
                          Microphone on"
                .to_owned(),
        }
    }
}

fn status_at(places: &Places) -> Status {
    let plist = installed(&places.bundle);
    let mine = read_key(&key_path(&places.keys, crate::system::my_uid()))
        .ok()
        .zip(plist.as_ref())
        .is_some_and(|(key, plist)| plist.hashes.contains(&hash(&key)));
    Status {
        installed: plist.is_some(),
        current: plist.as_ref().is_some_and(|p| p.build == build()),
        // SAFETY: asks Core Audio for two devices by name; no arguments.
        // A stand-in machine does not ask this Mac's audio server.
        loaded: if places.real && allowed() {
            unsafe { pace_mic_loaded() }
        } else {
            0
        },
        mine,
    }
}

pub fn status() -> Status {
    status_at(&Places {
        bundle: Path::new(HAL).join(BUNDLE_NAME),
        keys: PathBuf::from(KEYS),
        real: true,
    })
}

/// The fix `pace doctor` gives.
pub const FIX: &str = "At this Mac, run `sudo pace share microphone on`: it adds Pace Remote \
    Microphone to the Mac's sound devices (an audio plug-in in /Library/Audio/Plug-Ins/HAL) and \
    restarts the Mac's sound for a moment. `sudo pace share microphone off` removes it \
    (docs/macos.md, \"A Viewer's Microphone\").";

fn random_key() -> [u8; KEY_BYTES] {
    let mut key = [0u8; KEY_BYTES];
    // SAFETY: `key` is writable for its whole length; this call cannot
    // fail.
    unsafe { libc::arc4random_buf(key.as_mut_ptr().cast(), key.len()) };
    key
}

/// The account `sudo` was run from, when it was.
fn sudo_uid() -> Option<u32> {
    std::env::var("SUDO_UID").ok()?.parse().ok()
}

/// Makes `uid`'s key if it has none, readable by that account alone, and
/// returns it.
fn ensure_key(keys: &Path, uid: u32, real: bool) -> anyhow::Result<[u8; KEY_BYTES]> {
    let path = key_path(keys, uid);
    if let Ok(key) = read_key(&path) {
        return Ok(key);
    }
    let key = random_key();
    let part = keys.join(format!(".{uid}.key.part"));
    let _ = std::fs::remove_file(&part);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(&part)
            .with_context(|| format!("can't write {}", part.display()))?;
        file.write_all(&key)?;
    }
    if real {
        std::os::unix::fs::chown(&part, Some(uid), None)
            .with_context(|| format!("can't give {} to its account", part.display()))?;
    }
    std::fs::rename(&part, &path)
        .with_context(|| format!("can't put {} in place", path.display()))?;
    Ok(key)
}

/// The accounts that have a key already.
fn accounts(keys: &Path) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(keys) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".key")?.parse().ok())
        .collect()
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> anyhow::Result<()> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("can't run {program}"))?;
    if !out.status.success() {
        bail!(
            "{program} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Writes the bundle, whole and signed, at `bundle`: built beside it and
/// moved into place, so macOS never finds half of one.
fn write_bundle(bundle: &Path, staging: &Path, hashes: &[String]) -> anyhow::Result<()> {
    let _ = std::fs::remove_dir_all(staging);
    let staged = staging.join(BUNDLE_NAME);
    let programs = staged.join("Contents/MacOS");
    std::fs::create_dir_all(&programs)
        .with_context(|| format!("can't make {}", programs.display()))?;
    std::fs::write(staged.join("Contents/Info.plist"), info_plist(hashes))?;
    let program = programs.join(PROGRAM_NAME);
    std::fs::write(&program, DRIVER)?;
    let mode = |path: &Path, mode: u32| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .with_context(|| format!("can't set who reads {}", path.display()))
    };
    mode(&staged, 0o755)?;
    mode(&staged.join("Contents"), 0o755)?;
    mode(&programs, 0o755)?;
    mode(&staged.join("Contents/Info.plist"), 0o644)?;
    mode(&program, 0o755)?;
    // Signed here, for this Mac's Info.plist: macOS refuses a bundle whose
    // signature does not match what is in it.
    run(
        "/usr/bin/codesign",
        &[
            "--force".as_ref(),
            "--sign".as_ref(),
            "-".as_ref(),
            staged.as_os_str(),
        ],
    )
    .context("signing the microphone's plug-in")?;
    run(
        "/usr/bin/codesign",
        &["--verify".as_ref(), "--strict".as_ref(), staged.as_os_str()],
    )
    .context("checking the plug-in's signature")?;
    let old = staging.join("old");
    if bundle.exists() {
        std::fs::rename(bundle, &old)
            .with_context(|| format!("can't move the old {} away", bundle.display()))?;
    }
    if let Some(parent) = bundle.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&staged, bundle)
        .with_context(|| format!("can't put {} in place", bundle.display()))?;
    let _ = std::fs::remove_dir_all(staging);
    Ok(())
}

/// Makes macOS's audio server start again, which is when it looks for
/// plug-ins. Every program's sound stops for a moment.
///
/// `launchctl kickstart -k` is refused for `coreaudiod` while System
/// Integrity Protection is on (macOS 27 says so), so the server is ended
/// instead, as root may, and launchd starts it again at once.
fn restart_sound() -> anyhow::Result<()> {
    let kickstart = run(
        "/bin/launchctl",
        &[
            "kickstart".as_ref(),
            "-k".as_ref(),
            "system/com.apple.audio.coreaudiod".as_ref(),
        ],
    );
    if kickstart.is_ok() {
        return Ok(());
    }
    run("/usr/bin/killall", &["coreaudiod".as_ref()])
        .with_context(|| format!("{kickstart:?}, and then"))
}

/// Waits for macOS to have loaded the plug-in, or to have let go of it.
fn wait_loaded(want: bool) -> bool {
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        // SAFETY: asks Core Audio for two devices by name; no arguments.
        let loaded = unsafe { pace_mic_loaded() } != 0;
        if loaded == want {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub fn command(switch: Switch, trial: Option<&Path>) -> anyhow::Result<()> {
    let places = places(trial, switch != Switch::Status)?;
    if switch != Switch::Status && places.real && crate::system::my_uid() != 0 {
        let word = if switch == Switch::On { "on" } else { "off" };
        bail!(
            "this changes the Mac's sound devices, which takes an administrator: run `sudo pace \
             share microphone {word}`"
        );
    }
    match switch {
        Switch::On => {
            std::fs::create_dir_all(&places.keys)
                .with_context(|| format!("can't make {}", places.keys.display()))?;
            // Root's folder, which every account may look into and none
            // but root may change.
            std::fs::set_permissions(&places.keys, std::fs::Permissions::from_mode(0o755))?;
            // Everyone who had a key keeps it; the account this was run
            // for gets one, and so does root, for the system service.
            let mut uids = accounts(&places.keys);
            let me = crate::system::my_uid();
            uids.extend(
                [Some(me), sudo_uid(), places.real.then_some(0)]
                    .into_iter()
                    .flatten(),
            );
            uids.sort_unstable();
            uids.dedup();
            let mut hashes = Vec::new();
            for uid in &uids {
                hashes.push(hash(&ensure_key(&places.keys, *uid, places.real)?));
            }
            let staging = places.keys.join("staging");
            write_bundle(&places.bundle, &staging, &hashes)?;
            if !places.real {
                println!(
                    "Microphone: written for a trial at {}, with keys for {} account(s). \
                     Nothing on this Mac was changed.",
                    places.bundle.display(),
                    uids.len()
                );
                return Ok(());
            }
            restart_sound().context(
                "the microphone is in place, but macOS's sound could not be restarted to load \
                 it: restart the Mac",
            )?;
            let who = match sudo_uid() {
                Some(uid) if uid != 0 => format!("the account that ran this (user {uid})"),
                _ => "the system service".to_owned(),
            };
            if wait_loaded(true) {
                println!(
                    "Microphone: on. While a device has Use My Microphone on, programs on this \
                     Mac can record from Pace Remote Microphone. It is turned on for {who}: only \
                     that account's host, and the system service's, can play into it. The Mac's \
                     sound stopped for a moment while macOS loaded it. `sudo pace share \
                     microphone off` removes it."
                );
            } else {
                bail!(
                    "the microphone is in place at {}, but macOS has not loaded it. Restart the \
                     Mac; if `pace doctor` still says so after that, `log show --last 5m \
                     --predicate 'process == \"coreaudiod\"'` says why",
                    places.bundle.display()
                );
            }
        }
        Switch::Off => {
            let had = places.bundle.exists();
            if had {
                std::fs::remove_dir_all(&places.bundle)
                    .with_context(|| format!("can't remove {}", places.bundle.display()))?;
            }
            let _ = std::fs::remove_dir_all(&places.keys);
            // Pace Remote's folder there, if `on` made it and nothing else
            // (the system service) is in it now.
            if places.real
                && let Some(parent) = places.keys.parent()
            {
                let _ = std::fs::remove_dir(parent);
            }
            if !had {
                println!(
                    "Microphone: already off (there is no {}).",
                    places.bundle.display()
                );
                return Ok(());
            }
            if places.real {
                restart_sound().context(
                    "the microphone is removed, but macOS's sound could not be restarted: it \
                     goes at the next restart of the Mac",
                )?;
                wait_loaded(false);
            }
            println!(
                "Microphone: off. Removed {} and its keys; this Mac takes no viewer's \
                 microphone. The Mac's sound stopped for a moment.",
                places.bundle.display()
            );
        }
        Switch::Status => {
            let status = status_at(&places);
            println!("Pace Remote Microphone: {}", status.words());
            if status.installed {
                println!("  Installed at {}", places.bundle.display());
            }
            if !status.ready() {
                println!("  {FIX}");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn pace_mic_check(bundle: *const std::ffi::c_char, key: *const u8, wrong: *const u8)
        -> i32;
    }

    /// The decision this plug-in makes: only a process that showed one of
    /// this Mac's keys plays into the microphone. The bundle is written as
    /// `on` writes it, loaded as macOS loads it (by its Info.plist's
    /// factory), and asked what the audio server would ask.
    #[test]
    fn only_a_process_that_showed_a_key_plays_into_the_microphone() {
        let dir = std::env::temp_dir().join(format!("pace-mic-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        command(Switch::On, Some(&dir)).unwrap();
        let places = places(Some(&dir), false).unwrap();
        let key = read_key(&key_path(&places.keys, crate::system::my_uid())).unwrap();
        let plist = installed(&places.bundle).unwrap();
        assert_eq!(plist.build, build());
        assert!(plist.hashes.contains(&hash(&key)));
        let mut wrong = key;
        wrong[0] ^= 1;
        let bundle = std::ffi::CString::new(places.bundle.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-terminated path and two keys of `KEY_BYTES`.
        let failed = unsafe { pace_mic_check(bundle.as_ptr(), key.as_ptr(), wrong.as_ptr()) };
        assert_eq!(failed, 0, "the check printed what failed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

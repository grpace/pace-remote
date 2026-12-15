//! Which OpenH264 library Pace Remote may use: the rule the host encodes
//! under and the viewer decodes under.
//!
//! Cisco's H.264 patent license covers a binary Cisco itself distributed,
//! so a library is admitted only if it is, byte for byte, a file Cisco
//! publishes, or was installed by a distribution's package that only Cisco
//! serves and is still the file that package installed. Fetching the
//! library, and where it is kept, are the host's (`pace-host/src/codec.rs`).

use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

/// Larger than any of the libraries, smaller than a mistake.
pub const LIMIT: u64 = 16 << 20;

/// A library Cisco publishes: its version, and the SHA-256 of the file.
struct Published {
    version: &'static str,
    sha256: &'static str,
}

/// Every library Cisco publishes for this platform with the interface
/// the host uses (`pace-host/shim/openh264.c`), hashed from
/// ciscobinary.openh264.org: 2.6.0 on 2026-11-19, as `BINARY`, and on
/// Linux 2.7.0 on 2026-11-19, which a system package may fetch.
const PUBLISHED: &[Published] = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    &[
        Published {
            version: "2.6.0",
            sha256: "2f0cde7c6a6abcf5cae76942894ea42897fa677bce4ed6c91a24dd1b041d5f04",
        },
        Published {
            version: "2.7.0",
            sha256: "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3",
        },
    ]
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    &[
        Published {
            version: "2.6.0",
            sha256: "12e7b33623667cdab0e575170c147b1b36eadb77d0d2aa7ceb5afd3e58902140",
        },
        Published {
            version: "2.7.0",
            sha256: "9ac664b0154fd0868491c2a904397b8a05779874c0603b8b1f16ad15de1ffd82",
        },
    ]
} else if cfg!(all(windows, target_arch = "x86_64")) {
    &[Published {
        version: "2.6.0",
        sha256: "2076cb5675ec6c1a4c70e7a2a322552f547b6eeed649d6dfcd9e02a543b24691",
    }]
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    &[Published {
        version: "2.6.0",
        sha256: "052e98bfcf7a9167d22f3bbb3f5988ef79065591f36af8b52924b22b13624551",
    }]
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    &[Published {
        version: "2.6.0",
        sha256: "e3dc8bc01fe69363f61fd3c02fd27798537a585eadd38cd808f303d1ee505a19",
    }]
} else {
    &[]
};

/// The packages of OpenH264 a distribution builds and only Cisco hands
/// out: the vendor the package names, the package, and the distribution
/// in words. Both were looked at in a container of the distribution on
/// 2026-11-19 (Fedora 45, openSUSE Tumbleweed); Fedora's own
/// repositories hold no `openh264`. openSUSE names its package for the
/// interface, so a later interface is a later line here.
const SERVED_BY_CISCO: &[(&str, &str, &str)] = &[
    ("Fedora Project", "openh264", "Fedora"),
    ("openSUSE", "libopenh264-8", "openSUSE"),
];

/// Why a library may be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The file is one Cisco publishes, of this version.
    Cisco(&'static str),
    /// A distribution's package that only Cisco serves put it there.
    Served {
        distribution: &'static str,
        package: String,
    },
}

/// What the system's RPM database says about a file: the package it
/// belongs to, and whether it is still the file that package installed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RpmOwner {
    pub name: String,
    pub vendor: String,
    /// The package carries a signature.
    pub signed: bool,
    /// The file's digest is the one the package recorded. `None` when
    /// the database holds none this program can compute.
    pub intact: Option<bool>,
}

/// The decision itself: is a library with this SHA-256, owned by this
/// package if by any, one Cisco distributed? `Err` says why not, as the
/// end of a sentence that began "… is not used: ".
pub fn decide(sha256: &str, rpm: Option<&RpmOwner>) -> Result<Origin, String> {
    if let Some(published) = PUBLISHED.iter().find(|p| p.sha256 == sha256) {
        return Ok(Origin::Cisco(published.version));
    }
    let Some(owner) = rpm else {
        return Err("it is not a file Cisco publishes".to_owned());
    };
    let Some(&(_, _, distribution)) = SERVED_BY_CISCO
        .iter()
        .find(|(vendor, name, _)| *vendor == owner.vendor && *name == owner.name)
    else {
        return Err(format!(
            "it belongs to the package {} ({}), which is not one Cisco serves",
            owner.name,
            if owner.vendor.is_empty() {
                "no vendor named"
            } else {
                &owner.vendor
            }
        ));
    };
    if !owner.signed {
        return Err(format!(
            "its package {} is not signed, so it is a rebuild and not the one Cisco serves \
             for {distribution}",
            owner.name
        ));
    }
    match owner.intact {
        Some(true) => Ok(Origin::Served {
            distribution,
            package: owner.name.clone(),
        }),
        Some(false) => Err(format!(
            "the file is no longer the one {distribution}'s package {} installed",
            owner.name
        )),
        None => Err(format!(
            "it cannot be checked against what {distribution}'s package {} installed",
            owner.name
        )),
    }
}

/// Whether this SHA-256 is that of a file Cisco publishes.
pub fn is_published(sha256: &str) -> bool {
    PUBLISHED.iter().any(|p| p.sha256 == sha256)
}

/// The SHA-256 of `bytes`, in hex.
pub fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Gathers what `decide` needs about one file, and decides.
pub fn examine(path: &Path) -> Result<Origin, String> {
    let bytes = match std::fs::File::open(path).and_then(|file| {
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).map(|_| bytes)
    }) {
        Ok(bytes) if bytes.len() as u64 <= LIMIT => bytes,
        Ok(_) => return Err("it is larger than any library Cisco publishes".to_owned()),
        Err(e) => return Err(format!("it cannot be read ({e})")),
    };
    let sha256 = sha256(&bytes);
    if let Ok(origin) = decide(&sha256, None) {
        return Ok(origin);
    }
    let owner = rpm_owner(path, &bytes);
    decide(&sha256, owner.as_ref()).map_err(|why| match &owner {
        Some(_) => why,
        // No RPM package: say whose it is, when another package manager
        // knows.
        None => match other_owner(path) {
            Some(package) => format!(
                "it belongs to the system's package {package}, which is the system's own \
                 build and not Cisco's binary"
            ),
            None => why,
        },
    })
}

/// Asks the RPM database about a file. `None` where there is no RPM, or
/// no package owns the file.
#[cfg(target_os = "linux")]
fn rpm_owner(path: &Path, bytes: &[u8]) -> Option<RpmOwner> {
    use sha2::Sha512;
    let rpm = ["/usr/bin/rpm", "/bin/rpm"]
        .into_iter()
        .find(|p| Path::new(p).is_file())?;
    // One line about the package, then one a file: its name and the
    // digest recorded when it was installed. Signatures are in one of
    // four tags, by the kind of key and the age of the package format.
    let format = "%{NAME}\t%{VENDOR}\t%{FILEDIGESTALGO}\t%{RSAHEADER:pgpsig}\
                  %{DSAHEADER:pgpsig}%{SIGPGP:pgpsig}%{SIGGPG:pgpsig}\n\
                  [%{FILENAMES}\t%{FILEDIGESTS}\n]";
    let output = std::process::Command::new(rpm)
        .args(["-q", "--qf", format, "-f"])
        .arg(path)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let mut package = lines.next()?.split('\t');
    let (name, vendor, algorithm, signature) = (
        package.next()?,
        package.next()?,
        package.next()?,
        package.next().unwrap_or(""),
    );
    let none = |field: &str| field.replace("(none)", "").trim().to_owned();
    let recorded = lines.find_map(|line| {
        let (file, digest) = line.split_once('\t')?;
        (Path::new(file) == path).then(|| digest.to_owned())
    });
    // RPM's numbers for digests are OpenPGP's: 8 is SHA-256, 10 SHA-512.
    let actual = match algorithm {
        "8" => Some(hex::encode(Sha256::digest(bytes))),
        "10" => Some(hex::encode(Sha512::digest(bytes))),
        _ => None,
    };
    Some(RpmOwner {
        name: name.to_owned(),
        vendor: none(vendor),
        signed: !none(signature).is_empty(),
        intact: match (recorded, actual) {
            (Some(recorded), Some(actual)) => Some(recorded.eq_ignore_ascii_case(&actual)),
            _ => None,
        },
    })
}

#[cfg(not(target_os = "linux"))]
fn rpm_owner(_: &Path, _: &[u8]) -> Option<RpmOwner> {
    None
}

/// The dpkg or pacman package a refused file belongs to, to name in the
/// refusal. Asked only for a file that is being refused.
#[cfg(target_os = "linux")]
fn other_owner(path: &Path) -> Option<String> {
    let ask = |program: &str, args: &[&str]| {
        let output = std::process::Command::new(program)
            .args(args)
            .arg(path)
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    };
    // "libopenh264-8:amd64: /usr/lib/…" and "openh264".
    let name = ask("/usr/bin/dpkg-query", &["-S"])
        .and_then(|out| out.split(':').next().map(str::to_owned))
        .or_else(|| ask("/usr/bin/pacman", &["-Qqo"]))?;
    let name = name.trim();
    (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| name.to_owned())
}

#[cfg(not(target_os = "linux"))]
fn other_owner(_: &Path) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rpm(name: &str, vendor: &str, signed: bool, intact: Option<bool>) -> RpmOwner {
        RpmOwner {
            name: name.to_owned(),
            vendor: vendor.to_owned(),
            signed,
            intact,
        }
    }

    /// Which library the host loads: a file Cisco publishes, or one a
    /// package only Cisco serves installed and nobody changed since.
    /// Everything else is refused, a distribution's own build first of
    /// all.
    #[test]
    fn only_a_library_cisco_distributed_is_admitted() {
        let cisco = PUBLISHED[0].sha256;
        // Fedora's file, as hashed in a fedora:45 container: no hash here
        // knows it.
        let other = "4a913412c34aad274530d43794c1bb442d09b7b81376b1c1f895b7ecc99ced1d";

        // Cisco's own file, wherever it is and whoever owns it.
        assert_eq!(decide(cisco, None), Ok(Origin::Cisco(PUBLISHED[0].version)));
        let debian = rpm("libopenh264-8", "Debian", true, Some(true));
        assert!(matches!(decide(cisco, Some(&debian)), Ok(Origin::Cisco(_))));

        // The packages Cisco serves.
        let fedora = rpm("openh264", "Fedora Project", true, Some(true));
        assert_eq!(
            decide(other, Some(&fedora)),
            Ok(Origin::Served {
                distribution: "Fedora",
                package: "openh264".to_owned()
            })
        );
        let suse = rpm("libopenh264-8", "openSUSE", true, Some(true));
        assert!(matches!(
            decide(other, Some(&suse)),
            Ok(Origin::Served {
                distribution: "openSUSE",
                ..
            })
        ));

        // A file no package owns that Cisco does not publish: Debian's
        // libopenh264-8, Arch's openh264, anything built by hand.
        assert!(decide(other, None).is_err());
        // The same package names from someone else, a rebuild nobody
        // signed, a file replaced after the install, and one whose digest
        // cannot be compared.
        for owner in [
            rpm("openh264", "RPM Fusion", true, Some(true)),
            rpm("openh264", "", true, Some(true)),
            rpm("libopenh264-8", "Fedora Project", true, Some(true)),
            rpm("openh264", "openSUSE", true, Some(true)),
            rpm("openh264", "Fedora Project", false, Some(true)),
            rpm("openh264", "Fedora Project", true, Some(false)),
            rpm("openh264", "Fedora Project", true, None),
            // Fedora's placeholder on older releases, which encodes nothing.
            rpm("noopenh264", "Fedora Project", true, Some(true)),
            rpm("openh264-devel", "Fedora Project", true, Some(true)),
        ] {
            assert!(decide(other, Some(&owner)).is_err(), "{owner:?}");
        }
    }
}

//! Release manifests: what a channel currently offers, signed so that a
//! host can trust it without trusting the server it came from.
//!
//! A manifest travels as an envelope: the exact bytes that were signed,
//! plus signatures over them. The signed bytes are kept verbatim so that
//! verification never depends on how JSON happens to be re-serialized.
//!
//! This crate decides whether an update may be installed ([`decide`]),
//! fetches it ([`fetch`]), puts it in place and takes it back out
//! ([`install`]), and remembers how it went ([`state`]). Restarting the
//! service and confirming the new version came up live with the host
//! (`pace update`).

pub mod appimage;
pub mod bundle;
pub mod elevate;
#[cfg(feature = "fetch")]
pub mod fetch;
pub mod install;
pub mod state;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt, str::FromStr};

/// This build's version: set by the release pipeline, or the crate version
/// for a local build.
pub const VERSION: &str = match option_env!("PACE_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// The channel this build came from; `dev` for a local build.
pub const BUILD_CHANNEL: &str = match option_env!("PACE_CHANNEL") {
    Some(c) => c,
    None => "dev",
};

/// The commit this build came from, when the pipeline recorded it.
pub const COMMIT: Option<&str> = option_env!("PACE_COMMIT");

/// What installed this build, when that is not the person themselves
/// with an archive or a build from source: `rpm` or `deb` (the system's
/// package manager owns the programs, which never replace themselves: see
/// [`managed`]) or `app` (a Mac app bundle, which replaces itself whole:
/// [`bundle`]). Set by `scripts/package.sh`.
pub const PACKAGE: Option<&str> = option_env!("PACE_PACKAGE");

/// Why this build does not update itself, and what does instead; `None`
/// for a build that does (an archive unpacked by its user, the Windows
/// installer's folder, the Mac app, a build from source).
pub fn managed() -> Option<&'static str> {
    match PACKAGE? {
        "rpm" => Some(
            "Pace Remote was installed here as an RPM package, so the system's package \
             manager updates it, not Pace Remote: download the newer .rpm and run `sudo dnf \
             install ./pace-remote-*.rpm`. Nothing was changed",
        ),
        "deb" => Some(
            "Pace Remote was installed here as a Debian package, so the system's package \
             manager updates it, not Pace Remote: download the newer .deb and run `sudo apt \
             install ./pace-remote_*.deb`. Nothing was changed",
        ),
        // The Mac app replaces its own bundle from the release's disk image.
        "app" => None,
        _ => Some(
            "this copy of Pace Remote was installed by a package manager, which updates it, \
             not Pace Remote. Nothing was changed",
        ),
    }
}

/// Whether this build also trusts the test key ([`TEST_KEY`]), for
/// trying the update path end to end. Off unless the `test-keys` feature
/// is on; a release must never have it (`pace-release` refuses to sign
/// one with any other key, and the release workflow checks).
pub const TEST_KEYS: bool = cfg!(feature = "test-keys");

/// Written into every test-keys build's version line, so that
/// `pace-release` and the release workflow can find one in an archive.
#[cfg(feature = "test-keys")]
const TEST_KEYS_MARKER: &str = " [PACE-REMOTE-TEST-KEYS-BUILD: TEST KEYS, never for release]";

/// The marker [`version_line`] carries in a test-keys build, built at run
/// time so that a release build does not contain it.
pub fn test_keys_marker() -> String {
    ["PACE", "REMOTE", "TEST", "KEYS", "BUILD"].join("-")
}

/// One line for `--version`.
pub fn version_line() -> String {
    let line = match COMMIT {
        Some(commit) => format!("{VERSION} ({BUILD_CHANNEL}, {commit})"),
        None => format!("{VERSION} ({BUILD_CHANNEL})"),
    };
    #[cfg(feature = "test-keys")]
    let line = line + TEST_KEYS_MARKER;
    line
}

/// Which stream of releases a machine follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// A build of the newest code, made often and signed in CI.
    Nightly,
    /// A release, signed with the stable key.
    Stable,
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Nightly => "nightly",
            Self::Stable => "stable",
        })
    }
}

impl FromStr for Channel {
    type Err = UpdateError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "nightly" => Ok(Self::Nightly),
            "stable" => Ok(Self::Stable),
            other => Err(UpdateError::Malformed(format!("unknown channel {other:?}"))),
        }
    }
}

/// One platform's build of a release: where it is, and what it must be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    /// Where to download it, over `https`.
    pub url: String,
    /// Its size in bytes. A download of any other size is refused.
    pub size: u64,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
}

/// What a channel offers now: one version, and its build for each
/// platform. It is trusted only as the payload of an [`Envelope`] whose
/// signature was checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The channel it was signed for.
    pub channel: Channel,
    /// Semantic version. Nightlies look like `0.4.0-nightly.20261118.1`.
    pub version: String,
    /// The commit it was built from.
    pub commit: String,
    /// Stream protocol version this release speaks.
    pub protocol: u16,
    /// Oldest protocol version it still speaks, so a half-updated fleet
    /// stays reachable.
    pub min_protocol: u16,
    /// When it was signed, in seconds since the Unix epoch. A machine
    /// refuses one older than the newest it has read.
    pub published: u64,
    /// When it stops counting, in the same seconds. Without this an old
    /// signed manifest, replayed by whoever controls the download server,
    /// would say forever that nothing newer exists.
    pub expires: u64,
    /// Keyed by platform, such as `linux-x86_64`.
    pub artifacts: BTreeMap<String, Artifact>,
}

/// A manifest as published.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    /// The manifest's JSON, exactly as signed.
    pub payload: String,
    /// Signatures over `payload`. One from a key trusted for the manifest's
    /// channel is enough.
    pub signatures: Vec<EnvelopeSignature>,
}

/// One signature in an [`Envelope`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvelopeSignature {
    /// Hex of the signer's public key.
    pub key: String,
    /// Hex of the Ed25519 signature over `payload`.
    pub signature: String,
}

/// A public key the app was built to trust, and what it may sign.
#[derive(Debug, Clone, Copy)]
pub struct TrustedKey {
    /// The Ed25519 public key.
    pub key: [u8; 32],
    /// The stable key may sign any channel. A nightly key lives in CI, so
    /// it may sign nightlies only: stealing it cannot forge a stable
    /// release.
    pub stable: bool,
}

/// The keys this build accepts updates from.
///
/// The nightly key's secret half is a secret of the release workflow, with a
/// copy the maintainer keeps offline. The stable key's secret half is kept
/// offline by the maintainer only, so no workflow can sign a stable release.
///
/// There is no other way to add a key: not a file, a setting or an
/// environment variable. A test-keys build adds [`TEST_KEY`].
#[cfg(not(feature = "test-keys"))]
pub const TRUSTED_KEYS: &[TrustedKey] = &[NIGHTLY_KEY, STABLE_KEY];
#[cfg(feature = "test-keys")]
pub const TRUSTED_KEYS: &[TrustedKey] = &[NIGHTLY_KEY, STABLE_KEY, TEST_KEY];

// nightly: 2ead3b3dfac5f168b69d44c8092e384813dfc69d43855cf21d702f91a1963b94
const NIGHTLY_KEY: TrustedKey = TrustedKey {
    key: [
        0x2e, 0xad, 0x3b, 0x3d, 0xfa, 0xc5, 0xf1, 0x68, 0xb6, 0x9d, 0x44, 0xc8, 0x09, 0x2e, 0x38,
        0x48, 0x13, 0xdf, 0xc6, 0x9d, 0x43, 0x85, 0x5c, 0xf2, 0x1d, 0x70, 0x2f, 0x91, 0xa1, 0x96,
        0x3b, 0x94,
    ],
    stable: false,
};

// stable: d04c1d11534a33260b5a39287eb295d992a9827b6fcda23d2b520181364f2885
// Its secret half is kept offline, in the maintainer's password manager.
const STABLE_KEY: TrustedKey = TrustedKey {
    key: [
        0xd0, 0x4c, 0x1d, 0x11, 0x53, 0x4a, 0x33, 0x26, 0x0b, 0x5a, 0x39, 0x28, 0x7e, 0xb2, 0x95,
        0xd9, 0x92, 0xa9, 0x82, 0x7b, 0x6f, 0xcd, 0xa2, 0x3d, 0x2b, 0x52, 0x01, 0x81, 0x36, 0x4f,
        0x28, 0x85,
    ],
    stable: true,
};

/// The test key: its secret half is derived from a public phrase
/// ([`test_signing_key`]), so anyone can sign with it, and only a build
/// with the `test-keys` feature trusts it. Nightlies only.
pub const TEST_KEY: TrustedKey = TrustedKey {
    key: TEST_KEY_PUBLIC,
    stable: false,
};
// test: 57317e8c23f9946e36e6441bfcf9ef495d0ac226f76ecb728539a41e098c2b3c
const TEST_KEY_PUBLIC: [u8; 32] = [
    0x57, 0x31, 0x7e, 0x8c, 0x23, 0xf9, 0x94, 0x6e, 0x36, 0xe6, 0x44, 0x1b, 0xfc, 0xf9, 0xef, 0x49,
    0x5d, 0x0a, 0xc2, 0x26, 0xf7, 0x6e, 0xcb, 0x72, 0x85, 0x39, 0xa4, 0x1e, 0x09, 0x8c, 0x2b, 0x3c,
];

/// Whether `key` is the test key.
pub fn is_test_key(key: &SigningKey) -> bool {
    key.verifying_key().to_bytes() == TEST_KEY_PUBLIC
}

/// The test key's secret half. Public on purpose: it signs nothing a
/// release build trusts.
pub fn test_signing_key() -> SigningKey {
    SigningKey::from_bytes(
        &Sha256::digest(b"paceremote test key: trusted only by test-keys builds").into(),
    )
}

/// Why a manifest or a download is refused.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum UpdateError {
    /// The manifest is not what a manifest looks like.
    #[error("the release manifest is malformed: {0}")]
    Malformed(String),
    /// No signature on it is from a key trusted for this channel.
    #[error("the release manifest is not signed by a key this app trusts for the {0} channel")]
    Untrusted(Channel),
    /// It was signed for another channel than the one this machine follows.
    #[error("the manifest is for the {found} channel, but this device follows {expected}")]
    WrongChannel {
        /// The channel this machine follows.
        expected: Channel,
        /// The channel the manifest names.
        found: Channel,
    },
    #[error(
        "the manifest offers version {offered}, which is not newer than the running \
         {installed}: an update never goes back (to return to the version before the last \
         update, roll back)"
    )]
    /// It offers nothing newer than what runs here.
    NotNewer {
        /// The version running here.
        installed: String,
        /// The version the manifest offers.
        offered: String,
    },
    #[error(
        "the release manifest has expired ({}, by this computer's clock). Either no release has \
         been signed since, or something is replaying an old one to keep this computer from \
         hearing of a newer version. If this computer's clock is wrong, set it right",
        expired_ago(*.ago)
    )]
    /// It is past its end, so it no longer says what the channel offers.
    Expired {
        /// When it stopped counting, in Unix seconds.
        expired: u64,
        /// How many seconds ago that was.
        ago: u64,
    },
    #[error(
        "the release manifest was signed {} before one this computer has already read: \
         something is replaying an old one",
        pace_protocol::text::count(.seen.saturating_sub(*.published).div_ceil(60), "minute")
    )]
    /// It is older than a manifest this machine has already read: an old
    /// manifest served again.
    Replayed {
        /// When this one was signed, in Unix seconds.
        published: u64,
        /// When the newest one read here was signed.
        seen: u64,
    },
    /// The release has no build for this platform.
    #[error("there is no build for {0} in this release")]
    NoArtifact(String),
    /// The downloaded file is not the one the manifest describes.
    #[error("the downloaded archive does not match the manifest ({0})")]
    BadDownload(String),
}

/// How long ago a manifest expired, in words.
fn expired_ago(secs: u64) -> String {
    match secs / 86_400 {
        0 => "today".to_owned(),
        days => format!("{} ago", pace_protocol::text::count(days, "day")),
    }
}

/// What a channel's manifest means for this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// The running version is the one the channel offers. `published` is
    /// when that manifest was signed.
    Current {
        /// When the manifest was signed, in Unix seconds.
        published: u64,
    },
    /// A newer version to download, and the build for this platform.
    Install {
        /// The manifest that offers it.
        manifest: Manifest,
        /// This platform's build in it.
        artifact: Artifact,
    },
}

/// What a machine knows of the time, for judging a manifest's age.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Freshness {
    /// This computer's clock, in seconds since the Unix epoch.
    pub now: u64,
    /// When the newest manifest this machine has read was signed: 0 for
    /// none. A clock set back cannot make an expired manifest count again,
    /// since time never reads earlier than this.
    pub newest_seen: u64,
}

/// How long a manifest counts from when it is signed, unless the release
/// tool is told otherwise: nightlies are signed by the pipeline, stable
/// releases offline by a person.
pub fn default_validity_days(channel: Channel) -> u64 {
    match channel {
        Channel::Nightly => 30,
        Channel::Stable => 180,
    }
}

/// The whole decision on a published manifest: signed by a key this build
/// trusts for its channel, for the channel this machine follows, neither
/// expired nor older than one already read, newer than the running
/// version, with a build for this platform. The archive it names must
/// still pass [`Artifact::check`] once downloaded.
pub fn decide(
    published: &str,
    trusted: &[TrustedKey],
    channel: Channel,
    installed: &str,
    platform: &str,
    fresh: Freshness,
) -> Result<Decision, UpdateError> {
    let manifest = Envelope::from_json(published)?.verify(trusted)?;
    // Before anything is concluded from it, "you are current" above all:
    // that is the answer an old manifest replayed would be there to give.
    if manifest.channel == channel {
        manifest.check_fresh(fresh)?;
    }
    let same = |a: &str, b: &str| matches!((semver::Version::parse(a), semver::Version::parse(b)), (Ok(a), Ok(b)) if a == b);
    if manifest.channel == channel && same(&manifest.version, installed) {
        return Ok(Decision::Current {
            published: manifest.published,
        });
    }
    let artifact = manifest.offer(channel, installed, platform)?.clone();
    Ok(Decision::Install { manifest, artifact })
}

/// Whether `url` may be downloaded from: https, or, in a test-keys build
/// only, plain http to this machine (a local server for trying updates).
pub fn allowed_url(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    TEST_KEYS
        && ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
            .iter()
            .any(|p| url.starts_with(p))
}

fn malformed(e: impl fmt::Display) -> UpdateError {
    UpdateError::Malformed(e.to_string())
}

impl Envelope {
    /// Signs `manifest` with `key`.
    pub fn sign(manifest: &Manifest, key: &SigningKey) -> Self {
        let payload = serde_json::to_string(manifest).expect("manifests always serialize");
        let signature = key.sign(payload.as_bytes());
        Self {
            payload,
            signatures: vec![EnvelopeSignature {
                key: hex::encode(key.verifying_key().to_bytes()),
                signature: hex::encode(signature.to_bytes()),
            }],
        }
    }

    /// Reads an envelope as it is published. Nothing is trusted yet: see
    /// [`Envelope::verify`].
    pub fn from_json(json: &str) -> Result<Self, UpdateError> {
        serde_json::from_str(json).map_err(malformed)
    }

    /// The envelope as it is published.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("envelopes always serialize")
    }

    /// Returns the manifest if a trusted key allowed to sign its channel
    /// signed these exact bytes.
    pub fn verify(&self, trusted: &[TrustedKey]) -> Result<Manifest, UpdateError> {
        let manifest: Manifest = serde_json::from_str(&self.payload).map_err(malformed)?;
        let signed_by_trusted = self.signatures.iter().any(|s| {
            let Some(trust) = trusted.iter().find(|t| hex::encode(t.key) == s.key) else {
                return false;
            };
            if manifest.channel == Channel::Stable && !trust.stable {
                return false;
            }
            let mut sig = [0u8; 64];
            if hex::decode_to_slice(&s.signature, &mut sig).is_err() {
                return false;
            }
            VerifyingKey::from_bytes(&trust.key).is_ok_and(|key| {
                key.verify_strict(self.payload.as_bytes(), &Signature::from_bytes(&sig))
                    .is_ok()
            })
        });
        if signed_by_trusted {
            Ok(manifest)
        } else {
            Err(UpdateError::Untrusted(manifest.channel))
        }
    }
}

impl Manifest {
    /// Refuses a manifest past its expiry, or older than the newest one
    /// this machine has read.
    pub fn check_fresh(&self, fresh: Freshness) -> Result<(), UpdateError> {
        if self.published < fresh.newest_seen {
            return Err(UpdateError::Replayed {
                published: self.published,
                seen: fresh.newest_seen,
            });
        }
        let now = fresh.now.max(fresh.newest_seen);
        if now >= self.expires {
            return Err(UpdateError::Expired {
                expired: self.expires,
                ago: now - self.expires,
            });
        }
        Ok(())
    }

    /// Decides whether this release may replace `installed` on a device
    /// that follows `channel`, and picks the build for `platform`.
    ///
    /// Call it only on a manifest that came out of [`Envelope::verify`].
    pub fn offer(
        &self,
        channel: Channel,
        installed: &str,
        platform: &str,
    ) -> Result<&Artifact, UpdateError> {
        if self.channel != channel {
            return Err(UpdateError::WrongChannel {
                expected: channel,
                found: self.channel,
            });
        }
        let offered = semver::Version::parse(&self.version).map_err(malformed)?;
        let current = semver::Version::parse(installed).map_err(malformed)?;
        // Never go backwards: an old release with a known hole, replayed by
        // whoever controls the download server, must be refused.
        if offered <= current {
            return Err(UpdateError::NotNewer {
                installed: installed.to_owned(),
                offered: self.version.clone(),
            });
        }
        let artifact = self
            .artifacts
            .get(platform)
            .ok_or_else(|| UpdateError::NoArtifact(platform.to_owned()))?;
        if artifact.sha256.len() != 64 || !allowed_url(&artifact.url) {
            return Err(UpdateError::Malformed(
                "an artifact needs an https URL and a SHA-256".into(),
            ));
        }
        Ok(artifact)
    }
}

impl Artifact {
    /// Checks a downloaded file against the manifest before it is installed.
    pub fn check(&self, bytes: &[u8]) -> Result<(), UpdateError> {
        if bytes.len() as u64 != self.size {
            return Err(UpdateError::BadDownload(format!(
                "{} bytes, expected {}",
                bytes.len(),
                self.size
            )));
        }
        if hex::encode(Sha256::digest(bytes)) != self.sha256.to_ascii_lowercase() {
            return Err(UpdateError::BadDownload("SHA-256 differs".into()));
        }
        Ok(())
    }
}

/// Where each channel's manifest is published: the places the release
/// workflow uploads to.
pub const NIGHTLY_MANIFEST: &str =
    "https://github.com/grpace/pace-remote/releases/download/nightly/nightly.json";
/// Where the stable channel's manifest is published.
pub const STABLE_MANIFEST: &str =
    "https://github.com/grpace/pace-remote/releases/latest/download/stable.json";

/// Where `channel`'s manifest is published.
pub fn manifest_url(channel: Channel) -> &'static str {
    match channel {
        Channel::Nightly => NIGHTLY_MANIFEST,
        Channel::Stable => STABLE_MANIFEST,
    }
}

/// Largest manifest read.
pub const MANIFEST_LIMIT: u64 = 1 << 20;
/// The platform name of this build, as used in manifests.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// A new signing key from the operating system's random source.
pub fn generate_key() -> Result<SigningKey, UpdateError> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(malformed)?;
    Ok(SigningKey::from_bytes(&seed))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400;
    const PUBLISHED: u64 = 1_800_000_000;
    /// A day after [`PUBLISHED`], having read nothing before.
    const FRESH: Freshness = Freshness {
        now: PUBLISHED + DAY,
        newest_seen: 0,
    };

    fn manifest(channel: Channel, version: &str) -> Manifest {
        let body = b"pretend this is a release archive";
        Manifest {
            channel,
            version: version.into(),
            commit: "0123abc".into(),
            protocol: 1,
            min_protocol: 0,
            published: PUBLISHED,
            expires: PUBLISHED + 30 * DAY,
            artifacts: BTreeMap::from([(
                "linux-x86_64".to_owned(),
                Artifact {
                    url: "https://example.invalid/pace-linux-x86_64.tar.zst".into(),
                    size: body.len() as u64,
                    sha256: hex::encode(Sha256::digest(body)),
                },
            )]),
        }
    }

    fn trust(key: &SigningKey, stable: bool) -> TrustedKey {
        TrustedKey {
            key: key.verifying_key().to_bytes(),
            stable,
        }
    }

    #[test]
    fn the_built_in_keys_are_valid_and_one_signs_stable() {
        assert!(!TRUSTED_KEYS.is_empty());
        for trusted in TRUSTED_KEYS {
            assert!(VerifyingKey::from_bytes(&trusted.key).is_ok());
        }
        let stable: Vec<_> = TRUSTED_KEYS.iter().filter(|k| k.stable).collect();
        assert_eq!(stable.len(), 1, "exactly one key signs stable releases");
        assert_eq!(stable[0].key, STABLE_KEY.key);
    }

    #[test]
    fn a_signed_manifest_survives_publishing_and_verifies() {
        let key = generate_key().unwrap();
        let m = manifest(Channel::Stable, "1.2.0");
        let published = Envelope::sign(&m, &key).to_json();
        let verified = Envelope::from_json(&published)
            .unwrap()
            .verify(&[trust(&key, true)])
            .unwrap();
        assert_eq!(verified, m);
    }

    #[test]
    fn a_changed_payload_or_unknown_signer_is_refused() {
        let (key, other) = (generate_key().unwrap(), generate_key().unwrap());
        let mut envelope = Envelope::sign(&manifest(Channel::Stable, "1.2.0"), &key);
        assert_eq!(
            envelope.verify(&[trust(&other, true)]),
            Err(UpdateError::Untrusted(Channel::Stable))
        );
        assert_eq!(
            envelope.verify(&[]),
            Err(UpdateError::Untrusted(Channel::Stable))
        );

        // Point the download somewhere else after signing.
        envelope.payload = envelope.payload.replace("example.invalid", "evil.invalid");
        assert_eq!(
            envelope.verify(&[trust(&key, true)]),
            Err(UpdateError::Untrusted(Channel::Stable))
        );
    }

    #[test]
    fn the_nightly_key_cannot_sign_a_stable_release() {
        let nightly_key = generate_key().unwrap();
        let trusted = [trust(&nightly_key, false)];
        let nightly = Envelope::sign(
            &manifest(Channel::Nightly, "1.3.0-nightly.20261118.1"),
            &nightly_key,
        );
        assert!(nightly.verify(&trusted).is_ok());
        let forged = Envelope::sign(&manifest(Channel::Stable, "9.9.9"), &nightly_key);
        assert_eq!(
            forged.verify(&trusted),
            Err(UpdateError::Untrusted(Channel::Stable))
        );
    }

    #[test]
    fn only_a_newer_release_on_the_followed_channel_is_offered() {
        let m = manifest(Channel::Stable, "1.2.0");
        assert!(m.offer(Channel::Stable, "1.1.9", "linux-x86_64").is_ok());
        assert!(matches!(
            m.offer(Channel::Stable, "1.2.0", "linux-x86_64"),
            Err(UpdateError::NotNewer { .. })
        ));
        assert!(matches!(
            m.offer(Channel::Stable, "1.3.0", "linux-x86_64"),
            Err(UpdateError::NotNewer { .. })
        ));
        assert!(matches!(
            m.offer(Channel::Nightly, "1.0.0", "linux-x86_64"),
            Err(UpdateError::WrongChannel { .. })
        ));
        assert_eq!(
            m.offer(Channel::Stable, "1.0.0", "windows-x86_64"),
            Err(UpdateError::NoArtifact("windows-x86_64".into()))
        );
    }

    #[test]
    fn nightlies_order_by_date_then_build_and_sit_below_their_release() {
        let newer = manifest(Channel::Nightly, "1.3.0-nightly.20261119.1");
        assert!(
            newer
                .offer(Channel::Nightly, "1.3.0-nightly.20261118.2", "linux-x86_64")
                .is_ok()
        );
        let same_day = manifest(Channel::Nightly, "1.3.0-nightly.20261118.10");
        assert!(
            same_day
                .offer(Channel::Nightly, "1.3.0-nightly.20261118.9", "linux-x86_64")
                .is_ok()
        );
        assert!(matches!(
            newer.offer(Channel::Nightly, "1.3.0", "linux-x86_64"),
            Err(UpdateError::NotNewer { .. })
        ));
    }

    #[test]
    fn a_download_must_match_the_manifest_exactly() {
        let m = manifest(Channel::Stable, "1.2.0");
        let artifact = &m.artifacts["linux-x86_64"];
        assert!(artifact.check(b"pretend this is a release archive").is_ok());
        assert!(matches!(
            artifact.check(b"pretend this is a release archivE"),
            Err(UpdateError::BadDownload(_))
        ));
        assert!(matches!(
            artifact.check(b"short"),
            Err(UpdateError::BadDownload(_))
        ));
    }

    /// Every decision on the way to installing an update, in one table:
    /// the manifest's signer, what it offers, and the archive downloaded.
    #[test]
    fn what_may_be_installed() {
        let archive = b"pretend this is a release archive".as_slice();
        let (nightly, stranger) = (generate_key().unwrap(), generate_key().unwrap());
        let trusted = [trust(&nightly, false)];
        let p = "linux-x86_64";
        let n = Channel::Nightly;
        let at = |v: &str| manifest(n, v);
        let signed = |m: &Manifest, k: &SigningKey| Envelope::sign(m, k).to_json();
        let tampered = signed(&at("1.3.0-nightly.2"), &nightly).replace("example", "evil");
        let mut plain_http = at("1.3.0-nightly.2");
        plain_http.artifacts.get_mut(p).unwrap().url = "http://example.invalid/a".into();

        type Row<'a> = (
            &'a str,
            String,
            &'a [TrustedKey],
            Channel,
            &'a str,
            &'a str,
            &'a [u8],
        );
        let rows: Vec<(Row, Result<&str, UpdateError>)> = vec![
            (
                (
                    "newer, signed, matching",
                    signed(&at("1.3.0-nightly.2"), &nightly),
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    archive,
                ),
                Ok("install"),
            ),
            (
                (
                    "the running version",
                    signed(&at("1.3.0-nightly.1"), &nightly),
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    archive,
                ),
                Ok("current"),
            ),
            (
                (
                    "older than running",
                    signed(&at("1.2.0-nightly.9"), &nightly),
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    archive,
                ),
                Err(UpdateError::NotNewer {
                    installed: "1.3.0-nightly.1".into(),
                    offered: "1.2.0-nightly.9".into(),
                }),
            ),
            (
                (
                    "an unknown signer",
                    signed(&at("1.3.0-nightly.2"), &stranger),
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    archive,
                ),
                Err(UpdateError::Untrusted(n)),
            ),
            (
                (
                    "changed after signing",
                    tampered,
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    archive,
                ),
                Err(UpdateError::Untrusted(n)),
            ),
            (
                (
                    "stable from the nightly key",
                    signed(&manifest(Channel::Stable, "2.0.0"), &nightly),
                    &trusted,
                    Channel::Stable,
                    "1.0.0",
                    p,
                    archive,
                ),
                Err(UpdateError::Untrusted(Channel::Stable)),
            ),
            (
                (
                    "another channel",
                    signed(&at("1.3.0-nightly.2"), &nightly),
                    &trusted,
                    Channel::Stable,
                    "1.0.0",
                    p,
                    archive,
                ),
                Err(UpdateError::WrongChannel {
                    expected: Channel::Stable,
                    found: n,
                }),
            ),
            (
                (
                    "no build for this platform",
                    signed(&at("1.3.0-nightly.2"), &nightly),
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    "windows-x86_64",
                    archive,
                ),
                Err(UpdateError::NoArtifact("windows-x86_64".into())),
            ),
            (
                (
                    "a plain http download",
                    signed(&plain_http, &nightly),
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    archive,
                ),
                Err(UpdateError::Malformed(
                    "an artifact needs an https URL and a SHA-256".into(),
                )),
            ),
            (
                (
                    "an archive with other bytes",
                    signed(&at("1.3.0-nightly.2"), &nightly),
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    b"pretend this is a release archivE",
                ),
                Err(UpdateError::BadDownload("SHA-256 differs".into())),
            ),
            (
                (
                    "a cut-off archive",
                    signed(&at("1.3.0-nightly.2"), &nightly),
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    b"pretend",
                ),
                Err(UpdateError::BadDownload("7 bytes, expected 33".into())),
            ),
            (
                (
                    "not a manifest",
                    "<html>".into(),
                    &trusted,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    archive,
                ),
                Err(UpdateError::Malformed(
                    "expected value at line 1 column 1".into(),
                )),
            ),
            // The test key's secret is public: only a test-keys build may
            // trust it.
            (
                (
                    "the test key, built-in keys",
                    signed(&at("1.3.0-nightly.2"), &test_signing_key()),
                    TRUSTED_KEYS,
                    n,
                    "1.3.0-nightly.1",
                    p,
                    archive,
                ),
                if TEST_KEYS {
                    Ok("install")
                } else {
                    Err(UpdateError::Untrusted(n))
                },
            ),
        ];
        for ((name, published, trusted, channel, installed, platform, download), expected) in rows {
            let got =
                decide(&published, trusted, channel, installed, platform, FRESH).and_then(|d| {
                    match d {
                        Decision::Current { .. } => Ok("current"),
                        Decision::Install { artifact, .. } => {
                            artifact.check(download).map(|()| "install")
                        }
                    }
                });
            assert_eq!(got, expected, "{name}");
        }
        assert_eq!(
            test_signing_key().verifying_key().to_bytes(),
            TEST_KEY_PUBLIC
        );
        assert!(!allowed_url("http://127.0.0.1:8775/a") || TEST_KEYS);
        assert!(!allowed_url("http://example.invalid/a"));
    }

    /// An old manifest, properly signed, is what someone who controls the
    /// download server would serve to keep a computer from hearing of a
    /// fix: it must stop counting, whatever it offers.
    #[test]
    fn an_old_manifest_cannot_hold_a_computer_back() {
        let key = generate_key().unwrap();
        let trusted = [trust(&key, false)];
        let p = "linux-x86_64";
        let n = Channel::Nightly;
        let old = Envelope::sign(&manifest(n, "1.3.0-nightly.1"), &key).to_json();
        let at = |now, newest_seen| Freshness { now, newest_seen };
        let judge = |fresh| decide(&old, &trusted, n, "1.3.0-nightly.1", p, fresh);

        // In its time it says this machine is current.
        assert!(matches!(
            judge(at(PUBLISHED + DAY, 0)),
            Ok(Decision::Current { .. })
        ));
        // At and past its expiry it says nothing, "current" included.
        for now in [PUBLISHED + 30 * DAY, PUBLISHED + 400 * DAY] {
            assert_eq!(
                judge(at(now, 0)),
                Err(UpdateError::Expired {
                    expired: PUBLISHED + 30 * DAY,
                    ago: now - (PUBLISHED + 30 * DAY),
                })
            );
        }
        // It offers an install no better than it says "current".
        let offering = decide(&old, &trusted, n, "1.2.0", p, at(PUBLISHED + 31 * DAY, 0));
        assert!(matches!(offering, Err(UpdateError::Expired { .. })));

        // Once a newer one was read it is refused while it has not
        // expired, and a clock set back cannot revive it.
        assert_eq!(
            judge(at(PUBLISHED + DAY, PUBLISHED + 2 * DAY)),
            Err(UpdateError::Replayed {
                published: PUBLISHED,
                seen: PUBLISHED + 2 * DAY
            })
        );
        let mut same_day = manifest(n, "1.3.0-nightly.1");
        same_day.expires = PUBLISHED + 3 * DAY;
        let same_day = Envelope::sign(&same_day, &key).to_json();
        assert!(matches!(
            decide(
                &same_day,
                &trusted,
                n,
                "1.3.0-nightly.1",
                p,
                at(PUBLISHED, PUBLISHED + 3 * DAY)
            ),
            Err(UpdateError::Replayed { .. } | UpdateError::Expired { .. })
        ));
        // The dates are signed: moving them breaks the signature.
        let moved = old.replace(
            &format!("expires\\\":{}", PUBLISHED + 30 * DAY),
            &format!("expires\\\":{}", PUBLISHED + 900 * DAY),
        );
        assert_ne!(moved, old);
        assert_eq!(
            decide(
                &moved,
                &trusted,
                n,
                "1.3.0-nightly.1",
                p,
                at(PUBLISHED + 40 * DAY, 0)
            ),
            Err(UpdateError::Untrusted(n))
        );
    }

    #[test]
    fn a_plain_http_download_is_refused() {
        let mut m = manifest(Channel::Stable, "1.2.0");
        m.artifacts.get_mut("linux-x86_64").unwrap().url = "http://example.invalid/x".into();
        assert!(matches!(
            m.offer(Channel::Stable, "1.0.0", "linux-x86_64"),
            Err(UpdateError::Malformed(_))
        ));
    }
}

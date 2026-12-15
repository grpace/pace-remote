//! A release manifest as an updater downloads it (protocol section 12,
//! docs/updates.md): the envelope read and its signatures checked against
//! the keys this build trusts, and the whole decision on it. Raw bytes go
//! to the real keys; a manifest the fuzzer writes is also signed with a
//! key of the target's own and decided on with that key trusted, so the
//! rules behind the signature are reached: channel, expiry, replay,
//! version order and the build for this platform. The input's documents
//! (`pace_fuzz::documents`) are a published envelope, a manifest to sign,
//! and the version installed; the steering bytes are the clocks, the
//! channel, the key's standing and a download.
#![no_main]

use ed25519_dalek::{Signer, SigningKey};
use libfuzzer_sys::fuzz_target;
use pace_update::{
    Channel, Decision, Envelope, EnvelopeSignature, Freshness, TRUSTED_KEYS, TrustedKey, decide,
};

struct Input {
    published: String,
    payload: String,
    stable_key: bool,
    stable_channel: bool,
    installed: String,
    now: u64,
    newest_seen: u64,
    download: Vec<u8>,
}

fn input(data: &[u8]) -> Input {
    let (mut steer, docs) = pace_fuzz::documents(data);
    let doc = |i: usize| docs.get(i).copied().unwrap_or_default().to_owned();
    Input {
        now: steer.arbitrary().unwrap_or_default(),
        newest_seen: steer.arbitrary().unwrap_or_default(),
        stable_key: steer.arbitrary().unwrap_or_default(),
        stable_channel: steer.arbitrary().unwrap_or_default(),
        download: steer.bytes(steer.len()).unwrap_or_default().to_vec(),
        published: doc(0),
        payload: doc(1),
        installed: doc(2),
    }
}

fuzz_target!(|data: &[u8]| {
    let input = input(data);
    let channel = if input.stable_channel {
        Channel::Stable
    } else {
        Channel::Nightly
    };
    let fresh = Freshness {
        now: input.now,
        newest_seen: input.newest_seen,
    };
    let platform = "linux-x86_64";
    for installed in [input.installed.as_str(), "0.1.0"] {
        let _ = decide(
            &input.published,
            TRUSTED_KEYS,
            channel,
            installed,
            platform,
            fresh,
        );
    }
    if let Ok(envelope) = Envelope::from_json(&input.published) {
        let _ = envelope.verify(TRUSTED_KEYS);
        let _ = envelope.to_json();
    }

    let key = SigningKey::from_bytes(&[7; 32]);
    let envelope = Envelope {
        signatures: vec![EnvelopeSignature {
            key: hex(key.verifying_key().as_bytes()),
            signature: hex(&key.sign(input.payload.as_bytes()).to_bytes()),
        }],
        payload: input.payload,
    };
    let trusted = [TrustedKey {
        key: key.verifying_key().to_bytes(),
        stable: input.stable_key,
    }];
    for installed in [input.installed.as_str(), "0.1.0"] {
        let decided = decide(
            &envelope.to_json(),
            &trusted,
            channel,
            installed,
            platform,
            fresh,
        );
        if let Ok(Decision::Install { manifest, artifact }) = decided {
            assert_eq!(
                manifest.channel, channel,
                "a manifest for another channel installs"
            );
            assert!(
                input.stable_key || channel != Channel::Stable,
                "a nightly key signs a stable release"
            );
            assert!(
                manifest.published >= fresh.newest_seen,
                "a replayed manifest installs"
            );
            assert!(
                fresh.now.max(fresh.newest_seen) < manifest.expires,
                "an expired manifest installs"
            );
            let offered = semver::Version::parse(&manifest.version).expect("a version");
            let current = semver::Version::parse(installed).expect("a version");
            assert!(offered > current, "an update goes backwards");
            assert!(pace_update::allowed_url(&artifact.url));
            let _ = artifact.check(&input.download);
        }
    }
});

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

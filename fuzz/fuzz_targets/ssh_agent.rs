//! SSH with device keys (docs/architecture.md, "SSH and SFTP"): the
//! ssh-agent's requests, which sign only a login with this device's own
//! key, and the keys and host certificates an SSH client is shown and
//! checks against the roster.
//! Structure-aware: login requests are built around the fuzzer's fields,
//! and host certificates are signed by the target's device key with the
//! fuzzer's names and times, then changed, so both checks are met and
//! missed at every field.
#![no_main]

use arbitrary::Arbitrary;
use base64::Engine as _;
use libfuzzer_sys::fuzz_target;
use pace_network::fleet::Roster;
use pace_ssh::{agent, key};
use std::sync::OnceLock;

const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;

#[derive(Arbitrary, Debug)]
struct Input {
    /// A request as a client sends it, or one built from the fields below.
    raw: Option<Vec<u8>>,
    session: Vec<u8>,
    user: Vec<u8>,
    service: Option<Vec<u8>>,
    method: u8,
    flag: u8,
    algorithm: Option<Vec<u8>>,
    blob: Option<Vec<u8>>,
    host_key: Vec<u8>,
    trailing: Vec<u8>,
    /// A host certificate's names and validity, and then a change.
    principals: Vec<String>,
    valid_after: u64,
    valid_before: u64,
    now: u64,
    flip: Option<(u16, u8)>,
    /// A key or certificate as text, as OpenSSH hands one over.
    shown: String,
}

fn put(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s);
}

fn device() -> &'static key::DeviceKey {
    static KEY: OnceLock<key::DeviceKey> = OnceLock::new();
    KEY.get_or_init(|| key::DeviceKey::of(pace_fuzz::identity()))
}

/// A roster with this device as the host `desk`.
fn roster() -> &'static Roster {
    static ROSTER: OnceLock<Roster> = OnceLock::new();
    ROSTER.get_or_init(|| {
        let json = serde_json::json!({
            "fleet": "", "root": "", "version": 1,
            "members": [{"name": "desk", "host": device().fingerprint().to_string(), "added": 0}],
        });
        serde_json::from_value(json).expect("a roster")
    })
}

fuzz_target!(|input: Input| {
    let device = device();
    let mut data = Vec::new();
    put(&mut data, &input.session);
    data.push(50);
    put(&mut data, &input.user);
    put(
        &mut data,
        input.service.as_deref().unwrap_or(b"ssh-connection"),
    );
    let hostbound = input.method % 3 == 1;
    put(
        &mut data,
        match input.method % 3 {
            0 => b"publickey".as_slice(),
            1 => b"publickey-hostbound-v00@openssh.com",
            _ => b"password",
        },
    );
    data.push(input.flag);
    put(
        &mut data,
        input
            .algorithm
            .as_deref()
            .unwrap_or(key::KEY_TYPE.as_bytes()),
    );
    put(
        &mut data,
        &input.blob.clone().unwrap_or_else(|| device.public_blob()),
    );
    if hostbound {
        put(&mut data, &input.host_key);
    }
    data.extend_from_slice(&input.trailing);
    let request = input.raw.clone().unwrap_or_else(|| {
        let mut r = vec![SIGN_REQUEST];
        put(&mut r, &device.public_blob());
        put(&mut r, &data);
        r.extend_from_slice(&0u32.to_be_bytes());
        r
    });
    let answer = agent::answer(device, "fuzz", &request);
    if answer.first() == Some(&SIGN_RESPONSE) {
        // Only a login with this very key is ever signed.
        let mut r = &request[1..];
        let mut string = || {
            let len = u32::from_be_bytes(r.get(..4)?.try_into().ok()?) as usize;
            let s = r.get(4..4 + len)?;
            r = &r[4 + len..];
            Some(s)
        };
        let (_, signed) = (string(), string().expect("a sign request carries data"));
        assert!(
            agent::login_request(device, signed).is_ok(),
            "the agent signed something that is not a login with its key"
        );
    }
    let _ = agent::login_request(device, &data);

    // Host certificates: made by the device key, then judged.
    let names: Vec<&str> = input
        .principals
        .iter()
        .map(String::as_str)
        .take(8)
        .collect();
    let point = device.point().to_vec();
    if let Ok(mut cert) = key::sign_host_certificate(
        device,
        &point,
        &names,
        input.valid_after,
        input.valid_before,
    ) {
        let changed = match input.flip {
            Some((at, xor)) if xor != 0 => {
                let at = usize::from(at) % cert.len();
                cert[at] ^= xor;
                true
            }
            _ => false,
        };
        let trusted = key::host_certificate_trusted(roster(), "desk", &cert, input.now);
        if !changed {
            let named = names.iter().any(|n| n.eq_ignore_ascii_case("desk"));
            let valid = input.valid_after <= input.now && input.now < input.valid_before;
            assert_eq!(
                trusted.is_ok(),
                named && valid,
                "a certificate judged wrongly: {trusted:?}"
            );
        }
        let _ = (
            key::certificate_subject(&cert),
            key::certificate_signer(&cert),
        );
    }

    let blob = base64::engine::general_purpose::STANDARD
        .decode(input.shown.trim())
        .unwrap_or_default();
    let _ = key::fingerprint_of_blob(&blob);
    let _ = key::host_certificate_trusted(roster(), "desk", &blob, input.now);
    let _ = key::host_key_trusted(roster(), "desk", key::KEY_TYPE, &input.shown);
    let _ = (
        key::certificate_subject(&blob),
        key::certificate_signer(&blob),
    );
});

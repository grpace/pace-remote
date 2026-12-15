//! Test vectors for identity and the fleet, as printed in
//! `docs/protocol.md`. ECDSA signatures are randomized, so the signed
//! documents here were made once with a throwaway test root key and are
//! checked, not reproduced: the stored signature verifies, both through
//! this crate and by hand from the bytes the document says are signed, and
//! a one-byte change fails.

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use pace_network::{
    DevicePublic, Fingerprint,
    fleet::{FleetError, RootPublic, SignedRemoval},
    join::JoinCode,
    pairing::{self, Side},
    recovery::{self, RecoveryCode, SignedSuccession},
};
use ring::{hmac, signature};
use rustls_pki_types::CertificateDer;
use sha2::{Digest, Sha256};

fn unhex(text: &str) -> Vec<u8> {
    hex::decode(text.split_whitespace().collect::<String>()).unwrap()
}

/// A device certificate as `Identity` makes them (rcgen, P-256), and its
/// SubjectPublicKeyInfo, which starts at byte 0x97 of it.
const CERT: &str = "3082015f30820105a00302010202147f3a06d31448481f70b0a206ab056b79e2f12dd9300a06082a8648ce3d0403023021311f301d06035504030c16726367656e2073656c66207369676e656420636572743020170d3735303130313030303030305a180f34303936303130313030303030305a3021311f301d06035504030c16726367656e2073656c66207369676e656420636572743059301306072a8648ce3d020106082a8648ce3d030107034200045d0dbab837fce0b1908391e58129a7517423f2ac3f8e360abee81a100eed0e9d223ff6aa805f5a7c4bbd9b27c3a2f40a85d06ebc2384fb1195049a9273efe317a319301730150603551d11040e300c820a7061636572656d6f7465300a06082a8648ce3d0403020348003045022033a24e88f4e33127b71facf618e59656c35e4d7d3fb865c4812916f6a4486c75022100848dd7c02314d9ffb579a58f6c4e1206ec537e06f5efc3e93cae53091b2af200";
const SPKI: &str = "3059301306072a8648ce3d020106082a8648ce3d030107034200045d0dbab837fce0b1908391e58129a7517423f2ac3f8e360abee81a100eed0e9d223ff6aa805f5a7c4bbd9b27c3a2f40a85d06ebc2384fb1195049a9273efe317";
const DESK: &str = "sha256:2847401ec3f124da3aeef8b8b28e850fd3dca128e87f399b5b831920e2d4dfc5";

/// The test fleet's root public key, and its fleet ID.
const ROOT: &str =
    "BPiuYGrCv93vWzNngXup0Iux77GT7Sb32w5LNj+96YWfLZo7D9fEoxPmFBQZ1MjfjLCzMG6ugXFBD7wjz+1sFGc=";
const FLEET: &str = "f5800109e1a21ae5";

const ROSTER: &str = r#"{
  "roster": "{\n  \"fleet\": \"f5800109e1a21ae5\",\n  \"root\": \"BPiuYGrCv93vWzNngXup0Iux77GT7Sb32w5LNj+96YWfLZo7D9fEoxPmFBQZ1MjfjLCzMG6ugXFBD7wjz+1sFGc=\",\n  \"version\": 3,\n  \"members\": [\n    {\n      \"name\": \"desk\",\n      \"host\": \"sha256:2847401ec3f124da3aeef8b8b28e850fd3dca128e87f399b5b831920e2d4dfc5\",\n      \"address\": \"desk:47600\",\n      \"admin\": false,\n      \"added\": 1763456789\n    },\n    {\n      \"name\": \"laptop\",\n      \"viewer\": \"sha256:2222222222222222222222222222222222222222222222222222222222222222\",\n      \"admin\": false,\n      \"added\": 1763456789\n    }\n  ],\n  \"removed\": [\n    \"sha256:3333333333333333333333333333333333333333333333333333333333333333\"\n  ]\n}",
  "signature": "OPXowYHhdCi9ml9TsL8M9m7MLMlgFdXQbxV+viiFRX8FU2ZO3FH+ZBxc8BkffjFQwj6wNfy00qg7JEkY47tLsw=="
}"#;

fn root() -> RootPublic {
    RootPublic::from_base64(ROOT).unwrap()
}

/// Checks a signed envelope by hand: the signature is ECDSA P-256 with
/// SHA-256, 64 bytes r || s, over `context` followed by the inner text.
fn verifies_by_hand(signed: &str, field: &str, context: &[u8]) -> bool {
    let envelope: serde_json::Value = serde_json::from_str(signed).unwrap();
    let mut message = context.to_vec();
    message.extend_from_slice(envelope[field].as_str().unwrap().as_bytes());
    let sig = B64.decode(envelope["signature"].as_str().unwrap()).unwrap();
    let point = B64.decode(ROOT).unwrap();
    signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &point)
        .verify(&message, &sig)
        .is_ok()
}

/// `signed` with its first `from` replaced: one byte changed.
fn tamper(signed: &str, from: &str, to: &str) -> String {
    assert!(signed.contains(from), "{from}");
    signed.replacen(from, to, 1)
}

/// Section 3.1: a fingerprint is the SHA-256 of the certificate's
/// SubjectPublicKeyInfo, DER, written `sha256:` and lowercase hex.
#[test]
fn device_fingerprint() {
    let cert = unhex(CERT);
    let fp = Fingerprint::of_certificate(&CertificateDer::from(cert.clone())).unwrap();
    assert_eq!(fp.to_string(), DESK);
    assert_eq!(fp.as_bytes()[..], Sha256::digest(unhex(SPKI))[..]);
    assert_eq!(cert[0x97..0x97 + 91], unhex(SPKI)[..]);
    assert_eq!(DESK.parse::<Fingerprint>().unwrap(), fp);
}

/// A certificate whose key structure holds more than the key (found by
/// the `certificates` fuzz target: the key's length byte cut from 66 to 2)
/// is refused, not pinned as the part one parser read while the handshake
/// is checked against the whole.
#[test]
fn certificate_with_bytes_after_its_key_is_refused() {
    let mut cert = unhex(CERT);
    assert_eq!(cert[0x97 + 23..0x97 + 25], [0x03, 0x42]);
    cert[0x97 + 24] = 0x02;
    let cert = CertificateDer::from(cert);
    assert!(Fingerprint::of_certificate(&cert).is_err());
    assert!(DevicePublic::of_certificate(&cert).is_none());
}

/// Section 10.1: the fleet ID is the first 8 bytes of the SHA-256 of the
/// root key's 65-byte point.
#[test]
fn fleet_id() {
    assert_eq!(root().fleet_id(), FLEET);
    assert_eq!(
        hex::encode(&Sha256::digest(B64.decode(ROOT).unwrap())[..8]),
        FLEET
    );
}

/// Section 10.2: a signed roster.
#[test]
fn signed_roster() {
    let roster = root().verify(ROSTER).unwrap();
    assert_eq!((roster.fleet.as_str(), roster.version), (FLEET, 3));
    assert!(roster.trusts_host(&DESK.parse().unwrap()));
    assert!(roster.admits_viewer(&Fingerprint::from_bytes([0x22; 32])));
    assert!(roster.is_removed(&Fingerprint::from_bytes([0x33; 32])));
    assert!(verifies_by_hand(
        ROSTER,
        "roster",
        b"paceremote roster v1\0"
    ));
    // The removal context does not verify a roster signature.
    assert!(!verifies_by_hand(
        ROSTER,
        "roster",
        b"paceremote removal v1\0"
    ));

    for (from, to) in [
        (r#"\"version\": 3"#, r#"\"version\": 4"#),
        ("desk:47600", "desk:47601"),
        ("OPXowYHh", "OPXowYHi"),
    ] {
        assert!(matches!(
            root().verify(&tamper(ROSTER, from, to)),
            Err(FleetError::BadSignature)
        ));
    }
}

/// The throwaway root key that signed the removal statement of section
/// 10.3, and its fleet ID. Its private half was not kept.
const REMOVAL_ROOT: &str =
    "BIJ8feKtQ+1bkNFhE1arWnl9Duj0IXkWp8ez6tRL7mJ+hQRAYwjFyYQXvGMPoZHTj6Ml699Ho1ReCHJYlMPhXKA=";
const REMOVAL_FLEET: &str = "877889a456704e06";
const REMOVAL: &str = r#"{"statement":"{\"fleet\":\"877889a456704e06\",\"keys\":[\"sha256:3333333333333333333333333333333333333333333333333333333333333333\"],\"version\":3,\"replaced\":false}","signature":"PdobC3FZCTBbcE3iN+eq6haQHIkGkQgGgM1vXDrGb9kTJGKDB7PReyberbHu2Y+8XiE+gy3/Uekxaqnqcy8Cwg=="}"#;

/// Section 10.3: a removal statement, checked and tampered.
#[test]
fn removal_statement() {
    let throwaway = RootPublic::from_base64(REMOVAL_ROOT).unwrap();
    assert_eq!(throwaway.fleet_id(), REMOVAL_FLEET);
    let signed = SignedRemoval::from_text(REMOVAL).unwrap();
    let st = signed.verify(&throwaway).unwrap();
    assert_eq!(
        (st.fleet.as_str(), st.keys, st.version, st.replaced),
        (
            REMOVAL_FLEET,
            vec![Fingerprint::from_bytes([0x33; 32])],
            3,
            false
        )
    );
    // By hand: the context, then the statement's bytes.
    let mut message = b"paceremote removal v1\0".to_vec();
    assert_eq!(
        hex::encode(&message),
        "7061636572656d6f74652072656d6f76616c20763100"
    );
    message.extend_from_slice(signed.statement.as_bytes());
    let sig = B64.decode(&signed.signature).unwrap();
    let point = B64.decode(REMOVAL_ROOT).unwrap();
    assert!(
        signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &point)
            .verify(&message, &sig)
            .is_ok()
    );
    // The roster's context does not verify it, nor does another root.
    let mut roster_context = b"paceremote roster v1\0".to_vec();
    roster_context.extend_from_slice(signed.statement.as_bytes());
    assert!(
        signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &point)
            .verify(&roster_context, &sig)
            .is_err()
    );
    assert!(signed.verify(&root()).is_err());
    for (from, to) in [
        (r#"\"version\":3"#, r#"\"version\":4"#),
        ("PdobC3FZ", "PdobC3FA"),
    ] {
        let changed = SignedRemoval::from_text(&tamper(REMOVAL, from, to)).unwrap();
        assert!(matches!(
            changed.verify(&throwaway),
            Err(FleetError::BadSignature)
        ));
    }
}

/// Section 10.5: a join code: where the machine waits and its secret,
/// with a 5-bit check. A tailnet address on the default port is 10
/// characters; any other IPv4 address and port 16.
#[test]
fn join_code() {
    let short = JoinCode::new("100.101.2.3:47602".parse().unwrap())
        .unwrap()
        .with_secret(0x12_3456);
    assert_eq!(short.to_string(), "JG40S-4D2PT");
    let long = JoinCode::new("127.0.4.9:49602".parse().unwrap())
        .unwrap()
        .with_secret(0x12_3456);
    assert_eq!(long.to_string(), "FW00-82E1-R8J6-HB0J");
    for code in [&short, &long] {
        assert_eq!(&JoinCode::parse(&code.to_string()).unwrap(), code);
    }
    // Read as typed: lower case, spaces, and O for 0, I and L for 1.
    let typed = short.to_string().to_lowercase().replace('-', " ");
    assert_eq!(JoinCode::parse(&typed).unwrap(), short);
}

/// Section 10.4: the pairing proofs, checked against an independent run
/// of SPAKE2 (the `spake2` crate, Ed25519 group) playing the admin: A is
/// the admin's key, B the joining machine's, the password
/// `paceremote join v1\0` and the code's secret as 4 bytes, big-endian,
/// and each proof HMAC-SHA256 under the shared key over the
/// side's label and the connection's exporter value.
#[test]
fn pairing_proofs() {
    use spake2::{Ed25519Group, Identity, Password, Spake2};
    let (admin, host) = (
        Fingerprint::from_bytes([1; 32]),
        Fingerprint::from_bytes([2; 32]),
    );
    let exporter = [0x5a; 32];
    let password = b"paceremote join v1\0\x00\x12\x34\x56";
    let (reference, admin_msg) = Spake2::<Ed25519Group>::start_a(
        &Password::new(password),
        &Identity::new(admin.as_bytes()),
        &Identity::new(host.as_bytes()),
    );
    assert_eq!((admin_msg.len(), admin_msg[0]), (33, b'A'));
    let (ours, host_msg) = pairing::start(Side::Joiner, password, &admin, &host);
    assert_eq!((host_msg.len(), host_msg[0]), (33, b'B'));
    let key = reference.finish(&host_msg).unwrap();
    let proofs = ours.finish(&admin_msg, &exporter).unwrap();

    let proof = |label: &[u8]| {
        let mut message = label.to_vec();
        message.extend_from_slice(&exporter);
        hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &key), &message)
            .as_ref()
            .to_vec()
    };
    assert_eq!(proofs.mine(), proof(b"paceremote pair host"));
    assert!(proofs.check(&proof(b"paceremote pair admin")));
    assert!(!proofs.check(&proof(b"paceremote pair host")));
}

/// Section 10.10: a guest's proofs, against an independent run of SPAKE2
/// playing the guest: A is the guest's key, B the host's, the password
/// `paceremote guest v1\0`, the invite's number as 4 bytes, big-endian,
/// and its secret's 10 bytes, and each proof HMAC-SHA256 under the shared
/// key over the side's label and the connection's exporter value. What
/// is refused in a proof's place: another secret, another invite's
/// number, another connection, and a proof made in a joining exchange.
#[test]
fn guest_proofs() {
    use pace_network::guest;
    use spake2::{Ed25519Group, Identity, Password, Spake2};
    let (device, host) = (
        Fingerprint::from_bytes([1; 32]),
        Fingerprint::from_bytes([2; 32]),
    );
    let exporter = [0x5a; 32];
    let secret = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x32];
    let password = guest::password(0x1234_5678, &secret);
    assert_eq!(
        password,
        b"paceremote guest v1\0\x12\x34\x56\x78\x01\x23\x45\x67\x89\xab\xcd\xef\x10\x32"
    );
    let proof_under = |key: &[u8], label: &[u8], exporter: &[u8]| {
        let mut message = label.to_vec();
        message.extend_from_slice(exporter);
        hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), &message)
            .as_ref()
            .to_vec()
    };
    // The reference plays the guest with `password`, and this
    // implementation's host answers with `held`.
    let run = |password: &[u8], held: &[u8]| {
        let (reference, device_msg) = Spake2::<Ed25519Group>::start_a(
            &Password::new(password),
            &Identity::new(device.as_bytes()),
            &Identity::new(host.as_bytes()),
        );
        let (ours, host_msg) = pairing::start_as(Side::Joiner, held, &device, &host, guest::LABELS);
        assert_eq!((host_msg.len(), host_msg[0]), (33, b'B'));
        let key = reference.finish(&host_msg).unwrap();
        (key, ours.finish(&device_msg, &exporter).unwrap())
    };
    let (key, proofs) = run(&password, &password);
    assert_eq!(
        proofs.mine(),
        proof_under(&key, b"paceremote guest host", &exporter)
    );
    assert!(proofs.check(&proof_under(&key, b"paceremote guest device", &exporter)));
    // The host's own proof handed back, a proof for another connection,
    // and one made as an admin device adding a machine.
    assert!(!proofs.check(&proof_under(&key, b"paceremote guest host", &exporter)));
    assert!(!proofs.check(&proof_under(&key, b"paceremote guest device", &[0x5b; 32])));
    assert!(!proofs.check(&proof_under(&key, b"paceremote pair admin", &exporter)));
    // A wrong secret, and the right secret for another invite's number.
    let mut wrong = secret;
    wrong[9] ^= 1;
    for held in [
        guest::password(0x1234_5678, &wrong),
        guest::password(0x1234_5679, &secret),
    ] {
        let (key, proofs) = run(&password, &held);
        assert!(!proofs.check(&proof_under(&key, b"paceremote guest device", &exporter)));
    }
}

/// Section 10.4: a pairing host's proof that its machine holds a viewing
/// key, made once with a throwaway key over the exporter value 0x5a * 32.
#[test]
fn pairing_viewer_proof() {
    const VIEWER_SPKI: &str = "3059301306072a8648ce3d020106082a8648ce3d03010703420004\
        1a93d66328fff83524fdd2dbd161bdfd05afa26c56c8614cf47d082a028ab62e\
        a9f22f73aca235222ec5630c9c6389f9647b657f20de45e534fd0bab03c66a10";
    const VIEWER_PROOF: &str = "d5b0055f83eb8af21ac6bad796353954cdd9e462dd686024253e31c08fa67fe2\
        11a0763cae71341b315d8acae47c8710ddeb9a10d3a3c290a0ec5201cb9f4072";
    const VIEWER: &str = "sha256:8c24c171cd5edf29fa4b78f34749460fe73c80a597db44a897b5b852e1a32523";
    let exporter = [0x5a; 32];
    let key = pace_protocol::control::ViewerKey {
        key: unhex(VIEWER_SPKI),
        proof: unhex(VIEWER_PROOF),
    };
    assert_eq!(
        pairing::check_viewer(&key, &exporter).map(|f| f.to_string()),
        Some(VIEWER.to_owned())
    );
    // By hand: the signed message is the context, then the exporter value.
    let mut message = b"paceremote pair viewer v1\0".to_vec();
    message.extend_from_slice(&exporter);
    signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &key.key[26..])
        .verify(&message, &key.proof)
        .unwrap();
    // Another connection, or one changed byte of the proof, fails.
    assert_eq!(pairing::check_viewer(&key, &[0x5b; 32]), None);
    let mut bent = key.clone();
    bent.proof[0] ^= 1;
    assert_eq!(pairing::check_viewer(&bent, &exporter), None);
}

/// The recovery code of section 10.7's examples: 18 bytes of 0x07.
const RECOVERY_CODE: &str = "0w3g-e1r7-0w3g-e1r7-0w3g-e1r7-0w3g-eeyh";
const RECOVERY_KEY: &str = "p1hd+AFXKoiEt2EpIVueM/hOb+cFBkyGryIsjfjGga4=";
/// The first succession of a chain: the recovery key above made the
/// recovery key of a fleet whose root key is a throwaway one (its private
/// half was not kept), which signed it too.
const FIRST_SUCCESSION: &str = r#"{"statement":"{\"seq\":1,\"root\":\"BEdqnpV3bZ22DBppTNJO7IG4geIQdVtmhpbCneyihETMc6Ucdu+vsQPCiQd2mlyxwG3AKkCF7wBJXahKvo8WCCU=\",\"recovery\":\"p1hd+AFXKoiEt2EpIVueM/hOb+cFBkyGryIsjfjGga4=\",\"time\":1763456789}","signature":"SvoxcKgAFlwaCJIxehosO/2qlDgZ9kjWOHALr/P/ArbSyQivyAXX5nPu46cLvLTpmMtkRp+ibgvOOkvg8pTrDw==","root_signature":"5qATE/FKmOIk2nmK1+kCBqmCl6iko1fzdWtKqCIJSmy+lovwTmasvMpRR7MANM/08FiD+CHIYkbjkNFQhke0pA=="}"#;
/// The second: the same recovery key names the test fleet's root key.
const SECOND_SUCCESSION: &str = r#"{"statement":"{\"seq\":2,\"root\":\"BPiuYGrCv93vWzNngXup0Iux77GT7Sb32w5LNj+96YWfLZo7D9fEoxPmFBQZ1MjfjLCzMG6ugXFBD7wjz+1sFGc=\",\"recovery\":\"p1hd+AFXKoiEt2EpIVueM/hOb+cFBkyGryIsjfjGga4=\",\"time\":1763460389}","signature":"LgsS4LcpyCfBM0hAZun8OawyMK5d7s9qux8OhG4kcK+wRikruV7JF97+2jinWxjJKZ7yGigbCg5iJNwAjN8KAw=="}"#;
const RECOVERY_PROOF: &str =
    "mDNytGRAjgNA6+Ghy9E0WZtKpZErbcaMJskUBy72vQd7dfrbSDulj7VmS/31C1V8sV98ykPzBQDFdzH2Um5NCA==";

/// Section 10.7: the recovery code, the key it stands for, a chain of two
/// successions followed and tampered with, and a recovery proof. Ed25519
/// signatures are not randomized, so the recovery key's are reproduced
/// here; the root key's signature on the first statement is checked.
#[test]
fn recovery_code_and_succession() {
    let code = RecoveryCode::parse(RECOVERY_CODE).unwrap();
    assert_eq!(code, RecoveryCode::from_secret([7; 18]));
    assert_eq!(code.to_string(), RECOVERY_CODE);
    let key = code.key();
    assert_eq!(key.public().to_base64(), RECOVERY_KEY);
    // The key by hand: the seed is SHA-256 of the context and the secret.
    let mut seed = Sha256::new();
    seed.update(b"paceremote recovery key v1\0");
    seed.update([7u8; 18]);
    let by_hand = signature::Ed25519KeyPair::from_seed_unchecked(&seed.finalize()).unwrap();
    assert_eq!(
        B64.encode(signature::KeyPair::public_key(&by_hand)),
        RECOVERY_KEY
    );

    let first: SignedSuccession = serde_json::from_str(FIRST_SUCCESSION).unwrap();
    let second: SignedSuccession = serde_json::from_str(SECOND_SUCCESSION).unwrap();
    let origin = RootPublic::from_base64(&first.claimed().unwrap().root).unwrap();
    assert_eq!(origin.fleet_id(), "4909052aa6d58336");
    // The recovery key's signatures, reproduced and checked by hand.
    assert_eq!(
        key.succeed(2, &root(), &key.public(), 1_763_460_389),
        second
    );
    let mut message = b"paceremote succession v1\0".to_vec();
    message.extend_from_slice(second.statement.as_bytes());
    assert_eq!(B64.encode(by_hand.sign(&message)), second.signature);
    // A device holding the throwaway root key and no recovery key follows
    // both; one that pinned the first follows the second.
    let chain = [first.clone(), second.clone()];
    let followed = recovery::follow(&origin, &[], &chain).unwrap();
    assert!(followed.rotated);
    assert_eq!(followed.root.fleet_id(), FLEET);
    assert_eq!(
        recovery::follow(&origin, std::slice::from_ref(&first), &chain)
            .unwrap()
            .root,
        root()
    );
    // One byte of either statement changed, or the first without the root
    // key's signature, or checked by a device holding another root key.
    for (from, to) in [("\"seq\":1", "\"seq\":2"), ("1763456789", "1763456780")] {
        let mut changed = first.clone();
        changed.statement = tamper(&first.statement, from, to);
        assert!(recovery::follow(&origin, &[], &[changed]).is_err());
    }
    let mut changed = second.clone();
    changed.statement = tamper(&second.statement, "1763460389", "1763460380");
    assert!(
        recovery::follow(
            &origin,
            std::slice::from_ref(&first),
            &[first.clone(), changed]
        )
        .is_err()
    );
    let mut unsigned = first.clone();
    unsigned.root_signature = None;
    assert!(recovery::follow(&origin, &[], &[unsigned]).is_err());
    assert!(matches!(
        recovery::follow(&root(), &[], std::slice::from_ref(&first)),
        Err(FleetError::BadSignature)
    ));

    // The proof: 32 bytes of 0x05 as the exporter value, the host `desk`
    // of section 3.1, a caller whose key is 32 bytes of 0x22.
    let (host, caller): (Fingerprint, Fingerprint) =
        (DESK.parse().unwrap(), Fingerprint::from_bytes([0x22; 32]));
    let proof = key.proof(&[5; 32], &host, &caller);
    assert_eq!(B64.encode(&proof), RECOVERY_PROOF);
    let mut message = b"paceremote recover v1\0".to_vec();
    message.extend_from_slice(&[5; 32]);
    message.extend_from_slice(host.as_bytes());
    message.extend_from_slice(caller.as_bytes());
    assert_eq!(message.len(), 22 + 96);
    assert_eq!(B64.encode(by_hand.sign(&message)), RECOVERY_PROOF);
    assert!(key.public().check_proof(&[5; 32], &host, &caller, &proof));
}

/// Section 11.1: one line of a host's audit log, its hash by hand, and a
/// witness taking it (section 11.3).
#[test]
fn audit_entry() {
    use pace_network::witness::{Entry, GENESIS, Line, Store, hash_of, parse};
    let entry = Entry {
        seq: 1,
        time: "2026-11-19T16:21:35Z".into(),
        device: "laptop".into(),
        node: "laptop".into(),
        action: "kept_new".into(),
        summary: "build".into(),
        result: "ok".into(),
        prev: GENESIS.into(),
        key: Some("sha256:4444444444444444444444444444444444444444444444444444444444444444".into()),
        step: None,
        of: None,
    };
    let hashed = r#"{"seq":1,"time":"2026-11-19T16:21:35Z","device":"laptop","node":"laptop","action":"kept_new","summary":"build","result":"ok","prev":"0000000000000000000000000000000000000000000000000000000000000000","key":"sha256:4444444444444444444444444444444444444444444444444444444444444444"}"#;
    assert_eq!(serde_json::to_string(&entry).unwrap(), hashed);
    let hash = hex::encode(Sha256::digest(hashed.as_bytes()));
    assert_eq!(hash, AUDIT_HASH);
    assert_eq!(hash_of(&entry), hash);
    // The line as the host writes it: the entry, its hash, and the
    // host's own signature over that hash. ECDSA is randomized, so the
    // signature is not a fixed vector; what is pinned is that the host's
    // key verifies it and nobody else's does.
    let host_key = pace_network::Identity::generate().unwrap();
    let signature = pace_network::witness::sign_line(&host_key, 1, &hash).unwrap();
    let line = serde_json::to_string(&Line {
        entry,
        hash: hash.clone(),
        signature: Some(signature.clone()),
    })
    .unwrap();
    assert_eq!(
        line,
        format!(
            "{},\"hash\":\"{AUDIT_HASH}\",\"signature\":\"{signature}\"}}",
            &hashed[..hashed.len() - 1]
        )
    );
    assert!(parse(&line).is_some());
    assert!(parse(&line.replace("\"build\"", "\"built\"")).is_none());
    assert!(pace_network::witness::signed_by(
        &parse(&line).unwrap(),
        &host_key.public()
    ));

    // A witness keeps only what the host it keeps for signed: the line as
    // written, and nothing a witness could have written itself.
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let stranger = pace_network::Identity::generate().unwrap();
    // Another host's key over the same line: refused, and nothing kept.
    assert!(
        store
            .take(
                &stranger.public(),
                std::slice::from_ref(&line),
                1_763_569_295
            )
            .is_err()
    );
    assert_eq!(
        store
            .read(&stranger.public().fingerprint(), None, 10)
            .unwrap()
            .total,
        0
    );
    // A line with the signature taken off: refused the same way.
    let bare = serde_json::to_string(&Line {
        entry: parse(&line).unwrap().entry,
        hash,
        signature: None,
    })
    .unwrap();
    assert!(
        store
            .take(&host_key.public(), &[bare], 1_763_569_295)
            .is_err()
    );
    // The line as the host wrote it: taken, and handed back as the proof
    // that the witness holds it.
    assert_eq!(
        store.take(
            &host_key.public(),
            std::slice::from_ref(&line),
            1_763_569_295
        ),
        Ok(1)
    );
    let source = host_key.public().fingerprint();
    let (seq, proof) = store.newest(&source);
    assert_eq!((seq, proof.as_deref()), (1, Some(line.as_str())));
    let holds = pace_network::witness::Holds { seq, line: proof };
    assert_eq!(holds.proved(&host_key.public()), Some(1));
    // A witness that claims a number it cannot show a signed line for
    // proves nothing, whatever the number.
    let lying = pace_network::witness::Holds {
        seq: u64::MAX,
        line: Some(line),
    };
    assert_eq!(lying.proved(&host_key.public()), None);
    assert_eq!(
        pace_network::witness::Holds {
            seq: u64::MAX,
            line: None,
        }
        .proved(&host_key.public()),
        None
    );
}

const AUDIT_HASH: &str = "6d2c599125655003ed8dcb2f0576d5f220a7be869dfe90295f87a7f27e78565a";

/// What a host announces itself as on a local network (section 10.9):
/// made of its fleet's ID and its host key, by anyone who knows both.
#[test]
fn lan_tag() {
    let host = Fingerprint::from_bytes([0x11; 32]);
    assert_eq!(
        pace_network::lan::tag("0011223344556677", &host),
        "78062b499c02fafb7a056b7f"
    );
    // The same, worked out by hand from the bytes the section names.
    let mut hash = Sha256::new();
    hash.update(b"paceremote lan v1\0");
    hash.update(b"0011223344556677");
    hash.update([0]);
    hash.update([0x11; 32]);
    assert_eq!(
        hex::encode(&hash.finalize()[..12]),
        "78062b499c02fafb7a056b7f"
    );
}

/// Section 10.10, "A guest in a browser": the browser's proofs, made with
/// the page's own code (`pace-web`, which runs in the browser compiled to
/// WebAssembly) against this host's, and each thing refused in their place:
/// an app's proof, a joining machine's, one bound to another exchange or
/// another certificate, and one made with another invite's secret.
#[test]
fn guest_web_proofs() {
    use pace_network::guest;
    use pace_protocol::{
        control::Control,
        guest::{GuestLink, web},
    };
    let link = GuestLink {
        at: vec!["127.0.0.1:1".parse().unwrap()],
        invite: 0x1234_5678,
        secret: [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x32],
        ends: 1_795_312_345,
        name: String::new(),
        web: Vec::new(),
    };
    assert_eq!(
        web::password(link.invite, &link.secret),
        b"paceremote guest web v1\0\x12\x34\x56\x78\x01\x23\x45\x67\x89\xab\xcd\xef\x10\x32"
    );
    let certificate = [0x5a; 32];
    // The browser's key, as the SHA-256 of its SubjectPublicKeyInfo.
    let spki = unhex(
        "3059301306072a8648ce3d020106082a8648ce3d03010703420004\
         1a93d66328fff83524fdd2dbd161bdfd05afa26c56c8614cf47d082a028ab62e\
         a9f22f73aca235222ec5630c9c6389f9647b657f20de45e534fd0bab03c66a10",
    );
    let browser = Fingerprint::from_bytes(Sha256::digest(&spki).into());

    // The binding: its context, the certificate, the key, then the two
    // messages as sent, hashed.
    let (a, b) = ([b'A'; 33], [b'B'; 33]);
    let mut text = b"paceremote guest web binding v1\0".to_vec();
    text.extend_from_slice(&certificate);
    text.extend_from_slice(browser.as_bytes());
    text.extend_from_slice(&a);
    text.extend_from_slice(&b);
    assert_eq!(
        guest::web_binding(&certificate, &browser, &a, &b),
        Some(Sha256::digest(&text).into())
    );
    assert_eq!(
        guest::web_binding(&certificate, &browser, &a[..32], &b),
        None
    );

    let run = |secret: &[u8; 10], labels, pinned: [u8; 32]| {
        let proving = pace_web::proof::Proving::begin(&link, pinned, &spki);
        let opening = proving.opening(&link, "Sam");
        let Ok(Control::FleetHello { .. }) =
            Control::decode_body(&opening[4..4 + opening[0] as usize])
        else {
            panic!("a fleet hello first");
        };
        let start = &opening[4 + opening[0] as usize..];
        let Ok(Control::PairStart { spake, key, .. }) = Control::decode_body(&start[4..]) else {
            panic!("its half next");
        };
        assert_eq!(key.as_deref(), Some(&spki[..]));
        let (host, from_host) = pairing::start_as(
            Side::Joiner,
            &web::password(link.invite, secret),
            &browser,
            &Fingerprint::from_bytes(certificate),
            labels,
        );
        let bound = guest::web_binding(&certificate, &browser, &spake, &from_host).unwrap();
        let proofs = host.finish(&spake, &bound).unwrap();
        let proved = proving.heard(&from_host).unwrap();
        let Ok(Control::PairConfirm { mac, viewer, .. }) =
            Control::decode_body(&proved.confirm(vec![1; 64])[4..])
        else {
            panic!("a proof");
        };
        assert_eq!(viewer.unwrap().key, spki);
        let mut signed = web::SIGNED.to_vec();
        signed.extend_from_slice(&bound);
        // What the browser's key signs is the binding as it sees it.
        assert_eq!(proved.to_sign() == signed, pinned == certificate);
        (proofs.check(&mac), proved.check(&proofs.mine()))
    };
    assert_eq!(
        run(&link.secret, guest::WEB_LABELS, certificate),
        (true, true)
    );
    // An app's labels, a joining machine's, another invite's secret, and
    // a browser that pinned another certificate.
    assert_eq!(
        run(&link.secret, guest::LABELS, certificate),
        (false, false)
    );
    assert_eq!(
        run(&link.secret, pairing::JOIN_LABELS, certificate),
        (false, false)
    );
    let mut other = link.secret;
    other[9] ^= 1;
    assert_eq!(run(&other, guest::WEB_LABELS, certificate), (false, false));
    assert_eq!(
        run(&link.secret, guest::WEB_LABELS, [0x5b; 32]),
        (false, false)
    );
}

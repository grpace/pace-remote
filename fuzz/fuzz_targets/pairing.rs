//! What a peer sends while two machines prove themselves to each other
//! (protocol sections 5.3, 5.5, 10.4, 10.7, 10.10, 10.11): the SPAKE2
//! message and proofs of a joining or a guest's invite, a joining host's
//! proof of its viewing key, a host's new key and a service's vouch, a
//! recovery proof and a chain of successions, and a host's wake card.
//! Structure-aware: the fuzzer chooses codes, exporters, documents and
//! changes, and the target signs with keys of its own, so the checks are
//! met where they should be and the code behind them is reached. Real
//! wake cards and successions come as documents after the steering bytes.
#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use base64::Engine as _;
use libfuzzer_sys::fuzz_target;
use pace_network::{
    Fingerprint, pairing, recovery, rekey,
    wake::{self, CARD_CONTEXT},
};
use pace_protocol::{
    control::{HostVouch, ViewerKey},
    wake::WakeCard,
};

#[derive(Arbitrary, Debug)]
struct Input {
    admin_code: Vec<u8>,
    joiner_code: Vec<u8>,
    exporter: Vec<u8>,
    /// Replaces the joiner's SPAKE2 message, when set.
    message: Option<Vec<u8>>,
    /// Replaces the joiner's proof, when set.
    proof: Option<Vec<u8>>,
    /// A key and signature as a peer sends them, or the target's own when
    /// `None`, then changed at one byte.
    key: Option<Vec<u8>>,
    signature: Option<Vec<u8>>,
    flip: Option<(u16, u8)>,
    until: u64,
    now: u64,
    /// The exchange is a guest's invite (`pace_network::guest::LABELS`)
    /// rather than a joining.
    guest: bool,
    /// A wake card's facts, as JSON, signed by the target's key.
    #[arbitrary(default)]
    card: String,
    /// A chain of successions, as JSON.
    #[arbitrary(default)]
    chain: String,
}

/// The fields from the steering bytes; the card and the chain from the
/// documents after them (`pace_fuzz::documents`), so real ones seed it.
fn input(data: &[u8]) -> Option<Input> {
    let (steer, docs) = pace_fuzz::documents(data);
    let mut input = Input::arbitrary(&mut Unstructured::new(steer.take_rest())).ok()?;
    input.card = docs.first().copied().unwrap_or_default().to_owned();
    input.chain = docs.get(1).copied().unwrap_or_default().to_owned();
    Some(input)
}

fn flipped(mut bytes: Vec<u8>, flip: Option<(u16, u8)>) -> Vec<u8> {
    if let Some((at, xor)) = flip
        && !bytes.is_empty()
    {
        let at = usize::from(at) % bytes.len();
        bytes[at] ^= xor;
    }
    bytes
}

fuzz_target!(|data: &[u8]| {
    let Some(input) = input(data) else {
        return;
    };
    let me = pace_fuzz::identity();
    let them = pace_fuzz::other_identity();
    let (admin, joiner) = (them.fingerprint(), me.fingerprint());

    // Joining with a code, or a guest's invite: each side's proof checks
    // only when both used the same code over the same connection.
    let labels = if input.guest {
        pace_network::guest::LABELS
    } else {
        pairing::JOIN_LABELS
    };
    let start = |side, code: &[u8]| pairing::start_as(side, code, &admin, &joiner, labels);
    let (a, a_msg) = start(pairing::Side::Admin, &input.admin_code);
    let (b, b_msg) = start(pairing::Side::Joiner, &input.joiner_code);
    let forged = input.message.is_some();
    let b_msg = input.message.clone().unwrap_or(b_msg);
    if let (Ok(a), Ok(b)) = (
        a.finish(&b_msg, &input.exporter),
        b.finish(&a_msg, &input.exporter),
    ) {
        let theirs = input.proof.clone().unwrap_or_else(|| b.mine());
        let passed = a.check(&theirs);
        if !forged && input.proof.is_none() {
            assert_eq!(
                passed,
                input.admin_code == input.joiner_code,
                "a pairing proof checks against the wrong code, or not against the right one"
            );
        }
        let _ = b.check(&a.mine());
    }

    // The keys and signatures a peer names, each bound to its context.
    let own = pairing::viewer_proof(me, &input.exporter).expect("a signature");
    let viewer = ViewerKey {
        key: flipped(input.key.clone().unwrap_or(own.key), input.flip),
        proof: input.signature.clone().unwrap_or(own.proof),
    };
    if let Some(fp) = pairing::check_viewer(&viewer, &input.exporter) {
        assert_eq!(
            Some(fp),
            pace_network::DevicePublic::from_spki(viewer.key.clone()).map(|k| k.fingerprint())
        );
    }
    let old = Fingerprint::from_bytes([7; 32]);
    let change = rekey::change(&old, me).expect("a signature");
    let change = ViewerKey {
        key: input.key.clone().unwrap_or(change.key),
        proof: flipped(input.signature.clone().unwrap_or(change.proof), input.flip),
    };
    if let Some(new) = rekey::check_change(&change, &old) {
        assert_ne!(new, old);
    }
    let vouch = rekey::vouch(me, &admin, input.until).expect("a signature");
    let vouch = HostVouch {
        key: input.key.clone().unwrap_or(vouch.key),
        until: vouch.until,
        proof: flipped(input.signature.clone().unwrap_or(vouch.proof), input.flip),
    };
    let _ = rekey::vouched_key(&vouch);
    if let Some(host) = rekey::check_vouch(&vouch, &admin, input.now) {
        assert!(vouch.until > input.now);
        assert_ne!(host, admin);
    }

    // A recovery proof and a chain of successions from a peer.
    if let Some(key) = input
        .key
        .as_deref()
        .and_then(|k| std::str::from_utf8(k).ok())
        && let Ok(public) = recovery::RecoveryPublic::from_base64(key)
    {
        let exporter: [u8; 32] =
            std::array::from_fn(|i| input.exporter.get(i).copied().unwrap_or(0));
        let _ = public.check_proof(
            &exporter,
            &joiner,
            &admin,
            input.signature.as_deref().unwrap_or_default(),
        );
    }
    if let Ok(chain) = serde_json::from_str::<Vec<recovery::SignedSuccession>>(&input.chain) {
        let _ = recovery::consistent(&chain);
        let _ = recovery::pinned(&chain);
        let root = pace_fuzz::root_key().public();
        let half = chain.len() / 2;
        let _ = recovery::follow(&root, &chain[..half], &chain);
        let _ = recovery::follow(&root, &chain, &chain[..half]);
    }

    // A host's wake card: signed by the target, so its facts are read.
    let signature = me
        .sign(CARD_CONTEXT, input.card.as_bytes())
        .expect("a signature");
    let card = WakeCard {
        card: input.card.clone(),
        key: me.public_key_info().to_vec(),
        signature: flipped(signature, input.flip.filter(|_| input.key.is_some())),
    };
    if let Ok((host, facts)) = wake::open(&card) {
        assert_eq!(host, me.fingerprint());
        wake::check_facts(&facts).expect("an opened card's facts pass");
        for adapter in facts.wakeable() {
            let _ = wake::destinations(adapter, &[]);
        }
    }
    let raw = WakeCard {
        card: input.card,
        key: input.key.unwrap_or_default(),
        signature: input.signature.unwrap_or_default(),
    };
    let _ = wake::open(&raw);
    let _ = base64::engine::general_purpose::STANDARD.encode(&raw.key);
});

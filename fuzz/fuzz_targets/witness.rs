//! Audit log lines from a peer (protocol section 11): a host's lines as a
//! witness takes them in and keeps them, read back as an admin device is
//! sent them, and checked as that device checks them. Structure-aware:
//! the input's documents (`pace_fuzz::documents`) are entries as JSON,
//! which the target hashes and signs as the host they are about would, so
//! they pass the witness's checks and reach what it does with lines it
//! keeps, beside lines it must refuse; the steering bytes choose how each
//! line goes and where one message ends.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_network::{
    DevicePublic,
    witness::{self, Entry, Line, Store},
};

fuzz_target!(|data: &[u8]| {
    let (mut steer, docs) = pace_fuzz::documents(data);
    let host = pace_fuzz::identity();
    let signer = DevicePublic::from_spki(host.public_key_info().to_vec()).expect("a P-256 key");
    let dir = pace_fuzz::scratch().join("witness");
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::new(&dir);
    let before: Option<u64> = steer.arbitrary().unwrap_or_default();
    let limit: u8 = steer.arbitrary().unwrap_or(16);
    let mut batches: Vec<Vec<String>> = vec![Vec::new()];
    for doc in docs.into_iter().take(witness::MAX_LINES * 2) {
        let how: u8 = steer.arbitrary().unwrap_or_default();
        // How the line goes: signed, unsigned, signed then changed, or as
        // it is; and whether a new message starts after it.
        let text = match (how % 4, serde_json::from_str::<Entry>(doc)) {
            (3, _) | (_, Err(_)) => doc.to_owned(),
            (how, Ok(entry)) => {
                let entry = entry.capped();
                let hash = witness::hash_of(&entry);
                let signature = (how != 1)
                    .then(|| witness::sign_line(host, entry.seq, &hash).expect("a signature"));
                let mut line = Line {
                    entry,
                    hash,
                    signature,
                };
                if how == 2 {
                    line.entry.summary.push('!');
                }
                serde_json::to_string(&line).expect("a line serializes")
            }
        };
        batches.last_mut().expect("one batch").push(text);
        if how & 0x80 != 0 {
            batches.push(Vec::new());
        }
    }
    for (n, lines) in batches.iter().enumerate() {
        for text in lines {
            if let Some(line) = witness::parse(text) {
                let signed = witness::signed_by(&line, &signer);
                let reader = witness::to_reader(line);
                if signed {
                    assert!(witness::reader_signed(&reader, &signer));
                }
                if witness::reader_proven(&reader, &signer) {
                    assert!(signed, "a reader proves a line the witness would refuse");
                }
                let _ = witness::from_reader(&reader);
            }
        }
        let taken = store.take(&signer, lines, 1_800_000_000 + n as u64);
        if let Ok(seq) = taken {
            assert_eq!(store.newest(&signer.fingerprint()).0, seq);
        }
        let read = store
            .read(&signer.fingerprint(), before, usize::from(limit))
            .expect("the witness reads back what it wrote");
        assert!(read.entries.len() <= usize::from(limit));
        for line in &read.entries {
            assert!(
                witness::reader_signed(line, &signer),
                "a witness kept a line its host never signed"
            );
        }
    }
    let _ = store.signer(&signer.fingerprint());
});

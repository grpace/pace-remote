//! SFTP and the kept-shell requests (docs/architecture.md, "SSH and
//! SFTP"; docs/protocol.md, "Kept Shells, Over SSH"): an SFTP packet as
//! the host's server and the app's client read it (the `russh-sftp`
//! decoder both use), the names in it as the host maps them to its files
//! and back, and a kept shell's subsystem request and list reply.
#![no_main]

use bytes::Bytes;
use libfuzzer_sys::fuzz_target;
use pace_ssh::{kept, names};
use russh_sftp::protocol::Packet;

fuzz_target!(|data: &[u8]| {
    // After the 4-byte length the stream reader takes off.
    let mut bytes = Bytes::copy_from_slice(data);
    if let Ok(packet) = Packet::try_from(&mut bytes) {
        let _ = packet.get_request_id();
        let _ = Bytes::try_from(packet);
    }

    // A name's bytes, sent as text and read back as the same bytes.
    let text = names::from_bytes(data);
    assert_eq!(
        names::to_bytes(&text),
        data,
        "a file name changes on its way round"
    );
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect();
    let wide = names::from_wide(&units);
    assert_eq!(
        names::to_wide(&wide),
        units,
        "a Windows name changes on its way round"
    );
    let _ = names::from_os(&names::to_os(&text));

    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let _ = names::to_os(text);
    if let Some(Ok(verb)) = kept::parse(text) {
        match verb {
            kept::Verb::New(n)
            | kept::Verb::Attach(n)
            | kept::Verb::Open(n)
            | kept::Verb::End(n) => assert!(kept::valid_name(&n)),
            kept::Verb::Rename(a, b) => assert!(kept::valid_name(&a) && kept::valid_name(&b)),
            kept::Verb::List => {}
        }
    }
    let _ = kept::tidy_name(text);
    if let Ok(reply) = serde_json::from_str::<kept::ListReply>(text) {
        for shell in &reply.shells {
            let _ = (shell.runs(), shell.described());
        }
    }
});

//! Codes a person types or scans, and the keys and fingerprints that come
//! as text from a peer (protocol sections 3.1, 10.1, 10.5, 10.7): a join
//! code, a recovery code, a fingerprint, and the base64 public keys a
//! roster and its successions name. What reads must write back the same.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_network::{
    DevicePublic, Fingerprint, fleet::RootPublic, join::JoinCode, recovery::RecoveryCode,
    recovery::RecoveryPublic,
};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(code) = JoinCode::parse(text) {
        let written = code.to_string();
        let again = JoinCode::parse(&written).expect("a code written reads back");
        assert_eq!(again.to_string(), written);
        assert_eq!((again.addr(), again.secret()), (code.addr(), code.secret()));
    }
    if let Ok(code) = JoinCode::parse_invite(text) {
        let uri = code.invite_uri();
        let again = JoinCode::parse_invite(&uri).expect("an invite URI written reads back");
        assert_eq!(again.to_string(), code.to_string());
    }
    if let Ok(code) = RecoveryCode::parse(text) {
        let written = code.to_string();
        let again = RecoveryCode::parse(&written).expect("a code written reads back");
        assert_eq!(again.to_string(), written);
        let _ = code.last_group();
    }
    if let Ok(fp) = text.parse::<Fingerprint>() {
        assert_eq!(fp.to_string().parse::<Fingerprint>().ok(), Some(fp));
    }
    if let Ok(root) = RootPublic::from_base64(text) {
        assert_eq!(
            RootPublic::from_base64(&root.to_base64()).ok(),
            Some(root.clone())
        );
        let _ = root.fleet_id();
    }
    if let Ok(key) = RecoveryPublic::from_base64(text) {
        let _ = key.to_base64();
    }
    if let Some(key) = DevicePublic::from_base64(text) {
        let again = DevicePublic::from_base64(&key.to_base64()).expect("a key written reads back");
        assert_eq!(again.fingerprint(), key.fingerprint());
    }
});

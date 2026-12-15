//! The certificate a peer shows in the TLS handshake (protocol section
//! 3.2). Its key is pinned by the fingerprint `x509-parser` reads from it,
//! while the handshake signature is checked against the key `webpki`
//! reads: wherever both read a certificate they must read the same key,
//! or a peer could be pinned as one key and prove another.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_network::{DevicePublic, Fingerprint};
use rustls_pki_types::CertificateDer;
use sha2::{Digest, Sha256};

fuzz_target!(|data: &[u8]| {
    let cert = CertificateDer::from(data);
    let pinned = Fingerprint::of_certificate(&cert);
    let device = DevicePublic::of_certificate(&cert);
    if let Some(device) = &device {
        assert_eq!(pinned.as_ref().ok(), Some(&device.fingerprint()));
    }
    let checked = webpki::EndEntityCert::try_from(&cert).ok();
    if let (Ok(pinned), Some(checked)) = (pinned, checked) {
        let checked: [u8; 32] = Sha256::digest(checked.subject_public_key_info().as_ref()).into();
        assert_eq!(
            pinned.as_bytes(),
            &checked,
            "the key pinned is not the key the handshake is checked against"
        );
    }
});

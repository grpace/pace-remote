//! The sharing channel (protocol section 9): length-prefixed JSON
//! messages about the clipboard, files and drags. Each message that
//! decodes must encode and decode again to the same thing; the names and
//! folders a peer sends for files must come out of the host's checks as
//! names that stay inside the folder they are saved in; and a clipboard
//! offer's image header is judged without decoding it.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_protocol::share::{self, Clip, Share};

fuzz_target!(|data: &[u8]| {
    for body in pace_fuzz::framed(data, Share::body_len) {
        let Ok(message) = Share::decode_body(body) else {
            // What came may be a fetched item's bytes: an image is judged
            // from its header alone.
            let clip = Clip {
                text: None,
                png: Some(body.to_vec()),
                withheld: None,
            }
            .within_limits();
            let _ = (clip.items(), clip.digest(), share::png_refusal(body));
            continue;
        };
        let wire = message.encode();
        let again = Share::decode_body(&wire[4..]).expect("what was encoded decodes");
        assert_eq!(again, message, "a message changes on its way round");
        match &message {
            Share::File { name, folder, .. } => {
                if let Ok(name) = share::safe_file_name(name) {
                    pace_fuzz::check_file_name(&name);
                }
                if let Ok(folder) = share::safe_folder(folder) {
                    assert!(folder.len() <= share::MAX_DEPTH);
                    folder.iter().for_each(|f| pace_fuzz::check_file_name(f));
                }
            }
            Share::Folder { folder } => {
                if let Ok(folder) = share::safe_folder(folder) {
                    folder.iter().for_each(|f| pace_fuzz::check_file_name(f));
                }
            }
            Share::DragOffer { items, .. } => {
                for item in items {
                    if let Ok(name) = share::safe_file_name(&item.name) {
                        pace_fuzz::check_file_name(&name);
                    }
                }
            }
            Share::ClipboardNotCarried { not_carried, .. } => {
                let _ = (not_carried.what(), not_carried.reason());
            }
            _ => {}
        }
    }
});

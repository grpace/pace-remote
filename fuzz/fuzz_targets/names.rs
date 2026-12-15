//! Words and names a peer chooses, as the programs read them: a file's
//! name and folders (which must never lead outside the folder they are
//! saved in), text made safe to show, an invite link pasted or scanned,
//! a guest's name and a hardware address.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_protocol::{guest, share, text, wake};

fuzz_target!(|data: &[u8]| {
    let Ok(sent) = std::str::from_utf8(data) else {
        return;
    };

    if let Ok(name) = share::safe_file_name(sent) {
        pace_fuzz::check_file_name(&name);
        let numbered = share::numbered_name(&name, 7);
        assert!(!numbered.contains(['/', '\\']));
    }
    let parts: Vec<String> = sent.split('\u{1f}').map(str::to_owned).collect();
    if let Ok(folder) = share::safe_folder(&parts) {
        assert!(folder.len() <= share::MAX_DEPTH);
        folder.iter().for_each(|f| pace_fuzz::check_file_name(f));
    }

    let shown = text::shown(sent);
    assert!(
        !shown
            .chars()
            .any(|c| text::is_unsafe(c) || text::is_invisible(c)),
        "shown text still holds a character that changes how it is drawn: {shown:?}"
    );
    assert!(shown.chars().count() <= text::SHOWN_MAX + 1);
    let _ = (
        text::is_plain(sent, 64),
        text::sentence(sent),
        text::without_os_words(sent),
    );
    let _ = text::error_line("pace", Some(sent), sent);

    let name = guest::shown_name(sent);
    assert!(!name.trim().is_empty());
    assert!(
        !name
            .chars()
            .any(|c| text::is_unsafe(c) || text::is_invisible(c))
    );

    if let Ok(link) = guest::GuestLink::parse(sent) {
        let written = link.to_text();
        let again = guest::GuestLink::parse(&written).expect("a link written reads back");
        assert_eq!(again.to_text(), written, "a link changes on its way round");
        assert!(!link.at.is_empty() && link.at.len() <= guest::MAX_PLACES);
    }

    if let Some(mac) = wake::parse_mac(sent) {
        assert_eq!(wake::parse_mac(&wake::format_mac(mac)), Some(mac));
    }
});

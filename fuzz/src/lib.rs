//! What the fuzz targets share: reading a byte stream as the framed
//! messages a peer sends, and keys made once per run for the targets that
//! sign what the fuzzer writes, so it gets past the signature checks to
//! the code behind them.

use std::sync::OnceLock;

/// The bodies of the length-prefixed messages in `data`, as a stream
/// reader takes them (`pace_network::recv_control`): a 4-byte
/// little-endian length checked by `body_len`, then that many bytes. Stops
/// where the stream would: at a refused length or at the end.
pub fn framed<E>(
    mut data: &[u8],
    body_len: impl Fn([u8; 4]) -> Result<usize, E>,
) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let (prefix, rest) = data.split_first_chunk::<4>()?;
        let len = body_len(*prefix).ok()?;
        if rest.len() < len {
            return None;
        }
        let (body, rest) = rest.split_at(len);
        data = rest;
        Some(body)
    })
}

/// A device key for this run, made once.
pub fn identity() -> &'static pace_network::Identity {
    static KEY: OnceLock<pace_network::Identity> = OnceLock::new();
    KEY.get_or_init(|| pace_network::Identity::generate().expect("a key for this run"))
}

/// A second device key, for the side across.
pub fn other_identity() -> &'static pace_network::Identity {
    static KEY: OnceLock<pace_network::Identity> = OnceLock::new();
    KEY.get_or_init(|| pace_network::Identity::generate().expect("a key for this run"))
}

/// A fleet root key for this run, made once.
pub fn root_key() -> &'static pace_network::fleet::RootKey {
    static KEY: OnceLock<pace_network::fleet::RootKey> = OnceLock::new();
    KEY.get_or_init(|| pace_network::fleet::RootKey::generate().expect("a root key for this run"))
}

/// A folder of this run's own for targets that write: under
/// `$PACE_FUZZ_SCRATCH` or else the system's shared-memory folder, one per
/// process, so parallel jobs never share one.
pub fn scratch() -> &'static std::path::Path {
    static DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let base = std::env::var_os("PACE_FUZZ_SCRATCH")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                let shm = std::path::Path::new("/dev/shm");
                if shm.is_dir() {
                    shm.to_owned()
                } else {
                    std::env::temp_dir()
                }
            });
        let dir = base.join(format!("pace-fuzz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    })
}

/// What `pace_protocol::share::safe_file_name` promises of a name it
/// passes: one component, joined to a folder, names a file directly
/// inside it, on any system the host may be.
pub fn check_file_name(name: &str) {
    use pace_protocol::share::MAX_NAME;
    assert!(!name.is_empty(), "an empty name passed");
    assert!(
        !name.contains(['/', '\\', ':']) && !name.chars().any(char::is_control),
        "a name with a separator, drive or control code passed: {name:?}"
    );
    assert!(
        !name.chars().all(|c| c == '.'),
        "a name of only dots passed: {name:?}"
    );
    assert!(
        !name.ends_with([' ', '.']) && !name.starts_with(' '),
        "a name Windows would change passed: {name:?}"
    );
    assert!(
        name.len() <= MAX_NAME,
        "a name too long passed: {}",
        name.len()
    );
    let mut parts = std::path::Path::new(name).components();
    assert!(
        matches!(
            (parts.next(), parts.next()),
            (Some(std::path::Component::Normal(_)), None)
        ),
        "a name that is not one plain component passed: {name:?}"
    );
}

/// Everything a device asks of a roster it holds, each of which must
/// answer for any roster an admin device could sign.
pub fn read_roster(roster: &pace_network::fleet::Roster) {
    let _ = (
        roster.recovery(),
        roster.replaced_root(),
        roster.ancestors(),
    );
    for member in &roster.members {
        let _ = (member.role(), roster.groups_of(member));
        for key in member.keys() {
            let _ = (
                roster.admits_viewer(&key),
                roster.trusts_host(&key),
                roster.admits(&key),
                roster.role_of(&key),
                roster.earlier_keys(&key),
                roster.removal_for(&key),
                roster.member_holding(&key).map(|m| &m.name),
            );
        }
        let _ = roster.member(&member.name);
    }
    for group in &roster.groups {
        let _ = roster.in_group(group);
        let _ = roster.group(&group.name);
    }
    for change in &roster.rekeyed {
        let _ = roster.key_became(&change.old, &change.new);
    }
    for removed in &roster.removed {
        let _ = roster.is_removed(removed);
    }
}

/// Splits an input into a few bytes that steer the target and the
/// documents after them, at each 0xFF byte (which UTF-8 never holds), so
/// a seed can be real documents as they are: `steer 0xFF doc 0xFF doc`.
/// Documents that are not UTF-8 are left out.
pub fn documents(data: &[u8]) -> (arbitrary::Unstructured<'_>, Vec<&str>) {
    let mut parts = data.split(|&b| b == 0xFF);
    let steer = arbitrary::Unstructured::new(parts.next().unwrap_or_default());
    let docs = parts.filter_map(|p| std::str::from_utf8(p).ok()).collect();
    (steer, docs)
}

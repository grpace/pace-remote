//! A newer Pace Remote, for an Android app installed from the release page.
//!
//! An APK a person installed by hand never updates itself, so the app asks
//! here whether its channel offers a newer version and, when it does, shows
//! a notice with a link to the release. It reads the same signed manifest
//! the desktops read, and trusts it by the same rules
//! ([`pace_update::decide`]: a trusted key for its channel, not expired,
//! no older than one already read, newer than this build, with a build for
//! Android). It downloads and installs nothing. The app fetches the
//! manifest itself, through the phone's own networking, and only on a copy
//! that Google Play did not install: Play updates its own.

use pace_update::{Channel, Decision, Freshness, TRUSTED_KEYS};
use std::path::Path;

/// The manifest's name for the Android app's build: one APK for every ABI.
pub const PLATFORM: &str = "android";

/// Where a newer version is, and what the app says about it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct UpdateNotice {
    /// The version on offer.
    pub version: String,
    /// One line, sentence case.
    pub title: String,
    /// What to do.
    pub detail: String,
    /// The button's label, Title Case.
    pub action: String,
    /// The release's page, where the APK and its SHA-256 are.
    pub page: String,
}

/// The file in the data folder holding when the newest manifest read was
/// signed, so an older one replayed later is refused.
const SEEN: &str = "update-seen";
/// In a test-keys build only: a file in the data folder naming another
/// manifest to read (a local server, for trying this end to end).
const TEST_URL: &str = "update-manifest-url";

fn channel() -> Channel {
    if pace_update::BUILD_CHANNEL == "stable" {
        Channel::Stable
    } else {
        Channel::Nightly
    }
}

/// The manifest this build's channel publishes, for the app to fetch.
#[uniffi::export]
pub fn update_manifest_url(data_dir: String) -> String {
    if pace_update::TEST_KEYS
        && let Ok(url) = std::fs::read_to_string(Path::new(&data_dir).join(TEST_URL))
        && pace_update::allowed_url(url.trim())
    {
        return url.trim().to_owned();
    }
    pace_update::manifest_url(channel()).to_owned()
}

/// What a fetched manifest means for this copy: a notice when it offers a
/// newer version, nothing when this one is current or the manifest is not
/// to be trusted (each reason goes to the log, not to the person).
#[uniffi::export]
pub fn update_notice(manifest: String, data_dir: String) -> Option<UpdateNotice> {
    let seen_path = Path::new(&data_dir).join(SEEN);
    let newest_seen = std::fs::read_to_string(&seen_path)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    let fresh = Freshness {
        now: pace_update::state::now(),
        newest_seen,
    };
    let decision = pace_update::decide(
        &manifest,
        TRUSTED_KEYS,
        channel(),
        pace_update::VERSION,
        PLATFORM,
        fresh,
    );
    let (published, notice) = match decision {
        Ok(Decision::Current { published }) => (published, None),
        Ok(Decision::Install { manifest, .. }) => {
            let page = match manifest.channel {
                Channel::Stable => format!(
                    "https://github.com/grpace/pace-remote/releases/tag/v{}",
                    manifest.version
                ),
                Channel::Nightly => {
                    "https://github.com/grpace/pace-remote/releases/tag/nightly".to_owned()
                }
            };
            let notice = UpdateNotice {
                title: format!("Pace Remote {} is out", manifest.version),
                detail: "This copy came from the release page, so it doesn't update itself. \
                         Install the new APK over it: your fleet and settings stay."
                    .to_owned(),
                action: "Get It".to_owned(),
                version: manifest.version,
                page,
            };
            (manifest.published, Some(notice))
        }
        Err(e) => {
            tracing::info!("no update notice ({}): {e}", pace_update::version_line());
            return None;
        }
    };
    if published > newest_seen
        && let Err(e) = std::fs::write(&seen_path, published.to_string())
    {
        tracing::warn!("cannot note the manifest's date: {e}");
    }
    notice
}

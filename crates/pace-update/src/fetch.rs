//! Downloading manifests and archives: HTTPS with rustls and the
//! operating system's certificate store. TLS is defense in depth: what is
//! installed is decided by the manifest's signature and the archive's
//! hash, not by the server.

use crate::allowed_url;
use std::{sync::Arc, time::Duration};

pub use crate::{MANIFEST_LIMIT, NIGHTLY_MANIFEST, STABLE_MANIFEST, manifest_url};

/// Largest archive read, whatever a manifest says.
pub const ARCHIVE_LIMIT: u64 = 1 << 30;

/// Why a download did not happen.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// The address is not `https`: nothing is fetched any other way.
    #[error("{0} is not an https address")]
    NotHttps(String),
    /// The server answered with something other than the file.
    #[error("{url} answered {status}{hint}")]
    Status {
        /// The address asked.
        url: String,
        /// The HTTP status it answered.
        status: u16,
        /// What a person can do about it, when the status says.
        hint: &'static str,
    },
    /// The file is larger than the caller allows, so it is not read.
    #[error("{url} is larger than {limit} bytes")]
    TooLarge {
        /// The address asked.
        url: String,
        /// The most that is read, in bytes.
        limit: u64,
    },
    /// The request failed before an answer: no network, no such server, a
    /// connection that broke.
    #[error("cannot download {url}")]
    Failed {
        /// The address asked.
        url: String,
        /// What went wrong underneath.
        #[source]
        source: ureq::Error,
    },
}

/// Downloads `url` into memory, up to `limit` bytes.
pub fn get(url: &str, limit: u64) -> Result<Vec<u8>, FetchError> {
    if !allowed_url(url) {
        return Err(FetchError::NotHttps(url.to_owned()));
    }
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(!crate::TEST_KEYS)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent(format!("pace-remote-updater/{}", crate::VERSION))
        .build()
        .into();
    let failed = |source| FetchError::Failed {
        url: url.to_owned(),
        source,
    };
    let mut response = match agent.get(url).call() {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(status)) => {
            return Err(FetchError::Status {
                url: url.to_owned(),
                status,
                hint: if status == 404 && [NIGHTLY_MANIFEST, STABLE_MANIFEST].contains(&url) {
                    " (no release has been published on this channel yet, or this device can't see it)"
                } else {
                    ""
                },
            });
        }
        Err(e) => return Err(failed(e)),
    };
    // ureq refuses a body that reaches its limit, even exactly: allow one
    // byte more and check here.
    let bytes = response
        .body_mut()
        .with_config()
        .limit(limit.saturating_add(1))
        .read_to_vec()
        .map_err(|e| match e {
            ureq::Error::BodyExceedsLimit(_) => FetchError::TooLarge {
                url: url.to_owned(),
                limit,
            },
            e => failed(e),
        })?;
    if bytes.len() as u64 > limit {
        return Err(FetchError::TooLarge {
            url: url.to_owned(),
            limit,
        });
    }
    Ok(bytes)
}

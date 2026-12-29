//! Why a sync command can't go on. Text from outside homr is filtered when
//! the error is built, so the message can be printed as it is.

use homr_kernel::text;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    #[error("remote {url} is refused: {reason}")]
    InvalidRemote { url: String, reason: &'static str },
    #[error("commit message refused: {0}")]
    InvalidMessage(&'static str),
}

impl SyncError {
    /// The URL is shown redacted ([`redact`]), whatever the reason: a URL
    /// refused for its credentials must not print them.
    pub(crate) fn remote(url: &str, reason: &'static str) -> Self {
        Self::InvalidRemote {
            url: text::plain(&redact(url)),
            reason,
        }
    }
}

/// `url` safe to print: what comes before the last `@` of its address (a
/// user, a password, a token) becomes `***`, and a query or fragment goes.
/// If a token's shape is still in it, the URL isn't shown at all.
fn redact(url: &str) -> String {
    let (base, cut) = match url.find(['?', '#']) {
        Some(at) => (&url[..at], true),
        None => (url, false),
    };
    let mut shown = match base.split_once("://") {
        Some((scheme, rest)) => {
            let (authority, path) = match rest.find('/') {
                Some(at) => rest.split_at(at),
                None => (rest, ""),
            };
            match authority.rsplit_once('@') {
                Some((_, host)) => format!("{scheme}://***@{host}{path}"),
                None => base.to_owned(),
            }
        }
        // scp's syntax (`user:pw@host:path`): up to the last `@`.
        None if !base.starts_with('/') => match base.rsplit_once('@') {
            Some((_, host)) => format!("***@{host}"),
            None => base.to_owned(),
        },
        None => base.to_owned(),
    };
    if cut {
        shown.push_str("***");
    }
    if super::scan_content(shown.as_bytes()).is_some() {
        return "(not shown: it holds what looks like a token)".to_owned();
    }
    shown
}

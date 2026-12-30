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
    /// The URL is shown filtered, then redacted ([`redact`]), whatever the
    /// reason: a URL refused for its credentials must not print them. The
    /// filter goes first, as it can join what an invisible character split.
    pub(crate) fn remote(url: &str, reason: &'static str) -> Self {
        Self::InvalidRemote {
            url: redact(&text::plain(url)),
            reason,
        }
    }
}

/// `url` safe to print. Its address's user part (a user, a password, a
/// token: up to the last `@`) becomes `***`, and so does a query or
/// fragment. In a `://` URL, an `@` past the address may close a password
/// that holds `/`, `?` or `#`: where it ends can't be told, so the URL
/// isn't shown. In scp's syntax (`user:pw@host:path`) all up to the last
/// `@` goes, wherever it is. Nor is the URL shown if a token's shape is
/// still left.
fn redact(url: &str) -> String {
    const UNCLEAR: &str = "(not shown: where its credentials end can't be told)";
    const TOKEN: &str = "(not shown: it holds what looks like a token)";
    // A scheme only if shaped like one: `me:pw@host://…` is scp's syntax.
    let (mut shown, rest) = match url.split_once("://") {
        Some((scheme, rest))
            if !scheme.is_empty()
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) =>
        {
            (format!("{scheme}://"), rest)
        }
        _ => (String::new(), url),
    };
    let mut tail = rest;
    // An absolute local path has no address: an `@` in it is a name.
    if !(shown.is_empty() && rest.starts_with('/')) {
        let (address, after) = if shown.is_empty() {
            rest.rsplit_once('@')
                .map_or(("", rest), |(user, _)| rest.split_at(user.len() + 1))
        } else {
            rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()))
        };
        if after.contains('@') {
            return UNCLEAR.to_owned();
        }
        match address.rsplit_once('@') {
            Some((_, host)) => {
                shown.push_str("***@");
                shown.push_str(host);
            }
            None => shown.push_str(address),
        }
        tail = after;
    }
    match tail.find(['?', '#']) {
        Some(at) => {
            shown.push_str(&tail[..at]);
            shown.push_str("***");
        }
        None => shown.push_str(tail),
    }
    if super::scan_content(shown.as_bytes()).is_some() {
        return TOKEN.to_owned();
    }
    shown
}

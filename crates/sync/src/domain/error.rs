//! Why a sync command can't go on. Text from outside homr is filtered when
//! the error is built, so the message can be printed as it is.

use homr_kernel::text;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    #[error("remote {url:?} is refused: {reason}")]
    InvalidRemote { url: String, reason: &'static str },
    #[error("commit message refused: {0}")]
    InvalidMessage(&'static str),
}

impl SyncError {
    pub(crate) fn remote(url: &str, reason: &'static str) -> Self {
        Self::InvalidRemote {
            url: text::plain(url),
            reason,
        }
    }
}

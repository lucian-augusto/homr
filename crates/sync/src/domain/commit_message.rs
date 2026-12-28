//! What `homr push -m` commits with.

use std::fmt;

use homr_kernel::text;

use super::SyncError;

/// Longer than this is refused.
const MAX_LEN: usize = 64 * 1024;

/// A commit message: not blank, and nothing hidden in it (line breaks and
/// tabs aside), as git shows it back in every log. Trailing whitespace is
/// trimmed. It goes to git on stdin, never on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitMessage(String);

impl CommitMessage {
    pub fn new(message: &str) -> Result<Self, SyncError> {
        let message = message.trim_end();
        if message.trim().is_empty() {
            return Err(SyncError::InvalidMessage("it is empty"));
        }
        if message.len() > MAX_LEN {
            return Err(SyncError::InvalidMessage("it is longer than 64 KiB"));
        }
        if message
            .chars()
            .any(|c| text::is_hidden(c) && !matches!(c, '\n' | '\t'))
        {
            return Err(SyncError::InvalidMessage(
                "it holds control or invisible characters",
            ));
        }
        Ok(Self(message.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CommitMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_kept_as_written_less_trailing_space() {
        assert_eq!(
            CommitMessage::new("kitty: font").unwrap().as_str(),
            "kitty: font"
        );
        let body = "kitty: font\n\n\tbigger, for the new screen\n\n";
        assert_eq!(
            CommitMessage::new(body).unwrap().as_str(),
            "kitty: font\n\n\tbigger, for the new screen"
        );
    }

    #[test]
    fn a_blank_or_hiding_message_is_refused() {
        for (message, why) in [
            ("", "empty"),
            (" \n\t ", "empty"),
            ("fix\u{1b}[2J", "control"),
            ("fix\r\nthis", "control"),
            ("fix \u{202e}txt", "invisible"),
            ("a\u{200b}b", "invisible"),
        ] {
            let error = CommitMessage::new(message).unwrap_err().to_string();
            assert!(error.contains(why), "{message:?}: {error}");
        }
        assert!(CommitMessage::new(&"x".repeat(64 * 1024 + 1)).is_err());
        assert!(CommitMessage::new(&"x".repeat(64 * 1024)).is_ok());
    }
}

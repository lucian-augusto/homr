//! Why a sync command can't go on. Text from outside homr is filtered when
//! the error is built, so the message can be printed as it is.

use homr_kernel::text;

use super::{Finding, PullBlocked, PushBlocked};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    #[error("remote {url} is refused: {reason}")]
    InvalidRemote { url: String, reason: &'static str },
    #[error("commit message refused: {0}")]
    InvalidMessage(&'static str),
    #[error(
        "the dotfiles folder isn't a git repository yet: run `homr init`, or `homr clone <url>`"
    )]
    NotARepository,
    #[error("the dotfiles folder is already a git repository: nothing was cloned")]
    AlreadyARepository,
    #[error("the repository has no remote yet: set one with `homr remote <url>`")]
    NoRemote,
    #[error("can't pull: {}", .0.describe())]
    PullBlocked(PullBlocked),
    #[error("can't push: {}", .0.describe())]
    PushBlocked(PushBlocked),
    /// Nothing was staged. The findings are listed by the caller.
    #[error(
        "push stopped, nothing was staged: {} like secrets (let one through with --allow-secret <path>)",
        files_look(.0)
    )]
    SecretsFound(Vec<Finding>),
    /// homr can't name it, so can't scan or stage it safely: a lossy
    /// conversion could make two files one.
    #[error(
        "the {} {path:?} isn't valid UTF-8, which homr can't handle: {}",
        .name.what(),
        .name.fix()
    )]
    NotUtf8 { name: BadName, path: String },
    /// A push to `origin` would go somewhere other than the one URL homr
    /// fetches from (`remote.origin.pushurl`, a second `remote.origin.url`,
    /// `url.<base>.pushInsteadOf`): the scan leaves out what the fetch saw,
    /// so commits nobody scanned could go there.
    #[error(
        "origin pushes somewhere other than where it fetches from (remote.origin.pushurl, a \
         second remote.origin.url, or url.<base>.pushInsteadOf): homr scans against what it \
         fetched, so remove that with git, then try again; for a pushInsteadOf rewrite (an \
         HTTPS origin pushed over SSH, say), point origin at the address it pushes to instead \
         (homr remote <url>)"
    )]
    SeparatePushUrl,
    /// git refused or failed; `detail` is what it said, filtered.
    #[error("git {action} failed: {detail}")]
    Git {
        action: &'static str,
        detail: String,
    },
}

/// One file found in several commits is one file.
fn files_look(findings: &[Finding]) -> String {
    let n = findings
        .iter()
        .map(|f| f.path.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    if n == 1 {
        "1 file looks".to_owned()
    } else {
        format!("{n} files look")
    }
}

/// Where a name that isn't UTF-8 was found, which decides how to fix it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadName {
    /// A file in the working tree or the index.
    File,
    /// A file in `commit`, not pushed yet: renaming it in a new commit
    /// doesn't help, as that commit would still be pushed.
    Committed { commit: String },
    /// A branch.
    Branch,
}

impl BadName {
    fn what(&self) -> &'static str {
        match self {
            Self::File | Self::Committed { .. } => "file name",
            Self::Branch => "branch name",
        }
    }

    fn fix(&self) -> String {
        match self {
            Self::File => {
                "rename it (if git tracks it, with git mv, and commit that), then try again".into()
            }
            // The id is git's hex (checked when read): safe to print.
            Self::Committed { commit } => format!(
                "it is in the commit {}, not pushed yet, so rename it in that commit (git \
                 commit --amend if it is the last one, git rebase -i if not), then try again",
                &commit[..commit.len().min(12)]
            ),
            Self::Branch => "rename the branch (git branch -m), then try again".into(),
        }
    }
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

    /// `detail` (git's own words) is filtered, then redacted
    /// here (each URL as a refused one is, each token's shape as `***`): git
    /// may repeat a remote's URL.
    pub fn git(action: &'static str, detail: &str) -> Self {
        Self::Git {
            action,
            detail: redact_text(&text::plain(detail.trim())),
        }
    }

    /// `path` (what `name` says it is) as git gave it, shown lossily and
    /// filtered.
    pub fn not_utf8(name: BadName, path: &[u8]) -> Self {
        Self::NotUtf8 {
            name,
            path: text::plain(&String::from_utf8_lossy(path)),
        }
    }
}

/// Text that may hold URLs, safe to print: in each word (between spaces:
/// a quote or a bracket may be part of a password), a URL is redacted as a
/// refused one is, from its scheme on; a word that looks like a token
/// becomes `***`.
fn redact_text(said: &str) -> String {
    let mut shown = String::with_capacity(said.len());
    let mut word = String::new();
    for c in said.chars() {
        if c.is_whitespace() {
            shown.push_str(&redact_word(&word));
            word.clear();
            shown.push(c);
        } else {
            word.push(c);
        }
    }
    shown.push_str(&redact_word(&word));
    shown
}

fn redact_word(word: &str) -> String {
    if let Some(at) = word.find("://") {
        // What opens the word (a quote, a bracket) is kept before the scheme.
        let before = word[..at]
            .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
        return format!("{}{}", redact_word(before), redact(&word[before.len()..]));
    }
    // scp's syntax with a password (`me:pw@host:path`).
    if word
        .rsplit_once('@')
        .is_some_and(|(user, _)| user.contains(':'))
    {
        redact(word)
    } else if super::scan_content(word.as_bytes()).is_some() {
        "***".to_owned()
    } else {
        word.to_owned()
    }
}

/// A remote as git has it (it may have been set by hand, credentials and
/// all), safe to print: filtered, then redacted as a refused URL is.
pub fn shown_remote(url: &str) -> String {
    redact(&text::plain(url))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::SecretKind;

    fn found(n: usize) -> SyncError {
        SyncError::SecretsFound(
            (0..n)
                .map(|i| Finding {
                    path: format!("f{i}"),
                    kind: SecretKind::PrivateKey,
                    commit: None,
                })
                .collect(),
        )
    }

    /// Review of #19, finding 4: git may repeat a URL, credentials and all.
    #[test]
    fn credentials_in_what_git_says_are_redacted() {
        let token = ["gh", "p_", &"a".repeat(36)].concat();
        for said in [
            "fatal: unable to access 'https://me:hunter2@host/x/': 403".to_owned(),
            "fatal: repository \"https://me:hunter2@host/x\" not found".to_owned(),
            "remote: <https://hunter2@host/x>".to_owned(),
            "fatal: could not read from 'me:hunter2@host:dots'".to_owned(),
            // Round 2, finding 3: quotes and brackets are valid in a password.
            "fatal: unable to access 'https://me:hun'ter2@host/x/'".to_owned(),
            "fatal: unable to access 'https://me:hun(ter2@host/x/'".to_owned(),
            "fatal: repository \"https://hun)ter2@host/x\" not found".to_owned(),
            format!("remote: token {token} revoked"),
            "fatal: 'https://host/x?access_token=hunter2' not found".to_owned(),
        ] {
            let shown = SyncError::git("fetch", &said).to_string();
            // No piece of the password either: a quote may have split it.
            for piece in ["hun", "ter2", token.as_str()] {
                assert!(!shown.contains(piece), "{shown}");
            }
        }
        assert_eq!(
            SyncError::git(
                "fetch",
                "fatal: unable to access 'https://me:hunter2@host/x/': 403"
            )
            .to_string(),
            "git fetch failed: fatal: unable to access 'https://***@host/x/': 403"
        );
        assert_eq!(
            SyncError::git(
                "push",
                "error: failed to push some refs to 'git@github.com:me/dots'"
            )
            .to_string(),
            "git push failed: error: failed to push some refs to 'git@github.com:me/dots'",
            "nothing to hide"
        );
    }

    /// Filtered before redacted: an invisible character can't split a
    /// token past the redaction, then be dropped.
    #[test]
    fn a_split_token_in_what_git_says_is_hidden() {
        let half = "a".repeat(18);
        let split = ["gh", "p_", &half, "\u{200b}", &half].concat();
        assert_eq!(
            SyncError::git("push", &format!("remote: {split}")).to_string(),
            "git push failed: remote: ***"
        );
    }

    /// Round 2, finding 2: one file in several commits is one file.
    #[test]
    fn findings_are_counted_as_files() {
        let at = |path: &str, commit: Option<&str>| Finding {
            path: path.into(),
            kind: SecretKind::PrivateKey,
            commit: commit.map(str::to_owned),
        };
        let one = SyncError::SecretsFound(vec![
            at("a/.env", Some("c1")),
            at("a/.env", Some("c2")),
            at("a/.env", None),
        ]);
        assert!(
            one.to_string().contains(": 1 file looks like secrets"),
            "{one}"
        );
        let two =
            SyncError::SecretsFound(vec![at("a/.env", Some("c1")), at("b/id_rsa", Some("c1"))]);
        assert!(
            two.to_string().contains(": 2 files look like secrets"),
            "{two}"
        );
    }

    #[test]
    fn a_name_that_isnt_utf8_is_shown_lossily_and_filtered() {
        assert_eq!(
            SyncError::not_utf8(BadName::File, b"caf\xe9\x1b[2J.conf").to_string(),
            "the file name \"caf\u{fffd}[2J.conf\" isn't valid UTF-8, which homr can't handle: \
             rename it (if git tracks it, with git mv, and commit that), then try again"
        );
    }

    #[test]
    fn messages_count_and_filter() {
        assert!(found(1).to_string().contains(": 1 file looks like secrets"));
        assert!(found(3).to_string().contains(": 3 files look like secrets"));
        assert_eq!(
            SyncError::git("push", "  remote: \u{1b}]0;x\u{7}hi\n").to_string(),
            "git push failed: remote: ]0;xhi"
        );
        assert_eq!(
            SyncError::PullBlocked(PullBlocked::NoUpstream).to_string(),
            format!("can't pull: {}", PullBlocked::NoUpstream.describe())
        );
        assert_eq!(
            SyncError::PushBlocked(PushBlocked::Detached).to_string(),
            format!("can't push: {}", PushBlocked::Detached.describe())
        );
    }
}

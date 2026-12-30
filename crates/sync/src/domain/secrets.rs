//! What looks like a secret, checked before `homr push` stages anything
//! (`docs/ARCHITECTURE.md` §7.7): by file name, and by the first
//! [`MAX_SCAN`] bytes of content. A finding stops the push;
//! `--allow-secret <path>` lets one through, by name.
//!
//! The rules look for shapes, not for every secret: they catch the common
//! accident (a key or token in a dotfile), and say so plainly.

use homr_kernel::text;

/// How much of a file's content is looked at.
pub const MAX_SCAN: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    /// Named like a key, or a file that holds credentials: what it is.
    Name(&'static str),
    /// `-----BEGIN … PRIVATE KEY-----`.
    PrivateKey,
    GitHubToken,
    AwsAccessKey,
    SlackToken,
    AnthropicKey,
    OpenAiKey,
}

impl SecretKind {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Name(what) => what,
            Self::PrivateKey => "it holds a private key",
            Self::GitHubToken => "it holds what looks like a GitHub token",
            Self::AwsAccessKey => "it holds what looks like an AWS access key",
            Self::SlackToken => "it holds what looks like a Slack token",
            Self::AnthropicKey => "it holds what looks like an Anthropic API key",
            Self::OpenAiKey => "it holds what looks like an OpenAI API key",
        }
    }
}

/// A file the push would include that looks like, or holds, a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Below the repository, as git gave it.
    pub path: String,
    pub kind: SecretKind,
    /// The commit not yet pushed that holds it; `None` for a change not
    /// yet committed. A committed secret stays in the history: it has to
    /// be taken out of the commit, not just deleted later.
    pub commit: Option<String>,
}

impl Finding {
    pub fn display(&self) -> String {
        text::plain(&self.path)
    }
}

/// The findings `--allow-secret` doesn't let through: those whose path
/// isn't named, exactly.
pub fn unallowed<'a>(findings: &'a [Finding], allowed: &[&str]) -> Vec<&'a Finding> {
    findings
        .iter()
        .filter(|f| !allowed.contains(&f.path.as_str()))
        .collect()
}

const SSH_KEYS: &[&str] = &[
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "id_ecdsa_sk",
    "id_ed25519_sk",
];
const KEY_FILES: &[&str] = &[".pem", ".key", ".p12", ".pfx", ".jks", ".keystore"];
const CREDENTIAL_FILES: &[&str] = &[
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".pgpass",
    ".htpasswd",
    ".pypirc",
];
/// `.env.*` files meant to be shared, with no values in them.
const ENV_SAMPLES: &[&str] = &[".example", ".sample", ".template", ".dist"];

/// Whether `path`'s name (case aside) is a key's, or a credentials file's.
pub fn scan_name(path: &str) -> Option<SecretKind> {
    let mut parts = path.rsplit('/');
    let name = parts.next()?.to_lowercase();
    let parent = parts.next().map(str::to_lowercase);
    if SSH_KEYS.contains(&name.as_str()) {
        return Some(SecretKind::Name("it is named like an SSH private key"));
    }
    if KEY_FILES
        .iter()
        .any(|ext| name.ends_with(ext) && name.len() > ext.len())
    {
        return Some(SecretKind::Name(
            "it is named like a key or certificate store",
        ));
    }
    if CREDENTIAL_FILES.contains(&name.as_str()) {
        return Some(SecretKind::Name("it is a file that holds credentials"));
    }
    if name.starts_with("secring.") {
        return Some(SecretKind::Name("it is a GPG secret keyring"));
    }
    if name == ".env"
        || (name.starts_with(".env.") && !ENV_SAMPLES.iter().any(|s| name.ends_with(s)))
    {
        return Some(SecretKind::Name(
            "it is an environment file, where secrets often go",
        ));
    }
    match (parent.as_deref(), name.as_str()) {
        (Some("gh"), "hosts.yml") => Some(SecretKind::Name("it is gh's file of tokens")),
        (Some("aws" | ".aws"), "credentials") => {
            Some(SecretKind::Name("it is AWS's file of credentials"))
        }
        _ => None,
    }
}

/// A token's shape: a prefix, then at least `min` characters of a set.
struct Token {
    prefix: &'static [u8],
    chars: fn(u8) -> bool,
    min: usize,
    /// Exactly `min`, then a boundary.
    exact: bool,
    kind: SecretKind,
}

fn alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn alnum_underscore(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn alnum_dash(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

fn alnum_dash_underscore(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn upper_digit(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}

const fn token(
    prefix: &'static [u8],
    chars: fn(u8) -> bool,
    min: usize,
    kind: SecretKind,
) -> Token {
    Token {
        prefix,
        chars,
        min,
        exact: false,
        kind,
    }
}

/// In order: Anthropic's `sk-ant-` before OpenAI's plain `sk-`.
const TOKENS: &[Token] = &[
    token(b"ghp_", alnum, 36, SecretKind::GitHubToken),
    token(b"gho_", alnum, 36, SecretKind::GitHubToken),
    token(b"ghu_", alnum, 36, SecretKind::GitHubToken),
    token(b"ghs_", alnum, 36, SecretKind::GitHubToken),
    token(b"ghr_", alnum, 36, SecretKind::GitHubToken),
    token(
        b"github_pat_",
        alnum_underscore,
        22,
        SecretKind::GitHubToken,
    ),
    Token {
        prefix: b"AKIA",
        chars: upper_digit,
        min: 16,
        exact: true,
        kind: SecretKind::AwsAccessKey,
    },
    Token {
        prefix: b"ASIA",
        chars: upper_digit,
        min: 16,
        exact: true,
        kind: SecretKind::AwsAccessKey,
    },
    token(b"xoxb-", alnum_dash, 10, SecretKind::SlackToken),
    token(b"xoxp-", alnum_dash, 10, SecretKind::SlackToken),
    token(b"xoxa-", alnum_dash, 10, SecretKind::SlackToken),
    token(b"xoxr-", alnum_dash, 10, SecretKind::SlackToken),
    token(b"xoxs-", alnum_dash, 10, SecretKind::SlackToken),
    token(b"xoxe-", alnum_dash, 10, SecretKind::SlackToken),
    token(
        b"sk-ant-",
        alnum_dash_underscore,
        20,
        SecretKind::AnthropicKey,
    ),
    token(
        b"sk-proj-",
        alnum_dash_underscore,
        20,
        SecretKind::OpenAiKey,
    ),
    token(
        b"sk-svcacct-",
        alnum_dash_underscore,
        20,
        SecretKind::OpenAiKey,
    ),
    token(
        b"sk-admin-",
        alnum_dash_underscore,
        20,
        SecretKind::OpenAiKey,
    ),
    token(b"sk-", alnum, 32, SecretKind::OpenAiKey),
];

/// What the first [`MAX_SCAN`] bytes of a file hold that looks like a
/// secret, if anything: the first found.
pub fn scan_content(content: &[u8]) -> Option<SecretKind> {
    let content = &content[..content.len().min(MAX_SCAN)];
    if has_private_key(content) {
        return Some(SecretKind::PrivateKey);
    }
    (0..content.len()).find_map(|at| {
        // A token starts a word: `xghp_…` is something else.
        if at > 0 && alnum_underscore(content[at - 1]) {
            return None;
        }
        TOKENS
            .iter()
            .find(|t| matches(t, &content[at..]))
            .map(|t| t.kind)
    })
}

fn matches(t: &Token, rest: &[u8]) -> bool {
    let Some(body) = rest.strip_prefix(t.prefix) else {
        return false;
    };
    let run = body.iter().take_while(|&&b| (t.chars)(b)).count();
    if t.exact { run == t.min } else { run >= t.min }
}

/// `-----BEGIN <label>-----` with `PRIVATE KEY` in its label (RSA, EC,
/// OpenSSH, PKCS#8, encrypted or not, PGP's `PRIVATE KEY BLOCK`). Only the
/// label is read, up to its closing `-----` within 80 bytes: so a key kept
/// on one line (a JSON value with escaped `\n`, a quoted string) is found.
fn has_private_key(content: &[u8]) -> bool {
    const BEGIN: &[u8] = b"-----BEGIN ";
    const END: &[u8] = b"-----";
    const PRIVATE: &[u8] = b"PRIVATE KEY";
    content.windows(BEGIN.len()).enumerate().any(|(at, w)| {
        if w != BEGIN {
            return false;
        }
        let after = &content[at + BEGIN.len()..];
        let near = &after[..after.len().min(80)];
        near.windows(END.len())
            .position(|w| w == END)
            .is_some_and(|end| near[..end].windows(PRIVATE.len()).any(|w| w == PRIVATE))
    })
}

#[cfg(test)]
mod tests;

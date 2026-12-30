//! Where git may push and pull: a [`RemoteUrl`] exists only once its checks
//! pass (`docs/ARCHITECTURE.md` §7.6).

use std::fmt;

use homr_kernel::text;

use super::SyncError;

/// Longer than this is refused.
const MAX_LEN: usize = 2048;

const CREDENTIALS: &str = "it holds credentials (user:password@ or a token), which git would \
     store in plain text in .git/config and print: use a credential helper, or ssh";

/// What kind of address it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteKind {
    /// `https://host/path`
    Https,
    /// `ssh://[user@]host[:port]/path`
    Ssh,
    /// `[user@]host:path`, ssh in scp's syntax
    Scp,
    /// `file:///path`
    File,
    /// `/path`
    Local,
}

/// A remote git may be pointed at:
/// - `https://`, `ssh://`, `user@host:path`, `file:///…` or an absolute path;
/// - never `http://` or `git://` (no encryption), a transport helper
///   (`<transport>::…`, which can run commands), a leading `-` (git could
///   take it for an option), or a user or host starting with `-` (ssh
///   could);
/// - never credentials (`user:password@`, or a query where a token hides):
///   git would store them in plain text in `.git/config`, and print them;
/// - no control or invisible characters, and in a network address no space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteUrl {
    url: String,
    kind: RemoteKind,
}

impl RemoteUrl {
    pub fn new(url: &str) -> Result<Self, SyncError> {
        let kind = check(url).map_err(|reason| SyncError::remote(url, reason))?;
        // git reads schemes in lowercase only (`SSH://` sends it looking
        // for a `remote-SSH` helper): kept as git understands it.
        let url = match url.split_once("://") {
            Some((scheme, rest)) => format!("{}://{rest}", scheme.to_ascii_lowercase()),
            None => url.to_owned(),
        };
        Ok(Self { url, kind })
    }

    pub fn as_str(&self) -> &str {
        &self.url
    }

    pub fn kind(&self) -> RemoteKind {
        self.kind
    }
}

impl fmt::Display for RemoteUrl {
    /// As written: it holds nothing [`text::plain`] would drop.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.url)
    }
}

fn check(url: &str) -> Result<RemoteKind, &'static str> {
    if url.is_empty() {
        return Err("it is empty");
    }
    if url.len() > MAX_LEN {
        return Err("it is longer than 2048 characters");
    }
    if url.chars().any(text::is_hidden) {
        return Err("it holds control or invisible characters");
    }
    if url.starts_with('-') {
        return Err("it starts with '-', which git could take for an option");
    }
    // A token anywhere (as the user name, in the path) is a credential.
    if super::scan_content(url.as_bytes()).is_some() {
        return Err(CREDENTIALS);
    }
    if names_a_helper(url) {
        return Err("it names a transport helper (<transport>::…), which can run commands");
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        return network_or_file(scheme, rest);
    }
    if url.starts_with('/') {
        return Ok(RemoteKind::Local);
    }
    // scp's syntax: a `:` before any `/`.
    match url.split_once(':') {
        Some((host, path)) if !host.contains('/') => scp(host, path),
        _ => Err("a local path must be absolute"),
    }
}

/// git's own rule (`transport.c`): a leading run of scheme characters (a
/// letter or digit first, then also `+`, `.` and `-`), then `::`. So
/// `ext::…`, `fd::…`, `https::…` and `1x::…` are helpers, and
/// `ssh://[::1]/x` isn't.
fn names_a_helper(url: &str) -> bool {
    let scheme = url
        .char_indices()
        .take_while(|&(i, c)| c.is_ascii_alphanumeric() || (i > 0 && matches!(c, '+' | '.' | '-')))
        .count();
    scheme > 0 && url[scheme..].starts_with("::")
}

fn network_or_file(scheme: &str, rest: &str) -> Result<RemoteKind, &'static str> {
    let kind = match scheme.to_ascii_lowercase().as_str() {
        "https" => RemoteKind::Https,
        "ssh" => RemoteKind::Ssh,
        "file" => RemoteKind::File,
        "http" | "git" => {
            return Err("it isn't encrypted (http://, git://): use https:// or ssh");
        }
        _ => {
            return Err(
                "homr takes https://, ssh://, user@host:path, file:///path or an absolute path",
            );
        }
    };
    if kind == RemoteKind::File {
        return if rest.starts_with('/') {
            Ok(kind)
        } else {
            Err("a file:// URL must name an absolute path (file:///…)")
        };
    }
    if rest.contains(char::is_whitespace) {
        return Err("it holds a space");
    }
    if rest.contains(['?', '#']) {
        return Err("it has a query or fragment (`?`, `#`), where tokens hide");
    }
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (user, host_port) = match authority.rsplit_once('@') {
        Some((user, host_port)) => {
            if user.contains(':') {
                return Err(CREDENTIALS);
            }
            check_user(user)?;
            (Some(user), host_port)
        }
        None => (None, authority),
    };
    let (host, port) = split_port(host_port)?;
    // `me:12/34@host/…` reads as host `me`, port `12`: a password with a
    // `/`. Also refuses the rare `host:8443/@me/…`.
    if user.is_none() && port.is_some() && path.contains('@') {
        return Err(CREDENTIALS);
    }
    check_host(host)?;
    if let Some(port) = port
        && (port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("its port isn't a number");
    }
    if path.is_empty() {
        return Err("it names no repository on the host");
    }
    Ok(kind)
}

/// `host`, `host:port`, `[v6]` or `[v6]:port`.
fn split_port(host_port: &str) -> Result<(&str, Option<&str>), &'static str> {
    if let Some(v6) = host_port.strip_prefix('[') {
        let (addr, after) = v6.split_once(']').ok_or("its host has an unclosed `[`")?;
        return match after {
            "" => Ok((addr, None)),
            _ => match after.strip_prefix(':') {
                Some(port) => Ok((addr, Some(port))),
                None => Err("its host is malformed"),
            },
        };
    }
    Ok(match host_port.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (host_port, None),
    })
}

fn scp(host_part: &str, path: &str) -> Result<RemoteKind, &'static str> {
    if host_part.contains(char::is_whitespace) || path.contains(char::is_whitespace) {
        return Err("it holds a space");
    }
    let host = match host_part.split_once('@') {
        Some((user, host)) => {
            check_user(user)?;
            host
        }
        None => host_part,
    };
    check_host(host)?;
    // `user:password@host:path` reads as host `user`, path `password@…`;
    // a password with a `/` puts its `@` further on, still before a `:`.
    let first = path.split('/').next().unwrap_or_default();
    if first.contains('@') || path.find('@').is_some_and(|at| path[at..].contains(':')) {
        return Err(CREDENTIALS);
    }
    if path.is_empty() {
        return Err("it names no repository on the host");
    }
    if path.starts_with('-') {
        return Err("its path starts with '-', which could be taken for an option");
    }
    Ok(RemoteKind::Scp)
}

fn check_user(user: &str) -> Result<(), &'static str> {
    if user.is_empty() {
        return Err("its user name is empty");
    }
    if user.starts_with('-') {
        return Err("its user name starts with '-', which ssh could take for an option");
    }
    if !user
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err("its user name has characters other than letters, digits, '.', '_' and '-'");
    }
    Ok(())
}

fn check_host(host: &str) -> Result<(), &'static str> {
    if host.is_empty() {
        return Err("it names no host");
    }
    if host.starts_with('-') {
        return Err("its host starts with '-', which ssh could take for an option");
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    {
        return Err("its host has characters other than letters, digits, '.', '-' and '_'");
    }
    Ok(())
}

#[cfg(test)]
mod tests;

//! The local file system: the repository ([`RepoSource`]), the targets in
//! `$HOME` ([`HomeFs`]) and the state file ([`StateFile`]).
//!
//! Links are never followed where the contract says so: every walk and
//! every lookup of a name reads entries with `lstat`, and a name is found
//! by comparing it with a directory's entries, never by opening the path.
//! Nothing of the user's is overwritten: links are made with `symlink(2)`,
//! files moved aside with a `rename` that refuses an existing destination
//! (a disk without one stops with an error, never overwrites). The one
//! replacement is adoption's, by design: the user's file takes the place
//! of the package's copy in the repository.

mod home_fs;
mod manifest_dto;
mod repo_source;
mod state_file;

pub use home_fs::HomeFs;
pub use repo_source::RepoSource;
pub use state_file::StateFile;

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::domain::PackagesError;

/// Files and depth a walk goes through before it stops (and says so).
pub(crate) const MAX_FILES: usize = 100_000;
pub(crate) const MAX_DEPTH: usize = 64;
/// `homr.toml` and the state file are refused past this size.
pub(crate) const MAX_TEXT: u64 = 64 * 1024;

/// Read a small text file homr didn't write: a regular file (not a link,
/// not a FIFO that would block), at most [`MAX_TEXT`] bytes, UTF-8.
/// `Ok(None)` if there is nothing there.
/// A refusal is reported through `refused`, as the caller's kind of error.
fn read_capped(
    path: &Path,
    refused: impl Fn(String) -> PackagesError,
) -> Result<Option<String>, PackagesError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(PackagesError::io("reading", path, e)),
    };
    let refuse = |why: &str| Err(refused(format!("{}: {why}", crate::domain::show(path))));
    if meta.file_type().is_symlink() {
        return refuse("it is a symbolic link, which homr doesn't follow");
    }
    if !meta.is_file() {
        return refuse("it isn't a regular file");
    }
    let file = File::open(path).map_err(|e| PackagesError::io("opening", path, e))?;
    let mut bytes = Vec::new();
    file.take(MAX_TEXT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| PackagesError::io("reading", path, e))?;
    if bytes.len() as u64 > MAX_TEXT {
        return refuse("it is larger than 64 KiB");
    }
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Some(text)),
        Err(_) => refuse("it isn't UTF-8 text"),
    }
}

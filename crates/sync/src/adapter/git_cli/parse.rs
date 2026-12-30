//! git's machine-readable output, read into the domain's types. Every name
//! comes as bytes (`-z`); one that isn't UTF-8 stops the command
//! ([`SyncError::NotUtf8`]) rather than being guessed at.

use std::collections::BTreeSet;

use crate::domain::{BadName, Change, ChangeKind, CommittedFile, SyncError};

/// `git status --porcelain=v2 --branch -z`, the upstream's remote aside.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Status {
    pub branch: Option<String>,
    /// No commit yet (`# branch.oid (initial)`).
    pub unborn: bool,
    /// Its name, and ahead and behind: no counts if it is gone.
    pub upstream: Option<(String, Option<(u32, u32)>)>,
    pub changes: Vec<Change>,
}

/// `what` (a file name, a branch name) as text, or the error that says so.
fn utf8(name: BadName, bytes: &[u8]) -> Result<String, SyncError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| SyncError::not_utf8(name, bytes))
}

/// A path from git's `action`, found where `name` says: never empty.
fn git_path(action: &'static str, name: BadName, bytes: &[u8]) -> Result<String, SyncError> {
    if bytes.is_empty() {
        return Err(malformed(action, "an empty path"));
    }
    utf8(name, bytes)
}

fn malformed(action: &'static str, what: &str) -> SyncError {
    SyncError::git(action, &format!("unexpected output from git ({what})"))
}

/// The first `n` space-separated fields of `entry`, then the rest whole
/// (a path, which may hold spaces).
fn fields(entry: &[u8], n: usize) -> Option<(Vec<&[u8]>, &[u8])> {
    let mut parts = entry.splitn(n + 1, |&b| b == b' ');
    let head: Vec<&[u8]> = parts.by_ref().take(n).collect();
    let rest = parts.next()?;
    (head.len() == n).then_some((head, rest))
}

/// A change's `XY`: the index's side, then the working tree's.
fn xy(field: &[u8]) -> Result<[u8; 2], SyncError> {
    <[u8; 2]>::try_from(field).map_err(|_| malformed("status", "a change's XY"))
}

/// From a change's `XY`: the index's side if it has one, else the working
/// tree's.
fn kind(xy: [u8; 2]) -> ChangeKind {
    let side = if xy[0] == b'.' { xy[1] } else { xy[0] };
    match side {
        b'A' | b'C' => ChangeKind::Added,
        b'D' => ChangeKind::Deleted,
        b'T' => ChangeKind::TypeChanged,
        _ => ChangeKind::Modified,
    }
}

pub(super) fn status(out: &[u8]) -> Result<Status, SyncError> {
    let mut status = Status::default();
    let mut upstream: Option<String> = None;
    let mut counts: Option<(u32, u32)> = None;
    let mut entries = out.split(|&b| b == 0).filter(|e| !e.is_empty());
    while let Some(entry) = entries.next() {
        match entry.first() {
            Some(b'#') => {
                if entry == b"# branch.oid (initial)" {
                    status.unborn = true;
                } else if let Some(head) = entry.strip_prefix(b"# branch.head ") {
                    status.branch = (head != b"(detached)")
                        .then(|| utf8(BadName::Branch, head))
                        .transpose()?;
                } else if let Some(name) = entry.strip_prefix(b"# branch.upstream ") {
                    upstream = Some(utf8(BadName::Branch, name)?);
                } else if let Some(ab) = entry.strip_prefix(b"# branch.ab ") {
                    counts =
                        Some(ahead_behind(ab).ok_or_else(|| malformed("status", "branch.ab"))?);
                }
            }
            Some(b'1') => {
                let (f, file) = fields(entry, 8).ok_or_else(|| malformed("status", "entry"))?;
                let xy = xy(f[1])?;
                status.changes.push(Change {
                    path: git_path("status", BadName::File, file)?,
                    kind: kind(xy),
                    unstaged: xy[1] != b'.',
                });
            }
            Some(b'2') => {
                let (f, file) = fields(entry, 9).ok_or_else(|| malformed("status", "rename"))?;
                let from = entries
                    .next()
                    .ok_or_else(|| malformed("status", "rename"))?;
                let xy = xy(f[1])?;
                let kind = if xy[0] == b'R' {
                    ChangeKind::Renamed {
                        from: git_path("status", BadName::File, from)?,
                    }
                } else {
                    ChangeKind::Added
                };
                status.changes.push(Change {
                    path: git_path("status", BadName::File, file)?,
                    kind,
                    unstaged: xy[1] != b'.',
                });
                // A rename only in the working tree (`.R`, after `git add
                // -N`): the old file's deletion isn't staged either, and is
                // a change of its own, or the commit would keep it.
                if xy[1] == b'R' {
                    status.changes.push(Change {
                        path: git_path("status", BadName::File, from)?,
                        kind: ChangeKind::Deleted,
                        unstaged: true,
                    });
                }
            }
            Some(b'u') => {
                let (_, file) = fields(entry, 10).ok_or_else(|| malformed("status", "conflict"))?;
                status.changes.push(Change {
                    path: git_path("status", BadName::File, file)?,
                    kind: ChangeKind::Conflicted,
                    unstaged: true,
                });
            }
            Some(b'?') => {
                let file = entry
                    .strip_prefix(b"? ")
                    .ok_or_else(|| malformed("status", "untracked"))?;
                status.changes.push(Change {
                    path: git_path("status", BadName::File, file)?,
                    kind: ChangeKind::Untracked,
                    unstaged: true,
                });
            }
            _ => {}
        }
    }
    // An upstream with no counts is gone: the remote no longer has it.
    status.upstream = upstream.map(|name| (name, counts));
    Ok(status)
}

/// `+3 -2`.
fn ahead_behind(ab: &[u8]) -> Option<(u32, u32)> {
    let ab = std::str::from_utf8(ab).ok()?;
    let (ahead, behind) = ab.split_once(' ')?;
    Some((
        ahead.strip_prefix('+')?.parse().ok()?,
        behind.strip_prefix('-')?.parse().ok()?,
    ))
}

/// `git diff-tree --stdin -r -z --no-renames -m --root --always`: each
/// commit's id, then `:<modes> <ids> <status>` and a path for each file.
/// A file a merge shows against more than one parent is listed once.
pub(super) fn files_of_commits(out: &[u8]) -> Result<Vec<CommittedFile>, SyncError> {
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    let mut commit: Option<String> = None;
    let mut entries = out.split(|&b| b == 0).filter(|e| !e.is_empty());
    while let Some(entry) = entries.next() {
        if let Some(meta) = entry.strip_prefix(b":") {
            let path = entries
                .next()
                .ok_or_else(|| malformed("diff-tree", "an entry"))?;
            let fields: Vec<&[u8]> = meta.split(|&b| b == b' ').collect();
            let [_, mode, _, blob, _] = fields[..] else {
                return Err(malformed("diff-tree", "an entry"));
            };
            let commit = commit
                .clone()
                .ok_or_else(|| malformed("diff-tree", "an entry"))?;
            let path = git_path(
                "diff-tree",
                BadName::Committed {
                    commit: commit.clone(),
                },
                path,
            )?;
            if !seen.insert((commit.clone(), path.clone())) {
                continue;
            }
            // 100644 and 100755: a regular file; a link (120000) or a
            // submodule (160000) has no content of its own to scan.
            let blob = mode.starts_with(b"100").then(|| hex(blob)).transpose()?;
            files.push(CommittedFile { commit, path, blob });
        } else {
            commit = Some(hex(entry)?);
        }
    }
    Ok(files)
}

/// An object id: hex only.
fn hex(bytes: &[u8]) -> Result<String, SyncError> {
    if !bytes.is_empty() && bytes.iter().all(u8::is_ascii_hexdigit) {
        Ok(String::from_utf8_lossy(bytes).into_owned())
    } else {
        Err(malformed("diff-tree", "an object id"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nul(parts: &[&str]) -> Vec<u8> {
        let mut out = parts.join("\0").into_bytes();
        out.push(0);
        out
    }

    const H: &str = "N... 100644 100644 100644 aaaa bbbb";

    #[test]
    fn a_status_with_every_kind_of_change() {
        let out = nul(&[
            "# branch.oid 1234",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -3",
            &format!("1 .M {H} edited file"),
            &format!("1 A. {H} added"),
            &format!("1 .D {H} gone"),
            &format!("1 D. {H} git-rm"),
            &format!("1 .T {H} now-a-link"),
            &format!("2 R. {H} R100 new name"),
            "old name",
            &format!("2 RM {H} R90 moved-then-edited"),
            "was",
            &format!("2 .R {H} R100 intent-to-add"),
            "moved away",
            "u UU N... 100644 100644 100644 100644 a b c both",
            "? new dir/untracked",
        ]);
        let s = status(&out).unwrap();
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.upstream, Some(("origin/main".into(), Some((2, 3)))));
        let got: Vec<(&str, &ChangeKind, bool)> = s
            .changes
            .iter()
            .map(|c| (c.path.as_str(), &c.kind, c.unstaged))
            .collect();
        use ChangeKind::*;
        let renamed = |from: &str| Renamed { from: from.into() };
        assert_eq!(
            got,
            [
                ("edited file", &Modified, true),
                ("added", &Added, false),
                ("gone", &Deleted, true),
                ("git-rm", &Deleted, false),
                ("now-a-link", &TypeChanged, true),
                ("new name", &renamed("old name"), false),
                ("moved-then-edited", &renamed("was"), true),
                ("intent-to-add", &Added, true),
                ("moved away", &Deleted, true),
                ("both", &Conflicted, true),
                ("new dir/untracked", &Untracked, true),
            ]
        );
    }

    #[test]
    fn a_detached_head_and_a_gone_upstream() {
        let s = status(&nul(&["# branch.head (detached)"])).unwrap();
        assert_eq!(s.branch, None);
        assert!(!s.unborn);
        let new = status(&nul(&["# branch.oid (initial)", "# branch.head main"])).unwrap();
        assert!(new.unborn, "no commit yet");
        let gone = nul(&["# branch.head main", "# branch.upstream origin/main"]);
        assert_eq!(
            status(&gone).unwrap().upstream,
            Some(("origin/main".into(), None)),
            "no counts: gone, but still named"
        );
        assert_eq!(status(b"").unwrap(), Status::default());
    }

    #[test]
    fn a_name_that_isnt_utf8_stops_it_and_says_what_it_is() {
        let mut out = b"? caf\xe9".to_vec();
        out.push(0);
        assert!(matches!(
            status(&out),
            Err(SyncError::NotUtf8 {
                name: BadName::File,
                ..
            })
        ));
        let mut out = b"# branch.head caf\xe9".to_vec();
        out.push(0);
        assert!(matches!(
            status(&out),
            Err(SyncError::NotUtf8 {
                name: BadName::Branch,
                ..
            })
        ));
        // In a commit, renaming it in a new one doesn't help: the advice
        // says to rename it in that commit.
        let mut out = b"c0ffee01\0:000000 100644 0 b A\0caf\xe9".to_vec();
        out.push(0);
        let e = files_of_commits(&out).unwrap_err();
        assert!(
            matches!(
                e,
                SyncError::NotUtf8 {
                    name: BadName::Committed { .. },
                    ..
                }
            ),
            "{e:?}"
        );
        assert!(
            e.to_string()
                .contains("in the commit c0ffee01, not pushed yet, so rename it in that commit"),
            "{e}"
        );
    }

    #[test]
    fn a_malformed_entry_names_the_command_it_came_from() {
        let e = files_of_commits(&nul(&["not hex"]))
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("git diff-tree failed"), "{e}");
        let e = status(&nul(&["? "])).unwrap_err().to_string();
        assert!(e.starts_with("git status failed"), "{e}");
    }

    #[test]
    fn output_it_can_t_read_is_an_error() {
        for bad in [
            "1 .M short",
            "2 R. x",
            "# branch.ab +x -1",
            "? ",
            "1 M N... 100644 100644 100644 a b short-xy",
        ] {
            assert!(status(&nul(&[bad])).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_files_of_outgoing_commits() {
        let z = "0".repeat(40);
        let out = nul(&[
            "c0ffee01",
            &format!(":000000 100644 {z} b10b01 A"),
            "a file",
            ":100644 120000 b10b01 1111 T",
            "a link",
            &format!(":000000 160000 {z} 2222 A"),
            "sub",
            // A merge, against each parent: `resolved` twice.
            "c0ffee02",
            &format!(":000000 100755 {z} b10b02 A"),
            "resolved",
            "c0ffee02",
            &format!(":000000 100755 {z} b10b02 A"),
            "resolved",
            &format!(":000000 100644 {z} b10b03 A"),
            "theirs",
        ]);
        let files = files_of_commits(&out).unwrap();
        let got: Vec<(&str, &str, Option<&str>)> = files
            .iter()
            .map(|f| (f.commit.as_str(), f.path.as_str(), f.blob.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("c0ffee01", "a file", Some("b10b01")),
                ("c0ffee01", "a link", None),
                ("c0ffee01", "sub", None),
                ("c0ffee02", "resolved", Some("b10b02")),
                ("c0ffee02", "theirs", Some("b10b03")),
            ]
        );
        assert_eq!(files_of_commits(b"").unwrap(), []);
    }

    #[test]
    fn files_of_commits_it_can_t_read_are_an_error() {
        for bad in [
            nul(&[":000000 100644 0 b A", "before any commit"]),
            nul(&["c0ffee01", ":000000 100644 0 b"]),
            nul(&["not hex"]),
            nul(&["c0ffee01", ":000000 100644 0 zz A", "x"]),
        ] {
            assert!(files_of_commits(&bad).is_err(), "{bad:?}");
        }
    }
}

//! The git command line behind [`GitRepository`]: homr runs the `git` you
//! have, so your SSH agent, credential helper, signing and configuration
//! work as usual. Every command is built in `command.rs`; its output is read
//! in `parse.rs`. Needs git 2.28 or newer (`init --initial-branch`).

mod command;
mod parse;

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use self::command::Git;
use crate::domain::{
    CommitMessage, CommittedFile, ORIGIN, RemoteUrl, RepoStatus, SyncError, Upstream,
};
use crate::port::outbound::GitRepository;

/// git, for the one dotfiles folder it was made for.
pub struct GitCli {
    git: Git,
}

impl fmt::Debug for GitCli {
    // The environment may hold secrets: only the folder is shown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitCli")
            .field("repo", &self.git.repo())
            .finish_non_exhaustive()
    }
}

impl GitCli {
    /// `repo` is the dotfiles folder, absolute. `env` is the environment
    /// git runs with (the process's own, normally): the `GIT_*` variables
    /// that would point git elsewhere are taken out of it.
    pub fn new(repo: PathBuf, env: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            git: Git::new(repo, env),
        }
    }

    fn run(&self, action: &'static str, args: &[OsString]) -> Result<Vec<u8>, SyncError> {
        self.git.run(action, true, args, None)
    }

    /// The branch's `key` setting (`remote`, `merge`), if set.
    fn branch_setting(&self, branch: &str, key: &str) -> Result<Option<String>, SyncError> {
        let output = self.git.output(
            "config",
            self.git
                .command(true, &command::branch_setting(branch, key)),
            None,
        )?;
        match output.status.code() {
            Some(0) => Ok(Some(
                String::from_utf8_lossy(&output.stdout)
                    .trim_end()
                    .to_owned(),
            )),
            Some(1) => Ok(None),
            _ => Err(command::failed("config", &output)),
        }
    }
}

/// A path below the repository as git gave it, safe to join: no root, no
/// `..`.
fn below(repo: &Path, path: &str) -> Option<PathBuf> {
    let rel = Path::new(path);
    rel.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then(|| repo.join(rel))
}

impl GitRepository for GitCli {
    fn is_repository(&self) -> Result<bool, SyncError> {
        let repo = self.git.repo();
        if !repo.is_dir() {
            return Ok(false);
        }
        let output = self.git.output(
            "rev-parse",
            self.git.command(true, &command::show_cdup()),
            None,
        )?;
        if output.status.success() {
            // Below another repository (`$HOME` itself, say) isn't one.
            return Ok(output.stdout.iter().all(u8::is_ascii_whitespace));
        }
        if fs::symlink_metadata(repo.join(".git")).is_ok() {
            // It looks like one, but git won't say: tell why.
            return Err(command::failed("rev-parse", &output));
        }
        Ok(false)
    }

    fn init(&self) -> Result<(), SyncError> {
        let args = command::init(self.git.repo());
        self.git.run("init", false, &args, None).map(drop)
    }

    fn clone_remote(&self, url: &RemoteUrl) -> Result<(), SyncError> {
        let args = command::clone(url, self.git.repo());
        self.git.run("clone", false, &args, None).map(drop)
    }

    fn remote(&self) -> Result<Option<String>, SyncError> {
        let output = self.git.output(
            "config",
            self.git.command(true, &command::remote_url()),
            None,
        )?;
        match output.status.code() {
            Some(0) => Ok(Some(
                String::from_utf8_lossy(&output.stdout)
                    .trim_end()
                    .to_owned(),
            )),
            Some(1) => Ok(None),
            _ => Err(command::failed("config", &output)),
        }
    }

    fn set_remote(&self, url: &RemoteUrl) -> Result<(), SyncError> {
        // `remote set-url` leaves a push URL alone: pushes would still go
        // to the old remote.
        let push_urls = self.git.output(
            "config",
            self.git.command(true, &command::push_urls()),
            None,
        )?;
        match push_urls.status.code() {
            Some(0) => return Err(SyncError::SeparatePushUrl),
            Some(1) => {}
            _ => return Err(command::failed("config", &push_urls)),
        }
        let add = self.remote()?.is_none();
        self.run("remote", &command::set_remote(url, add)).map(drop)
    }

    fn status(&self) -> Result<RepoStatus, SyncError> {
        let parsed = parse::status(&self.run("status", &command::status())?)?;
        // The remote comes from the branch's settings, so a gone upstream
        // is still known to be another remote's.
        let upstream = match (&parsed.branch, parsed.upstream) {
            (Some(branch), Some((name, counts))) => {
                let remote = self.branch_setting(branch, "remote")?.unwrap_or_default();
                let (ahead, behind) = counts.unwrap_or_default();
                Some(Upstream {
                    name,
                    remote,
                    ahead,
                    behind,
                    gone: counts.is_none(),
                })
            }
            // git shows no upstream for one it has no tracking ref for (a
            // URL, a remote whose fetch doesn't cover the branch): its
            // remote is still not origin's, and the push must not re-point
            // the branch.
            (Some(branch), None) => self.branch_setting(branch, "remote")?.and_then(|remote| {
                (remote != ORIGIN).then(|| Upstream {
                    name: branch.clone(),
                    remote,
                    ahead: 0,
                    behind: 0,
                    gone: false,
                })
            }),
            _ => None,
        };
        Ok(RepoStatus {
            branch: parsed.branch,
            unborn: parsed.unborn,
            upstream,
            changes: parsed.changes,
        })
    }

    fn pushes_where_it_fetches(&self) -> Result<bool, SyncError> {
        let lines = |out: Vec<u8>| -> Vec<String> {
            String::from_utf8_lossy(&out)
                .lines()
                .map(str::to_owned)
                .collect()
        };
        let fetch = lines(self.run("remote", &command::origin_urls(false))?);
        let push = lines(self.run("remote", &command::origin_urls(true))?);
        // A fetch reads only the first URL; a push goes to every push URL.
        Ok(fetch.len() == 1 && push == fetch)
    }

    fn fetch(&self) -> Result<(), SyncError> {
        self.run("fetch", &command::fetch()).map(drop)
    }

    fn fast_forward(&self) -> Result<(), SyncError> {
        self.run("merge", &command::fast_forward()).map(drop)
    }

    fn read_start(&self, path: &str, max: usize) -> Result<Option<Vec<u8>>, SyncError> {
        let Some(full) = below(self.git.repo(), path) else {
            return Ok(None);
        };
        // Not followed: a link's target isn't what the commit holds.
        match fs::symlink_metadata(&full) {
            Ok(meta) if meta.is_file() => {}
            _ => return Ok(None),
        }
        let mut start = Vec::new();
        match fs::File::open(&full) {
            Ok(file) => {
                file.take(max as u64)
                    .read_to_end(&mut start)
                    .map_err(|e| SyncError::git("read", &format!("{path}: {e}")))?;
                Ok(Some(start))
            }
            // Gone since git looked: nothing to scan.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(SyncError::git("read", &format!("{path}: {e}"))),
        }
    }

    fn outgoing(&self) -> Result<Vec<CommittedFile>, SyncError> {
        let head = self.git.output(
            "rev-parse",
            self.git.command(true, &command::has_head()),
            None,
        )?;
        // Exit 1 is "no commit yet"; anything else is git failing, and the
        // scan must not pass for done.
        match head.status.code() {
            Some(0) => {}
            Some(1) => return Ok(Vec::new()),
            _ => return Err(command::failed("rev-parse", &head)),
        }
        let commits = self.run("rev-list", &command::outgoing_commits())?;
        if commits.iter().all(u8::is_ascii_whitespace) {
            return Ok(Vec::new());
        }
        let out = self.git.run(
            "diff-tree",
            true,
            &command::files_of_commits(),
            Some(commits),
        )?;
        parse::files_of_commits(&out)
    }

    fn read_committed(
        &self,
        files: &[CommittedFile],
        max: usize,
        each: &mut dyn FnMut(usize, &[u8]),
    ) -> Result<(), SyncError> {
        let (blobs, holders) = unique_blobs(files);
        self.read_blobs(&blobs, max, &mut |b, start| {
            for &i in &holders[b] {
                each(i, start);
            }
        })
    }

    fn stage(&self, paths: &[String]) -> Result<(), SyncError> {
        // An empty list would mean "everything" to `git add --all`.
        if paths.is_empty() {
            return Ok(());
        }
        self.git
            .run(
                "add",
                true,
                &command::stage(),
                Some(command::nul_list(paths)),
            )
            .map(drop)
    }

    fn commit(&self, message: &CommitMessage) -> Result<(), SyncError> {
        let input = Some(command::message_bytes(message));
        self.git
            .run("commit", true, &command::commit(), input)
            .map(drop)
    }

    fn push(&self, set_upstream: bool) -> Result<(), SyncError> {
        let head = self.run("symbolic-ref", &command::current_branch())?;
        let head = String::from_utf8_lossy(&head).trim_end().to_owned();
        let branch = head.strip_prefix("refs/heads/").unwrap_or(&head);
        let merge = self
            .branch_setting(branch, "merge")?
            .filter(|m| !m.is_empty());
        // With no upstream git shows, the branch may still follow one on
        // origin that origin's fetch doesn't cover (a single-branch clone):
        // its own branch there, not one named like it, is where it goes.
        let target = if set_upstream {
            let on_origin = self.branch_setting(branch, "remote")?.as_deref() == Some(ORIGIN);
            merge.filter(|_| on_origin)
        } else {
            merge
        };
        self.run("push", &command::push(target.as_deref(), set_upstream))
            .map(drop)
    }
}

/// How much of `cat-file`'s stderr is kept for an error.
const STDERR_KEPT: u64 = 64 * 1024;

/// Each blob id once, in order, and the files (by index) that hold it.
fn unique_blobs(files: &[CommittedFile]) -> (Vec<&str>, Vec<Vec<usize>>) {
    let mut blobs: Vec<&str> = Vec::new();
    let mut holders: Vec<Vec<usize>> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for (i, blob) in files
        .iter()
        .enumerate()
        .filter_map(|(i, f)| Some((i, f.blob.as_deref()?)))
    {
        let b = *at.entry(blob).or_insert_with(|| {
            blobs.push(blob);
            holders.push(Vec::new());
            blobs.len() - 1
        });
        holders[b].push(i);
    }
    (blobs, holders)
}

impl GitCli {
    /// The first `max` bytes of each blob, handed to `each` with its index
    /// as one `git cat-file --batch` streams it: a large file is skipped
    /// through, and no start is held past its turn. A blob git can't find
    /// is an error.
    fn read_blobs(
        &self,
        blobs: &[&str],
        max: usize,
        each: &mut dyn FnMut(usize, &[u8]),
    ) -> Result<(), SyncError> {
        const ACTION: &str = "cat-file";
        if blobs.is_empty() {
            return Ok(());
        }
        let broken = |e: std::io::Error| SyncError::git(ACTION, &e.to_string());
        let mut cmd = self.git.command(true, &command::read_blobs());
        cmd.stdin(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| SyncError::git(ACTION, &format!("couldn't run git: {e}")))?;
        // stderr is read as git writes it, or a full pipe would leave git
        // waiting on homr while homr waits on stdout; only its start is
        // kept, for the error.
        let errors = child.stderr.take().map(|stderr| {
            std::thread::spawn(move || {
                let mut kept = Vec::new();
                let mut stderr = stderr;
                let _ = (&mut stderr).take(STDERR_KEPT).read_to_end(&mut kept);
                let _ = std::io::copy(&mut stderr, &mut std::io::sink());
                kept
            })
        });
        let input: Vec<u8> = blobs
            .iter()
            .flat_map(|b| format!("{b}\n").into_bytes())
            .collect();
        let writer = child.stdin.take().map(|mut stdin| {
            std::thread::spawn(move || std::io::Write::write_all(&mut stdin, &input))
        });
        let read = child
            .stdout
            .take()
            .ok_or_else(|| SyncError::git(ACTION, "no output"))
            .and_then(|stdout| {
                let mut out = BufReader::new(stdout);
                for (b, blob) in blobs.iter().enumerate() {
                    let mut header = String::new();
                    out.read_line(&mut header).map_err(broken)?;
                    let size = match header.trim_end().rsplit_once(' ') {
                        Some((id_type, size)) if id_type.ends_with(" blob") => {
                            size.parse::<u64>().ok()
                        }
                        _ => None,
                    };
                    let Some(size) = size else {
                        // Why is on stderr, read once git has stopped.
                        return Ok(Some((*blob, header.trim_end().to_owned())));
                    };
                    let mut start = Vec::new();
                    (&mut out)
                        .take(size.min(max as u64))
                        .read_to_end(&mut start)
                        .map_err(broken)?;
                    each(b, &start);
                    let rest = size.saturating_sub(start.len() as u64) + 1; // and its `\n`
                    std::io::copy(&mut (&mut out).take(rest), &mut std::io::sink())
                        .map_err(broken)?;
                }
                Ok(None)
            });
        // Stop git unless every blob was read; otherwise it ends on its own.
        if !matches!(read, Ok(None)) {
            let _ = child.kill();
        }
        let status = child.wait().map_err(broken)?;
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        let stderr = errors.and_then(|e| e.join().ok()).unwrap_or_default();
        let output = std::process::Output {
            status,
            stdout: Vec::new(),
            stderr,
        };
        if let Some((blob, header)) = read? {
            // git's reason if it gave one (a corrupt object), else its
            // header (`<id> missing`), else that it stopped.
            let stderr = String::from_utf8_lossy(&output.stderr);
            let why = [stderr.trim(), header.as_str()]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or("git stopped before giving it");
            return Err(SyncError::git(
                ACTION,
                &format!("git can't read the blob {blob}: {why}"),
            ));
        }
        if !output.status.success() {
            return Err(command::failed(ACTION, &output));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, blob: Option<&str>) -> CommittedFile {
        CommittedFile {
            commit: "c".into(),
            path: path.into(),
            blob: blob.map(str::to_owned),
        }
    }

    /// Review of #21, finding 5: a blob several files share is read once.
    #[test]
    fn each_blob_is_read_once_for_every_file_that_holds_it() {
        let files = [
            file("a", Some("b1")),
            file("link", None),
            file("b", Some("b2")),
            file("a-again", Some("b1")),
        ];
        let (blobs, holders) = unique_blobs(&files);
        assert_eq!(blobs, ["b1", "b2"]);
        assert_eq!(holders, [vec![0, 3], vec![2]]);
    }
}

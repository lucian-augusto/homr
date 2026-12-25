//! [`TargetFs`] on `$HOME`.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};

use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;

use super::{MAX_DEPTH, MAX_FILES};
use crate::domain::{
    Observed, PackagesError, Placement, PlanContext, ReadyPlan, Removal, Scan, Step, show,
};
use crate::port::outbound::TargetFs;

/// The suffix of a file on its way into the repository while adopting
/// (`.<name>.homr-adopt`). The repository's walk never lists one.
pub(crate) const ADOPTING: &str = ".homr-adopt";

/// Links a chain may pass through before it counts as leading nowhere
/// (as the kernel's own limit, `ELOOP`).
const MAX_LINKS: usize = 40;

/// `$HOME` and the repository, as homr was told them; [`TargetFs::context`]
/// makes them canonical.
#[derive(Debug, Clone)]
pub struct HomeFs {
    home: PathBuf,
    repo: PathBuf,
}

impl HomeFs {
    pub fn new(home: impl Into<PathBuf>, repo: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            repo: repo.into(),
        }
    }

    /// The link at `path`, its chain followed (see [`Observed::Link`]).
    fn link(&self, path: &Path) -> Observed {
        let Ok(dest) = fs::read_link(path) else {
            return Observed::Unreadable;
        };
        let mut hops = Vec::new();
        let mut budget = MAX_LINKS;
        let start = path.parent().and_then(|p| fs::canonicalize(p).ok());
        let mut at = start.and_then(|dir| walk(dir, &dest, &mut hops, &mut budget));
        // Each link of the chain: its destination is a hop; if that is a
        // link too, on to its own destination.
        let (resolved, resolved_is_dir) = loop {
            let Some(here) = at else { break (None, false) };
            hops.push(here.clone());
            match fs::symlink_metadata(&here) {
                Ok(m) if m.file_type().is_symlink() => {
                    at = step(&here, &mut hops, &mut budget);
                }
                Ok(m) => break (Some(here), m.is_dir()),
                Err(_) => break (None, false),
            }
        };
        Observed::Link {
            dest,
            hops,
            resolved,
            resolved_is_dir,
        }
    }

    fn one_step(&self, step: &Step) -> Result<(), PackagesError> {
        match step {
            Step::AlreadyLinked(_) => Ok(()),
            Step::Link(p) => make_link(p),
            Step::BackupThenLink(p, seen) => {
                if self.observe(&p.target) != *seen {
                    return Err(PackagesError::changed(&p.target));
                }
                back_up(&p.target)?;
                make_link(p)
            }
            Step::AdoptThenLink(p) => {
                if self.observe(&p.target) != Observed::File {
                    return Err(PackagesError::changed(&p.target));
                }
                adopt(p)?;
                make_link(p)
            }
        }
    }

    fn unlink_one(&self, removal: &Removal) -> Result<(), PackagesError> {
        let target = &removal.placement.target;
        let still = fs::symlink_metadata(target).is_ok_and(|m| m.file_type().is_symlink())
            && fs::read_link(target).is_ok_and(|dest| dest == removal.dest);
        if !still {
            return Err(PackagesError::changed(target));
        }
        fs::remove_file(target).map_err(|e| PackagesError::io("removing", target, e))?;
        // Directories left empty, up to the package's target (not it).
        let mut root = target.clone();
        for _ in removal.placement.rel.parts() {
            root.pop();
        }
        let mut dir = target.parent().map(Path::to_path_buf);
        while let Some(d) = dir {
            if d == root || !d.starts_with(&root) || d == self.home {
                break;
            }
            if fs::remove_dir(&d).is_err() {
                break;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
        Ok(())
    }
}

/// Resolve `text`, read from the real directory `dir`, up to its last part:
/// every link met in a part before the last is followed, and its real place
/// (then each further link it leads through) goes to `hops`. Gives back the
/// real path the text names, its last part as written; `None` if the way
/// leads nowhere.
fn walk(
    mut dir: PathBuf,
    text: &Path,
    hops: &mut Vec<PathBuf>,
    budget: &mut usize,
) -> Option<PathBuf> {
    let parts: Vec<Component> = text.components().collect();
    if parts.is_empty() {
        return None;
    }
    for (i, part) in parts.iter().enumerate() {
        match part {
            Component::RootDir => dir = PathBuf::from("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                dir.pop();
            }
            Component::Prefix(_) => return None,
            Component::Normal(name) => {
                let next = dir.join(name);
                if i + 1 == parts.len() {
                    return Some(next);
                }
                match fs::symlink_metadata(&next) {
                    Ok(m) if m.file_type().is_symlink() => {
                        hops.push(next.clone());
                        dir = follow(next, hops, budget)?;
                    }
                    Ok(m) if m.is_dir() => dir = next,
                    _ => return None,
                }
            }
        }
    }
    Some(dir)
}

/// The link at the real path `link`, followed to the end: each further
/// link on the way goes to `hops`. `None` if it leads nowhere.
fn follow(link: PathBuf, hops: &mut Vec<PathBuf>, budget: &mut usize) -> Option<PathBuf> {
    let mut at = step(&link, hops, budget)?;
    loop {
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => {
                hops.push(at.clone());
                at = step(&at, hops, budget)?;
            }
            Ok(_) => return Some(at),
            Err(_) => return None,
        }
    }
}

/// Where the link at the real path `link` points: its text, read from its
/// directory.
fn step(link: &Path, hops: &mut Vec<PathBuf>, budget: &mut usize) -> Option<PathBuf> {
    *budget = budget.checked_sub(1)?;
    let text = fs::read_link(link).ok()?;
    walk(link.parent()?.to_path_buf(), &text, hops, budget)
}

fn make_link(p: &Placement) -> Result<(), PackagesError> {
    if let Some(parent) = p.target.parent() {
        fs::create_dir_all(parent).map_err(|e| PackagesError::io("creating", parent, e))?;
    }
    symlink(&p.source, &p.target).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => PackagesError::changed(&p.target),
        _ => PackagesError::io("linking", &p.target, e),
    })
}

/// Rename `from` to `to`, failing if `to` exists: never overwrites.
fn rename_new(from: &Path, to: &Path) -> Result<(), Errno> {
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)
}

/// Move what is at `target` aside, next to it: `<name>.homr-backup`, or
/// `.homr-backup.1`, `.2`… if taken. A rename, so its mode is kept; next to
/// it, so it stays on the same disk and in the way the plan checked.
fn back_up(target: &Path) -> Result<PathBuf, PackagesError> {
    let name = target
        .file_name()
        .ok_or_else(|| PackagesError::changed(target))?
        .to_string_lossy()
        .into_owned();
    for n in 0..1000 {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!(".{n}")
        };
        let backup = target.with_file_name(format!("{name}.homr-backup{suffix}"));
        match rename_new(target, &backup) {
            Ok(()) => return Ok(backup),
            Err(Errno::EXIST) => continue,
            Err(e) => return Err(PackagesError::io("backing up", target, e.into())),
        }
    }
    Err(PackagesError::io(
        "backing up",
        target,
        io::Error::other("a thousand backups are already there"),
    ))
}

/// Move the file at the target into the repository, over the package's
/// copy (`git diff` shows the difference). Renamed when it can be; across
/// disks, copied (its mode kept) and then removed.
fn adopt(p: &Placement) -> Result<(), PackagesError> {
    let name = p
        .source
        .file_name()
        .ok_or_else(|| PackagesError::changed(&p.source))?
        .to_string_lossy()
        .into_owned();
    let incoming = p.source.with_file_name(format!(".{name}{ADOPTING}"));
    let moved = match rename_new(&p.target, &incoming) {
        Ok(()) => true,
        Err(Errno::XDEV) => {
            copy_new(&p.target, &incoming)?;
            false
        }
        // Left by an adoption that stopped halfway: maybe the user's only
        // copy, so named, never replaced.
        Err(Errno::EXIST) => {
            return Err(PackagesError::io(
                "adopting: a file left by an earlier adoption is in the way",
                &incoming,
                Errno::EXIST.into(),
            ));
        }
        Err(e) => return Err(PackagesError::io("adopting", &p.target, e.into())),
    };
    if let Err(e) = fs::rename(&incoming, &p.source) {
        if !moved {
            let _ = fs::remove_file(&incoming);
            return Err(PackagesError::io("adopting", &p.source, e));
        }
        // The user's file goes back where it was; if even that fails, the
        // error names where it is now.
        return Err(match rename_new(&incoming, &p.target) {
            Ok(()) => PackagesError::io("adopting", &p.source, e),
            Err(back) => PackagesError::io(
                "adopting (your file is now at this path)",
                &incoming,
                back.into(),
            ),
        });
    }
    // The user's file was a hard link to the package's copy: a rename
    // between two names of one file does nothing, and still succeeds. The
    // temporary name is that same file, so it goes.
    if let (Ok(left), Ok(placed)) = (
        fs::symlink_metadata(&incoming),
        fs::symlink_metadata(&p.source),
    ) && (left.dev(), left.ino()) == (placed.dev(), placed.ino())
    {
        fs::remove_file(&incoming).map_err(|e| PackagesError::io("removing", &incoming, e))?;
    }
    if !moved {
        fs::remove_file(&p.target).map_err(|e| PackagesError::io("removing", &p.target, e))?;
    }
    Ok(())
}

/// A new file at `path`, never over an existing one, readable by its owner
/// only until its final mode is set.
fn new_private_file(path: &Path) -> io::Result<File> {
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Copy `from` to a new file `to` (never over an existing one), mode kept;
/// private while it is written. If it fails after `to` was made, the
/// partial copy is deleted; a `to` it didn't make is never touched.
fn copy_new(from: &Path, to: &Path) -> Result<(), PackagesError> {
    let mut source = File::open(from).map_err(|e| PackagesError::io("reading", from, e))?;
    let mode = source
        .metadata()
        .map_err(|e| PackagesError::io("reading", from, e))?
        .permissions()
        .mode();
    let mut copy = new_private_file(to).map_err(|e| PackagesError::io("copying to", to, e))?;
    // From here on `to` is homr's own: a failure deletes it.
    let written = io::copy(&mut source, &mut copy)
        .and_then(|_| copy.set_permissions(fs::Permissions::from_mode(mode)))
        .and_then(|()| copy.sync_all());
    written.map_err(|e| {
        let _ = fs::remove_file(to);
        PackagesError::io("copying to", to, e)
    })
}

/// Refuse a plan whose targets differ only in case, before any change.
fn no_case_clash(steps: &[&Step]) -> Result<(), PackagesError> {
    let mut seen: HashMap<String, &Path> = HashMap::new();
    for step in steps {
        let target = &step.placement().target;
        let folded = target.to_string_lossy().to_lowercase();
        if let Some(other) = seen.insert(folded, target)
            && other != target
        {
            return Err(PackagesError::CaseClash {
                a: show(other),
                b: show(target),
            });
        }
    }
    Ok(())
}

/// `done` of `total` steps made before `cause`.
fn partly(done: usize, total: usize, cause: PackagesError) -> PackagesError {
    PackagesError::PartlyApplied {
        done,
        total,
        cause: Box::new(cause),
    }
}

impl TargetFs for HomeFs {
    fn context(&self) -> Result<PlanContext, PackagesError> {
        let repo = fs::canonicalize(&self.repo)
            .ok()
            .filter(|r| r.is_dir())
            .ok_or_else(|| PackagesError::RepoMissing(show(&self.repo)))?;
        let home = fs::canonicalize(&self.home)
            .map_err(|e| PackagesError::io("finding", &self.home, e))?;
        Ok(PlanContext { home, repo })
    }

    fn observe(&self, path: &Path) -> Observed {
        match fs::symlink_metadata(path) {
            Ok(m) if m.file_type().is_symlink() => self.link(path),
            Ok(m) if m.is_dir() => Observed::Dir,
            Ok(m) if m.is_file() => Observed::File,
            Ok(_) => Observed::Other,
            // A file where a directory should be: nothing can be below it.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                Observed::Missing
            }
            Err(_) => Observed::Unreadable,
        }
    }

    fn links_below(&self, dir: &Path) -> Result<Scan, PackagesError> {
        let repo = fs::metadata(&self.repo).ok().map(|m| (m.dev(), m.ino()));
        let is_repo = |m: &fs::Metadata| Some((m.dev(), m.ino())) == repo;
        let mut scan = Scan {
            links: Vec::new(),
            complete: true,
        };
        let skipped = |complete| {
            Ok(Scan {
                links: Vec::new(),
                complete,
            })
        };
        // Where the scan really starts: never in the repository or below
        // it, through the target's own link or a linked parent.
        let start = match fs::canonicalize(dir) {
            Ok(start) => start,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return skipped(true);
            }
            Err(_) => return skipped(false),
        };
        if fs::canonicalize(&self.repo).is_ok_and(|repo| start.starts_with(repo)) {
            return skipped(true);
        }
        match fs::metadata(&start) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return skipped(true),
            Err(_) => return skipped(false),
        }
        let mut seen = 0usize;
        let mut pending = vec![(dir.to_path_buf(), 0usize)];
        while let Some((here, depth)) = pending.pop() {
            let Ok(entries) = fs::read_dir(&here) else {
                scan.complete = false;
                continue;
            };
            for entry in entries {
                seen += 1;
                if seen > MAX_FILES {
                    scan.complete = false;
                    pending.clear();
                    break;
                }
                let Ok(entry) = entry else {
                    scan.complete = false;
                    continue;
                };
                let Ok(kind) = entry.file_type() else {
                    scan.complete = false;
                    continue;
                };
                let path = entry.path();
                if kind.is_symlink() {
                    scan.links.push(path);
                } else if kind.is_dir() {
                    match fs::symlink_metadata(&path) {
                        Ok(m) if is_repo(&m) => {}
                        Ok(_) if depth < MAX_DEPTH => pending.push((path, depth + 1)),
                        _ => scan.complete = false,
                    }
                }
            }
        }
        scan.links.sort();
        Ok(scan)
    }

    fn apply(&self, plan: &ReadyPlan) -> Result<(), PackagesError> {
        // The planner refuses these already (`CaseOnly`); a last check over
        // every step, those already linked included.
        no_case_clash(&plan.steps().iter().collect::<Vec<_>>())?;
        let steps: Vec<&Step> = plan.steps().iter().filter(|s| s.changes()).collect();
        for (done, step) in steps.iter().enumerate() {
            self.one_step(step)
                .map_err(|cause| partly(done, steps.len(), cause))?;
        }
        Ok(())
    }

    fn remove(&self, links: &[Removal]) -> Result<(), PackagesError> {
        for (done, removal) in links.iter().enumerate() {
            self.unlink_one(removal)
                .map_err(|cause| partly(done, links.len(), cause))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

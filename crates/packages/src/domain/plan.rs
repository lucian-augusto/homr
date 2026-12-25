//! Planning links: a pure function of what the adapter observed at each
//! path. A plan with conflicts can't be applied: only [`LinkPlan::ready`]
//! gives a [`ReadyPlan`], and only a `ReadyPlan` will reach the file system.
//!
//! Every check against the repository is made on *real* paths: the walk to a
//! target follows the user's own directory links and keeps track of where it
//! really is, so a link above the repository can't hide that a target is in
//! it, or holds it.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use homr_kernel::{PackageName, RelPath, text};

use super::{FileState, PackageSpec};

/// A path for the terminal: its text may come from the repository or the
/// file system, so it goes through `text::plain`.
pub fn show(path: &Path) -> String {
    text::plain(&path.to_string_lossy())
}

/// What is at a path, seen without following a link at the path itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observed {
    Missing,
    File,
    Dir,
    Link {
        /// Where it points, as written in the link (maybe relative).
        dest: PathBuf,
        /// Every link the chain traverses and every place it leads, in
        /// order, each as a *real* path (its directory canonical, `..`
        /// resolved, only its last part as written):
        /// - each link's own destination, as a link of the chain is reached;
        /// - the real place of **every link met in a directory part** of a
        ///   destination, before it is followed, not only links at the end.
        ///
        /// So a chain through the repository shows here even when it ends
        /// outside it, however it was written: with `~/code -> /data/code`,
        /// the repository at `/data/code/dotfiles`, and its directory `d` a
        /// link to `/data/shared`, a link to `~/code/dotfiles/d/foo` has the
        /// hops, in order, `/home/u/code` (the link `~/code`),
        /// `/data/code/dotfiles/d` (the link `d`) and `/data/shared/foo` (the
        /// destination). The adapter computes them one path part at a time:
        /// canonicalising a destination in one call loses the links in the
        /// middle.
        hops: Vec<PathBuf>,
        /// Where it leads in the end (canonical), if it leads anywhere.
        resolved: Option<PathBuf>,
        /// Whether that is a directory.
        resolved_is_dir: bool,
    },
    /// A socket, device or fifo.
    Other,
    /// Something homr may not look at (permission denied): never taken for
    /// nothing, never moved aside.
    Unreadable,
}

impl Observed {
    /// For the terminal: a link's destination is filtered.
    pub fn describe(&self) -> String {
        match self {
            Self::Missing => "nothing".into(),
            Self::File => "a file".into(),
            Self::Dir => "a directory".into(),
            Self::Link { dest, .. } => format!("a link to {}", show(dest)),
            Self::Other => "a special file".into(),
            Self::Unreadable => "something homr isn't allowed to look at".into(),
        }
    }
}

/// What to do when something is already where a link should go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConflictPolicy {
    /// Stop, change nothing.
    #[default]
    Refuse,
    /// Move it to the backup folder, then link.
    Backup,
    /// Move a file into the repository, over the package's copy, then link.
    Adopt,
}

/// The paths the planner works between. Both must be canonical (the file
/// system adapter resolves them): the planner compares real paths with them.
#[derive(Debug, Clone)]
pub struct PlanContext {
    pub home: PathBuf,
    pub repo: PathBuf,
}

/// One package's files, ready to place.
#[derive(Debug, Clone)]
pub struct PackageFiles {
    name: PackageName,
    source_root: PathBuf,
    target_root: PathBuf,
    files: Vec<RelPath>,
}

impl PackageFiles {
    /// The package's files as found below its source, placed by its spec:
    /// from `<repo>/<source>` to `<home>/<target>`. A file with an ignored
    /// or never-linked name in *any* of its parts is dropped here, whatever
    /// the walk that found it did: a `.git` deep inside a package is never
    /// linked.
    pub fn new(
        name: PackageName,
        spec: &PackageSpec,
        ctx: &PlanContext,
        files: Vec<RelPath>,
    ) -> Self {
        let under = |base: &Path, rel: Option<&RelPath>| match rel {
            Some(rel) => base.join(rel.to_path_buf()),
            None => base.to_path_buf(),
        };
        Self {
            source_root: under(&ctx.repo, spec.source.as_ref()),
            target_root: under(&ctx.home, spec.target.below_home()),
            files: files
                .into_iter()
                .filter(|f| !f.parts().any(|part| spec.ignores(part)))
                .collect(),
            name,
        }
    }

    pub fn name(&self) -> &PackageName {
        &self.name
    }

    pub fn files(&self) -> &[RelPath] {
        &self.files
    }

    /// Where its files go, as written (`$HOME` joined with the target).
    pub fn target_root(&self) -> &Path {
        &self.target_root
    }

    pub fn placements(&self) -> impl Iterator<Item = Placement> + '_ {
        self.files.iter().map(|rel| Placement {
            package: self.name.clone(),
            source: self.source_root.join(rel.to_path_buf()),
            target: self.target_root.join(rel.to_path_buf()),
            rel: rel.clone(),
        })
    }
}

/// One file: where it is in the repository and where its link goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub package: PackageName,
    pub rel: RelPath,
    pub source: PathBuf,
    pub target: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    AlreadyLinked(Placement),
    Link(Placement),
    /// Move what is at the target to the backup folder, then link.
    BackupThenLink(Placement, Observed),
    /// Move the file at the target over the package's copy, then link.
    AdoptThenLink(Placement),
}

impl Step {
    pub fn placement(&self) -> &Placement {
        match self {
            Self::AlreadyLinked(p)
            | Self::Link(p)
            | Self::BackupThenLink(p, _)
            | Self::AdoptThenLink(p) => p,
        }
    }

    /// Whether applying it changes anything.
    pub fn changes(&self) -> bool {
        !matches!(self, Self::AlreadyLinked(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub placement: Placement,
    pub kind: ConflictKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictKind {
    /// Something is at the target.
    Occupied(Observed),
    /// A directory on the way is not one homr may create or write into.
    BlockedParent { parent: PathBuf, observed: Observed },
    /// `--adopt` takes files only (`--backup` would do).
    CannotAdopt(Observed),
    /// Another file is placed at the same real path.
    SameTarget { other: PackageName },
    /// Another file is placed at a directory on this one's way
    /// (`~/.config/foo` against `~/.config/foo/bar`): both can't be placed.
    NestedTarget { other: PackageName, at: PathBuf },
    /// Another package's target differs from this one only in case: on a
    /// case-insensitive disk (macOS's default) they are one file. Refused
    /// on every system.
    CaseOnly { other: PackageName, at: PathBuf },
    /// This target is inside a place another package's file takes, spelled
    /// in another case (`app/a/b` against `App/a`): on a case-insensitive
    /// disk it would need that file to be a folder. Refused on every system.
    CaseNested { other: PackageName, at: PathBuf },
    /// The target isn't below `$HOME`. Can't happen for a target built from
    /// a manifest `Target`; refused rather than assumed.
    OutsideHome,
    /// The target is, really, inside the repository: linking there writes
    /// into it.
    InsideRepo,
    /// The target is, really, a directory that holds the repository: moving
    /// it aside would move the repository.
    ContainsRepo,
}

impl ConflictKind {
    /// For the terminal: paths are filtered.
    pub fn describe(&self) -> String {
        match self {
            Self::Occupied(o) => format!("{} is already there", o.describe()),
            Self::BlockedParent { parent, observed } => format!(
                "{} is {}, not a directory homr can link into",
                show(parent),
                observed.describe()
            ),
            Self::CannotAdopt(o) => {
                format!("{} is there, and only files can be adopted", o.describe())
            }
            Self::SameTarget { other } => format!("package {other} links a file here too"),
            Self::NestedTarget { other, at } => format!(
                "package {other} places a file at {}, on this one's way",
                show(at)
            ),
            Self::CaseOnly { other, at } => format!(
                "package {other} places a file at {}, which differs from this one only in case: \
                 on a case-insensitive disk they are one file",
                show(at)
            ),
            Self::CaseNested { other, at } => format!(
                "package {other} places a file at {}; this target is inside it, spelled in \
                 another case: on a case-insensitive disk that file would have to be a folder",
                show(at)
            ),
            Self::OutsideHome => "it is outside your home directory".into(),
            Self::InsideRepo => "it is inside the dotfiles repository".into(),
            Self::ContainsRepo => "it holds the dotfiles repository".into(),
        }
    }

    /// Whether `--backup` or `--adopt` could resolve it: `Occupied` by one
    /// or both, `CannotAdopt` by `--backup`.
    pub fn resolvable(&self) -> bool {
        match self {
            Self::Occupied(o) | Self::CannotAdopt(o) => *o != Observed::Unreadable,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkPlan {
    steps: Vec<Step>,
    conflicts: Vec<Conflict>,
}

impl LinkPlan {
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn conflicts(&self) -> &[Conflict] {
        &self.conflicts
    }

    /// The plan, if nothing stands in its way.
    pub fn ready(self) -> Result<ReadyPlan, LinkPlan> {
        if self.conflicts.is_empty() {
            Ok(ReadyPlan { steps: self.steps })
        } else {
            Err(self)
        }
    }
}

/// A plan without conflicts: the only kind that is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyPlan {
    steps: Vec<Step>,
}

impl ReadyPlan {
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
}

/// Where a target really is, once the user's directory links on its way
/// are followed.
#[derive(Debug, Clone)]
struct Route {
    /// The real directory the target's link goes into.
    real_parent: PathBuf,
    /// The real path of the target itself.
    real_target: PathBuf,
    /// Where the walk went through a link: the link's own real place, and
    /// each of its hops. Another package's file at any of them (or above
    /// one) stands in this one's way, as much as one above `real_target`.
    passed: Vec<PathBuf>,
}

/// Plan the links for `packages`, given what `observe` reports at a path.
/// Every file is planned, and every conflict listed, so one run shows all
/// that stands in the way.
pub fn plan_link(
    packages: &[PackageFiles],
    ctx: &PlanContext,
    policy: ConflictPolicy,
    observe: impl Fn(&Path) -> Observed,
) -> LinkPlan {
    let mut plan = LinkPlan::default();

    // 1. Where each target really is; a blocked way is a conflict.
    let mut routed = Vec::new();
    for placement in packages.iter().flat_map(PackageFiles::placements) {
        match route(&placement.target, ctx, &observe) {
            Ok(r) => routed.push((placement, r)),
            Err(kind) => plan.conflicts.push(Conflict { placement, kind }),
        }
    }

    // 2. Targets against each other, by real path: one file per place, and
    //    no file where another needs a directory, whatever the order. The
    //    one inside is the one in conflict.
    let mut owner: HashMap<&Path, &PackageName> = HashMap::new();
    let mut clashes: HashMap<usize, ConflictKind> = HashMap::new();
    for (i, (placement, r)) in routed.iter().enumerate() {
        match owner.get(r.real_target.as_path()) {
            Some(other) => {
                clashes.insert(
                    i,
                    ConflictKind::SameTarget {
                        other: (*other).clone(),
                    },
                );
            }
            None => {
                owner.insert(&r.real_target, &placement.package);
            }
        }
    }
    // Differing only in case is one place on a case-insensitive disk: seen
    // here, before what is at each target, so an already-linked file
    // counts and a dry run shows it.
    let mut folded: HashMap<String, (&Path, &PackageName)> = HashMap::new();
    for (i, (placement, r)) in routed.iter().enumerate() {
        let key = r.real_target.to_string_lossy().to_lowercase();
        match folded.get(&key) {
            Some((at, other)) if *at != r.real_target.as_path() => {
                clashes.entry(i).or_insert(ConflictKind::CaseOnly {
                    other: (*other).clone(),
                    at: at.to_path_buf(),
                });
            }
            Some(_) => {}
            None => {
                folded.insert(key, (&r.real_target, &placement.package));
            }
        }
    }
    // And one inside a place that differs from another's only in case
    // (`App/a` against `app/a/b`): an exact match is `NestedTarget`'s.
    let fold = |p: &Path| p.to_string_lossy().to_lowercase();
    for (i, (_, r)) in routed.iter().enumerate() {
        let mut on_the_way = r
            .real_target
            .ancestors()
            .skip(1)
            .chain(r.passed.iter().flat_map(|p| p.ancestors()));
        let near = on_the_way.find_map(|a| {
            folded
                .get(&fold(a))
                .filter(|(at, _)| *at != a)
                .map(|(at, other)| (*at, *other))
        });
        if let Some((at, other)) = near {
            clashes.entry(i).or_insert(ConflictKind::CaseNested {
                other: other.clone(),
                at: at.to_path_buf(),
            });
        }
    }
    for (i, (_, r)) in routed.iter().enumerate() {
        // Above the real target, or at or above a link the walk went through.
        let mut on_the_way = r
            .real_target
            .ancestors()
            .skip(1)
            .chain(r.passed.iter().flat_map(|p| p.ancestors()));
        let ancestor = on_the_way.find_map(|a| owner.get(a).map(|other| (a, *other)));
        if let Some((at, other)) = ancestor {
            clashes.entry(i).or_insert(ConflictKind::NestedTarget {
                other: other.clone(),
                at: at.to_path_buf(),
            });
        }
    }

    // 3. What is at each target.
    for (i, (placement, r)) in routed.into_iter().enumerate() {
        if let Some(kind) = clashes.remove(&i) {
            plan.conflicts.push(Conflict { placement, kind });
            continue;
        }
        let observed = observe(&placement.target);
        if points_to(&observed, &placement.source, &r.real_parent) {
            plan.steps.push(Step::AlreadyLinked(placement));
            continue;
        }
        match (observed, policy) {
            (Observed::Missing, _) => plan.steps.push(Step::Link(placement)),
            // Neither moved aside nor adopted: homr can't see what it is.
            (Observed::Unreadable, _) => plan.conflicts.push(Conflict {
                placement,
                kind: ConflictKind::Occupied(Observed::Unreadable),
            }),
            (observed, ConflictPolicy::Refuse) => plan.conflicts.push(Conflict {
                placement,
                kind: ConflictKind::Occupied(observed),
            }),
            (observed, ConflictPolicy::Backup) => {
                plan.steps.push(Step::BackupThenLink(placement, observed))
            }
            (Observed::File, ConflictPolicy::Adopt) => {
                plan.steps.push(Step::AdoptThenLink(placement))
            }
            (observed, ConflictPolicy::Adopt) => plan.conflicts.push(Conflict {
                placement,
                kind: ConflictKind::CannotAdopt(observed),
            }),
        }
    }
    plan
}

/// Walk from `$HOME` to `target`, keeping track of where the walk really is.
///
/// A parent that is a link to a directory is followed, as the user's own
/// layout (a `~/.config` kept on another disk): homr itself only ever links
/// files. Unless any hop of it enters the repository: a repository can turn
/// a linked file of its own into a link to a directory, and must not choose
/// where homr writes that way. A link to a file, a dangling link, a file or
/// a special file is a blocked parent.
///
/// The real target may not be inside the repository, nor hold it.
fn route(
    target: &Path,
    ctx: &PlanContext,
    observe: &impl Fn(&Path) -> Observed,
) -> Result<Route, ConflictKind> {
    let below_home = target
        .strip_prefix(&ctx.home)
        .map_err(|_| ConflictKind::OutsideHome)?;
    let mut parts = Vec::new();
    for c in below_home.components() {
        match c {
            Component::Normal(part) => parts.push(part),
            _ => return Err(ConflictKind::OutsideHome),
        }
    }
    let Some((last, parents)) = parts.split_last() else {
        return Err(ConflictKind::OutsideHome);
    };

    let mut logical = ctx.home.clone();
    let mut real = ctx.home.clone();
    let mut passed = Vec::new();
    let mut missing = false;
    for part in parents {
        logical.push(part);
        if missing {
            real.push(part);
            continue;
        }
        match observe(&logical) {
            // Nothing there: homr creates it, and everything below it.
            Observed::Missing => {
                missing = true;
                real.push(part);
            }
            Observed::Dir => real.push(part),
            observed => match followed(&observed, &real, &ctx.repo) {
                Some(resolved) => {
                    passed.push(real.join(part));
                    if let Observed::Link { hops, .. } = &observed {
                        passed.extend(hops.iter().cloned());
                    }
                    real = resolved;
                }
                None => {
                    return Err(ConflictKind::BlockedParent {
                        parent: logical,
                        observed,
                    });
                }
            },
        }
        if real.starts_with(&ctx.repo) {
            return Err(ConflictKind::InsideRepo);
        }
    }

    let real_target = real.join(last);
    if real_target.starts_with(&ctx.repo) {
        return Err(ConflictKind::InsideRepo);
    }
    if ctx.repo.starts_with(&real_target) {
        return Err(ConflictKind::ContainsRepo);
    }
    Ok(Route {
        real_parent: real,
        real_target,
        passed,
    })
}

/// Where a parent that is a link, sitting in the real directory `dir`, leads,
/// if homr may follow it: to a directory, and no hop of it in `repo` (the
/// hops the adapter reported, the link's own text made absolute, and where
/// it ends). `None` for anything else.
fn followed(observed: &Observed, dir: &Path, repo: &Path) -> Option<PathBuf> {
    let Observed::Link {
        dest,
        hops,
        resolved: Some(resolved),
        resolved_is_dir: true,
    } = observed
    else {
        return None;
    };
    let touches_repo = hops
        .iter()
        .chain([resolved, &absolute(dest, dir)])
        .any(|p| p.starts_with(repo));
    (!touches_repo).then(|| resolved.clone())
}

/// `dest` made absolute against `dir`, `.` and `..` folded by their text.
/// Used where nothing can be resolved (a dangling link) or as a second
/// opinion beside the adapter's hops.
fn absolute(dest: &Path, dir: &Path) -> PathBuf {
    let mut out = if dest.is_absolute() {
        PathBuf::new()
    } else {
        dir.to_path_buf()
    };
    for c in dest.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Whether `observed`, sitting in the real directory `dir`, is a link to
/// `source`: written so, or leading there (a relative link left by stow, or
/// `ln -s` by hand, counts). Only a dangling link, which leads nowhere, is
/// judged by its text read against `dir`: one that resolves elsewhere isn't
/// the package's, whatever its text folds to.
fn points_to(observed: &Observed, source: &Path, dir: &Path) -> bool {
    match observed {
        Observed::Link {
            dest,
            resolved: Some(resolved),
            ..
        } => dest == source || resolved == source,
        Observed::Link {
            dest,
            resolved: None,
            ..
        } => dest == source || absolute(dest, dir) == source,
        _ => false,
    }
}

/// Each file's state, as `plan_link` would see it on its own: a target whose
/// way is blocked, or that lands in or around the repository, is `Blocked`,
/// so "not linked" means "nothing in the way". (Clashes between packages
/// show only in a plan, which sees them all at once.)
pub fn file_states(
    packages: &[PackageFiles],
    ctx: &PlanContext,
    observe: impl Fn(&Path) -> Observed,
) -> Vec<(Placement, FileState)> {
    packages
        .iter()
        .flat_map(PackageFiles::placements)
        .map(|placement| {
            let state = match route(&placement.target, ctx, &observe) {
                Err(kind) => FileState::Blocked(kind),
                Ok(r) => match observe(&placement.target) {
                    o if points_to(&o, &placement.source, &r.real_parent) => FileState::Linked,
                    Observed::Missing => FileState::Missing,
                    o => FileState::Occupied(o),
                },
            };
            (placement, state)
        })
        .collect()
}

/// A link to remove, and its text as it was observed: the adapter removes
/// it only if it still reads so, never a link put there since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub placement: Placement,
    pub dest: PathBuf,
}

/// Which links to remove: only those that point to the package's own file,
/// on a way `plan_link` would take.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnlinkPlan {
    pub remove: Vec<Removal>,
    /// Something else is there: left alone, and reported.
    pub left: Vec<(Placement, Observed)>,
    /// The way to the target is blocked, or it lands in or around the
    /// repository: nothing there is touched, and the reason is reported.
    pub blocked: Vec<(Placement, ConflictKind)>,
}

/// Files of `package` the repository no longer holds, named by the links
/// found below its target (issue #9): a *dangling* link at
/// `<target>/<path>` whose `<path>` isn't among the package's files. Only
/// names: [`plan_unlink`] still decides whether each link is the
/// package's, and leaves it if not.
pub fn deleted_files(package: &PackageFiles, found: &[(PathBuf, Observed)]) -> Vec<RelPath> {
    let mut names: Vec<RelPath> = found
        .iter()
        .filter(|(_, o)| matches!(o, Observed::Link { resolved: None, .. }))
        .filter_map(|(path, _)| {
            let rel = path.strip_prefix(&package.target_root).ok()?.to_str()?;
            RelPath::new(rel).ok()
        })
        .filter(|rel| !package.files.contains(rel))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Plan removing the links of `packages`' files. A file a pull deleted is
/// seen only if the caller names it ([`deleted_files`]); its link then
/// dangles, and still counts as the package's.
pub fn plan_unlink(
    packages: &[PackageFiles],
    ctx: &PlanContext,
    observe: impl Fn(&Path) -> Observed,
) -> UnlinkPlan {
    let mut plan = UnlinkPlan::default();
    for placement in packages.iter().flat_map(PackageFiles::placements) {
        // Where linking would refuse, unlinking touches nothing: through a
        // folded stow link, "the link at the target" is a file of the
        // repository itself.
        let r = match route(&placement.target, ctx, &observe) {
            Ok(r) => r,
            Err(kind) => {
                plan.blocked.push((placement, kind));
                continue;
            }
        };
        let observed = observe(&placement.target);
        match &observed {
            Observed::Missing => {}
            Observed::Link { dest, .. }
                if points_to(&observed, &placement.source, &r.real_parent) =>
            {
                let dest = dest.clone();
                plan.remove.push(Removal { placement, dest });
            }
            _ => plan.left.push((placement, observed)),
        }
    }
    plan
}

#[cfg(test)]
mod tests;

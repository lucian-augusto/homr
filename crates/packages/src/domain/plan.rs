//! Planning links: a pure function of what the adapter observed at each
//! path. A plan with conflicts can't be applied: only [`LinkPlan::ready`]
//! gives a [`ReadyPlan`], and only a `ReadyPlan` will reach the file system.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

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
        /// Where it points, as written in the link.
        dest: PathBuf,
        /// Where it leads in the end (canonical), if it leads anywhere.
        resolved: Option<PathBuf>,
        /// Whether that is a directory.
        resolved_is_dir: bool,
    },
    /// A socket, device or fifo.
    Other,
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

/// The paths the planner works between.
#[derive(Debug, Clone)]
pub struct PlanContext {
    pub home: PathBuf,
    /// The repository's canonical path.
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
    /// `--adopt` takes files only.
    CannotAdopt(Observed),
    /// Two packages place a file at the same target.
    SameTarget { other: PackageName },
    /// The target isn't below `$HOME`. Can't happen for a target built from
    /// a manifest `Target`; refused rather than assumed.
    OutsideHome,
    /// The target is inside the repository (`target = "~/dotfiles/x"`, with
    /// the repository at `~/dotfiles`): linking there writes into it.
    InsideRepo,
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
            Self::OutsideHome => "it is outside your home directory".into(),
            Self::InsideRepo => "it is inside the dotfiles repository".into(),
        }
    }

    /// Whether `--backup` or `--adopt` could resolve it.
    pub fn resolvable(&self) -> bool {
        matches!(self, Self::Occupied(_))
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
    let mut claimed: HashMap<PathBuf, PackageName> = HashMap::new();
    for placement in packages.iter().flat_map(PackageFiles::placements) {
        if let Some(other) = claimed.get(&placement.target) {
            let other = other.clone();
            plan.conflicts.push(Conflict {
                placement,
                kind: ConflictKind::SameTarget { other },
            });
            continue;
        }
        claimed.insert(placement.target.clone(), placement.package.clone());

        if let Some(kind) = blocked_parent(&placement, ctx, &observe) {
            plan.conflicts.push(Conflict { placement, kind });
            continue;
        }
        let observed = observe(&placement.target);
        if points_to(&observed, &placement.source) {
            plan.steps.push(Step::AlreadyLinked(placement));
            continue;
        }
        match (observed, policy) {
            (Observed::Missing, _) => plan.steps.push(Step::Link(placement)),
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

/// The first directory between `$HOME` and the target that homr may not
/// create or write into.
///
/// A parent that is a link to a directory is followed, as the user's own
/// layout (a `~/.config` kept on another disk): homr itself only ever links
/// files, so a repository can't plant one. Unless it leads into the
/// repository: then homr would write into the repository itself (a folded
/// stow link). A link to a file, a dangling link, a file or a special file
/// is a blocked parent.
fn blocked_parent(
    placement: &Placement,
    ctx: &PlanContext,
    observe: &impl Fn(&Path) -> Observed,
) -> Option<ConflictKind> {
    let Ok(below_home) = placement.target.strip_prefix(&ctx.home) else {
        return Some(ConflictKind::OutsideHome);
    };
    if placement.target.starts_with(&ctx.repo) {
        return Some(ConflictKind::InsideRepo);
    }
    let parts: Vec<_> = below_home.components().collect();
    let mut dir = ctx.home.clone();
    for part in &parts[..parts.len().saturating_sub(1)] {
        dir.push(part);
        match observe(&dir) {
            // Nothing there: homr creates it, and everything below it.
            Observed::Missing => return None,
            Observed::Dir => {}
            Observed::Link {
                resolved: Some(ref resolved),
                resolved_is_dir: true,
                ..
            } if !resolved.starts_with(&ctx.repo) => {}
            observed => {
                return Some(ConflictKind::BlockedParent {
                    parent: dir,
                    observed,
                });
            }
        }
    }
    None
}

/// Whether `observed` is a link to `source`: written so, or leading there
/// (a relative link left by stow, or `ln -s` by hand, counts).
fn points_to(observed: &Observed, source: &Path) -> bool {
    match observed {
        Observed::Link { dest, resolved, .. } => {
            dest == source || resolved.as_deref() == Some(source)
        }
        _ => false,
    }
}

/// A file's state at its target.
pub fn file_state(placement: &Placement, observed: Observed) -> FileState {
    if points_to(&observed, &placement.source) {
        FileState::Linked
    } else if observed == Observed::Missing {
        FileState::Missing
    } else {
        FileState::Occupied(observed)
    }
}

/// Which links to remove: only those that point to the package's own file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnlinkPlan {
    pub remove: Vec<Placement>,
    /// Something else is there: left alone, and reported.
    pub left: Vec<(Placement, Observed)>,
}

pub fn plan_unlink(packages: &[PackageFiles], observe: impl Fn(&Path) -> Observed) -> UnlinkPlan {
    let mut plan = UnlinkPlan::default();
    for placement in packages.iter().flat_map(PackageFiles::placements) {
        match observe(&placement.target) {
            Observed::Missing => {}
            o if points_to(&o, &placement.source) => plan.remove.push(placement),
            o => plan.left.push((placement, o)),
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Glob, Target};

    const HOME: &str = "/home/u";
    const REPO: &str = "/home/u/dotfiles";

    fn ctx() -> PlanContext {
        PlanContext {
            home: HOME.into(),
            repo: REPO.into(),
        }
    }

    fn name(s: &str) -> PackageName {
        PackageName::new(s).unwrap()
    }

    fn rels(files: &[&str]) -> Vec<RelPath> {
        files.iter().map(|f| RelPath::new(f).unwrap()).collect()
    }

    /// An implicit package: `<repo>/<name>` into `~/.config/<name>`.
    fn pkg(n: &str, files: &[&str]) -> PackageFiles {
        PackageFiles::new(
            name(n),
            &PackageSpec::implicit(&name(n)),
            &ctx(),
            rels(files),
        )
    }

    /// A package from `<repo>/<name>` straight into `$HOME`.
    fn home_pkg(n: &str, files: &[&str]) -> PackageFiles {
        let spec = PackageSpec {
            target: Target::home(),
            ..PackageSpec::implicit(&name(n))
        };
        PackageFiles::new(name(n), &spec, &ctx(), rels(files))
    }

    /// A world: everything listed, the rest missing; `/home/u` and
    /// `/home/u/.config` are directories.
    fn world(entries: Vec<(&str, Observed)>) -> impl Fn(&Path) -> Observed {
        let mut map: HashMap<PathBuf, Observed> = entries
            .into_iter()
            .map(|(p, o)| (PathBuf::from(p), o))
            .collect();
        map.entry(HOME.into()).or_insert(Observed::Dir);
        map.entry(format!("{HOME}/.config").into())
            .or_insert(Observed::Dir);
        move |p| map.get(p).cloned().unwrap_or(Observed::Missing)
    }

    fn link(dest: &str) -> Observed {
        Observed::Link {
            dest: dest.into(),
            resolved: Some(dest.into()),
            resolved_is_dir: false,
        }
    }

    fn dir_link(dest: &str) -> Observed {
        Observed::Link {
            dest: dest.into(),
            resolved: Some(dest.into()),
            resolved_is_dir: true,
        }
    }

    #[test]
    fn package_files_are_placed_by_the_spec() {
        let p = pkg("nvim", &["init.lua"]);
        let placed: Vec<_> = p.placements().collect();
        assert_eq!(
            placed[0].source,
            Path::new("/home/u/dotfiles/nvim/init.lua")
        );
        assert_eq!(placed[0].target, Path::new("/home/u/.config/nvim/init.lua"));

        let root = PackageSpec {
            source: None,
            files: Some(rels(&[".zshrc"])),
            target: Target::home(),
            ignore: vec![],
            os: vec![],
        };
        let z = PackageFiles::new(name("zsh"), &root, &ctx(), rels(&[".zshrc"]));
        let placed: Vec<_> = z.placements().collect();
        assert_eq!(placed[0].source, Path::new("/home/u/dotfiles/.zshrc"));
        assert_eq!(placed[0].target, Path::new("/home/u/.zshrc"));
    }

    #[test]
    fn ignored_and_never_linked_names_are_dropped_at_any_depth() {
        let spec = PackageSpec {
            ignore: vec![Glob::new("*.bak").unwrap()],
            ..PackageSpec::implicit(&name("x"))
        };
        let files = rels(&[
            "keep.conf",
            "sub/keep.lua",
            "sub/.git/config",
            "deep/a/b/.GIT/HEAD",
            "old.bak",
            "dir.bak/inside",
            "sub/.DS_Store",
            "sub/homr.toml",
        ]);
        let p = PackageFiles::new(name("x"), &spec, &ctx(), files);
        let kept: Vec<&str> = p.files().iter().map(RelPath::as_str).collect();
        assert_eq!(kept, ["keep.conf", "sub/keep.lua"]);
    }

    #[test]
    fn links_missing_files_and_keeps_existing_links() {
        let p = pkg("nvim", &["init.lua", "lua/a.lua"]);
        let w = world(vec![
            ("/home/u/.config/nvim", Observed::Dir),
            (
                "/home/u/.config/nvim/init.lua",
                link("/home/u/dotfiles/nvim/init.lua"),
            ),
        ]);
        let ready = plan_link(&[p], &ctx(), ConflictPolicy::Refuse, w)
            .ready()
            .unwrap();
        assert!(matches!(ready.steps()[0], Step::AlreadyLinked(_)));
        assert!(!ready.steps()[0].changes());
        assert!(matches!(ready.steps()[1], Step::Link(_)));
        assert_eq!(
            ready.steps()[1].placement().target,
            Path::new("/home/u/.config/nvim/lua/a.lua")
        );
    }

    #[test]
    fn a_relative_link_that_leads_here_counts_as_linked() {
        let p = home_pkg("zsh", &[".zshrc"]);
        let w = world(vec![(
            "/home/u/.zshrc",
            Observed::Link {
                dest: "dotfiles/zsh/.zshrc".into(),
                resolved: Some("/home/u/dotfiles/zsh/.zshrc".into()),
                resolved_is_dir: false,
            },
        )]);
        let plan = plan_link(&[p], &ctx(), ConflictPolicy::Refuse, w);
        assert!(matches!(
            plan.ready().unwrap().steps()[0],
            Step::AlreadyLinked(_)
        ));
    }

    #[test]
    fn occupied_targets_conflict_unless_a_policy_resolves_them() {
        let w = || {
            world(vec![
                ("/home/u/.config/x", Observed::Dir),
                ("/home/u/.config/x/a", Observed::File),
                ("/home/u/.config/x/b", Observed::Dir),
                ("/home/u/.config/x/c", link("/elsewhere")),
            ])
        };
        let p = || pkg("x", &["a", "b", "c"]);

        let refuse = plan_link(&[p()], &ctx(), ConflictPolicy::Refuse, w());
        assert_eq!(refuse.conflicts().len(), 3);
        assert!(refuse.conflicts().iter().all(|c| c.kind.resolvable()));
        assert!(refuse.ready().is_err());

        let backup = plan_link(&[p()], &ctx(), ConflictPolicy::Backup, w());
        let ready = backup.ready().unwrap();
        assert!(
            ready
                .steps()
                .iter()
                .all(|s| matches!(s, Step::BackupThenLink(..)))
        );

        let adopt = plan_link(&[p()], &ctx(), ConflictPolicy::Adopt, w());
        assert!(matches!(adopt.steps()[0], Step::AdoptThenLink(_)));
        let kinds: Vec<_> = adopt.conflicts().iter().map(|c| &c.kind).collect();
        assert_eq!(
            kinds.len(),
            2,
            "a directory and a foreign link can't be adopted"
        );
        assert!(
            kinds
                .iter()
                .all(|k| matches!(k, ConflictKind::CannotAdopt(_)))
        );
    }

    #[test]
    fn blocked_parents_stop_every_policy() {
        let dangling = Observed::Link {
            dest: "/gone".into(),
            resolved: None,
            resolved_is_dir: false,
        };
        let blockers = [
            Observed::File,
            Observed::Other,
            link("/some/file"),
            dangling,
            // A whole-directory link into the repository (stow's folding):
            // writing below it would write into the repository.
            dir_link("/home/u/dotfiles/nvim"),
        ];
        for blocker in blockers {
            for policy in [
                ConflictPolicy::Refuse,
                ConflictPolicy::Backup,
                ConflictPolicy::Adopt,
            ] {
                let w = world(vec![("/home/u/.config/nvim", blocker.clone())]);
                let plan = plan_link(&[pkg("nvim", &["lua/init.lua"])], &ctx(), policy, w);
                assert!(plan.steps().is_empty(), "{blocker:?} {policy:?}");
                let kind = &plan.conflicts()[0].kind;
                assert!(
                    matches!(kind, ConflictKind::BlockedParent { parent, .. }
                        if parent == Path::new("/home/u/.config/nvim")),
                    "{blocker:?} {policy:?}: {kind:?}"
                );
                assert!(!kind.resolvable());
            }
        }
    }

    #[test]
    fn a_blocked_parent_higher_up_is_found_too() {
        let w = world(vec![("/home/u/.config", Observed::File)]);
        let plan = plan_link(
            &[pkg("nvim", &["init.lua"])],
            &ctx(),
            ConflictPolicy::Refuse,
            w,
        );
        assert!(matches!(
            &plan.conflicts()[0].kind,
            ConflictKind::BlockedParent { parent, .. } if parent == Path::new("/home/u/.config")
        ));
    }

    #[test]
    fn a_parent_linked_to_a_directory_outside_the_repo_is_followed() {
        let w = world(vec![("/home/u/.config", dir_link("/data/config"))]);
        let plan = plan_link(
            &[pkg("nvim", &["init.lua"])],
            &ctx(),
            ConflictPolicy::Refuse,
            w,
        );
        assert!(plan.ready().is_ok());
    }

    #[test]
    fn a_target_outside_home_is_refused() {
        let elsewhere = PlanContext {
            home: "/home/u".into(),
            repo: REPO.into(),
        };
        // Built against another home, planned against this one.
        let other = PlanContext {
            home: "/home/v".into(),
            repo: REPO.into(),
        };
        let p = PackageFiles::new(
            name("x"),
            &PackageSpec::implicit(&name("x")),
            &other,
            rels(&["a"]),
        );
        let plan = plan_link(&[p], &elsewhere, ConflictPolicy::Backup, world(vec![]));
        assert_eq!(plan.conflicts()[0].kind, ConflictKind::OutsideHome);
    }

    #[test]
    fn a_target_inside_the_repo_is_refused() {
        let spec = PackageSpec {
            target: Target::parse("~/dotfiles/x").unwrap(),
            ..PackageSpec::implicit(&name("x"))
        };
        let p = PackageFiles::new(name("x"), &spec, &ctx(), rels(&["a"]));
        let w = world(vec![("/home/u/dotfiles", Observed::Dir)]);
        let plan = plan_link(&[p], &ctx(), ConflictPolicy::Backup, w);
        assert_eq!(plan.conflicts()[0].kind, ConflictKind::InsideRepo);
        assert!(!plan.conflicts()[0].kind.resolvable());
    }

    #[test]
    fn two_packages_cant_claim_one_target() {
        let plan = plan_link(
            &[home_pkg("a", &[".zshrc"]), home_pkg("b", &[".zshrc"])],
            &ctx(),
            ConflictPolicy::Backup,
            world(vec![]),
        );
        assert_eq!(plan.conflicts().len(), 1);
        assert!(matches!(
            &plan.conflicts()[0].kind,
            ConflictKind::SameTarget { other } if other.as_str() == "a"
        ));
    }

    #[test]
    fn every_conflict_is_listed_at_once() {
        let w = world(vec![
            ("/home/u/.config/x", Observed::Dir),
            ("/home/u/.config/x/a", Observed::File),
            ("/home/u/.config/x/b", Observed::File),
        ]);
        let plan = plan_link(
            &[pkg("x", &["a", "b", "c"])],
            &ctx(),
            ConflictPolicy::Refuse,
            w,
        );
        assert_eq!(plan.conflicts().len(), 2);
        assert_eq!(plan.steps().len(), 1);
    }

    #[test]
    fn descriptions_filter_paths_from_outside() {
        let o = link("/x\x1b[2J\u{202e}y");
        assert_eq!(o.describe(), "a link to /x[2Jy");
        let kind = ConflictKind::BlockedParent {
            parent: "/home/u/\x1b]0;pwned\x07".into(),
            observed: Observed::File,
        };
        let text = kind.describe();
        assert!(!text.contains('\x1b') && !text.contains('\x07'), "{text:?}");
    }

    #[test]
    fn unlink_removes_only_our_links() {
        let p = pkg("x", &["mine", "theirs", "file", "gone"]);
        let w = world(vec![
            ("/home/u/.config/x/mine", link("/home/u/dotfiles/x/mine")),
            ("/home/u/.config/x/theirs", link("/elsewhere")),
            ("/home/u/.config/x/file", Observed::File),
        ]);
        let plan = plan_unlink(&[p], w);
        assert_eq!(plan.remove.len(), 1);
        assert_eq!(plan.remove[0].rel.as_str(), "mine");
        assert_eq!(plan.left.len(), 2);
    }

    #[test]
    fn a_dangling_link_to_a_deleted_source_is_still_ours() {
        let p = pkg("x", &["deleted"]);
        let w = world(vec![(
            "/home/u/.config/x/deleted",
            Observed::Link {
                dest: "/home/u/dotfiles/x/deleted".into(),
                resolved: None,
                resolved_is_dir: false,
            },
        )]);
        assert_eq!(plan_unlink(&[p], w).remove.len(), 1);
    }

    #[test]
    fn file_states() {
        let p = pkg("x", &["a"]);
        let placement = p.placements().next().unwrap();
        assert_eq!(
            file_state(&placement, link("/home/u/dotfiles/x/a")),
            FileState::Linked
        );
        assert_eq!(
            file_state(&placement, Observed::Missing),
            FileState::Missing
        );
        assert_eq!(
            file_state(&placement, Observed::File),
            FileState::Occupied(Observed::File)
        );
    }
}

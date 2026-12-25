use std::collections::HashMap;

use super::*;
use crate::domain::{Glob, Target};

const HOME: &str = "/home/u";
const REPO: &str = "/home/u/dotfiles";

const POLICIES: [ConflictPolicy; 3] = [
    ConflictPolicy::Refuse,
    ConflictPolicy::Backup,
    ConflictPolicy::Adopt,
];

fn ctx() -> PlanContext {
    ctx_at(REPO)
}

fn ctx_at(repo: &str) -> PlanContext {
    PlanContext {
        home: HOME.into(),
        repo: repo.into(),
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

/// `<repo>/<name>` into `target`, against `ctx`.
fn pkg_to(n: &str, target: &str, ctx: &PlanContext, files: &[&str]) -> PackageFiles {
    let spec = PackageSpec {
        target: Target::parse(target).unwrap(),
        ..PackageSpec::implicit(&name(n))
    };
    PackageFiles::new(name(n), &spec, ctx, rels(files))
}

/// A world: everything listed, the rest missing; `/home/u` and
/// `/home/u/.config` are directories unless listed.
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

/// A link straight to an existing file.
fn link(dest: &str) -> Observed {
    Observed::Link {
        dest: dest.into(),
        hops: vec![dest.into()],
        resolved: Some(dest.into()),
        resolved_is_dir: false,
    }
}

/// A link straight to an existing directory.
fn dir_link(dest: &str) -> Observed {
    Observed::Link {
        dest: dest.into(),
        hops: vec![dest.into()],
        resolved: Some(dest.into()),
        resolved_is_dir: true,
    }
}

fn dangling(dest: &str) -> Observed {
    Observed::Link {
        dest: dest.into(),
        hops: vec![],
        resolved: None,
        resolved_is_dir: false,
    }
}

fn kinds(plan: &LinkPlan) -> Vec<&ConflictKind> {
    plan.conflicts().iter().map(|c| &c.kind).collect()
}

// --- Placing files -------------------------------------------------------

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

// --- At the target -------------------------------------------------------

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
    let p = pkg_to("zsh", "~", &ctx(), &[".zshrc"]);
    let w = world(vec![(
        "/home/u/.zshrc",
        Observed::Link {
            dest: "dotfiles/zsh/.zshrc".into(),
            hops: vec!["/home/u/dotfiles/zsh/.zshrc".into()],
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
    let kinds = kinds(&adopt);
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
    // `--backup` resolves what `--adopt` can't.
    assert!(kinds.iter().all(|k| k.resolvable()));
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

// --- On the way to the target --------------------------------------------

#[test]
fn blocked_parents_stop_every_policy() {
    let blockers = [
        Observed::File,
        Observed::Other,
        link("/some/file"),
        dangling("/gone"),
        // A whole-directory link into the repository (stow's folding):
        // writing below it would write into the repository.
        dir_link("/home/u/dotfiles/nvim"),
    ];
    for blocker in blockers {
        for policy in POLICIES {
            let w = world(vec![("/home/u/.config/nvim", blocker.clone())]);
            let plan = plan_link(&[pkg("nvim", &["lua/init.lua"])], &ctx(), policy, w);
            assert!(plan.steps().is_empty(), "{blocker:?} {policy:?}");
            let kind = kinds(&plan)[0];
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
        kinds(&plan)[0],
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

/// Review of #8, finding 1: the repository turns a file homr linked
/// (`~/.config/foo -> <repo>/foo`) into a link to a directory elsewhere;
/// homr must not follow it, wherever it ends.
#[test]
fn a_parent_link_with_any_hop_in_the_repo_is_not_followed() {
    let through_repo = [
        // Written into the repository, ending outside it.
        Observed::Link {
            dest: "/home/u/dotfiles/foo".into(),
            hops: vec!["/home/u/dotfiles/foo".into(), "/data/shared".into()],
            resolved: Some("/data/shared".into()),
            resolved_is_dir: true,
        },
        // The same, with no hops reported: the link's own text is enough.
        Observed::Link {
            dest: "/home/u/dotfiles/foo".into(),
            hops: vec![],
            resolved: Some("/data/shared".into()),
            resolved_is_dir: true,
        },
        // Written relative to its directory.
        Observed::Link {
            dest: "../dotfiles/foo".into(),
            hops: vec![],
            resolved: Some("/data/shared".into()),
            resolved_is_dir: true,
        },
        // Written outside, through the repository on a later hop.
        Observed::Link {
            dest: "/tmp/a".into(),
            hops: vec![
                "/tmp/a".into(),
                "/home/u/dotfiles/foo".into(),
                "/data/shared".into(),
            ],
            resolved: Some("/data/shared".into()),
            resolved_is_dir: true,
        },
    ];
    for parent in through_repo {
        for policy in POLICIES {
            let w = world(vec![("/home/u/.config/foo", parent.clone())]);
            let plan = plan_link(
                &[pkg_to("x", "~/.config/foo", &ctx(), &["a"])],
                &ctx(),
                policy,
                w,
            );
            assert!(
                matches!(kinds(&plan)[..], [ConflictKind::BlockedParent { .. }]),
                "{parent:?} {policy:?}: {:?}",
                plan.conflicts()
            );
        }
    }
}

/// Review of #8, round 2, finding 1: `~/code -> /data/code`, the repository
/// at `/data/code/dotfiles`. The user linked `~/.config/foo` by hand to
/// `~/code/dotfiles/foo`; a pull made `foo` a link to `/data/shared`. Hops
/// are real paths, so one of them is `/data/code/dotfiles/foo`: in the
/// repository, however the link was written.
#[test]
fn a_parent_link_written_through_another_link_into_the_repo_is_not_followed() {
    let repo_ctx = ctx_at("/data/code/dotfiles");
    let parent = Observed::Link {
        dest: "/home/u/code/dotfiles/foo".into(),
        // `~/code` (a link met on the way), `foo` (the destination, itself
        // a link), then where `foo` leads.
        hops: vec![
            "/home/u/code".into(),
            "/data/code/dotfiles/foo".into(),
            "/data/shared".into(),
        ],
        resolved: Some("/data/shared".into()),
        resolved_is_dir: true,
    };
    let p = pkg_to("x", "~/.config/foo", &repo_ctx, &["a"]);
    for policy in POLICIES {
        let w = world(vec![("/home/u/.config/foo", parent.clone())]);
        let plan = plan_link(std::slice::from_ref(&p), &repo_ctx, policy, w);
        assert!(
            matches!(kinds(&plan)[..], [ConflictKind::BlockedParent { .. }]),
            "{policy:?}: {:?}",
            plan.conflicts()
        );
    }
}

/// Review of #8, round 3, finding 1: the same layout, but the pull replaced
/// the repository's *directory* `d` with a link to `/data/shared`, and the
/// user's link points to `~/code/dotfiles/d/foo`. Its text and its end are
/// outside the repository; only the link met in the middle, `d` itself, is
/// in it, so hops list every link traversed.
#[test]
fn a_parent_link_through_a_repo_link_in_the_middle_is_not_followed() {
    let repo_ctx = ctx_at("/data/code/dotfiles");
    let parent = Observed::Link {
        dest: "/home/u/code/dotfiles/d/foo".into(),
        // `~/code` and `d` (links met on the way), then the destination.
        hops: vec![
            "/home/u/code".into(),
            "/data/code/dotfiles/d".into(),
            "/data/shared/foo".into(),
        ],
        resolved: Some("/data/shared/foo".into()),
        resolved_is_dir: true,
    };
    let p = pkg_to("x", "~/.config/foo", &repo_ctx, &["a"]);
    for policy in POLICIES {
        let w = world(vec![("/home/u/.config/foo", parent.clone())]);
        let plan = plan_link(std::slice::from_ref(&p), &repo_ctx, policy, w);
        assert!(
            matches!(kinds(&plan)[..], [ConflictKind::BlockedParent { .. }]),
            "{policy:?}: {:?}",
            plan.conflicts()
        );
    }
}

/// A hop in the middle of a chain can be another package's target: B's way
/// goes `~/.config/alt -> /data/mid -> /data/final`, and A places a file at
/// `/data/mid` (through `~/.config/real -> /data`). Moving `/data/mid` aside
/// for A would cut B's way; only the hops show it.
#[test]
fn a_hop_that_is_another_packages_target_clashes() {
    let w = world(vec![
        ("/home/u/.config/real", dir_link("/data")),
        (
            "/home/u/.config/alt",
            Observed::Link {
                dest: "/data/mid".into(),
                hops: vec!["/data/mid".into(), "/data/final".into()],
                resolved: Some("/data/final".into()),
                resolved_is_dir: true,
            },
        ),
    ]);
    let a = || pkg_to("a", "~/.config/real", &ctx(), &["mid"]);
    let b = || pkg_to("b", "~/.config/alt", &ctx(), &["bar"]);
    for order in [[a(), b()], [b(), a()]] {
        let plan = plan_link(&order, &ctx(), ConflictPolicy::Backup, &w);
        assert!(
            matches!(plan.conflicts(), [c] if c.placement.package.as_str() == "b"
                && matches!(&c.kind, ConflictKind::NestedTarget { at, .. } if at == Path::new("/data/mid"))),
            "{:?}",
            plan.conflicts()
        );
    }
}

// --- The repository itself ----------------------------------------------

#[test]
fn a_target_inside_the_repo_is_refused() {
    let p = pkg_to("x", "~/dotfiles/x", &ctx(), &["a"]);
    let w = world(vec![("/home/u/dotfiles", Observed::Dir)]);
    for policy in POLICIES {
        let plan = plan_link(std::slice::from_ref(&p), &ctx(), policy, &w);
        assert_eq!(kinds(&plan), [&ConflictKind::InsideRepo]);
        assert!(!kinds(&plan)[0].resolvable());
    }
}

/// Review of #8, finding 2: `~/code -> /data/code`, the repository at
/// `/data/code/dotfiles`, and a target written as `~/code/dotfiles/x`: the
/// target is, really, the repository's own file.
#[test]
fn a_target_reaching_the_repo_through_a_link_above_it_is_refused() {
    let repo_ctx = ctx_at("/data/code/dotfiles");
    let w = world(vec![
        ("/home/u/code", dir_link("/data/code")),
        ("/home/u/code/dotfiles", Observed::Dir),
        ("/home/u/code/dotfiles/x", Observed::Dir),
        ("/home/u/code/dotfiles/x/a", Observed::File),
    ]);
    let p = pkg_to("x", "~/code/dotfiles/x", &repo_ctx, &["a"]);
    for policy in POLICIES {
        let plan = plan_link(std::slice::from_ref(&p), &repo_ctx, policy, &w);
        assert!(plan.steps().is_empty(), "{policy:?}");
        assert_eq!(kinds(&plan), [&ConflictKind::InsideRepo], "{policy:?}");
    }
}

/// Review of #8, finding 4: the repository at `~/projects/dotfiles`, and a
/// home package with a file named `projects`.
#[test]
fn a_target_that_holds_the_repo_is_refused() {
    let repo_ctx = ctx_at("/home/u/projects/dotfiles");
    let w = world(vec![("/home/u/projects", Observed::Dir)]);
    let p = pkg_to("h", "~", &repo_ctx, &["projects"]);
    for policy in POLICIES {
        let plan = plan_link(std::slice::from_ref(&p), &repo_ctx, policy, &w);
        assert!(plan.steps().is_empty(), "{policy:?}");
        assert_eq!(kinds(&plan), [&ConflictKind::ContainsRepo], "{policy:?}");
        assert!(!kinds(&plan)[0].resolvable());
    }

    // Through a link above it, too: `~/p -> /data`, a file named `sub`,
    // and the repository at `/data/sub/dotfiles`.
    let repo_ctx = ctx_at("/data/sub/dotfiles");
    let w = world(vec![("/home/u/p", dir_link("/data"))]);
    let p = pkg_to("h", "~/p", &repo_ctx, &["sub"]);
    for policy in POLICIES {
        let plan = plan_link(std::slice::from_ref(&p), &repo_ctx, policy, &w);
        assert_eq!(kinds(&plan), [&ConflictKind::ContainsRepo], "{policy:?}");
    }
}

#[test]
fn a_target_outside_home_is_refused() {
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
    let plan = plan_link(&[p], &ctx(), ConflictPolicy::Backup, world(vec![]));
    assert_eq!(kinds(&plan), [&ConflictKind::OutsideHome]);
}

// --- Packages against each other -----------------------------------------

#[test]
fn two_packages_cant_claim_one_target() {
    let plan = plan_link(
        &[
            pkg_to("a", "~", &ctx(), &[".zshrc"]),
            pkg_to("b", "~", &ctx(), &[".zshrc"]),
        ],
        &ctx(),
        ConflictPolicy::Backup,
        world(vec![]),
    );
    assert!(matches!(
        kinds(&plan)[..],
        [ConflictKind::SameTarget { other }] if other.as_str() == "a"
    ));
}

#[test]
fn two_packages_reaching_one_file_through_different_links_clash() {
    // `~/.config/alt` is the user's link to `~/.config/x`.
    let w = world(vec![
        ("/home/u/.config/x", Observed::Dir),
        ("/home/u/.config/alt", dir_link("/home/u/.config/x")),
    ]);
    let plan = plan_link(
        &[
            pkg_to("a", "~/.config/x", &ctx(), &["conf"]),
            pkg_to("b", "~/.config/alt", &ctx(), &["conf"]),
        ],
        &ctx(),
        ConflictPolicy::Refuse,
        w,
    );
    assert!(matches!(
        kinds(&plan)[..],
        [ConflictKind::SameTarget { .. }]
    ));
}

/// Review of #8, finding 3: package A places a file at `~/.config/foo`,
/// package B a file at `~/.config/foo/bar`. Whatever the order, the plan
/// isn't ready, and nothing is moved aside first.
#[test]
fn a_file_where_another_package_needs_a_directory_clashes() {
    let a = || pkg_to("a", "~/.config", &ctx(), &["foo"]);
    let b = || pkg_to("b", "~/.config/foo", &ctx(), &["bar"]);
    // Nothing there, a real directory, and the user's own link to one
    // (review of #8, round 2, finding 2).
    for existing in [None, Some(Observed::Dir), Some(dir_link("/data/foo"))] {
        for policy in POLICIES {
            for order in [[a(), b()], [b(), a()]] {
                let w = world(match &existing {
                    Some(o) => vec![("/home/u/.config/foo", o.clone())],
                    None => vec![],
                });
                let plan = plan_link(&order, &ctx(), policy, w);
                let nested: Vec<_> = plan
                    .conflicts()
                    .iter()
                    .filter(|c| matches!(c.kind, ConflictKind::NestedTarget { .. }))
                    .collect();
                assert_eq!(nested.len(), 1, "{existing:?} {policy:?}");
                // The one inside is the one in conflict.
                assert_eq!(nested[0].placement.package.as_str(), "b");
                assert!(!nested[0].kind.resolvable());
                assert!(plan.ready().is_err(), "{existing:?} {policy:?}");
            }
        }
    }
}

// --- Printing ------------------------------------------------------------

#[test]
fn descriptions_filter_paths_from_outside() {
    let o = link("/x\x1b[2J\u{202e}y");
    assert_eq!(o.describe(), "a link to /x[2Jy");
    for kind in [
        ConflictKind::BlockedParent {
            parent: "/home/u/\x1b]0;pwned\x07".into(),
            observed: Observed::File,
        },
        ConflictKind::NestedTarget {
            other: name("a"),
            at: "/home/u/\x1b[2J".into(),
        },
    ] {
        let text = kind.describe();
        assert!(!text.contains('\x1b') && !text.contains('\x07'), "{text:?}");
    }
}

// --- Status --------------------------------------------------------------

#[test]
fn file_states_say_what_plan_link_would_see() {
    let w = world(vec![
        ("/home/u/.config/x", Observed::Dir),
        (
            "/home/u/.config/x/linked",
            link("/home/u/dotfiles/x/linked"),
        ),
        ("/home/u/.config/x/taken", Observed::File),
        ("/home/u/.config/x/sub", Observed::File),
    ]);
    let states = file_states(
        &[pkg("x", &["linked", "missing", "taken", "sub/blocked"])],
        &ctx(),
        w,
    );
    let states: Vec<_> = states.into_iter().map(|(_, s)| s).collect();
    assert_eq!(states[0], FileState::Linked);
    assert_eq!(states[1], FileState::Missing);
    assert_eq!(states[2], FileState::Occupied(Observed::File));
    assert!(matches!(
        states[3],
        FileState::Blocked(ConflictKind::BlockedParent { .. })
    ));
}

// --- Unlinking -----------------------------------------------------------

#[test]
fn unlink_removes_only_our_links() {
    let p = pkg("x", &["mine", "theirs", "file", "gone"]);
    let w = world(vec![
        ("/home/u/.config/x", Observed::Dir),
        ("/home/u/.config/x/mine", link("/home/u/dotfiles/x/mine")),
        ("/home/u/.config/x/theirs", link("/elsewhere")),
        ("/home/u/.config/x/file", Observed::File),
    ]);
    let plan = plan_unlink(&[p], &ctx(), w);
    assert_eq!(plan.remove.len(), 1);
    assert_eq!(plan.remove[0].placement.rel.as_str(), "mine");
    assert_eq!(plan.left.len(), 2);
}

/// Review of #8, finding 6: once a pull deleted the file, its link dangles,
/// absolute or relative, and is still the package's.
#[test]
fn a_dangling_link_to_a_deleted_source_is_still_ours() {
    for dest in [
        "/home/u/dotfiles/x/deleted",
        "../../dotfiles/x/deleted",
        "./../../dotfiles/x/deleted",
    ] {
        let w = world(vec![
            ("/home/u/.config/x", Observed::Dir),
            ("/home/u/.config/x/deleted", dangling(dest)),
        ]);
        let plan = plan_unlink(&[pkg("x", &["deleted"])], &ctx(), w);
        assert_eq!(plan.remove.len(), 1, "{dest}");
    }
    // A dangling link elsewhere is left.
    let w = world(vec![
        ("/home/u/.config/x", Observed::Dir),
        ("/home/u/.config/x/deleted", dangling("../../other/deleted")),
    ]);
    let plan = plan_unlink(&[pkg("x", &["deleted"])], &ctx(), w);
    assert_eq!((plan.remove.len(), plan.left.len()), (0, 1));
}

/// Review of #8, round 2, finding 3: `~/.config/y` is a folded stow link to
/// `<repo>/y`, and `<repo>/y/a` links to `../x/a`. For a package `x` placed
/// in `~/.config/y`, "the link at the target" is the repository's own file:
/// linking refuses the way, so unlinking touches nothing.
#[test]
fn unlink_touches_nothing_where_the_way_is_blocked() {
    let w = world(vec![
        ("/home/u/.config/y", dir_link("/home/u/dotfiles/y")),
        (
            "/home/u/.config/y/a",
            Observed::Link {
                dest: "../x/a".into(),
                hops: vec!["/home/u/dotfiles/x/a".into()],
                resolved: Some("/home/u/dotfiles/x/a".into()),
                resolved_is_dir: false,
            },
        ),
    ]);
    let plan = plan_unlink(&[pkg_to("x", "~/.config/y", &ctx(), &["a"])], &ctx(), w);
    assert!(plan.remove.is_empty());
    assert!(matches!(
        plan.blocked[..],
        [(_, ConflictKind::BlockedParent { .. })]
    ));
}

/// A link that resolves elsewhere isn't the package's, whatever its text
/// folds to: only a dangling link is judged by its text.
#[test]
fn a_link_that_resolves_elsewhere_is_not_ours_whatever_its_text() {
    let w = world(vec![
        ("/home/u/.config/x", Observed::Dir),
        (
            "/home/u/.config/x/a",
            Observed::Link {
                dest: "../../dotfiles/x/a".into(),
                hops: vec!["/elsewhere/a".into()],
                resolved: Some("/elsewhere/a".into()),
                resolved_is_dir: false,
            },
        ),
    ]);
    let plan = plan_unlink(&[pkg("x", &["a"])], &ctx(), w);
    assert_eq!((plan.remove.len(), plan.left.len()), (0, 1));
}

/// A relative link is read against the real directory it sits in, not the
/// path written: `~/.config` is the user's link to `/data/config`.
#[test]
fn a_relative_link_is_read_against_its_real_directory() {
    let repo_ctx = ctx_at("/data/dotfiles");
    let w = world(vec![
        ("/home/u/.config", dir_link("/data/config")),
        ("/home/u/.config/x", Observed::Dir),
        ("/home/u/.config/x/a", dangling("../../dotfiles/x/a")),
    ]);
    let p = pkg_to("x", "~/.config/x", &repo_ctx, &["a"]);
    let plan = plan_unlink(&[p], &repo_ctx, w);
    assert_eq!(plan.remove.len(), 1);
}

/// What homr may not look at is never taken for nothing, nor moved aside:
/// at the target, a conflict no flag resolves; above it, a blocked way.
#[test]
fn what_cannot_be_read_is_never_touched() {
    let at_target = world(vec![("/home/u/.config/x/a", Observed::Unreadable)]);
    for policy in POLICIES {
        let plan = plan_link(&[pkg("x", &["a"])], &ctx(), policy, &at_target);
        assert_eq!(
            kinds(&plan),
            [&ConflictKind::Occupied(Observed::Unreadable)],
            "{policy:?}"
        );
        assert!(!plan.conflicts()[0].kind.resolvable());
    }
    let above = world(vec![("/home/u/.config/x", Observed::Unreadable)]);
    let plan = plan_link(&[pkg("x", &["a"])], &ctx(), ConflictPolicy::Backup, above);
    assert!(matches!(
        kinds(&plan)[..],
        [ConflictKind::BlockedParent { .. }]
    ));
}

/// Review of #12, finding 5: targets that differ only in case are a
/// conflict in the plan itself (so a dry run shows it), already-linked
/// ones included.
#[test]
fn targets_differing_only_in_case_clash_in_the_plan() {
    let a = pkg_to("a", "~/.config/App", &ctx(), &["x"]);
    let b = pkg_to("b", "~/.config/app", &ctx(), &["x"]);
    let plan = plan_link(
        &[a.clone(), b.clone()],
        &ctx(),
        ConflictPolicy::Backup,
        world(vec![]),
    );
    let case_only = |plan: &LinkPlan| {
        matches!(plan.conflicts(), [c] if c.placement.package.as_str() == "b"
            && matches!(&c.kind, ConflictKind::CaseOnly { other, .. } if other.as_str() == "a")
            && !c.kind.resolvable())
    };
    assert!(case_only(&plan), "both missing: {:?}", plan.conflicts());

    let linked = world(vec![(
        "/home/u/.config/App/x",
        link("/home/u/dotfiles/a/x"),
    )]);
    let plan = plan_link(&[a, b], &ctx(), ConflictPolicy::Backup, linked);
    assert!(case_only(&plan), "one linked: {:?}", plan.conflicts());
}

/// Review of #12 round 2 (optional): one target inside another's place
/// that differs only in case clashes too.
#[test]
fn a_target_inside_a_place_differing_only_in_case_clashes() {
    let a = pkg_to("a", "~/.config/App", &ctx(), &["a"]);
    let b = pkg_to("b", "~/.config/app", &ctx(), &["a/b"]);
    let plan = plan_link(&[a, b], &ctx(), ConflictPolicy::Backup, world(vec![]));
    assert!(
        matches!(plan.conflicts(), [c] if c.placement.package.as_str() == "b"
            && matches!(&c.kind, ConflictKind::CaseNested { other, at }
                if other.as_str() == "a" && at == Path::new("/home/u/.config/App/a"))
            && !c.kind.resolvable()
            && c.kind.describe().contains("inside")),
        "{:?}",
        plan.conflicts()
    );
}

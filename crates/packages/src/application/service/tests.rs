//! The service against in-memory fakes: a repository given as its files, a
//! file system given as what is at each path, a selection in memory.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use homr_kernel::{PackageName, ProfileName, RelPath};

use super::*;
use crate::domain::{
    Absence, Entry, FileState, Glob, Listing, Observed, ReadyPlan, Removal, Scan, SkipReason,
    Skipped, Target,
};

const HOME: &str = "/home/u";
const REPO: &str = "/home/u/dotfiles";

fn name(s: &str) -> PackageName {
    PackageName::new(s).unwrap()
}

fn rel(s: &str) -> RelPath {
    RelPath::new(s).unwrap()
}

// --- Fakes ----------------------------------------------------------------

/// The repository: its files, by path from its root.
struct FakeSource {
    manifest: Manifest,
    files: Vec<String>,
}

impl FakeSource {
    /// Everything below `dir` ("" for the root), as paths relative to it.
    fn below(&self, dir: &str) -> Vec<String> {
        self.files
            .iter()
            .filter_map(|f| {
                if dir.is_empty() {
                    Some(f.clone())
                } else {
                    f.strip_prefix(&format!("{dir}/")).map(str::to_owned)
                }
            })
            .collect()
    }
}

impl PackageSource for FakeSource {
    fn manifest(&self) -> Result<Manifest, PackagesError> {
        Ok(self.manifest.clone())
    }

    fn entries(&self, dir: Option<&RelPath>) -> Result<Vec<Entry>, PackagesError> {
        let mut entries: BTreeMap<String, bool> = BTreeMap::new();
        for path in self.below(dir.map_or("", RelPath::as_str)) {
            let (first, rest) = path.split_once('/').unwrap_or((&path, ""));
            *entries.entry(first.to_owned()).or_default() |= !rest.is_empty();
        }
        Ok(entries
            .into_iter()
            .map(|(name, is_dir)| Entry { name, is_dir })
            .collect())
    }

    fn files(&self, spec: &PackageSpec) -> Result<Listing, PackagesError> {
        let root = spec.source.as_ref().map_or("", RelPath::as_str);
        let all = self.below(root);
        let Some(named) = &spec.files else {
            return Ok(Listing {
                files: all.iter().map(|f| rel(f)).collect(),
                skipped: Vec::new(),
            });
        };
        let mut listing = Listing::default();
        for entry in named {
            let e = entry.as_str();
            let found: Vec<&String> = all
                .iter()
                .filter(|f| *f == e || f.starts_with(&format!("{e}/")))
                .collect();
            if found.is_empty() {
                listing.skipped.push(Skipped {
                    path: e.to_owned(),
                    reason: SkipReason::NotFound,
                });
            }
            listing.files.extend(found.into_iter().map(|f| rel(f)));
        }
        Ok(listing)
    }
}

/// The file system: what is at each path. A path above one of them is a
/// directory; anything else, nothing.
struct FakeFs {
    world: Mutex<BTreeMap<PathBuf, Observed>>,
    /// What was done, in order: `link <target>`, `remove <target>`.
    done: Mutex<Vec<String>>,
    /// Make `apply` fail after its first change.
    fail_apply: bool,
    /// Put this there just before `remove` runs: another program, between
    /// the plan and its removal.
    before_remove: Option<(PathBuf, Observed)>,
    scan_complete: bool,
}

impl FakeFs {
    fn new(world: &[(&str, Observed)]) -> Self {
        Self {
            world: Mutex::new(world.iter().map(|(p, o)| (p.into(), o.clone())).collect()),
            done: Mutex::new(Vec::new()),
            fail_apply: false,
            before_remove: None,
            scan_complete: true,
        }
    }

    fn done(&self) -> Vec<String> {
        self.done.lock().unwrap().clone()
    }
}

fn link_to(dest: &str) -> Observed {
    Observed::Link {
        dest: dest.into(),
        hops: vec![dest.into()],
        resolved: Some(dest.into()),
        resolved_is_dir: false,
    }
}

fn dangling(dest: &str) -> Observed {
    Observed::Link {
        dest: dest.into(),
        hops: vec![dest.into()],
        resolved: None,
        resolved_is_dir: false,
    }
}

impl TargetFs for FakeFs {
    fn context(&self) -> Result<PlanContext, PackagesError> {
        Ok(PlanContext {
            home: HOME.into(),
            repo: REPO.into(),
        })
    }

    fn observe(&self, path: &Path) -> Observed {
        let world = self.world.lock().unwrap();
        if let Some(o) = world.get(path) {
            return o.clone();
        }
        if Path::new(HOME).starts_with(path) || world.keys().any(|k| k.starts_with(path)) {
            return Observed::Dir;
        }
        Observed::Missing
    }

    fn links_below(&self, dir: &Path) -> Result<Scan, PackagesError> {
        let world = self.world.lock().unwrap();
        Ok(Scan {
            links: world
                .iter()
                .filter(|(p, o)| p.starts_with(dir) && matches!(o, Observed::Link { .. }))
                .map(|(p, _)| p.clone())
                .collect(),
            complete: self.scan_complete,
        })
    }

    fn apply(&self, plan: &ReadyPlan) -> Result<(), PackagesError> {
        let changes: Vec<_> = plan.steps().iter().filter(|s| s.changes()).collect();
        for (i, step) in changes.iter().enumerate() {
            let p = step.placement();
            if self.fail_apply && i == 1 {
                return Err(PackagesError::PartlyApplied {
                    done: 1,
                    total: changes.len(),
                    cause: Box::new(PackagesError::changed(&p.target)),
                });
            }
            self.world
                .lock()
                .unwrap()
                .insert(p.target.clone(), link_to(p.source.to_str().unwrap()));
            self.done
                .lock()
                .unwrap()
                .push(format!("link {}", p.target.display()));
        }
        Ok(())
    }

    /// As the contract says: only a link that still reads as planned.
    fn remove(&self, links: &[Removal]) -> Result<(), PackagesError> {
        if let Some((path, observed)) = &self.before_remove {
            self.world
                .lock()
                .unwrap()
                .insert(path.clone(), observed.clone());
        }
        for (done, removal) in links.iter().enumerate() {
            let target = &removal.placement.target;
            let mut world = self.world.lock().unwrap();
            match world.get(target) {
                Some(Observed::Link { dest, .. }) if *dest == removal.dest => {
                    world.remove(target);
                }
                _ => {
                    return Err(PackagesError::PartlyApplied {
                        done,
                        total: links.len(),
                        cause: Box::new(PackagesError::changed(target)),
                    });
                }
            }
            self.done
                .lock()
                .unwrap()
                .push(format!("remove {}", target.display()));
        }
        Ok(())
    }
}

#[derive(Default)]
struct FakeStore {
    selection: Mutex<Selection>,
    saves: Mutex<usize>,
    /// `prepare` refuses, as a state folder homr won't use would.
    refuse: bool,
}

impl FakeStore {
    fn with(active: &[&str]) -> Self {
        let store = Self::default();
        store.selection.lock().unwrap().active = active.iter().map(|n| name(n)).collect();
        store
    }

    fn get(&self) -> Selection {
        self.selection.lock().unwrap().clone()
    }

    fn saves(&self) -> usize {
        *self.saves.lock().unwrap()
    }
}

impl SelectionStore for FakeStore {
    fn load(&self) -> Result<Selection, PackagesError> {
        Ok(self.get())
    }

    fn prepare(&self) -> Result<(), PackagesError> {
        if self.refuse {
            return Err(PackagesError::State("refused".into()));
        }
        Ok(())
    }

    fn update(&self, change: &mut dyn FnMut(&mut Selection)) -> Result<Selection, PackagesError> {
        self.prepare()?;
        let mut selection = self.selection.lock().unwrap();
        change(&mut selection);
        *self.saves.lock().unwrap() += 1;
        Ok(selection.clone())
    }
}

// --- Setup ----------------------------------------------------------------

struct World {
    service: PackagesService,
    fs: Arc<FakeFs>,
    store: Arc<FakeStore>,
}

fn world(manifest: Manifest, files: &[&str], fs: FakeFs, store: FakeStore) -> World {
    world_on(Os::Linux, manifest, files, fs, store)
}

fn world_on(os: Os, manifest: Manifest, files: &[&str], fs: FakeFs, store: FakeStore) -> World {
    let source = Arc::new(FakeSource {
        manifest,
        files: files.iter().map(|f| (*f).to_owned()).collect(),
    });
    let fs = Arc::new(fs);
    let store = Arc::new(store);
    World {
        service: PackagesService::new(source, fs.clone(), store.clone(), os),
        fs,
        store,
    }
}

fn manifest(declared: Vec<(&str, PackageSpec)>, profiles: Vec<(&str, Vec<&str>)>) -> Manifest {
    Manifest::new(
        Vec::new(),
        declared
            .into_iter()
            .map(|(n, spec)| (name(n), spec))
            .collect(),
        profiles
            .into_iter()
            .map(|(p, names)| {
                (
                    ProfileName::new(p).unwrap(),
                    names.into_iter().map(name).collect(),
                )
            })
            .collect(),
    )
    .unwrap()
}

fn declared(n: &str, source: Option<&str>, files: Option<Vec<&str>>, target: &str) -> PackageSpec {
    PackageSpec {
        source: source.map(rel),
        files: files.map(|f| f.into_iter().map(rel).collect()),
        target: Target::parse(target).unwrap(),
        ..PackageSpec::implicit(&name(n))
    }
}

fn link_request(names: &[&str]) -> LinkRequest {
    LinkRequest {
        packages: names.iter().map(|n| name(n)).collect(),
        policy: ConflictPolicy::Refuse,
        dry_run: false,
    }
}

fn unlink_request(names: &[&str]) -> UnlinkRequest {
    UnlinkRequest {
        packages: names.iter().map(|n| name(n)).collect(),
        dry_run: false,
    }
}

fn names(set: &BTreeSet<PackageName>) -> Vec<&str> {
    set.iter().map(PackageName::as_str).collect()
}

const KITTY_CONF: &str = "/home/u/.config/kitty/kitty.conf";
const KITTY_SRC: &str = "/home/u/dotfiles/kitty/kitty.conf";

// --- Browsing -------------------------------------------------------------

#[test]
fn the_overview_shows_each_package_its_files_and_the_selection() {
    let m = manifest(
        vec![("zsh", declared("zsh", Some("zsh"), None, "~"))],
        vec![],
    );
    let w = world(
        m,
        &["kitty/kitty.conf", "zsh/.zshrc", "README.md"],
        FakeFs::new(&[(KITTY_CONF, link_to(KITTY_SRC))]),
        FakeStore::with(&["kitty"]),
    );
    let overview = w.service.overview(&[]).unwrap();
    let got: Vec<_> = overview
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p.active, p.files.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("kitty", true, vec![(rel("kitty.conf"), FileState::Linked)]),
            ("zsh", false, vec![(rel(".zshrc"), FileState::Missing)]),
        ]
    );
    assert!(overview.warnings.is_empty(), "{:?}", overview.warnings);

    let only = w.service.overview(&[name("zsh")]).unwrap();
    assert_eq!(only.packages.len(), 1);
    assert!(matches!(
        w.service.overview(&[name("vim")]),
        Err(PackagesError::UnknownPackage(n)) if n.as_str() == "vim"
    ));
}

#[test]
fn directories_that_are_not_packages_are_reported() {
    let m = manifest(
        vec![(
            "nvim",
            declared("nvim", Some("nvim/lua"), None, "~/.config/nvim/lua"),
        )],
        vec![],
    );
    let w = world(
        m,
        &[
            "nvim/lua/init.lua",
            "bad name/x",
            ".github/ci.yml",
            "kitty/kitty.conf",
        ],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    let warnings = w.service.overview(&[]).unwrap().warnings;
    let said: Vec<String> = warnings.iter().map(Warning::describe).collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said[0].starts_with("bad name/ is not a package"),
        "{said:?}"
    );
    assert!(said[1].starts_with("nvim/ is not a package"), "{said:?}");
}

// --- Issue #7: names in the manifest match exactly -------------------------

#[test]
fn a_source_in_another_case_is_refused_naming_the_real_one() {
    let m = manifest(
        vec![(
            "term",
            declared("term", Some("Kitty"), None, "~/.config/kitty"),
        )],
        vec![],
    );
    let w = world(
        m,
        &["kitty/kitty.conf"],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    let err = w.service.overview(&[]).unwrap_err();
    assert!(
        matches!(&err, PackagesError::WrongCase { what: "source", real, .. } if real == "kitty"),
        "{err:?}"
    );
    assert!(
        err.to_string().contains(r#"did you mean "kitty"?"#),
        "{err}"
    );
    // Every command loads the repository the same way.
    assert!(w.service.link(&link_request(&["term"])).is_err());
    assert_eq!(w.fs.done(), Vec::<String>::new());
}

#[test]
fn a_source_in_its_own_case_is_taken() {
    let m = manifest(
        vec![(
            "term",
            declared("term", Some("kitty"), None, "~/.config/kitty"),
        )],
        vec![],
    );
    let w = world(
        m,
        &["kitty/kitty.conf"],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    let overview = w.service.overview(&[]).unwrap();
    assert_eq!(
        overview
            .packages
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["term"]
    );
}

#[test]
fn a_file_in_another_case_is_refused_and_a_missing_one_skipped() {
    let wrong = manifest(
        vec![(
            "zsh",
            declared("zsh", Some("zsh"), Some(vec![".ZSHRC"]), "~"),
        )],
        vec![],
    );
    let w = world(
        wrong,
        &["zsh/.zshrc"],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    assert!(matches!(
        w.service.overview(&[]),
        Err(PackagesError::WrongCase { what: "file", real, .. }) if real == "zsh/.zshrc"
    ));

    let missing = manifest(
        vec![(
            "zsh",
            declared("zsh", Some("zsh"), Some(vec![".zshenv"]), "~"),
        )],
        vec![],
    );
    let w = world(
        missing,
        &["zsh/.zshrc"],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    let zsh = &w.service.overview(&[]).unwrap().packages[0];
    assert_eq!(zsh.skipped[0].reason, SkipReason::NotFound);
}

// --- Linking --------------------------------------------------------------

#[test]
fn linking_makes_the_links_and_selects_the_package() {
    let w = world(
        Manifest::default(),
        &["kitty/kitty.conf"],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    let report = w.service.link(&link_request(&["kitty"])).unwrap();
    assert_eq!(report.outcome, Outcome::Applied);
    assert_eq!(w.fs.done(), [format!("link {KITTY_CONF}")]);
    assert_eq!(names(&w.store.get().active), ["kitty"]);
}

#[test]
fn a_conflict_or_a_dry_run_changes_nothing() {
    let w = world(
        Manifest::default(),
        &["kitty/kitty.conf"],
        FakeFs::new(&[(KITTY_CONF, Observed::File)]),
        FakeStore::default(),
    );
    let report = w.service.link(&link_request(&["kitty"])).unwrap();
    assert_eq!(report.outcome, Outcome::Refused);
    assert_eq!(report.plan.conflicts().len(), 1);

    let dry = LinkRequest {
        policy: ConflictPolicy::Backup,
        dry_run: true,
        ..link_request(&["kitty"])
    };
    let report = w.service.link(&dry).unwrap();
    assert_eq!(report.outcome, Outcome::DryRun);
    assert!(report.plan.conflicts().is_empty());

    assert_eq!(w.fs.done(), Vec::<String>::new());
    assert_eq!(w.store.saves(), 0);
}

#[test]
fn a_package_for_another_system_or_unknown_is_refused() {
    let m = manifest(
        vec![(
            "aerospace",
            PackageSpec {
                os: vec![Os::MacOs],
                ..declared("aerospace", Some("aerospace"), None, "~/.config/aerospace")
            },
        )],
        vec![],
    );
    let w = world(
        m,
        &["aerospace/aerospace.toml"],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    let err = w.service.link(&link_request(&["aerospace"])).unwrap_err();
    assert_eq!(
        err.to_string(),
        "package aerospace is only for macos, and this is linux"
    );
    assert!(matches!(
        w.service.link(&link_request(&["vim"])),
        Err(PackagesError::UnknownPackage(_))
    ));
    assert_eq!(w.store.saves(), 0);
}

#[test]
fn a_failure_while_applying_leaves_the_selection_unchanged() {
    let mut fs = FakeFs::new(&[]);
    fs.fail_apply = true;
    let w = world(
        Manifest::default(),
        &["kitty/kitty.conf", "kitty/theme.conf"],
        fs,
        FakeStore::default(),
    );
    let err = w.service.link(&link_request(&["kitty"])).unwrap_err();
    assert!(
        matches!(
            err,
            PackagesError::PartlyApplied {
                done: 1,
                total: 2,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(w.store.saves(), 0);
}

// --- Unlinking, and issue #9: links of deleted files -----------------------

#[test]
fn unlinking_removes_the_links_and_deselects_the_package() {
    let w = world(
        Manifest::default(),
        &["kitty/kitty.conf"],
        FakeFs::new(&[(KITTY_CONF, link_to(KITTY_SRC))]),
        FakeStore::with(&["kitty", "zsh"]),
    );
    let report = w.service.unlink(&unlink_request(&["kitty"])).unwrap();
    assert_eq!(report.outcome, Outcome::Applied);
    assert_eq!(w.fs.done(), [format!("remove {KITTY_CONF}")]);
    assert_eq!(names(&w.store.get().active), ["zsh"]);
}

#[test]
fn unlinking_finds_the_links_of_files_deleted_from_the_repository() {
    // `old.conf` left the repository; its link dangles. Next to it: a
    // dangling link to somewhere else, and the user's own live link.
    let w = world(
        Manifest::default(),
        &["kitty/kitty.conf"],
        FakeFs::new(&[
            (KITTY_CONF, link_to(KITTY_SRC)),
            (
                "/home/u/.config/kitty/old.conf",
                dangling("/home/u/dotfiles/kitty/old.conf"),
            ),
            ("/home/u/.config/kitty/gone", dangling("/elsewhere/gone")),
            ("/home/u/.config/kitty/mine", link_to("/home/u/notes/mine")),
        ]),
        FakeStore::with(&["kitty"]),
    );
    let report = w.service.unlink(&unlink_request(&["kitty"])).unwrap();
    let removed: Vec<&str> = report
        .plan
        .remove
        .iter()
        .map(|r| r.placement.rel.as_str())
        .collect();
    assert_eq!(removed, ["kitty.conf", "old.conf"]);
    // Neither of the others is the package's, nor reported as in its way.
    assert!(report.plan.left.is_empty(), "{:?}", report.plan.left);
    assert_eq!(
        w.fs.done(),
        [
            format!("remove {KITTY_CONF}"),
            "remove /home/u/.config/kitty/old.conf".to_owned(),
        ]
    );
}

#[test]
fn a_scan_that_stopped_early_is_reported() {
    let mut fs = FakeFs::new(&[]);
    fs.scan_complete = false;
    let w = world(
        Manifest::default(),
        &["kitty/kitty.conf"],
        fs,
        FakeStore::default(),
    );
    let dry = UnlinkRequest {
        dry_run: true,
        ..unlink_request(&["kitty"])
    };
    let report = w.service.unlink(&dry).unwrap();
    assert_eq!(report.outcome, Outcome::DryRun);
    assert_eq!(
        report.warnings,
        [Warning::ScanIncomplete {
            dir: "/home/u/.config/kitty".into()
        }]
    );
    assert_eq!(w.store.saves(), 0);
}

// --- Apply: the selection, or a profile ------------------------------------

fn apply_request(profile: Option<&str>) -> ApplyRequest {
    ApplyRequest {
        profile: profile.map(|p| ProfileName::new(p).unwrap()),
        policy: ConflictPolicy::Refuse,
        dry_run: false,
    }
}

fn mac_only(n: &str) -> PackageSpec {
    PackageSpec {
        os: vec![Os::MacOs],
        ..PackageSpec::implicit(&name(n))
    }
}

#[test]
fn apply_links_the_selection_leaving_out_what_cannot_be_linked() {
    let m = manifest(vec![("aerospace", mac_only("aerospace"))], vec![]);
    let w = world(
        m,
        &["kitty/kitty.conf", "aerospace/aerospace.toml"],
        FakeFs::new(&[]),
        FakeStore::with(&["kitty", "aerospace", "vanished"]),
    );
    let report = w.service.apply(&apply_request(None)).unwrap();
    assert_eq!(report.outcome, Outcome::Applied);
    assert_eq!(w.fs.done(), [format!("link {KITTY_CONF}")]);
    assert_eq!(
        report.warnings,
        [
            Warning::OtherOs {
                package: name("aerospace"),
                only: "macos".into()
            },
            Warning::Gone {
                package: name("vanished"),
                absence: Absence::Missing,
            },
        ]
    );
    // The selection is the user's: apply doesn't trim it.
    assert_eq!(
        names(&w.store.get().active),
        ["aerospace", "kitty", "vanished"]
    );
}

#[test]
fn apply_with_a_profile_makes_it_the_selection() {
    let m = manifest(
        vec![("aerospace", mac_only("aerospace"))],
        vec![("desk", vec!["kitty", "aerospace"])],
    );
    let w = world_on(
        Os::Linux,
        m,
        &["kitty/kitty.conf", "aerospace/aerospace.toml", "zsh/.zshrc"],
        FakeFs::new(&[]),
        FakeStore::with(&["zsh"]),
    );
    let report = w.service.apply(&apply_request(Some("desk"))).unwrap();
    assert_eq!(report.outcome, Outcome::Applied);
    let selection = w.store.get();
    assert_eq!(names(&selection.active), ["kitty"]);
    assert_eq!(selection.profile.unwrap().as_str(), "desk");
}

#[test]
fn apply_refuses_an_unknown_profile_or_one_naming_an_unknown_package() {
    let m = manifest(vec![], vec![("desk", vec!["kitty", "vim"])]);
    let w = world(
        m,
        &["kitty/kitty.conf"],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    assert!(matches!(
        w.service.apply(&apply_request(Some("work"))),
        Err(PackagesError::UnknownProfile(_))
    ));
    assert!(matches!(
        w.service.apply(&apply_request(Some("desk"))),
        Err(PackagesError::ProfileNamesUnknownPackage { package, .. }) if package.as_str() == "vim"
    ));
    assert_eq!(w.fs.done(), Vec::<String>::new());
}

#[test]
fn profiles_are_the_manifests() {
    let m = manifest(vec![], vec![("desk", vec!["kitty"])]);
    let w = world(
        m,
        &["kitty/kitty.conf"],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    let profiles = w.service.profiles().unwrap();
    assert_eq!(
        profiles.keys().map(ProfileName::as_str).collect::<Vec<_>>(),
        ["desk"]
    );
}

#[test]
fn unlinking_leaves_a_live_link_to_a_file_the_package_does_not_list() {
    // The package takes only `a`; the user linked `b` from the same folder
    // by hand. Only a dangling link names a deleted file.
    let m = manifest(
        vec![(
            "tools",
            declared("tools", Some("tools"), Some(vec!["a"]), "~/bin"),
        )],
        vec![],
    );
    let w = world(
        m,
        &["tools/a", "tools/b"],
        FakeFs::new(&[
            ("/home/u/bin/a", link_to("/home/u/dotfiles/tools/a")),
            ("/home/u/bin/b", link_to("/home/u/dotfiles/tools/b")),
        ]),
        FakeStore::with(&["tools"]),
    );
    let report = w.service.unlink(&unlink_request(&["tools"])).unwrap();
    assert_eq!(w.fs.done(), ["remove /home/u/bin/a"]);
    assert!(report.plan.left.is_empty());
}

// --- Review of #11 ----------------------------------------------------------

/// Finding 1: a `files` entry that isn't in the repository is in the
/// report, applied or not: "it worked" isn't all that happened.
#[test]
fn what_a_plan_leaves_out_is_reported() {
    let m = manifest(
        vec![(
            "zsh",
            declared("zsh", Some("zsh"), Some(vec![".zshrc", ".zshenvv"]), "~"),
        )],
        vec![],
    );
    let w = world(
        m,
        &["zsh/.zshrc", "zsh/.zshenv"],
        FakeFs::new(&[]),
        FakeStore::default(),
    );
    let report = w.service.link(&link_request(&["zsh"])).unwrap();
    assert_eq!(report.outcome, Outcome::Applied);
    let skipped: Vec<(&str, &str, SkipReason)> = report
        .skipped
        .iter()
        .map(|(n, s)| (n.as_str(), s.path.as_str(), s.reason))
        .collect();
    assert_eq!(skipped, [("zsh", ".zshenvv", SkipReason::NotFound)]);

    let applied = w.service.apply(&apply_request(None)).unwrap().skipped.len();
    assert_eq!(applied, 1);
    let unlinked = w.service.unlink(&unlink_request(&["zsh"])).unwrap();
    assert_eq!(unlinked.skipped.len(), 1);
}

/// Finding 2: `kitty/` left the repository, and its link dangles. It can
/// still be unlinked, from where an undeclared package goes, and dropped.
#[test]
fn a_selected_package_that_left_the_repository_can_be_unlinked() {
    let w = world(
        Manifest::default(),
        &["zsh/.zshrc"],
        FakeFs::new(&[(KITTY_CONF, dangling(KITTY_SRC))]),
        FakeStore::with(&["kitty", "zsh"]),
    );
    let report = w.service.unlink(&unlink_request(&["kitty"])).unwrap();
    assert_eq!(report.outcome, Outcome::Applied);
    assert_eq!(w.fs.done(), [format!("remove {KITTY_CONF}")]);
    assert_eq!(names(&w.store.get().active), ["zsh"]);
    assert_eq!(
        report.warnings,
        [Warning::GoneUnlinked {
            package: name("kitty"),
            dir: "/home/u/.config/kitty".into(),
            absence: Absence::Missing,
        }]
    );
    // A name neither in the repository nor selected is still unknown.
    assert!(matches!(
        w.service.unlink(&unlink_request(&["vim"])),
        Err(PackagesError::UnknownPackage(_))
    ));
}

/// Finding 3: a package named twice is unlinked once.
#[test]
fn a_package_named_twice_is_unlinked_once() {
    let w = world(
        Manifest::default(),
        &["kitty/kitty.conf"],
        FakeFs::new(&[(KITTY_CONF, link_to(KITTY_SRC))]),
        FakeStore::with(&["kitty"]),
    );
    let report = w
        .service
        .unlink(&unlink_request(&["kitty", "kitty"]))
        .unwrap();
    assert_eq!(report.plan.remove.len(), 1);
    assert_eq!(w.fs.done(), [format!("remove {KITTY_CONF}")]);
    assert!(w.store.get().active.is_empty());
}

/// Finding 4: between the plan and the removal, another program pointed
/// the link elsewhere. It is kept, and the package stays selected.
#[test]
fn a_link_changed_since_the_plan_is_kept() {
    let mut fs = FakeFs::new(&[(KITTY_CONF, link_to(KITTY_SRC))]);
    fs.before_remove = Some((KITTY_CONF.into(), link_to("/home/u/other/kitty.conf")));
    let w = world(
        Manifest::default(),
        &["kitty/kitty.conf"],
        fs,
        FakeStore::with(&["kitty"]),
    );
    let err = w.service.unlink(&unlink_request(&["kitty"])).unwrap_err();
    assert!(
        matches!(&err, PackagesError::PartlyApplied { done: 0, cause, .. }
            if matches!(**cause, PackagesError::Changed { .. })),
        "{err:?}"
    );
    assert_eq!(
        w.fs.observe(Path::new(KITTY_CONF)),
        link_to("/home/u/other/kitty.conf")
    );
    assert_eq!(names(&w.store.get().active), ["kitty"]);
}

/// Optional B: each directory is listed once while checking names, however
/// many `files` entries sit in it.
#[test]
fn names_are_checked_with_one_listing_per_directory() {
    struct Counting(FakeSource, Mutex<usize>);
    impl PackageSource for Counting {
        fn manifest(&self) -> Result<Manifest, PackagesError> {
            self.0.manifest()
        }
        fn entries(&self, dir: Option<&RelPath>) -> Result<Vec<Entry>, PackagesError> {
            *self.1.lock().unwrap() += 1;
            self.0.entries(dir)
        }
        fn files(&self, spec: &PackageSpec) -> Result<Listing, PackagesError> {
            self.0.files(spec)
        }
    }
    let files: Vec<String> = (0..50).map(|i| format!("bin/tool{i}")).collect();
    let m = manifest(
        vec![(
            "bin",
            declared(
                "bin",
                Some("bin"),
                Some(files.iter().map(|f| &f[4..]).collect()),
                "~/bin",
            ),
        )],
        vec![],
    );
    let source = Arc::new(Counting(FakeSource { manifest: m, files }, Mutex::new(0)));
    let service = PackagesService::new(
        source.clone(),
        Arc::new(FakeFs::new(&[])),
        Arc::new(FakeStore::default()),
        Os::Linux,
    );
    service.overview(&[]).unwrap();
    // The root for the top-level directories, then the root and `bin` once
    // each for the check.
    assert_eq!(*source.1.lock().unwrap(), 3);
}

// --- Review of #11, round 2 -------------------------------------------------

/// Finding 1: `kitty` was linked, then homr.toml ignored its folder, which
/// is still there. It is no package now, but its live links are still its
/// own: unlink removes them, and says why it is no package.
#[test]
fn a_selected_package_whose_folder_is_now_ignored_is_unlinked() {
    let m = Manifest::new(
        vec![Glob::new("kitty").unwrap()],
        BTreeMap::new(),
        BTreeMap::new(),
    )
    .unwrap();
    let w = world(
        m,
        &["kitty/kitty.conf"],
        FakeFs::new(&[(KITTY_CONF, link_to(KITTY_SRC))]),
        FakeStore::with(&["kitty"]),
    );
    let report = w.service.unlink(&unlink_request(&["kitty"])).unwrap();
    assert_eq!(w.fs.done(), [format!("remove {KITTY_CONF}")]);
    assert!(w.store.get().active.is_empty());
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(
        report.warnings,
        [Warning::GoneUnlinked {
            package: name("kitty"),
            dir: "/home/u/.config/kitty".into(),
            absence: Absence::Ignored,
        }]
    );
}

/// Finding 1, second case: `[packages.term] source = "kitty"` now claims
/// the folder. With another target, `kitty`'s old links are still its own
/// and are removed; with the same target, they are `term`'s now: they are
/// left, and `kitty` is only dropped from the selection (round 3, finding
/// 1: a refusal could never be cleared).
#[test]
fn a_selected_package_whose_folder_another_package_claims() {
    let elsewhere = manifest(
        vec![(
            "term",
            declared("term", Some("kitty"), None, "~/.config/term"),
        )],
        vec![],
    );
    let w = world(
        elsewhere,
        &["kitty/kitty.conf"],
        FakeFs::new(&[(KITTY_CONF, link_to(KITTY_SRC))]),
        FakeStore::with(&["kitty"]),
    );
    let report = w.service.unlink(&unlink_request(&["kitty"])).unwrap();
    assert_eq!(w.fs.done(), [format!("remove {KITTY_CONF}")]);
    assert!(matches!(
        &report.warnings[..],
        [Warning::GoneUnlinked { absence: Absence::Claimed(by), .. }] if by.as_str() == "term"
    ));

    let same_place = manifest(
        vec![(
            "term",
            declared("term", Some("kitty"), None, "~/.config/kitty"),
        )],
        vec![],
    );
    let w = world(
        same_place,
        &["kitty/kitty.conf"],
        FakeFs::new(&[(KITTY_CONF, link_to(KITTY_SRC))]),
        FakeStore::with(&["kitty"]),
    );
    let report = w.service.unlink(&unlink_request(&["kitty"])).unwrap();
    assert_eq!(report.outcome, Outcome::Applied);
    assert!(report.plan.remove.is_empty());
    assert_eq!(w.fs.done(), Vec::<String>::new());
    assert_eq!(
        w.fs.observe(Path::new(KITTY_CONF)),
        link_to(KITTY_SRC),
        "term's link survives"
    );
    assert!(w.store.get().active.is_empty());
    assert_eq!(
        report.warnings,
        [Warning::TakenOver {
            package: name("kitty"),
            by: name("term"),
        }]
    );
}

/// Round 3, finding 2: `apply` says why a selected name is no package, as
/// `unlink` does: not "the repository no longer has it" while its folder
/// is there.
#[test]
fn apply_says_why_a_selected_name_is_no_package() {
    let mut declared_pkgs = BTreeMap::new();
    declared_pkgs.insert(
        name("term"),
        declared("term", Some("kitty"), None, "~/.config/term"),
    );
    let m = Manifest::new(
        vec![Glob::new("old*").unwrap()],
        declared_pkgs,
        BTreeMap::new(),
    )
    .unwrap();
    let w = world(
        m,
        &["kitty/kitty.conf", "oldvim/vimrc"],
        FakeFs::new(&[]),
        FakeStore::with(&["kitty", "oldvim", "gone"]),
    );
    let report = w.service.apply(&apply_request(None)).unwrap();
    assert_eq!(
        report.warnings,
        [
            Warning::Gone {
                package: name("gone"),
                absence: Absence::Missing,
            },
            Warning::Gone {
                package: name("kitty"),
                absence: Absence::Claimed(name("term")),
            },
            Warning::Gone {
                package: name("oldvim"),
                absence: Absence::Ignored,
            },
        ]
    );
    let said: Vec<String> = report.warnings.iter().map(Warning::describe).collect();
    assert!(
        said[1].contains("its folder is package term's source"),
        "{said:?}"
    );
    assert!(said[2].contains("homr.toml ignores its folder"), "{said:?}");
}

/// Review of #11, round 4: two packages claim `kitty/`, `alt` (first by
/// name, another target) and `term` (same target). The links in
/// `~/.config/kitty` are `term`'s: unlinking `kitty` leaves them.
#[test]
fn every_package_claiming_the_folder_is_checked_for_the_same_target() {
    let m = manifest(
        vec![
            ("alt", declared("alt", Some("kitty"), None, "~/.config/alt")),
            (
                "term",
                declared("term", Some("kitty"), None, "~/.config/kitty"),
            ),
        ],
        vec![],
    );
    let w = world(
        m,
        &["kitty/kitty.conf"],
        FakeFs::new(&[(KITTY_CONF, link_to(KITTY_SRC))]),
        FakeStore::with(&["kitty"]),
    );
    let report = w.service.unlink(&unlink_request(&["kitty"])).unwrap();
    assert_eq!(w.fs.done(), Vec::<String>::new());
    assert!(w.store.get().active.is_empty());
    assert_eq!(
        report.warnings,
        [Warning::TakenOver {
            package: name("kitty"),
            by: name("term"),
        }]
    );
}

/// Review of #12, finding 1: a store that would refuse stops `link` and
/// `unlink` before anything changes.
#[test]
fn a_store_that_would_refuse_stops_the_command_before_any_change() {
    let mut store = FakeStore::with(&["kitty"]);
    store.refuse = true;
    let w = world(
        Manifest::default(),
        &["kitty/kitty.conf", "kitty/theme.conf"],
        FakeFs::new(&[(
            "/home/u/.config/kitty/theme.conf",
            link_to("/home/u/dotfiles/kitty/theme.conf"),
        )]),
        store,
    );
    assert!(w.service.link(&link_request(&["kitty"])).is_err());
    assert!(w.service.unlink(&unlink_request(&["kitty"])).is_err());
    assert_eq!(w.fs.done(), Vec::<String>::new());
}

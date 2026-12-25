//! The repository's manifest, `homr.toml`: which top-level directories are
//! packages, where each one goes, and the profiles. The adapter reads the
//! TOML; the rules about what it may say are here.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use homr_kernel::{PackageName, ProfileName, RelPath};

use super::{Glob, Warning};

/// Names never linked, in any package, and never named as a source or file.
const ALWAYS_IGNORED: [&str; 3] = [".git", ".DS_Store", "homr.toml"];

/// In any case: macOS disks are case-insensitive by default, so `.GIT`
/// opens `.git` and `Homr.toml` opens `homr.toml`.
fn is_never_linked(name: &str) -> bool {
    ALWAYS_IGNORED.iter().any(|n| n.eq_ignore_ascii_case(name))
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ManifestError(pub String);

/// The systems a package can be limited to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Os {
    MacOs,
    Linux,
    /// Anything else homr runs on; no manifest can name it.
    Other,
}

impl Os {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "macos" => Some(Self::MacOs),
            "linux" => Some(Self::Linux),
            _ => None,
        }
    }
}

impl fmt::Display for Os {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MacOs => "macos",
            Self::Linux => "linux",
            Self::Other => "another system",
        })
    }
}

/// Where a package's files go: a directory inside `$HOME`, or `$HOME`
/// itself. Nothing else can be said, so no manifest links outside home.
/// No `Display`: see [`Target::display`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target(Option<RelPath>);

impl Target {
    /// `~` or `~/<relative path>`.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let rest = match text {
            "~" | "~/" => return Ok(Self(None)),
            _ => text.strip_prefix("~/"),
        };
        let rest = rest.ok_or_else(|| {
            ManifestError(format!(
                "target {:?} must be \"~\" or start with \"~/\": homr only links inside your home directory",
                homr_kernel::text::plain(text)
            ))
        })?;
        let rel = RelPath::new(rest.trim_end_matches('/'))
            .map_err(|e| ManifestError(format!("target: {e}")))?;
        Ok(Self(Some(rel)))
    }

    /// `~/.config/<name>`, where a package goes unless the manifest says otherwise.
    pub fn config_dir(name: &PackageName) -> Self {
        Self(Some(
            RelPath::new(".config")
                .and_then(|c| c.child(name.as_str()))
                .expect("a package name is a valid path part"),
        ))
    }

    pub fn home() -> Self {
        Self(None)
    }

    /// The path below `$HOME`; `None` for `$HOME` itself.
    pub fn below_home(&self) -> Option<&RelPath> {
        self.0.as_ref()
    }

    /// `~` or `~/<path>`, for the terminal: the path is the manifest's text,
    /// so it goes through [`RelPath::display`]. There is no `Display`.
    pub fn display(&self) -> String {
        match &self.0 {
            None => "~".to_owned(),
            Some(rel) => format!("~/{}", rel.display()),
        }
    }
}

/// One package's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSpec {
    /// Its directory in the repository; `None` for the repository's root,
    /// which needs `files`.
    pub source: Option<RelPath>,
    /// Only these files or directories below `source`; all of it if `None`.
    pub files: Option<Vec<RelPath>>,
    pub target: Target,
    /// Names left out, below `source`.
    pub ignore: Vec<Glob>,
    /// The systems it's for; every system if empty.
    pub os: Vec<Os>,
}

impl PackageSpec {
    /// A top-level directory not named in the manifest: all of it, into
    /// `~/.config/<name>`.
    pub fn implicit(name: &PackageName) -> Self {
        Self {
            source: Some(RelPath::new(name.as_str()).expect("a package name is a valid path")),
            files: None,
            target: Target::config_dir(name),
            ignore: Vec::new(),
            os: Vec::new(),
        }
    }

    pub fn is_for(&self, os: Os) -> bool {
        self.os.is_empty() || self.os.contains(&os)
    }

    /// Whether a file or directory named `name` is left out of the package.
    pub fn ignores(&self, name: &str) -> bool {
        is_never_linked(name) || self.ignore.iter().any(|g| g.matches(name))
    }

    pub fn os_list(&self) -> String {
        self.os
            .iter()
            .map(Os::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Why a name this machine selected is no package now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Absence {
    /// Its folder has left the repository.
    Missing,
    /// Its folder is there, but the manifest's `ignore` leaves it out.
    Ignored,
    /// Its folder is there, as the source of this declared package.
    Claimed(PackageName),
}

/// The manifest as a whole. An absent `homr.toml` is [`Manifest::default`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    ignore: Vec<Glob>,
    declared: BTreeMap<PackageName, PackageSpec>,
    profiles: BTreeMap<ProfileName, BTreeSet<PackageName>>,
}

impl Manifest {
    pub fn new(
        ignore: Vec<Glob>,
        declared: BTreeMap<PackageName, PackageSpec>,
        profiles: BTreeMap<ProfileName, BTreeSet<PackageName>>,
    ) -> Result<Self, ManifestError> {
        for (name, spec) in &declared {
            let named = spec.source.iter().chain(spec.files.iter().flatten());
            if let Some(path) = named.into_iter().find(|p| p.parts().any(is_never_linked)) {
                return Err(ManifestError(format!(
                    "package {name} names {:?}: homr never links {}",
                    path.display(),
                    ALWAYS_IGNORED.join(", ")
                )));
            }
            if spec.source.is_none() && spec.files.is_none() {
                return Err(ManifestError(format!(
                    "package {name} takes its files from the repository's root, so it needs `files`: \
                     homr won't link the whole repository"
                )));
            }
            let ignored = spec.files.iter().flatten().find(|f| {
                f.parts()
                    .any(|part| spec.ignore.iter().any(|g| g.matches(part)))
            });
            if let Some(file) = ignored {
                return Err(ManifestError(format!(
                    "package {name} lists {:?} in `files`, but its own `ignore` leaves it out: \
                     drop one of the two",
                    file.display()
                )));
            }
            if spec.files.as_ref().is_some_and(Vec::is_empty) {
                return Err(ManifestError(format!(
                    "package {name} has an empty `files`"
                )));
            }
        }
        Ok(Self {
            ignore,
            declared,
            profiles,
        })
    }

    /// Every package: those the manifest declares, and each other top-level
    /// directory (`top_dirs`) that isn't hidden, ignored or a declared
    /// package's source. Only a source that *is* a top-level directory
    /// replaces it: `[packages.nvim-lua] source = "nvim/lua"` leaves the
    /// `nvim` package be. A declared package's name always wins, though:
    /// `[packages.nvim] source = "nvim/lua"` is the `nvim` package, and the
    /// `nvim/` directory as a whole is no package.
    pub fn packages(&self, top_dirs: &[String]) -> BTreeMap<PackageName, PackageSpec> {
        let mut all = self.declared.clone();
        for dir in self.unclaimed(top_dirs) {
            if let Ok(name) = PackageName::new(dir) {
                all.entry(name.clone())
                    .or_insert_with(|| PackageSpec::implicit(&name));
            }
        }
        all
    }

    /// The top-level directories [`Manifest::packages`] passes over without
    /// the manifest asking it to: a name no package can have, or one a
    /// declared package with another source has taken. Hidden and ignored
    /// directories are left out on purpose, and aren't listed.
    pub fn skipped_dirs(&self, top_dirs: &[String]) -> Vec<Warning> {
        self.unclaimed(top_dirs)
            .filter_map(|dir| match PackageName::new(dir) {
                Err(e) => Some(Warning::InvalidName {
                    dir: dir.to_owned(),
                    reason: e.to_string(),
                }),
                Ok(name) if self.declared.contains_key(&name) => Some(Warning::Shadowed {
                    dir: dir.to_owned(),
                    by: name,
                }),
                Ok(_) => None,
            })
            .collect()
    }

    /// Top-level directories that aren't hidden, ignored, or a declared
    /// package's source.
    fn unclaimed<'a>(&self, top_dirs: &'a [String]) -> impl Iterator<Item = &'a str> {
        let claimed: BTreeSet<&str> = self
            .declared
            .values()
            .filter_map(|s| s.source.as_ref())
            .filter(|s| s.parent().is_none())
            .map(RelPath::as_str)
            .collect();
        top_dirs.iter().map(String::as_str).filter(move |dir| {
            !dir.starts_with('.')
                && !claimed.contains(dir)
                && !self.ignore.iter().any(|g| g.matches(dir))
        })
    }

    /// Why `name`, not among [`Manifest::packages`], isn't one: its folder
    /// is gone, or the manifest ignores it, or a declared package takes it
    /// as its source. (A name can't be hidden, and a declared package of
    /// that name would be among the packages.)
    pub fn absence(&self, name: &PackageName, top_dirs: &[String]) -> Absence {
        let dir = name.as_str();
        if !top_dirs.iter().any(|d| d == dir) {
            return Absence::Missing;
        }
        let claimer = self
            .declared
            .iter()
            .find(|(_, spec)| spec.source.as_ref().is_some_and(|s| s.as_str() == dir));
        match claimer {
            Some((by, _)) => Absence::Claimed(by.clone()),
            None => Absence::Ignored,
        }
    }

    /// The packages the manifest declares, as written.
    pub fn declared(&self) -> &BTreeMap<PackageName, PackageSpec> {
        &self.declared
    }

    pub fn profiles(&self) -> &BTreeMap<ProfileName, BTreeSet<PackageName>> {
        &self.profiles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> PackageName {
        PackageName::new(s).unwrap()
    }

    #[test]
    fn targets_stay_in_home() {
        assert_eq!(Target::parse("~").unwrap(), Target::home());
        assert_eq!(Target::parse("~/").unwrap(), Target::home());
        assert_eq!(
            Target::parse("~/.config/x").unwrap().display(),
            "~/.config/x"
        );
        assert_eq!(
            Target::parse("~/.config/x/").unwrap().display(),
            "~/.config/x"
        );
        assert_eq!(
            Target::parse("~/.config/x")
                .unwrap()
                .below_home()
                .unwrap()
                .as_str(),
            ".config/x"
        );
        assert_eq!(Target::home().below_home(), None);
        for bad in [
            "/etc",
            "~/../x",
            "~/a/../../b",
            "x",
            "",
            "~root/x",
            "$HOME/x",
            "~/./x",
        ] {
            assert!(Target::parse(bad).is_err(), "{bad:?} accepted");
        }
    }

    #[test]
    fn a_target_prints_filtered_but_keeps_its_exact_path() {
        let t = Target::parse("~/.config/a\x1b[2Jb\u{202e}").unwrap();
        assert_eq!(t.display(), "~/.config/a[2Jb");
        assert_eq!(
            t.below_home().unwrap().as_str(),
            ".config/a\x1b[2Jb\u{202e}"
        );
        let err = Target::parse("/etc\x1b[2J").unwrap_err().to_string();
        assert!(!err.contains('\x1b'), "{err}");
    }

    #[test]
    fn implicit_packages_skip_hidden_ignored_and_claimed_dirs() {
        let mut declared = BTreeMap::new();
        declared.insert(
            name("doom"),
            PackageSpec {
                source: Some(RelPath::new(".config/doom").unwrap()),
                ..PackageSpec::implicit(&name("doom"))
            },
        );
        declared.insert(
            name("term"),
            PackageSpec {
                source: Some(RelPath::new("kitty").unwrap()),
                ..PackageSpec::implicit(&name("term"))
            },
        );
        let m = Manifest::new(
            vec![Glob::new("scripts").unwrap()],
            declared,
            BTreeMap::new(),
        )
        .unwrap();
        let dirs: Vec<String> = [".config", ".git", "kitty", "nvim", "scripts", "bad name"]
            .map(String::from)
            .to_vec();
        let found: Vec<String> = m.packages(&dirs).keys().map(|n| n.to_string()).collect();
        assert_eq!(found, ["doom", "nvim", "term"]);
    }

    #[test]
    fn a_source_below_a_top_level_dir_doesnt_hide_it() {
        let mut declared = BTreeMap::new();
        declared.insert(
            name("nvim-lua"),
            PackageSpec {
                source: Some(RelPath::new("nvim/lua").unwrap()),
                ..PackageSpec::implicit(&name("nvim-lua"))
            },
        );
        let m = Manifest::new(vec![], declared, BTreeMap::new()).unwrap();
        let found: Vec<String> = m
            .packages(&["nvim".to_owned()])
            .keys()
            .map(|n| n.to_string())
            .collect();
        assert_eq!(found, ["nvim", "nvim-lua"]);
    }

    #[test]
    fn a_declared_name_wins_over_a_directory_of_the_same_name() {
        let lua = RelPath::new("nvim/lua").unwrap();
        let declared = BTreeMap::from([(
            name("nvim"),
            PackageSpec {
                source: Some(lua.clone()),
                ..PackageSpec::implicit(&name("nvim"))
            },
        )]);
        let m = Manifest::new(vec![], declared, BTreeMap::new()).unwrap();
        let all = m.packages(&["nvim".to_owned()]);
        assert_eq!(all.len(), 1);
        assert_eq!(all[&name("nvim")].source, Some(lua));
    }

    #[test]
    fn git_internals_and_the_manifest_cant_be_named() {
        let root = |files: &[&str]| PackageSpec {
            source: None,
            files: Some(files.iter().map(|f| RelPath::new(f).unwrap()).collect()),
            target: Target::home(),
            ignore: vec![],
            os: vec![],
        };
        let in_dir = |source: &str| PackageSpec {
            source: Some(RelPath::new(source).unwrap()),
            ..PackageSpec::implicit(&name("x"))
        };
        for spec in [
            root(&[".git"]),
            root(&[".zshrc", ".git/hooks"]),
            root(&["homr.toml"]),
            in_dir(".git"),
            in_dir("zsh/.git"),
            in_dir("a/.DS_Store"),
            // Any case: on a case-insensitive disk these open the real thing.
            root(&[".GIT"]),
            root(&["Homr.toml"]),
            in_dir("zsh/.Git"),
        ] {
            let declared = BTreeMap::from([(name("x"), spec.clone())]);
            let err = Manifest::new(vec![], declared, BTreeMap::new());
            assert!(err.is_err(), "{spec:?} accepted");
        }
        let fine = BTreeMap::from([(name("zsh"), root(&[".zshrc", ".gitconfig"]))]);
        assert!(Manifest::new(vec![], fine, BTreeMap::new()).is_ok());
    }

    #[test]
    fn files_and_ignore_cant_contradict_each_other() {
        let spec = |files: &[&str]| PackageSpec {
            source: None,
            files: Some(files.iter().map(|f| RelPath::new(f).unwrap()).collect()),
            target: Target::home(),
            ignore: vec![Glob::new("*.bak").unwrap()],
            os: vec![],
        };
        for files in [&["a.bak"][..], &["dir.bak/a"], &[".zshrc", "x/old.bak"]] {
            let declared = BTreeMap::from([(name("x"), spec(files))]);
            let err = Manifest::new(vec![], declared, BTreeMap::new()).unwrap_err();
            assert!(err.0.contains("ignore"), "{err}");
        }
        let fine = BTreeMap::from([(name("x"), spec(&[".zshrc", "a.conf"]))]);
        assert!(Manifest::new(vec![], fine, BTreeMap::new()).is_ok());
    }

    #[test]
    fn root_packages_need_files() {
        let mut declared = BTreeMap::new();
        declared.insert(
            name("zsh"),
            PackageSpec {
                source: None,
                files: None,
                target: Target::home(),
                ignore: vec![],
                os: vec![],
            },
        );
        assert!(Manifest::new(vec![], declared, BTreeMap::new()).is_err());
    }

    #[test]
    fn ignores_defaults_and_globs() {
        let spec = PackageSpec {
            ignore: vec![Glob::new("*.bak").unwrap()],
            ..PackageSpec::implicit(&name("kitty"))
        };
        assert!(spec.ignores(".DS_Store"));
        assert!(spec.ignores(".git"));
        assert!(spec.ignores(".GIT"));
        assert!(spec.ignores("kitty.conf.bak"));
        assert!(!spec.ignores("kitty.conf"));
    }

    #[test]
    fn os_limits() {
        let mut spec = PackageSpec::implicit(&name("hypr"));
        assert!(spec.is_for(Os::MacOs));
        spec.os = vec![Os::Linux];
        assert!(spec.is_for(Os::Linux));
        assert!(!spec.is_for(Os::MacOs));
        assert!(!spec.is_for(Os::Other));
    }

    #[test]
    fn directories_passed_over_are_reported() {
        let mut declared = BTreeMap::new();
        declared.insert(
            name("nvim"),
            PackageSpec {
                source: Some(RelPath::new("nvim/lua").unwrap()),
                ..PackageSpec::implicit(&name("nvim"))
            },
        );
        declared.insert(
            name("term"),
            PackageSpec {
                source: Some(RelPath::new("kitty").unwrap()),
                ..PackageSpec::implicit(&name("term"))
            },
        );
        let m =
            Manifest::new(vec![Glob::new("*.bak").unwrap()], declared, BTreeMap::new()).unwrap();
        let dirs: Vec<String> = ["nvim", "kitty", "bad name", ".github", "old.bak", "zsh"]
            .map(String::from)
            .into();
        let warnings = m.skipped_dirs(&dirs);
        assert!(
            matches!(&warnings[..], [
                Warning::Shadowed { dir: a, by },
                Warning::InvalidName { dir: b, .. },
            ] if a == "nvim" && by.as_str() == "nvim" && b == "bad name"),
            "{warnings:?}"
        );
    }
}

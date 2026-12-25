use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use homr_kernel::{PackageName, ProfileName, RelPath, text};

use crate::domain::{
    Absence, ApplyRequest, ConflictPolicy, Entry, LinkReport, LinkRequest, Located, Manifest, Os,
    Outcome, Overview, PackageFiles, PackageSpec, PackageStatus, PackagesError, PlanContext,
    Selection, Skipped, UnlinkReport, UnlinkRequest, Warning, deleted_files, file_states, locate,
    plan_link, plan_unlink,
};
use crate::port::inbound::{BrowsePackages, LinkPackages};
use crate::port::outbound::{PackageSource, SelectionStore, TargetFs};

/// Application service: implements [`BrowsePackages`] and [`LinkPackages`]
/// with a [`PackageSource`], a [`TargetFs`] and a [`SelectionStore`]. Each
/// call reads the repository and the targets afresh; what may be linked,
/// and how, is the domain's to decide.
pub struct PackagesService {
    source: Arc<dyn PackageSource>,
    fs: Arc<dyn TargetFs>,
    store: Arc<dyn SelectionStore>,
    os: Os,
}

impl fmt::Debug for PackagesService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PackagesService")
            .field("os", &self.os)
            .finish_non_exhaustive()
    }
}

/// The repository as one call sees it.
struct Loaded {
    ctx: PlanContext,
    top_dirs: Vec<String>,
    manifest: Manifest,
    specs: BTreeMap<PackageName, PackageSpec>,
    warnings: Vec<Warning>,
}

impl Loaded {
    fn spec(&self, name: &PackageName) -> Result<&PackageSpec, PackagesError> {
        self.specs
            .get(name)
            .ok_or_else(|| PackagesError::UnknownPackage(name.clone()))
    }
}

impl PackagesService {
    /// `os` is the system homr runs on: packages for others are left out.
    pub fn new(
        source: Arc<dyn PackageSource>,
        fs: Arc<dyn TargetFs>,
        store: Arc<dyn SelectionStore>,
        os: Os,
    ) -> Self {
        Self {
            source,
            fs,
            store,
            os,
        }
    }

    /// Read the manifest and the repository's top level, and check that
    /// every name the manifest writes is in the repository as written.
    fn load(&self) -> Result<Loaded, PackagesError> {
        let ctx = self.fs.context()?;
        let manifest = self.source.manifest()?;
        let top_dirs: Vec<String> = self
            .source
            .entries(None)?
            .into_iter()
            .filter(|e| e.is_dir)
            .map(|e| e.name)
            .collect();
        self.check_case(&manifest)?;
        Ok(Loaded {
            ctx,
            specs: manifest.packages(&top_dirs),
            warnings: manifest.skipped_dirs(&top_dirs),
            manifest,
            top_dirs,
        })
    }

    /// Issue #7: each declared `source`, and each `files` entry below it,
    /// must match the repository's names exactly. One that is there only in
    /// another case is refused, naming the real one. One that isn't there
    /// at all is in the overview's and each report's `skipped`.
    fn check_case(&self, manifest: &Manifest) -> Result<(), PackagesError> {
        // Each directory is read once, however many entries sit in it.
        let mut listed: HashMap<Option<RelPath>, Vec<Entry>> = HashMap::new();
        let mut list = |dir: Option<&RelPath>| -> Result<Vec<Entry>, PackagesError> {
            if let Some(entries) = listed.get(&dir.cloned()) {
                return Ok(entries.clone());
            }
            let entries = self.source.entries(dir)?;
            listed.insert(dir.cloned(), entries.clone());
            Ok(entries)
        };
        for (name, spec) in manifest.declared() {
            let mut paths: Vec<(&'static str, RelPath)> = Vec::new();
            if let Some(source) = &spec.source {
                paths.push(("source", source.clone()));
            }
            for file in spec.files.iter().flatten() {
                let full = match &spec.source {
                    Some(source) => source.join(file)?,
                    None => file.clone(),
                };
                paths.push(("file", full));
            }
            for (what, path) in paths {
                if let Located::OtherCase(real) = locate(&path, &mut list)? {
                    return Err(PackagesError::WrongCase {
                        package: name.clone(),
                        what,
                        written: path.display(),
                        real: text::plain(&real),
                    });
                }
            }
        }
        Ok(())
    }

    /// A package's files, and what its source holds that homr won't link.
    fn package(
        &self,
        loaded: &Loaded,
        name: &PackageName,
    ) -> Result<(PackageFiles, Vec<Skipped>), PackagesError> {
        let spec = loaded.spec(name)?;
        let listing = self.source.files(spec)?;
        let files = PackageFiles::new(name.clone(), spec, &loaded.ctx, listing.files);
        Ok((files, listing.skipped))
    }

    /// A package's files; what its source holds that homr won't link goes
    /// to `skipped`, under its name.
    fn listed(
        &self,
        name: &PackageName,
        spec: &PackageSpec,
        skipped: &mut Vec<(PackageName, Skipped)>,
    ) -> Result<Vec<RelPath>, PackagesError> {
        let listing = self.source.files(spec)?;
        skipped.extend(listing.skipped.into_iter().map(|s| (name.clone(), s)));
        Ok(listing.files)
    }

    /// The names a profile, or else the selection, asks for; those this
    /// system or this repository can't have are left out with a warning.
    fn wanted(
        &self,
        loaded: &Loaded,
        selection: &Selection,
        profile: Option<&ProfileName>,
        warnings: &mut Vec<Warning>,
    ) -> Result<BTreeSet<PackageName>, PackagesError> {
        let names = match profile {
            Some(profile) => {
                let names = loaded
                    .manifest
                    .profiles()
                    .get(profile)
                    .ok_or_else(|| PackagesError::UnknownProfile(profile.clone()))?;
                if let Some(missing) = names.iter().find(|n| !loaded.specs.contains_key(*n)) {
                    return Err(PackagesError::ProfileNamesUnknownPackage {
                        profile: profile.clone(),
                        package: missing.clone(),
                    });
                }
                names.clone()
            }
            None => selection.active.clone(),
        };
        let mut wanted = BTreeSet::new();
        for name in names {
            match loaded.specs.get(&name) {
                None => warnings.push(Warning::Gone {
                    absence: loaded.manifest.absence(&name, &loaded.top_dirs),
                    package: name,
                }),
                Some(spec) if !spec.is_for(self.os) => warnings.push(Warning::OtherOs {
                    package: name,
                    only: spec.os_list(),
                }),
                Some(_) => {
                    wanted.insert(name);
                }
            }
        }
        Ok(wanted)
    }

    /// Plan linking `names`, and carry it out unless it is a dry run or has
    /// conflicts. `select` is called on the selection once every step is
    /// made, and the result saved. The report says what was left out.
    fn link_names(
        &self,
        loaded: &Loaded,
        names: &BTreeSet<PackageName>,
        policy: ConflictPolicy,
        dry_run: bool,
        select: impl FnOnce(&mut Selection),
        warnings: Vec<Warning>,
    ) -> Result<LinkReport, PackagesError> {
        let mut packages = Vec::new();
        let mut skipped = Vec::new();
        for name in names {
            let (files, left_out) = self.package(loaded, name)?;
            packages.push(files);
            skipped.extend(left_out.into_iter().map(|s| (name.clone(), s)));
        }
        let plan = plan_link(&packages, &loaded.ctx, policy, |p| self.fs.observe(p));
        let report = |plan, outcome| LinkReport {
            plan,
            outcome,
            skipped,
            warnings,
        };
        if dry_run {
            return Ok(report(plan, Outcome::DryRun));
        }
        let Ok(ready) = plan.clone().ready() else {
            return Ok(report(plan, Outcome::Refused));
        };
        // A state store that would refuse stops the command before any
        // change, not after.
        self.store.load()?;
        self.store.prepare()?;
        self.fs.apply(&ready)?;
        let mut select = Some(select);
        self.store.update(&mut |s| {
            if let Some(select) = select.take() {
                select(s);
            }
        })?;
        Ok(report(plan, Outcome::Applied))
    }
}

impl BrowsePackages for PackagesService {
    fn overview(&self, only: &[PackageName]) -> Result<Overview, PackagesError> {
        let loaded = self.load()?;
        let selection = self.store.load()?;
        let names: Vec<PackageName> = if only.is_empty() {
            loaded.specs.keys().cloned().collect()
        } else {
            for name in only {
                loaded.spec(name)?;
            }
            only.to_vec()
        };
        let mut packages = Vec::new();
        for name in names {
            let spec = loaded.spec(&name)?;
            let (files, skipped) = self.package(&loaded, &name)?;
            let states = file_states(&[files], &loaded.ctx, |p| self.fs.observe(p));
            packages.push(PackageStatus {
                active: selection.is_active(&name),
                for_this_os: spec.is_for(self.os),
                target: spec.target.clone(),
                files: states.into_iter().map(|(p, s)| (p.rel, s)).collect(),
                skipped,
                name,
            });
        }
        Ok(Overview {
            packages,
            warnings: loaded.warnings,
        })
    }

    fn profiles(&self) -> Result<BTreeMap<ProfileName, BTreeSet<PackageName>>, PackagesError> {
        Ok(self.source.manifest()?.profiles().clone())
    }
}

impl LinkPackages for PackagesService {
    fn link(&self, request: &LinkRequest) -> Result<LinkReport, PackagesError> {
        let loaded = self.load()?;
        for name in &request.packages {
            let spec = loaded.spec(name)?;
            if !spec.is_for(self.os) {
                return Err(PackagesError::NotForThisOs {
                    package: name.clone(),
                    only: spec.os_list(),
                    os: self.os,
                });
            }
        }
        let names: BTreeSet<PackageName> = request.packages.iter().cloned().collect();
        self.link_names(
            &loaded,
            &names,
            request.policy,
            request.dry_run,
            |s| s.active.extend(names.iter().cloned()),
            loaded.warnings.clone(),
        )
    }

    fn unlink(&self, request: &UnlinkRequest) -> Result<UnlinkReport, PackagesError> {
        let loaded = self.load()?;
        let mut warnings = loaded.warnings.clone();
        let selection = self.store.load()?;
        // Each package once, however often it was named.
        let names: BTreeSet<PackageName> = request.packages.iter().cloned().collect();
        let mut packages = Vec::new();
        let mut skipped = Vec::new();
        // Names only a scan gave: their links are reported if removed, not
        // if left (a scan finds links of every kind).
        let mut scanned = BTreeSet::new();
        for name in &names {
            // A selected package that is no package now is looked for as an
            // undeclared package: where it goes, with what its folder holds
            // if it is still there. Its declaration, if it had one, is gone.
            let implicit;
            let mut absence = None;
            let (spec, files) = match loaded.specs.get(name) {
                Some(spec) => (spec, self.listed(name, spec, &mut skipped)?),
                None if selection.is_active(name) => {
                    implicit = PackageSpec::implicit(name);
                    let why = loaded.manifest.absence(name, &loaded.top_dirs);
                    // A declared package with the same folder and target
                    // owns the links there now: leave them, and only drop
                    // the name. Any of them, not only the first claimer:
                    // several packages may share a source.
                    let owner = loaded.manifest.declared().iter().find(|(_, theirs)| {
                        theirs.source == implicit.source && theirs.target == implicit.target
                    });
                    if let Some((by, _)) = owner {
                        warnings.push(Warning::TakenOver {
                            package: name.clone(),
                            by: by.clone(),
                        });
                        continue;
                    }
                    let files = match why {
                        Absence::Missing => Vec::new(),
                        _ => self.listed(name, &implicit, &mut skipped)?,
                    };
                    absence = Some(why);
                    (&implicit, files)
                }
                None => return Err(PackagesError::UnknownPackage(name.clone())),
            };
            let found = PackageFiles::new(name.clone(), spec, &loaded.ctx, files.clone());
            let dir = found.target_root().to_string_lossy().into_owned();
            if let Some(absence) = absence {
                warnings.push(Warning::GoneUnlinked {
                    package: name.clone(),
                    dir: dir.clone(),
                    absence,
                });
            }
            let scan = self.fs.links_below(found.target_root())?;
            if !scan.complete {
                warnings.push(Warning::ScanIncomplete { dir });
            }
            let links: Vec<_> = scan
                .links
                .into_iter()
                .map(|path| {
                    let observed = self.fs.observe(&path);
                    (path, observed)
                })
                .collect();
            let deleted = deleted_files(&found, &links);
            scanned.extend(deleted.iter().map(|rel| (name.clone(), rel.clone())));
            let mut files = files;
            files.extend(deleted);
            packages.push(PackageFiles::new(name.clone(), spec, &loaded.ctx, files));
        }
        let mut plan = plan_unlink(&packages, &loaded.ctx, |p| self.fs.observe(p));
        plan.left
            .retain(|(p, _)| !scanned.contains(&(p.package.clone(), p.rel.clone())));
        let report = |plan, outcome| UnlinkReport {
            plan,
            outcome,
            skipped,
            warnings,
        };
        if request.dry_run {
            return Ok(report(plan, Outcome::DryRun));
        }
        self.store.prepare()?;
        self.fs.remove(&plan.remove)?;
        self.store.update(&mut |s| {
            for name in &names {
                s.active.remove(name);
            }
        })?;
        Ok(report(plan, Outcome::Applied))
    }

    fn apply(&self, request: &ApplyRequest) -> Result<LinkReport, PackagesError> {
        let loaded = self.load()?;
        let mut warnings = loaded.warnings.clone();
        let selection = self.store.load()?;
        let names = self.wanted(&loaded, &selection, request.profile.as_ref(), &mut warnings)?;
        let profile = request.profile.clone();
        self.link_names(
            &loaded,
            &names,
            request.policy,
            request.dry_run,
            |s| {
                if let Some(profile) = profile {
                    s.active = names.clone();
                    s.profile = Some(profile);
                }
            },
            warnings,
        )
    }
}

#[cfg(test)]
mod tests;

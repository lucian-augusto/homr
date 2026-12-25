use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use homr_kernel::{PackageName, ProfileName, RelPath, text};

use crate::domain::{
    ApplyRequest, ConflictPolicy, LinkPlan, LinkReport, LinkRequest, Located, Manifest, Os,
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
        })
    }

    /// Issue #7: each declared `source`, and each `files` entry below it,
    /// must match the repository's names exactly. One that is there only in
    /// another case is refused, naming the real one. One that isn't there
    /// at all shows up later, as skipped.
    fn check_case(&self, manifest: &Manifest) -> Result<(), PackagesError> {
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
                if let Located::OtherCase(real) = locate(&path, |dir| self.source.entries(dir))? {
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
                None => warnings.push(Warning::Gone(name)),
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
    /// made, and the result saved.
    fn link_names(
        &self,
        loaded: &Loaded,
        names: &BTreeSet<PackageName>,
        policy: ConflictPolicy,
        dry_run: bool,
        select: impl FnOnce(&mut Selection),
    ) -> Result<(LinkPlan, Outcome), PackagesError> {
        let packages = names
            .iter()
            .map(|name| self.package(loaded, name).map(|(files, _)| files))
            .collect::<Result<Vec<_>, _>>()?;
        let plan = plan_link(&packages, &loaded.ctx, policy, |p| self.fs.observe(p));
        if dry_run {
            return Ok((plan, Outcome::DryRun));
        }
        let Ok(ready) = plan.clone().ready() else {
            return Ok((plan, Outcome::Refused));
        };
        let mut selection = self.store.load()?;
        self.fs.apply(&ready)?;
        select(&mut selection);
        self.store.save(&selection)?;
        Ok((plan, Outcome::Applied))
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
        let (plan, outcome) =
            self.link_names(&loaded, &names, request.policy, request.dry_run, |s| {
                s.active.extend(names.iter().cloned());
            })?;
        Ok(LinkReport {
            plan,
            outcome,
            warnings: loaded.warnings,
        })
    }

    fn unlink(&self, request: &UnlinkRequest) -> Result<UnlinkReport, PackagesError> {
        let loaded = self.load()?;
        let mut warnings = loaded.warnings.clone();
        let mut packages = Vec::new();
        // Names only a scan gave: their links are reported if removed, not
        // if left (a scan finds links of every kind).
        let mut scanned = BTreeSet::new();
        for name in &request.packages {
            let spec = loaded.spec(name)?;
            let listing = self.source.files(spec)?;
            let found = PackageFiles::new(name.clone(), spec, &loaded.ctx, listing.files.clone());
            let scan = self.fs.links_below(found.target_root())?;
            if !scan.complete {
                warnings.push(Warning::ScanIncomplete {
                    dir: found.target_root().to_string_lossy().into_owned(),
                });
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
            let mut files = listing.files;
            files.extend(deleted);
            packages.push(PackageFiles::new(name.clone(), spec, &loaded.ctx, files));
        }
        let mut plan = plan_unlink(&packages, &loaded.ctx, |p| self.fs.observe(p));
        plan.left
            .retain(|(p, _)| !scanned.contains(&(p.package.clone(), p.rel.clone())));
        if request.dry_run {
            return Ok(UnlinkReport {
                plan,
                outcome: Outcome::DryRun,
                warnings,
            });
        }
        let mut selection = self.store.load()?;
        self.fs.remove(&plan.remove)?;
        for name in &request.packages {
            selection.active.remove(name);
        }
        self.store.save(&selection)?;
        Ok(UnlinkReport {
            plan,
            outcome: Outcome::Applied,
            warnings,
        })
    }

    fn apply(&self, request: &ApplyRequest) -> Result<LinkReport, PackagesError> {
        let loaded = self.load()?;
        let mut warnings = loaded.warnings.clone();
        let selection = self.store.load()?;
        let names = self.wanted(&loaded, &selection, request.profile.as_ref(), &mut warnings)?;
        let profile = request.profile.clone();
        let (plan, outcome) =
            self.link_names(&loaded, &names, request.policy, request.dry_run, |s| {
                if let Some(profile) = profile {
                    s.active = names.clone();
                    s.profile = Some(profile);
                }
            })?;
        Ok(LinkReport {
            plan,
            outcome,
            warnings,
        })
    }
}

#[cfg(test)]
mod tests;

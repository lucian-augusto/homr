//! `link`, `unlink` and `apply`: the commands that change `$HOME`.

use homr_kernel::{PackageName, ProfileName};
use homr_packages::domain::{
    ApplyRequest, Conflict, ConflictPolicy, LinkReport, LinkRequest, Outcome, Skipped, Step,
    UnlinkReport, UnlinkRequest,
};

use super::Io;
use crate::bootstrap::Services;
use crate::output::count;
use crate::{EXIT_FAILED, EXIT_OK};

pub fn link(
    services: &Services,
    packages: &[PackageName],
    policy: ConflictPolicy,
    dry_run: bool,
    io: &mut Io,
) -> anyhow::Result<u8> {
    let report = services.link.link(&LinkRequest {
        packages: packages.to_vec(),
        policy,
        dry_run,
    })?;
    link_report(&report, policy, io)
}

pub fn apply(
    services: &Services,
    profile: Option<ProfileName>,
    policy: ConflictPolicy,
    dry_run: bool,
    io: &mut Io,
) -> anyhow::Result<u8> {
    let report = services.link.apply(&ApplyRequest {
        profile,
        policy,
        dry_run,
    })?;
    link_report(&report, policy, io)
}

/// What a link plan did, or would do, or why it didn't.
fn link_report(report: &LinkReport, policy: ConflictPolicy, io: &mut Io) -> anyhow::Result<u8> {
    let plan = &report.plan;
    let conflicts = plan.conflicts();
    let changes: Vec<&Step> = plan.steps().iter().filter(|s| s.changes()).collect();
    let already = plan.steps().len() - changes.len();
    let dry_run = report.outcome == Outcome::DryRun;

    if report.outcome == Outcome::Refused || (dry_run && !conflicts.is_empty()) {
        let head = if dry_run {
            "Would change nothing"
        } else {
            "Nothing changed"
        };
        writeln!(io.out, "{head}: {}.", count(conflicts.len(), "conflict"))?;
        for conflict in conflicts {
            writeln!(io.out, "  {}", describe_conflict(conflict, policy, io))?;
        }
        if conflicts.iter().any(|c| c.kind.resolvable()) {
            writeln!(io.out, "{}", hint(policy))?;
        }
    } else if changes.is_empty() {
        if already == 0 {
            writeln!(io.out, "Nothing to link.")?;
        } else {
            writeln!(
                io.out,
                "Nothing to do: {} already linked.",
                count(already, "file")
            )?;
        }
    } else {
        let head = if dry_run { "Would link" } else { "Linked" };
        writeln!(io.out, "{head} {}:", count(changes.len(), "file"))?;
        for step in &changes {
            let p = step.placement();
            let how = match (step, dry_run) {
                (Step::BackupThenLink(_, observed), false) => {
                    format!(" (moved {} aside first)", observed.describe())
                }
                (Step::BackupThenLink(_, observed), true) => {
                    format!(" (would move {} aside first)", observed.describe())
                }
                (Step::AdoptThenLink(_), false) => {
                    " (adopted: your file replaced the package's copy)".to_owned()
                }
                (Step::AdoptThenLink(_), true) => {
                    " (would adopt: your file would replace the package's copy)".to_owned()
                }
                _ => String::new(),
            };
            writeln!(io.out, "  {}  {}{how}", p.package, io.path(&p.target))?;
        }
        if already > 0 {
            writeln!(io.out, "Already linked: {}.", count(already, "file"))?;
        }
    }
    skipped(&report.skipped, io)?;
    io.warnings(&report.warnings)?;
    Ok(if conflicts.is_empty() {
        EXIT_OK
    } else {
        EXIT_FAILED
    })
}

fn describe_conflict(conflict: &Conflict, policy: ConflictPolicy, io: &Io) -> String {
    let p = &conflict.placement;
    let flag = if !conflict.kind.resolvable() {
        ""
    } else if policy == ConflictPolicy::Adopt {
        "  [--backup]"
    } else {
        "  [--backup or --adopt]"
    };
    format!(
        "{}  {}: {}{flag}",
        p.package,
        io.path(&p.target),
        conflict.kind.describe()
    )
}

fn hint(policy: ConflictPolicy) -> &'static str {
    if policy == ConflictPolicy::Adopt {
        "Those marked can be moved aside with --backup; the others can't be linked as things stand."
    } else {
        "Those marked can be moved aside with --backup, or taken into the repository with \
         --adopt (files only); the others can't be linked as things stand."
    }
}

pub fn unlink(
    services: &Services,
    packages: &[PackageName],
    dry_run: bool,
    io: &mut Io,
) -> anyhow::Result<u8> {
    let report = services.link.unlink(&UnlinkRequest {
        packages: packages.to_vec(),
        dry_run,
    })?;
    unlink_report(&report, io)
}

fn unlink_report(report: &UnlinkReport, io: &mut Io) -> anyhow::Result<u8> {
    let plan = &report.plan;
    if plan.remove.is_empty() {
        writeln!(io.out, "No links to remove.")?;
    } else {
        let head = if report.outcome == Outcome::DryRun {
            "Would remove"
        } else {
            "Removed"
        };
        writeln!(io.out, "{head} {}:", count(plan.remove.len(), "link"))?;
        for removal in &plan.remove {
            let p = &removal.placement;
            writeln!(io.out, "  {}  {}", p.package, io.path(&p.target))?;
        }
    }
    if !plan.left.is_empty() {
        writeln!(io.out, "Left alone, not homr's links:")?;
        for (p, observed) in &plan.left {
            writeln!(
                io.out,
                "  {}  {}: {} is there",
                p.package,
                io.path(&p.target),
                observed.describe()
            )?;
        }
    }
    if !plan.blocked.is_empty() {
        writeln!(io.out, "Not looked at:")?;
        for (p, kind) in &plan.blocked {
            writeln!(
                io.out,
                "  {}  {}: {}",
                p.package,
                io.path(&p.target),
                kind.describe()
            )?;
        }
    }
    skipped(&report.skipped, io)?;
    io.warnings(&report.warnings)?;
    Ok(EXIT_OK)
}

/// What the plan left out of the packages' sources.
fn skipped(skipped: &[(PackageName, Skipped)], io: &mut Io) -> anyhow::Result<()> {
    if skipped.is_empty() {
        return Ok(());
    }
    writeln!(io.out, "Left out:")?;
    for (package, s) in skipped {
        writeln!(
            io.out,
            "  {package}  {}: {}",
            s.display(),
            s.reason.describe()
        )?;
    }
    Ok(())
}

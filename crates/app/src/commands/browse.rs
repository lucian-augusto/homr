//! `list`, `status` and `profiles`: reading, never changing.

use homr_kernel::PackageName;
use homr_packages::domain::{FileState, PackageStatus, Summary};

use super::Io;
use crate::EXIT_OK;
use crate::bootstrap::Services;
use crate::output::count;

/// `homr list`: one line a package.
pub fn list(services: &Services, io: &mut Io) -> anyhow::Result<u8> {
    let overview = services.browse.overview(&[])?;
    if overview.packages.is_empty() {
        writeln!(io.out, "No packages in the repository.")?;
    }
    let width = overview
        .packages
        .iter()
        .map(|p| p.name.as_str().len())
        .max()
        .unwrap_or(0);
    for package in &overview.packages {
        let marker = if package.active { '*' } else { ' ' };
        let mut summary = describe(package.summary());
        if !package.for_this_os {
            summary.push_str(" (not for this system)");
        }
        writeln!(
            io.out,
            "{marker} {:<width$}  {summary:<22}  {}",
            package.name.as_str(),
            package.target.display(),
        )?;
    }
    if overview.packages.iter().any(|p| p.active) {
        writeln!(io.out, "\n* selected on this machine")?;
    }
    io.warnings(&overview.warnings)?;
    Ok(EXIT_OK)
}

fn describe(summary: Summary) -> String {
    match summary {
        Summary::Empty => "no files".into(),
        Summary::Linked => "linked".into(),
        Summary::Partial { linked, total } => format!("{linked} of {total} linked"),
        Summary::NotLinked => "not linked".into(),
        Summary::Conflicts(n) => count(n, "conflict"),
    }
}

/// `homr status [<pkg>…]`: each file of each package.
pub fn status(services: &Services, only: &[PackageName], io: &mut Io) -> anyhow::Result<u8> {
    let overview = services.browse.overview(only)?;
    if overview.packages.is_empty() {
        writeln!(io.out, "No packages in the repository.")?;
    }
    for (i, package) in overview.packages.iter().enumerate() {
        if i > 0 {
            writeln!(io.out)?;
        }
        package_status(package, io)?;
    }
    io.warnings(&overview.warnings)?;
    Ok(EXIT_OK)
}

fn package_status(package: &PackageStatus, io: &mut Io) -> anyhow::Result<()> {
    let mut notes = Vec::new();
    if package.active {
        notes.push("selected");
    }
    if !package.for_this_os {
        notes.push("not for this system");
    }
    let notes = if notes.is_empty() {
        String::new()
    } else {
        format!(" ({})", notes.join(", "))
    };
    writeln!(
        io.out,
        "{} → {}{notes}",
        package.name,
        package.target.display()
    )?;
    if package.files.is_empty() && package.skipped.is_empty() {
        writeln!(io.out, "  no files")?;
    }
    for (rel, state) in &package.files {
        let (word, why) = match state {
            FileState::Linked => ("linked", String::new()),
            FileState::Missing => ("missing", String::new()),
            FileState::Occupied(observed) => {
                ("conflict", format!(": {} is there", observed.describe()))
            }
            FileState::Blocked(kind) => ("blocked", format!(": {}", kind.describe())),
        };
        writeln!(io.out, "  {word:<9} {}{why}", rel.display())?;
    }
    for skipped in &package.skipped {
        writeln!(
            io.out,
            "  {:<9} {}: {}",
            "skipped",
            skipped.display(),
            skipped.reason.describe()
        )?;
    }
    Ok(())
}

/// `homr profiles`: each profile and its packages.
pub fn profiles(services: &Services, io: &mut Io) -> anyhow::Result<u8> {
    let profiles = services.browse.profiles()?;
    if profiles.is_empty() {
        writeln!(io.out, "No profiles in homr.toml.")?;
    }
    for (name, packages) in &profiles {
        let names: Vec<&str> = packages.iter().map(PackageName::as_str).collect();
        writeln!(io.out, "{name}: {}", names.join(", "))?;
    }
    Ok(EXIT_OK)
}

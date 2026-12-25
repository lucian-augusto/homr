//! What a command tells the user without stopping.

use homr_kernel::{PackageName, text};

use super::Absence;

/// Something worth saying that doesn't stop the command. Text from outside
/// homr is kept as found: print it with [`Warning::describe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Warning {
    /// A top-level directory whose name can't be a package's.
    InvalidName { dir: String, reason: String },
    /// A top-level directory that a declared package of the same name, with
    /// another source, keeps from being a package.
    Shadowed { dir: String, by: PackageName },
    /// A package the manifest limits to other systems, left out.
    OtherOs { package: PackageName, only: String },
    /// A package this machine had selected is no package now, for this
    /// reason.
    Gone {
        package: PackageName,
        absence: Absence,
    },
    /// A selected package's folder is now a declared package's source, with
    /// the same target: the links there are that package's. Unlinking the
    /// old name leaves them, and only drops it from the selection (not even
    /// that in a dry run).
    TakenOver {
        package: PackageName,
        by: PackageName,
    },
    /// A selected package that is no package now was unlinked: its links
    /// were looked for only where an undeclared package goes, `dir`.
    GoneUnlinked {
        package: PackageName,
        dir: String,
        absence: Absence,
    },
    /// The scan for links to deleted files stopped at its limits: links
    /// further down weren't looked at.
    ScanIncomplete { dir: String },
}

impl Warning {
    pub fn describe(&self) -> String {
        match self {
            Self::InvalidName { dir, reason } => {
                format!(
                    "{}/ is not a package: {}",
                    text::plain(dir),
                    text::plain(reason)
                )
            }
            Self::Shadowed { dir, by } => format!(
                "{}/ is not a package: the declared package {by} has its name and another source",
                text::plain(dir)
            ),
            Self::OtherOs { package, only } => {
                format!("{package} left out: it is only for {only}")
            }
            Self::Gone { package, absence } => {
                let why = match absence {
                    Absence::Missing => "the repository no longer has it".to_owned(),
                    Absence::Ignored => "homr.toml ignores its folder".to_owned(),
                    Absence::Claimed(by) => format!("its folder is package {by}'s source"),
                };
                format!("{package} was selected here, but {why}: unlink {package} to drop it")
            }
            Self::TakenOver { package, by } => format!(
                "{package} is no package now: its folder and target are package {by}'s, and so \
                 are the links there; unlinking {package} leaves them, and only drops the name \
                 from this machine's selection"
            ),
            Self::GoneUnlinked {
                package,
                dir,
                absence,
            } => {
                let dir = text::plain(dir);
                match absence {
                    Absence::Missing => format!(
                        "{package} is no longer in the repository: its links were looked for in \
                         {dir}, where an undeclared package goes; if homr.toml gave it another \
                         target, links there remain"
                    ),
                    Absence::Ignored => format!(
                        "{package} is no package now: homr.toml ignores its folder; its links \
                         were looked for in {dir}"
                    ),
                    Absence::Claimed(by) => format!(
                        "{package} is no package now: its folder is package {by}'s source; its \
                         links were looked for in {dir}"
                    ),
                }
            }
            Self::ScanIncomplete { dir } => format!(
                "couldn't look everywhere below {} for links to deleted files: \
                 the walk hit its limit",
                text::plain(dir)
            ),
        }
    }
}

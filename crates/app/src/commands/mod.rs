//! One file per command. Each prints what it did to `out`, warnings to
//! `err`, and gives the exit code; an error is returned for `run` to print.

mod browse;
mod link;

use std::io::Write;
use std::path::Path;

use homr_packages::domain::Warning;

use crate::cli::Command;
use crate::config::{self, Env};
use crate::{bootstrap, output};

pub fn run(
    command: &Command,
    repo: Option<&Path>,
    env: &Env,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> anyhow::Result<u8> {
    let repo = config::repo(repo, env)?;
    let services = bootstrap::wire(env, &repo)?;
    let mut io = Io {
        out,
        err,
        home: &services.home,
    };
    match command {
        Command::List => browse::list(&services, &mut io),
        Command::Status { packages } => browse::status(&services, packages, &mut io),
        Command::Profiles => browse::profiles(&services, &mut io),
        Command::Link {
            packages,
            conflicts,
            dry_run,
        } => link::link(&services, packages, conflicts.policy(), dry_run.on, &mut io),
        Command::Unlink { packages, dry_run } => {
            link::unlink(&services, packages, dry_run.on, &mut io)
        }
        Command::Apply {
            profile,
            conflicts,
            dry_run,
        } => link::apply(
            &services,
            profile.clone(),
            conflicts.policy(),
            dry_run.on,
            &mut io,
        ),
    }
}

/// Where a command prints, and `$HOME` for its paths.
struct Io<'a> {
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    home: &'a Path,
}

impl Io<'_> {
    fn path(&self, path: &Path) -> String {
        output::path(path, self.home)
    }

    /// Each warning on its own line, to `err`.
    fn warnings(&mut self, warnings: &[Warning]) -> anyhow::Result<()> {
        for warning in warnings {
            writeln!(self.err, "homr: warning: {}", warning.describe())?;
        }
        Ok(())
    }
}

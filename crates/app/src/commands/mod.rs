//! One file per command. Each prints what it did to `out`, warnings to
//! `err`, and gives the exit code; an error is returned for `run` to print.

mod browse;
mod link;

use std::io::{self, Write};
use std::path::Path;

use homr_kernel::text;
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
        failed: None,
    };
    let code = match command {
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
    }?;
    match io.failed.take() {
        None => {}
        // The reader went away (`homr list | head -1`): stop quietly.
        Some(e) if e.kind() == io::ErrorKind::BrokenPipe => {}
        // The command did what it did; only its report is lost.
        Some(e) => {
            let _ = writeln!(
                io.err,
                "homr: the command finished, but its report couldn't be printed: {}",
                text::plain(&e.to_string())
            );
        }
    }
    Ok(code)
}

/// Where a command prints, and `$HOME` for its paths. Every line goes
/// through `text::plain` here, whatever it holds, so no value reaches the
/// terminal unfiltered by construction. Printing never fails a command:
/// the first write error is kept, and nothing more is written, so a
/// command that changed `$HOME` still reports its own exit code.
pub(crate) struct Io<'a> {
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    home: &'a Path,
    /// The first write that failed, to `out` or `err`.
    pub(crate) failed: Option<io::Error>,
}

/// `say!(io, "…", args)`: one line to `out`, formatted, then filtered.
macro_rules! say {
    ($io:expr, $($arg:tt)*) => {
        $io.line(&format!($($arg)*))
    };
}
pub(crate) use say;

impl Io<'_> {
    fn path(&self, path: &Path) -> String {
        output::path(path, self.home)
    }

    /// One line to `out`, filtered.
    pub(crate) fn line(&mut self, text: &str) {
        let line = text::plain(text);
        self.write(false, &line);
    }

    /// Each warning on its own line, to `err`, filtered.
    fn warnings(&mut self, warnings: &[Warning]) {
        for warning in warnings {
            let line = text::plain(&format!("homr: warning: {}", warning.describe()));
            self.write(true, &line);
        }
    }

    fn write(&mut self, to_err: bool, line: &str) {
        if self.failed.is_some() {
            return;
        }
        let to = if to_err {
            &mut *self.err
        } else {
            &mut *self.out
        };
        if let Err(e) = writeln!(to, "{line}") {
            self.failed = Some(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever a line holds, it is filtered here: the guarantee doesn't
    /// rest on every value having been filtered before.
    #[test]
    fn every_line_is_filtered_here() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut io = Io {
            out: &mut out,
            err: &mut err,
            home: Path::new("/home/u"),
            failed: None,
        };
        say!(io, "a\x1b[2J{}", "b\u{202e}c\nd");
        io.warnings(&[Warning::ScanIncomplete {
            dir: "x\x1by".into(),
        }]);
        assert!(io.failed.is_none());
        assert_eq!(String::from_utf8(out).unwrap(), "a[2Jbcd\n");
        assert!(String::from_utf8(err).unwrap().contains(" xy "));
    }
}

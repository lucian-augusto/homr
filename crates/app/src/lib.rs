//! The `homr` app: homr's own config, the wiring of every feature, the
//! command line and what it prints. A library, so tests drive it whole;
//! the binary only reads the command line and calls [`run`].

pub mod bootstrap;
pub mod cli;
pub mod commands;
pub mod config;
pub mod output;

use std::ffi::OsString;
use std::io::Write;

use clap::Parser;
use clap::error::ErrorKind;

pub use config::Env;

/// Exit codes: done; a failure, or a plan with conflicts (nothing changed);
/// a command line homr can't read.
pub const EXIT_OK: u8 = 0;
pub const EXIT_FAILED: u8 = 1;
pub const EXIT_USAGE: u8 = 2;

/// Run homr with these arguments (the program's name first) in `env`,
/// printing to `out` and `err`; the exit code.
pub fn run<I, T>(args: I, env: &Env, out: &mut dyn Write, err: &mut dyn Write) -> u8
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match cli::Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) => return usage(&e, out, err),
    };
    let Some(command) = cli.command else {
        // The TUI picker comes in Phase 4; until then, the help.
        let _ = write!(out, "{}", cli::help());
        return EXIT_OK;
    };
    match commands::run(&command, cli.repo.as_deref(), env, out, err) {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(err, "homr: error: {}", output::lines(&causes(&e)));
            EXIT_FAILED
        }
    }
}

/// The error and its causes, on one line. A cause the line already holds
/// (an error that shows its source, as `homr.toml: {0}` does) isn't said
/// twice.
fn causes(e: &anyhow::Error) -> String {
    let mut line = String::new();
    for cause in e.chain() {
        let cause = cause.to_string();
        if line.contains(&cause) {
            continue;
        }
        if !line.is_empty() {
            line.push_str(": ");
        }
        line.push_str(&cause);
    }
    line
}

/// A command line clap stopped at: help and version are asked for, the
/// rest is a mistake. clap quotes what was typed, so it is filtered.
fn usage(e: &clap::Error, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let text = output::lines(&e.render().to_string());
    match e.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            let _ = write!(out, "{text}");
            EXIT_OK
        }
        _ => {
            let _ = write!(err, "{text}");
            EXIT_USAGE
        }
    }
}

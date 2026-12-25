use clap::Parser;
use clap::error::ErrorKind;
use homr_packages::domain::ConflictPolicy;

use super::*;

fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(std::iter::once("homr").chain(args.iter().copied()))
}

#[test]
fn the_definition_is_consistent() {
    Cli::command().debug_assert();
}

#[test]
fn link_takes_names_and_one_policy() {
    let cli = parse(&["link", "kitty", "zsh", "--backup", "--repo", "/r"]).unwrap();
    assert_eq!(cli.repo.as_deref(), Some(std::path::Path::new("/r")));
    let Some(Command::Link {
        packages,
        conflicts,
        dry_run,
    }) = cli.command
    else {
        panic!("not link");
    };
    let names: Vec<_> = packages.iter().map(|p| p.as_str()).collect();
    assert_eq!(names, ["kitty", "zsh"]);
    assert_eq!(conflicts.policy(), ConflictPolicy::Backup);
    assert!(!dry_run.on);

    let Some(Command::Apply { conflicts, .. }) = parse(&["apply", "--adopt"]).unwrap().command
    else {
        panic!("not apply");
    };
    assert_eq!(conflicts.policy(), ConflictPolicy::Adopt);
    let Some(Command::Apply { conflicts, .. }) = parse(&["apply"]).unwrap().command else {
        panic!("not apply");
    };
    assert_eq!(conflicts.policy(), ConflictPolicy::Refuse);
}

#[test]
fn mistakes_are_refused() {
    let kind = |args: &[&str]| parse(args).unwrap_err().kind();
    assert_eq!(
        kind(&["link", "zsh", "--backup", "--adopt"]),
        ErrorKind::ArgumentConflict
    );
    assert_eq!(kind(&["link"]), ErrorKind::MissingRequiredArgument);
    assert_eq!(kind(&["unlink"]), ErrorKind::MissingRequiredArgument);
    assert_eq!(kind(&["link", "a/b"]), ErrorKind::ValueValidation);
    assert_eq!(
        kind(&["apply", "--profile", "../x"]),
        ErrorKind::ValueValidation
    );
    assert_eq!(
        kind(&["unlink", "zsh", "--backup"]),
        ErrorKind::UnknownArgument
    );
    assert_eq!(kind(&["lnk"]), ErrorKind::InvalidSubcommand);
}

/// After `--`, a word is a value, never a flag: it reaches the name check
/// (which refuses a leading `-`), rather than being taken for an option.
#[test]
fn after_two_dashes_a_word_is_a_value() {
    let kind = |args: &[&str]| parse(args).unwrap_err().kind();
    assert_eq!(kind(&["link", "-x"]), ErrorKind::UnknownArgument);
    assert_eq!(kind(&["link", "--", "-x"]), ErrorKind::ValueValidation);
    let message = parse(&["link", "--", "-x"]).unwrap_err().to_string();
    assert!(message.contains("starts with '.' or '-'"), "{message}");
}

#[test]
fn no_command_is_allowed() {
    assert!(parse(&[]).unwrap().command.is_none());
}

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

#[test]
fn the_git_commands() {
    assert!(matches!(
        parse(&["init"]).unwrap().command,
        Some(Command::Init)
    ));
    let Some(Command::Clone { url }) = parse(&["clone", "git@github.com:me/d.git"])
        .unwrap()
        .command
    else {
        panic!("not clone");
    };
    assert_eq!(url, "git@github.com:me/d.git");
    assert!(matches!(
        parse(&["remote"]).unwrap().command,
        Some(Command::Remote { url: None })
    ));

    let Some(Command::Push {
        message,
        allow_secret,
    }) = parse(&[
        "update",
        "-m",
        "Tidy",
        "--allow-secret",
        "a/.env",
        "--allow-secret",
        "b",
    ])
    .unwrap()
    .command
    else {
        panic!("not push");
    };
    assert_eq!(message.unwrap().as_str(), "Tidy");
    assert_eq!(allow_secret, ["a/.env", "b"]);
    let Some(Command::Push { message, .. }) = parse(&["push"]).unwrap().command else {
        panic!("not push");
    };
    assert!(message.is_none());

    let kind = |args: &[&str]| parse(args).unwrap_err().kind();
    assert_eq!(kind(&["clone"]), ErrorKind::MissingRequiredArgument);
    assert_eq!(kind(&["push", "-m", ""]), ErrorKind::ValueValidation);
    assert_eq!(kind(&["remote", "a", "b"]), ErrorKind::UnknownArgument);
}

/// A refused URL is homr's to report, redacted: clap would quote it whole.
#[test]
fn a_url_is_taken_as_text() {
    let url = "https://me:secret@example.com/d.git";
    assert!(parse(&["clone", url]).is_ok());
    assert!(parse(&["remote", url]).is_ok());
}

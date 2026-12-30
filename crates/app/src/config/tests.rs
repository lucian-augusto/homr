use std::path::{Path, PathBuf};

use super::*;

fn env(home: &str) -> Env {
    Env {
        home: Some(PathBuf::from(home)),
        config_home: None,
        state_home: None,
        cwd: Some(PathBuf::from("/work")),
        vars: Vec::new(),
    }
}

#[test]
fn folders_follow_xdg_and_fall_back_below_home() {
    let mut e = env("/home/u");
    assert_eq!(
        e.config_file().unwrap(),
        Path::new("/home/u/.config/homr/config.toml")
    );
    assert_eq!(
        e.state_file().unwrap(),
        Path::new("/home/u/.local/state/homr/state.toml")
    );
    e.config_home = Some("/xdg/config".into());
    e.state_home = Some("/xdg/state".into());
    assert_eq!(
        e.config_file().unwrap(),
        Path::new("/xdg/config/homr/config.toml")
    );
    assert_eq!(
        e.state_file().unwrap(),
        Path::new("/xdg/state/homr/state.toml")
    );
    // A relative or empty one is ignored, as the spec says.
    e.config_home = Some("relative".into());
    e.state_home = Some("".into());
    assert_eq!(
        e.config_file().unwrap(),
        Path::new("/home/u/.config/homr/config.toml")
    );
    assert_eq!(
        e.state_file().unwrap(),
        Path::new("/home/u/.local/state/homr/state.toml")
    );
}

#[test]
fn home_must_be_set_and_absolute() {
    let mut e = env("relative");
    assert!(
        e.home()
            .unwrap_err()
            .to_string()
            .contains("not an absolute path")
    );
    e.home = None;
    assert!(e.home().unwrap_err().to_string().contains("isn't set"));
    assert!(e.config_file().is_err());
}

#[test]
fn the_repository_is_the_flag_then_the_config_then_dotfiles() {
    let e = env("/home/u");
    let repo = |text: Option<&str>| Config::parse(text, e.home().unwrap()).map(|c| c.repo);
    assert_eq!(repo(None).unwrap(), Path::new("/home/u/dotfiles"));
    assert_eq!(repo(Some("")).unwrap(), Path::new("/home/u/dotfiles"));
    assert_eq!(
        repo(Some("repo = \"~/code/dots\"")).unwrap(),
        Path::new("/home/u/code/dots")
    );
    assert_eq!(repo(Some("repo = \"~\"")).unwrap(), Path::new("/home/u"));
    // Review of #15, finding 3: `~//` is still below `~`.
    assert_eq!(
        repo(Some("repo = \"~//code/dots\"")).unwrap(),
        Path::new("/home/u/code/dots")
    );
    assert_eq!(
        repo(Some("repo = \"/srv/dots\"")).unwrap(),
        Path::new("/srv/dots")
    );

    // A flag wins; relative to the working directory.
    assert_eq!(
        super::repo(Some(Path::new("/r")), &e).unwrap(),
        Path::new("/r")
    );
    assert_eq!(
        super::repo(Some(Path::new("dots")), &e).unwrap(),
        Path::new("/work/dots")
    );
}

#[test]
fn a_bad_config_is_refused_on_one_line_and_filtered() {
    let e = env("/home/u");
    let message = |text: &str| {
        format!(
            "{:#}",
            Config::parse(Some(text), e.home().unwrap()).unwrap_err()
        )
    };
    for (text, expected) in [
        ("rpeo = \"~/x\"", "line 1, column 1: unknown field"),
        ("repo = \"dots\"", "absolute path or start with ~/"),
        ("repo = 3", "line 1, column 8: invalid type"),
        ("repo = \"\\u001b[2Jx\"", "must be an absolute path"),
    ] {
        let m = message(text);
        assert!(m.contains(expected), "{text:?}: {m}");
        assert!(!m.chars().any(char::is_control), "{text:?}: {m:?}");
    }
}

#[test]
fn the_file_is_read_with_care() {
    let tmp = tempfile::tempdir().unwrap();
    let mut e = env(tmp.path().to_str().unwrap());
    e.config_home = Some(tmp.path().join("cfg"));
    // None: the defaults.
    assert_eq!(Config::load(&e).unwrap().repo, tmp.path().join("dotfiles"));
    std::fs::create_dir_all(tmp.path().join("cfg/homr")).unwrap();
    let file = tmp.path().join("cfg/homr/config.toml");
    std::fs::write(&file, "repo = \"~/d\"").unwrap();
    assert_eq!(Config::load(&e).unwrap().repo, tmp.path().join("d"));
    // Too large, or not UTF-8: refused, and the file named.
    std::fs::write(&file, format!("# {}", "x".repeat(70 * 1024))).unwrap();
    let m = format!("{:#}", Config::load(&e).unwrap_err());
    assert!(
        m.contains("larger than 64 KiB") && m.contains("config.toml"),
        "{m}"
    );
    std::fs::write(&file, b"repo = \"\xff\"").unwrap();
    let m = format!("{:#}", Config::load(&e).unwrap_err());
    assert!(m.contains("isn't UTF-8"), "{m}");
    // Review of #15, finding 4: too large is said as such, even when the
    // limit falls inside a character; a folder isn't blamed on UTF-8.
    let mut big = b"# ".to_vec();
    while big.len() < 64 * 1024 - 1 {
        big.push(b'x');
    }
    big.extend("ééé".as_bytes());
    std::fs::write(&file, &big).unwrap();
    let m = format!("{:#}", Config::load(&e).unwrap_err());
    assert!(
        m.contains("larger than 64 KiB") && !m.contains("UTF-8"),
        "{m}"
    );
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let m = format!("{:#}", Config::load(&e).unwrap_err());
    assert!(m.contains("config.toml") && !m.contains("UTF-8"), "{m}");
    std::fs::remove_dir(&file).unwrap();
    // A mistake names the file.
    std::fs::write(&file, "nope = 1").unwrap();
    let m = format!("{:#}", Config::load(&e).unwrap_err());
    assert!(
        m.contains("config.toml") && m.contains("unknown field"),
        "{m}"
    );
}

use super::*;

#[test]
fn the_usual_remotes_are_accepted() {
    for (url, kind) in [
        ("https://github.com/me/dotfiles.git", RemoteKind::Https),
        (
            "https://user@git.example.com:8443/me/dotfiles",
            RemoteKind::Https,
        ),
        ("https://GitHub.com/me/dotfiles", RemoteKind::Https),
        ("ssh://git@github.com/me/dotfiles.git", RemoteKind::Ssh),
        ("ssh://git@[::1]:2222/srv/dots", RemoteKind::Ssh),
        ("git@github.com:me/dotfiles.git", RemoteKind::Scp),
        ("my-server:dotfiles", RemoteKind::Scp),
        ("file:///srv/git/dotfiles.git", RemoteKind::File),
        ("/srv/git/dotfiles.git", RemoteKind::Local),
        ("/Users/me/My Repos/dots", RemoteKind::Local),
    ] {
        let remote = RemoteUrl::new(url).unwrap_or_else(|e| panic!("{url}: {e}"));
        assert_eq!(remote.kind(), kind, "{url}");
        assert_eq!(remote.as_str(), url);
        assert_eq!(remote.to_string(), url);
    }
}

#[test]
fn what_git_could_be_turned_with_is_refused() {
    for (url, why) in [
        ("", "empty"),
        ("http://github.com/me/dotfiles", "encrypted"),
        ("git://github.com/me/dotfiles", "encrypted"),
        ("ftp://example.com/dots", "homr takes"),
        ("ext::sh -c touch% /tmp/pwned", "transport helper"),
        ("fd::17", "transport helper"),
        ("git+ext::x", "transport helper"),
        // Review of #18, finding 4: git takes a digit first too.
        ("1x::y", "transport helper"),
        ("127.0.0.1::x", "transport helper"),
        ("https::github.com/me/x", "transport helper"),
        ("-uhttps://x", "starts with '-'"),
        ("--upload-pack=touch /tmp/x", "starts with '-'"),
        (
            "ssh://-oProxyCommand=touch%20x/dots",
            "host starts with '-'",
        ),
        ("ssh://-o@host/dots", "user name starts with '-'"),
        ("-oProxyCommand=x:dots", "starts with '-'"),
        ("host:-oProxyCommand=x", "path starts with '-'"),
        ("https://me:ghp_secret@github.com/me/dots", "credentials"),
        ("ssh://me:pw@host/dots", "credentials"),
        ("me:pw@host:dots", "credentials"),
        ("https://github.com/me/dots?access_token=x", "query"),
        ("https://github.com/me/dots#x", "query"),
        ("https://github.com/me/my dots", "space"),
        ("https://github.com", "no repository"),
        ("https:///me/dots", "no host"),
        ("ssh://host:22x/dots", "port"),
        ("ssh://[::1/dots", "unclosed"),
        ("file://relative/dots", "file:///"),
        ("dots", "absolute"),
        ("../dots", "absolute"),
        ("me/dots:x", "absolute"),
        ("host:", "no repository"),
        ("ho st:dots", "space"),
        ("/srv/dots\n", "control"),
        ("https://github.com/me/\u{202e}stod", "invisible"),
        ("ssh://us*r@host/dots", "user name has"),
        ("https://exa$mple.com/dots", "host has"),
    ] {
        let message = RemoteUrl::new(url).unwrap_err().to_string();
        assert!(message.contains(why), "{url:?}: {message}");
        assert!(
            !message.chars().any(char::is_control),
            "{url:?}: {message:?}"
        );
    }
    let long = format!("https://github.com/{}", "a".repeat(2100));
    assert!(
        RemoteUrl::new(&long)
            .unwrap_err()
            .to_string()
            .contains("longer")
    );
}

#[test]
fn the_refused_url_is_shown_filtered() {
    let message = RemoteUrl::new("http://x/\u{1b}[2Jy")
        .unwrap_err()
        .to_string();
    assert!(message.contains("http://x/[2Jy"), "{message}");
}

// --- Review of #18 -------------------------------------------------------------

/// A token built from pieces, so none appears whole in the source.
fn token() -> String {
    ["gh", "p_", &"T".repeat(36)].concat()
}

/// Finding 1: a refused URL never shows its credentials, whatever the
/// reason it is refused for.
#[test]
fn a_refusal_never_shows_the_credentials() {
    let t = token();
    for url in [
        format!("https://me:{t}@github.com/me/dots"),
        format!("http://me:{t}@github.com/me/dots"),
        format!("ssh://me:{t}@host/dots"),
        format!("me:{t}@host:dots"),
        format!("https://github.com/me/dots?access_token={t}"),
        format!("https://github.com/me/dots#{t}"),
        format!("https://{t}@github.com/me/dots"),
        format!("http://{t}@github.com/me/dots"),
        format!("ftp://{t}@example.com/dots"),
    ] {
        let e = RemoteUrl::new(&url).unwrap_err();
        let (shown, debug) = (e.to_string(), format!("{e:?}"));
        assert!(
            !shown.contains(&t) && !debug.contains(&t),
            "{url}: {shown} / {debug}"
        );
    }
}

/// Finding 2: a token as the user name is a credential too.
#[test]
fn a_token_as_the_user_name_is_refused() {
    let pat = ["github", "_pat_", &"b".repeat(82)].concat();
    for user in [token(), pat] {
        for url in [
            format!("https://{user}@github.com/me/dots"),
            format!("ssh://{user}@github.com/me/dots"),
        ] {
            let message = RemoteUrl::new(&url).unwrap_err().to_string();
            assert!(message.contains("credentials"), "{message}");
        }
    }
    // A plain user name is still fine.
    assert!(RemoteUrl::new("https://me@github.com/me/dots").is_ok());
}

/// Finding 5: git reads schemes in lowercase only; homr keeps them so.
#[test]
fn a_scheme_is_kept_in_lowercase() {
    for (url, kept) in [
        ("HTTPS://github.com/me/dots", "https://github.com/me/dots"),
        ("SSH://git@host/Dots", "ssh://git@host/Dots"),
        ("File:///srv/Dots", "file:///srv/Dots"),
    ] {
        assert_eq!(RemoteUrl::new(url).unwrap().as_str(), kept);
    }
}

/// Finding 1, without a token's shape to fall back on: a plain password,
/// in each form, and what follows a `?` or `#`, are redacted themselves.
#[test]
fn a_plain_password_is_redacted_too() {
    for (url, shown) in [
        (
            "https://me:hunter2@github.com/me/dots",
            "https://***@github.com/me/dots",
        ),
        (
            "http://me:hunter2@github.com/me/dots",
            "http://***@github.com/me/dots",
        ),
        ("me:hunter2@host:dots", "***@host:dots"),
        (
            "https://github.com/me/dots?password=hunter2",
            "https://github.com/me/dots***",
        ),
        (
            "https://github.com/me/dots#hunter2",
            "https://github.com/me/dots***",
        ),
    ] {
        let e = RemoteUrl::new(url).unwrap_err();
        let (message, debug) = (e.to_string(), format!("{e:?}"));
        assert!(
            message.contains(&format!("remote {shown} is refused")),
            "{message}"
        );
        assert!(
            !message.contains("hunter2") && !debug.contains("hunter2"),
            "{debug}"
        );
    }
}

/// A token's shape that redaction leaves (in the path) keeps the whole URL
/// out of the message.
#[test]
fn a_token_left_after_redaction_hides_the_url() {
    let t = token();
    for url in [
        format!("https://github.com/{t}/dots"),
        format!("http://github.com/{t}"),
    ] {
        let message = RemoteUrl::new(&url).unwrap_err().to_string();
        assert!(message.contains("(not shown"), "{message}");
        assert!(!message.contains(&t), "{message}");
    }
}

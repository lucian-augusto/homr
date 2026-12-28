use super::*;

#[test]
fn the_usual_remotes_are_accepted() {
    for (url, kind) in [
        ("https://github.com/me/dotfiles.git", RemoteKind::Https),
        (
            "https://user@git.example.com:8443/me/dotfiles",
            RemoteKind::Https,
        ),
        ("HTTPS://github.com/me/dotfiles", RemoteKind::Https),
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

//! Token-shaped strings are built here from pieces, so none appears whole
//! in the source for a scanner (GitHub's own included) to find.

use super::*;

fn of(prefix: &str, body: &str) -> String {
    format!("{prefix}{body}")
}

fn rep(c: char, n: usize) -> String {
    c.to_string().repeat(n)
}

#[test]
fn names_of_keys_and_credential_files() {
    for path in [
        "ssh/.ssh/id_rsa",
        "id_ed25519",
        "ssh/ID_ECDSA",
        "tls/server.pem",
        "x/client.KEY",
        "certs/me.p12",
        ".env",
        "app/.env.local",
        ".env.production",
        ".netrc",
        "git/.git-credentials",
        "pg/.pgpass",
        "gnupg/secring.gpg",
        "gh/hosts.yml",
        "config/gh/hosts.yml",
        "aws/credentials",
        ".aws/credentials",
        ".pypirc",
    ] {
        assert!(scan_name(path).is_some(), "{path}");
    }
}

#[test]
fn names_that_only_look_close() {
    for path in [
        "ssh/.ssh/id_rsa.pub",
        "ssh/config",
        "ssh/known_hosts",
        ".env.example",
        "app/.env.sample",
        ".env.template",
        "environment",
        "kitty/keybindings.conf",
        ".key",
        "hosts.yml",
        "aws/config",
        "credentials",
        "notes/credentials.md",
    ] {
        assert_eq!(scan_name(path), None, "{path}");
    }
}

#[test]
fn shapes_of_keys_and_tokens() {
    let cases = [
        (
            "-----BEGIN OPENSSH PRIVATE KEY-----\nb3Bl\n".to_owned(),
            SecretKind::PrivateKey,
        ),
        (
            "x\n-----BEGIN RSA PRIVATE KEY-----\n".to_owned(),
            SecretKind::PrivateKey,
        ),
        (
            "-----BEGIN ENCRYPTED PRIVATE KEY-----".to_owned(),
            SecretKind::PrivateKey,
        ),
        (
            "-----BEGIN PGP PRIVATE KEY BLOCK-----".to_owned(),
            SecretKind::PrivateKey,
        ),
        (
            format!("token = \"{}\"", of("ghp", &of("_", &rep('a', 36)))),
            SecretKind::GitHubToken,
        ),
        (
            format!("t={}", of("github_pat", &of("_", &rep('b', 82)))),
            SecretKind::GitHubToken,
        ),
        (
            format!("key {}\n", of("AK", &of("IA", &rep('Q', 16)))),
            SecretKind::AwsAccessKey,
        ),
        (
            of("xo", &of("xb-", "1234-5678-abcdef")),
            SecretKind::SlackToken,
        ),
        (
            format!("export K={}", of("sk-", &of("ant-", &rep('c', 40)))),
            SecretKind::AnthropicKey,
        ),
        (
            format!("K={}", of("sk-", &of("proj-", &rep('d', 40)))),
            SecretKind::OpenAiKey,
        ),
        (
            format!("K={}", of("sk-", &rep('e', 48))),
            SecretKind::OpenAiKey,
        ),
    ];
    for (content, kind) in cases {
        assert_eq!(scan_content(content.as_bytes()), Some(kind), "{content:?}");
    }
}

#[test]
fn what_only_looks_close() {
    let cases = [
        "-----BEGIN PUBLIC KEY-----".to_owned(),
        "-----BEGIN CERTIFICATE-----".to_owned(),
        // Only the label counts, not what follows it.
        "-----BEGIN PUBLIC KEY----- (pair of a PRIVATE KEY)".to_owned(),
        // A label is at most 80 bytes: this is prose, not a header.
        format!("-----BEGIN {} PRIVATE KEY-----", rep('x', 100)),
        "ssh-ed25519 AAAAC3Nza me@host".to_owned(),
        of("ghp", &of("_", &rep('a', 20))),
        format!("x{}", of("ghp", &of("_", &rep('a', 36)))),
        of("AK", &of("IA", &rep('Q', 15))),
        of("AK", &of("IA", &rep('Q', 17))),
        "theme = sk-dark-blue-for-the-night-mode".to_owned(),
        of("sk-", &rep('e', 20)),
        "font_size 12\nbackground_opacity 0.9\n".to_owned(),
    ];
    for content in cases {
        assert_eq!(scan_content(content.as_bytes()), None, "{content:?}");
    }
    // Binary content is just bytes.
    assert_eq!(scan_content(&[0, 159, 146, 150, 255]), None);
}

#[test]
fn only_the_first_64_kib_are_looked_at() {
    let token = of("ghp", &of("_", &rep('a', 36)));
    let mut content = vec![b' '; MAX_SCAN - token.len()];
    content.extend(token.as_bytes());
    assert_eq!(
        scan_content(&content),
        Some(SecretKind::GitHubToken),
        "within"
    );
    content.insert(0, b' ');
    assert_eq!(scan_content(&content), None, "one byte past");
}

#[test]
fn allowed_findings_go_through_by_exact_path() {
    let findings = [
        Finding {
            path: "ssh/id_rsa".into(),
            kind: SecretKind::Name("x"),
            commit: None,
        },
        Finding {
            path: "app/.env".into(),
            kind: SecretKind::Name("y"),
            commit: None,
        },
    ];
    let left = unallowed(&findings, &["app/.env", "ssh/id_rsa.pub"]);
    assert_eq!(left, [&findings[0]]);
    assert_eq!(unallowed(&findings, &[]).len(), 2);
}

#[test]
fn a_finding_prints_filtered_and_says_why() {
    let f = Finding {
        path: "a\u{1b}[2J/.env".into(),
        kind: scan_name(".env").unwrap(),
        commit: None,
    };
    assert_eq!(f.display(), "a[2J/.env");
    assert!(f.kind.describe().contains("environment file"));
    for kind in [
        SecretKind::PrivateKey,
        SecretKind::GitHubToken,
        SecretKind::AwsAccessKey,
        SecretKind::SlackToken,
        SecretKind::AnthropicKey,
        SecretKind::OpenAiKey,
    ] {
        assert!(kind.describe().starts_with("it holds"), "{kind:?}");
    }
}

/// Review of #18, finding 3: a key stored on one line (a JSON value with
/// escaped `\n`, a quoted shell or YAML string) is still a private key; a
/// public key on one line isn't.
#[test]
fn a_key_on_one_line_is_found() {
    let body = rep('M', 1600);
    let json = format!(
        "{{\"type\": \"service_account\", \"private_key\": \"-----BEGIN PRIVATE KEY-----\\n{body}\\n-----END PRIVATE KEY-----\\n\"}}"
    );
    assert_eq!(
        scan_content(json.as_bytes()),
        Some(SecretKind::PrivateKey),
        "json"
    );
    let shell =
        format!("KEY='-----BEGIN RSA PRIVATE KEY----- {body} -----END RSA PRIVATE KEY-----'");
    assert_eq!(
        scan_content(shell.as_bytes()),
        Some(SecretKind::PrivateKey),
        "shell"
    );
    let public =
        format!("\"key\": \"-----BEGIN PUBLIC KEY-----\\n{body}\\n-----END PUBLIC KEY-----\"");
    assert_eq!(scan_content(public.as_bytes()), None, "public");
}

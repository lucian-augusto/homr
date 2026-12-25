# Security policy

`homr` writes into your home directory, links files from a git repository that may come from
elsewhere, and pushes that repository to a remote that is often public, so we take security reports
seriously.

## Reporting a vulnerability

Please **do not open a public issue**. Report it privately with GitHub's
[private vulnerability reporting](https://github.com/lucian-augusto/homr/security/advisories/new)
(*Security* tab → *Report a vulnerability*).

Include what you found, how to reproduce it and what an attacker could do with it. We aim to reply
within a week. Once a fix is released, the advisory is published with credit to you, unless you'd
rather stay anonymous.

## Supported versions

`homr` has no releases yet. Fixes go to `main`.

## Scope

Examples of what we want to hear about ([threat model](docs/ARCHITECTURE.md#7-security-design)):

- a repository (its manifest, file names or links) making homr write, link or delete outside `$HOME`,
  or overwrite or delete a file it didn't create
- homr running a program from a repository without the user asking for it
- git being pointed at another repository, remote or configuration than the user's
- a secret reaching a remote despite the scan before `homr push`
- text from a repository, git or a remote changing what the terminal shows or does

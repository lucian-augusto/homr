# homr — implementation roadmap

Every phase ends with: `cargo build`, `cargo test`, `cargo clippy --all-targets -- -D warnings` and
`cargo fmt --check` clean, plus something runnable. One pull request per numbered step.

## Before Phase 0 — decisions
- [x] the application's name: **homr** (binary `homr`; crates `homr-*`; `~/.config/homr/`,
      `$XDG_STATE_HOME/homr/`; manifest `homr.toml`). Free on crates.io and Homebrew; `dfm` was
      taken by another dotfiles manager, `dottr` sounds like the existing `dotter`
- [x] create the GitHub repository (public); rulesets on `main` copied from revu: pull requests
      with one approval, no force-push or deletion, and the `ci` check required
- [x] licence: MIT OR Apache-2.0, as revu

## Phase 0 — Foundation ✅
One pull request: the `ci` check is required on `main`, so CI arrives with the first code.
1. [x] Cargo workspace (`crates/`, `crates/shared/`), shared lints (`unsafe_code = forbid`, clippy
       `all`), MSRV 1.88, `deny.toml` (advisories, licences, crates.io only; bans on TLS stacks,
       `reqwest` and `git2`: the tool makes no network calls of its own). Each phase adds its crates
       to the workspace.
2. [x] `kernel`: `PackageName`, `ProfileName`, `RelPath`, `text::plain` (+ tests, hostile inputs)
3. [x] CI as revu's: fmt, clippy, test (Linux per PR, macOS on `main`; offline, behind a dead proxy),
       doc, MSRV, cargo-deny, actions pinned by SHA, a summing `ci` job; Dependabot (cargo and
       actions, a week's cooldown)
4. [x] `docs/ARCHITECTURE.md`, this roadmap, `SECURITY.md`, `README.md`

- **Demo:** `cargo test` runs the kernel's tests; CI green.

## Phase 1 — Packages and linking (the stow part)
1. [x] `packages` domain: `Manifest` (implicit and declared packages, `source`/`files`/`target`/
       `ignore`/`os`, profiles), `Target` (inside `$HOME` only), `Glob`
2. [x] the planner: `plan_link` (link / already linked / conflict; `--backup`, `--adopt`; blocked
       parents; two packages on one target), `ReadyPlan`, `plan_unlink`, `PackageStatus`
3. [x] ports `BrowsePackages`, `LinkPackages` (in); `PackageSource`, `TargetFs`, `SelectionStore`
       (out); `PackagesService` against in-memory fakes; names in the manifest match exactly (#7);
       `unlink` finds the links of deleted files by scanning the targets (#9; recorded links: #10)
4. [x] `fs` adapter: reading `homr.toml` (64 KiB cap, unknown keys refused), walking without following
       links (100,000 files, depth 64), `Observed` per path (hops one part at a time, unreadable
       reported), `symlink(2)` and renames with no overwrite, backups next to the target, adoption
       (rename, copy + remove across file systems), state file (0700 folder, locked)
5. [x] app: config (`~/.config/<name>/config.toml`: where the repository is), composition root, CLI
       (`list`, `status`, `link`, `unlink`, `apply`, `profiles`; `--dry-run`, `--backup`, `--adopt`,
       `--repo`), output filtered through `text::plain`
6. [x] app tests: the binary against a temporary `$HOME` and repository (exit codes, stdout and stderr, a closed pipe, the demo below)

Decisions:
- One link per file, never per directory (no stow folding).
- Absolute links to the repository's canonical path; a relative link that leads to the same file
  (stow's, or `ln -s` by hand) counts as linked, so an existing setup is picked up as it is.
- Any conflict stops the whole command before a change; every conflict is listed at once.
- The selection (active packages, profile) lives per machine in `$XDG_STATE_HOME`, never in the repo.
- macOS and Linux only.

- **Demo:** on a machine linked by hand (`ln -sv ~/dotfiles/.zshrc ~/.zshrc`), `homr status` shows
  `zsh` linked; `homr link kitty --backup` moves the old config aside and links the repo's.

## Phase 2 — Git sync
1. [x] `sync` domain: `RemoteUrl` (https, ssh, scp-like, local; no `http://`, `git://`, `::`
       transports or credentials in the URL), `CommitMessage`, `RepoStatus`, the secret scanner
       (names and content)
2. [x] ports `SyncRepository` (in), `GitRepository` (out); `SyncService` against fakes
3. [ ] `git_cli` adapter: one place that builds every command (`-C`, `--end-of-options`,
       `-c protocol.ext.allow=never`, `GIT_*` scrubbed but for an allowlist, message on stdin, output
       captured and filtered); tested against real git and a local bare repository
4. [ ] CLI: `init` (repository + starter manifest), `clone <url>`, `remote [<url>]`, `status` (adds
       the repository's state), `push [-m] [--allow-secret <path>]` (alias `update`)
5. [ ] `refresh` (alias `pull`): note active packages' files → fetch and fast-forward → link what's new
       → remove links of files the pull deleted. The one place `sync` and `packages` meet, in `app`.

Decisions:
- The user's own `git`: SSH agent, credential helpers, signing and `~/.gitconfig` keep working.
- Pull is fast-forward only; a diverged history is reported, with what to do, never merged for you.
- No submodules.
- Push stages everything (`git add --all`), after the secret scan; a finding stops it.

- **Demo:** on a new machine, `homr clone git@github.com:me/dotfiles && homr apply --profile mac`;
  edit a file, `homr push -m "kitty: font"`; on the other machine, `homr refresh`.

## Phase 3 — Profiles and selection, complete
1. [ ] `apply --profile <name>` switches profile: links the new set, unlinks packages the old one had
       and the new one hasn't (one plan; conflicts stop all of it)
2. [ ] packages for another OS are skipped by profiles, refused by `link`, shown in `list`
3. [ ] `profile save <name>`: write the current selection into the manifest, keeping its comments
       and layout (`toml_edit`)
4. [ ] `status` reports active packages that left the repository, and `forget <pkg>` drops them
5. [ ] `add <path> --to <pkg>`: move an existing config into a package (creating it, and its
       manifest entry if it needs one) and link it back

- **Demo:** `homr apply --profile linux-desktop` on the Linux box, `--profile mac` on the laptop,
  from the same repository.

## Phase 4 — TUI picker
1. [ ] the tool alone opens it: ratatui, Elm-style `update(&mut App, Msg) -> Vec<Effect>` as in revu;
       an `EffectRunner` on a worker thread runs the inbound ports
2. [ ] packages screen: a checklist (active / linked / partial / conflict / not for this system);
       space toggles, `p` picks a profile, `Enter` shows the plan, `y` applies it
3. [ ] conflicts screen: per conflict, back up / adopt / skip; the plan is shown again before applying
4. [ ] git panel: branch, ahead/behind, changed files; `r` refresh, `P` push (message box; secret
       findings shown, `--allow-secret` per file as a choice)
5. [ ] hostile-name tests on every screen (`hostile::assert_safe`, as revu)

- **Demo:** pick packages with the keyboard and watch them link.

## Phase 5 — Variants (per machine, per OS)
1. [ ] `Facts { os, host, profile }`, gathered by the app; the domain only compares
2. [ ] `name##os.macos`, `##os.linux`, `##host.<name>`, `##profile.<name>`: the most specific match
       wins and is linked under the plain name; a tie is a conflict, never a guess
3. [ ] `status` shows which variant is linked and why

- **Demo:** `kitty.conf##os.macos` and `kitty.conf##os.linux`, one repository, the right one on each.

## Phase 6 — Templates (the chezmoi part)
1. [ ] `*.tmpl` rendered (not linked) with variables: the machine's facts and a local, untracked
       `vars.toml`; a missing variable is an error that names it
2. [ ] no command execution, no includes, no environment lookups from a template
3. [ ] rendered files written 0600 and tracked in state with their hash: re-rendered when the source
       changes; `unlink` removes only unchanged ones; `status` shows local edits

- **Demo:** `.gitconfig.tmpl` with a work email on one machine, a personal one on the other.

## Phase 7 — Hooks (opt-in), polish, release
- [ ] hooks named in the manifest (`run_after_link = "scripts/setup/…"`): never run unless asked
      (`--run-hooks`), each shown in full and confirmed first; never on `refresh`
- [ ] `openat`-style walking, to close the check-then-write window (architecture §7)
- [ ] shell completions, `man` page
- [ ] release builds (prebuilt binaries for macOS and Linux, checksums), install instructions

# homr — architecture

> Keep your dotfiles in one git repository and link the ones you want into place.

A dotfiles manager for the terminal: `stow`'s linking, some of `chezmoi`'s per-machine customization,
and the git chores (clone, pull, commit, push) wrapped so a dotfiles repository is one command away on
a new machine. Rust, modular monolith, package-by-feature, hexagonal modules, after revu's design.

## 1. Big picture

```
                     ┌──────────────────────────────────────────┐
                     │  app  (library + binary `homr`)          │
                     │  ├─ bootstrap.rs   composition root (DI) │
                     │  ├─ config/        homr's own settings   │
                     │  ├─ cli.rs         driving adapter (CLI) │
                     │  ├─ commands/      one file per command  │
                     │  └─ tui/           driving adapter (TUI, │
                     │                    Phase 4)              │
                     └───────┬─────────────────────┬────────────┘
                             │ inbound ports       │
          ┌──────────────────▼────────┐  ┌─────────▼────────────────┐
          │ packages                  │  │ sync                     │
          │  domain/  manifest, plan, │  │  domain/  remote URL,    │
          │           selection       │  │           status,secrets │
          │  application/             │  │  application/            │
          │  port/                    │  │  port/                   │
          │  adapter/fs               │  │  adapter/git_cli         │
          └─────────┬─────────────────┘  └─────────┬────────────────┘
                    │                              │
             the file system                 the `git` program
          ┌───────────────────────────────────────────────────────┐
          │ kernel  (shared value objects + the text filter)      │ ← every crate
          └───────────────────────────────────────────────────────┘
```

Features are hexagons and never depend on each other. `kernel` is a library: no domain, no ports,
no I/O. Only `app` sees every feature; it wires them and runs the commands that need both (`refresh`
pulls with `sync`, then relinks with `packages`).

### Why a Cargo workspace?

Each module is its own crate, so **the compiler enforces module boundaries**. `packages` can't call
git and `sync` can't touch your home directory: neither lists the other, and neither has the other's
adapters.

### Why no async?

revu talks to GitHub over HTTP; homr reads and writes local files and runs `git`. Nothing waits on
the network but git, which runs as a child process. Ports are plain `Send + Sync` traits; the TUI
(Phase 4) runs commands on a worker thread rather than an async runtime.

## 2. Crates

```
crates/
├── app/            composition root + CLI (and later TUI): the only crate that sees every feature
├── packages/       feature: packages, the manifest, link plans, the machine's selection
├── sync/           feature: the repository's git chores
└── shared/
    └── kernel/     shared value objects; the filter for untrusted text
```

| Crate | Kind | Who may use it | Responsibility |
|---|---|---|---|
| `homr-kernel` | shared library | every crate, `domain/` included | `PackageName`, `ProfileName`, `RelPath` (a relative path that can't climb out: no `..`, no root, no empty part). Each is checked when built. `text::plain`, the filter every crate uses before printing text from the repository or from git. No I/O. |
| `homr-packages` | feature | `app` | Finding packages (implicit and declared, limited by OS) in the repository, the repository's manifest (`homr.toml`), planning and applying links (conflicts, backups, adoption), unlinking, status, and the machine's selection of active packages and profile. |
| `homr-sync` | feature | `app` | `git init` / `clone`, the `origin` remote, status (branch, ahead/behind, changes), fast-forward pull, and push (stage, scan for secrets, commit, push). |
| `homr` (app) | composition root + UI | nobody | homr's config, DI wiring, the command line, output. A library, so tests can drive it whole; the binary only reads the command line and calls it. |

## 3. Inside a feature module (hexagonal)

```
crates/<feature>/src/
├── lib.rs
├── domain/          business rules: pure data + invariants (no I/O)
├── application/     use cases: implement inbound ports, call outbound ones; no rules of their own
├── port/
│   ├── inbound/     what the feature offers, one contract per file
│   └── outbound/    what it needs from the world, one contract per file
└── adapter/
    └── <system>/    one folder per external system; one file per outbound port; private DTOs
```

Rules (as in revu):

1. `domain` depends on `kernel` and std only. No serde, no `std::fs`, no `std::process`.
2. `application` depends on `domain` + `port`. A decision (is this a conflict? may this file be
   adopted? is this a secret?) belongs in `domain`.
3. `port` holds `Send + Sync` traits over domain types; `inbound/` and `outbound/` re-export them.
4. `adapter` maps the outside world (TOML DTOs, `std::fs` metadata, `git` output) into domain types;
   DTOs never leave it.
5. Services receive dependencies through the constructor as `Arc<dyn OutboundPort>`; the CLI
   receives `Arc<dyn InboundPort>`. **No service locator, no global state.**
6. Each feature has its own error enum (`thiserror`). Only the binary uses `anyhow`.

## 4. Principles, and where they apply

| Principle / pattern | Where |
|---|---|
| **SRP** | Discovering packages, planning links and applying them are separate: `PackageSource`, `plan_link`, `TargetFs`. |
| **OCP** | Templates (Phase 6) are a new kind of placement (render instead of link), not a change to the planner's conflict rules. A libgit2 backend would be a new `GitRepository` adapter. |
| **LSP** | Any `TargetFs` (real, in-memory fake) is interchangeable; services are tested against fakes. |
| **ISP** | `BrowsePackages`, `LinkPackages`, `ManageSelection` rather than one fat "DotfilesService". |
| **DIP** | Services depend on port traits; the binary wires concrete adapters. |
| Parse, don't validate | A `LinkPlan` with conflicts can't be applied: only `LinkPlan::ready()` gives a `ReadyPlan`, and only a `ReadyPlan` reaches `TargetFs`. A `RemoteUrl` can only be built by its checks. |
| Functional core, imperative shell | The planner is a pure function of what the adapter observed (`Observed` per path); the service then applies the plan. |
| Anti-corruption layer | `app/commands/refresh.rs` is the only place `sync` and `packages` meet, through their inbound ports. |

## 5. Key domain concepts

### Repository layout

```
~/dotfiles/                 the repository (homr's config says where)
├── homr.toml               optional manifest
├── nvim/                   a package: every top-level directory
│   ├── init.lua            → ~/.config/nvim/init.lua
│   └── lua/plugins.lua     → ~/.config/nvim/lua/plugins.lua
└── zsh/                    target set to "~" in homr.toml
    └── .zshrc              → ~/.zshrc
```

- **Package (implicit):** a top-level directory whose name is a valid `PackageName` (letters, digits,
  `.`, `_`, `-`; not starting with `.` or `-`), unless the manifest ignores it. Hidden directories
  (`.git`, `.config`) are never implicit packages. All of it goes to `~/.config/<package>`.
- **Package (declared):** a `[packages.<name>]` table in the manifest. It can take its files from
  anywhere in the repository (`source`, which may be hidden, or `"."` for the root), only some of them
  (`files`), and send them anywhere in `$HOME` (`target`). A root package must list its `files`: the
  whole repository is never linked.
- **Target:** `"~"` or `"~/<relative path>"`, nothing else. An absolute path or one with `..` is
  refused when the manifest is read, so a repository can't link files outside your home.
- **OS:** a package can be limited to `os = ["linux"]` / `["macos"]`. On another system it is listed
  as *not for this system*; `link` refuses it, and a profile that names it skips it.
- **Manifest (`homr.toml`)**, all optional. A real repository (mixed layout, as many grow) reads:

  ```
  ~/dotfiles/
  ├── .zshrc  starship.toml        loose files at the root
  ├── .config/doom/                already laid out like $HOME
  ├── kitty/  yazi/                one directory per app
  ├── hypr/  waybar/               Linux only
  └── scripts/  agents/            not configs at all
  ```

  ```toml
  ignore = ["scripts", "agents"]          # top-level directories that aren't packages

  [packages.zsh]
  source = "."                            # the repository's root…
  files  = [".zshrc"]                     # …but only this
  target = "~"

  [packages.starship]
  source = "."
  files  = ["starship.toml"]
  target = "~/.config"

  [packages.doom]
  source = ".config/doom"                 # target defaults to ~/.config/doom

  [packages.kitty]
  ignore = ["*.bak"]                      # names below the package, `*` and `?` wildcards

  [packages.hypr]
  os = ["linux"]

  [packages.waybar]
  os = ["linux"]

  [profiles.mac]
  packages = ["zsh", "starship", "doom", "kitty", "yazi"]

  [profiles.linux-desktop]
  packages = ["zsh", "starship", "doom", "kitty", "yazi", "hypr", "waybar"]
  ```

  Unknown keys are refused, so a misspelt `targte` doesn't silently link into `~/.config`.
  `.git`, `.DS_Store` and `homr.toml` are never linked, and a `source` or `files` entry that names
  one (`files = [".git"]`, `source = "zsh/.git"`) is refused when the manifest is read. In any case
  (`.GIT`, `Homr.toml`): macOS disks are case-insensitive by default.
- A declared package whose `source` *is* a top-level directory takes the place of that directory's
  implicit package (`[packages.term] source = "kitty"`: no `kitty` package besides). A source deeper
  down (`[packages.nvim-lua] source = "nvim/lua"`) doesn't: `nvim` stays a package of its own. A
  declared name always wins, though: `[packages.nvim] source = "nvim/lua"` *is* the `nvim` package,
  and the `nvim/` directory as a whole is not linked.
- **Scripts are never run.** A repository's setup scripts (installing Homebrew, `chsh`, `curl … | sh`)
  are its own business: homr links files and nothing else. Opt-in hooks are a late phase, and always
  ask first, showing the command (see the roadmap).

### Linking

- **One symlink per file**, never per directory. Directories on the way are created as real
  directories. So an app that writes caches into its config directory writes into `~/.config`, not
  into your repository, and a package can be linked next to files homr doesn't manage.
  (stow "folds" whole directories; homr doesn't.)
- Links are **absolute**, to the repository's canonical path.
- **Plan, then apply.** `plan_link` sees what is at each target (`Observed`: missing, file,
  directory, a link and where it points) and decides per file:

  | At the target | Plan |
  |---|---|
  | nothing | link |
  | a link to this file (absolute, or relative that resolves here, e.g. from stow) | already linked |
  | a file, a directory, or a link elsewhere | **conflict** |
  | a parent that is a file, a special file, a link to a file, a dangling link, or a link with any hop in the repository | **conflict** (can't be resolved by a flag) |
  | a target that is, really, inside the repository or holds it, or, somehow, is outside `$HOME` | **conflict** (can't be resolved by a flag) |
  | two files at the same real place, or one file where another needs a directory (`~/.config/foo` and `~/.config/foo/bar`) | **conflict** (can't be resolved by a flag) |

  The planner works on **real paths**. Walking from `$HOME` to a target, it follows a parent that is
  a link to a directory (your own layout: a `~/.config` kept on another disk) and keeps track of
  where it really is. A link is followed only if no hop of it is in the repository: the adapter
  reports every hop as a *real* path: each destination, and the real place of every link met in
  the middle of one (the repository's directory `d` swapped for a link shows as `<repo>/d`, though
  the link reads `~/code/dotfiles/d/foo` and ends outside), its directory canonical and `..`
  resolved. The adapter walks one path part at a time to find them. The planner also reads the link's
  own text. Otherwise a repository could
  turn a file homr linked (`~/.config/foo -> <repo>/foo`) into a link to a directory anywhere, and
  choose where homr writes. Every check against the repository uses the real path: a target written
  as `~/code/dotfiles/x`, with `~/code` linked to the repository's parent, is inside it; a target
  named `projects`, with the repository at `~/projects/dotfiles`, holds it (`--backup` would move
  the repository). Two packages reaching one file through different links clash, and so does a file
  placed where another package's way goes through a link (at the link, or at one of its hops).
  `$HOME` and the repository are given to the planner canonical. `unlink` touches nothing on a way
  that linking would refuse: through a folded stow link, "the link at the target" is the
  repository's own file.
- **What gets linked.** A file with an ignored or never-linked name in *any* of its parts
  (`sub/.git/config`, `old.bak/x` with `ignore = ["*.bak"]`) is dropped when the package's files are
  placed, whatever found them. A `files` entry that the package's own `ignore` matches is refused
  when the manifest is read: neither silently wins.

- **Conflicts** stop the whole command before anything changes, and every one is listed. Two opt-in
  ways out:
  - `--backup` moves what is there aside, next to it, then links: `kitty.conf` becomes
    `kitty.conf.homr-backup` (or `.homr-backup.1`, `.2`… if that is taken). One rename, on the same
    disk and in a folder the plan has already checked, so its mode is kept, nothing is copied, and
    the backup is where you'd look for it. Nothing is ever deleted.
  - `--adopt` moves a **file** that is there into the repository, over the package's copy, then links
    (stow's `--adopt`): `git diff` shows what changed. Directories and foreign links can't be adopted.
    Across disks the file is copied (private while it is written, then its own mode) and then
    removed. If adopting fails halfway, the file goes back where it was, and a partial copy homr
    made is deleted (never a file it didn't make). A leftover `.<name>.homr-adopt` (homr stopped
    between the two renames) is never taken for a package's file, but it is listed as skipped,
    since it may be the user's only copy (beside a file named in `files` too, the file there or
    not; only a regular file counts, as adoption moves nothing else), and an adoption it blocks names it. Adoption
    replaces the package's copy: commit first, as uncommitted changes there are lost.
  - Neither touches what homr may not look at (permission denied): that is a conflict no flag
    resolves, as a parent it is a blocked way, and never taken for nothing.
- **Applying** checks every step again right before making it: a link is made with `symlink(2)` and
  a file moved with a rename that refuses an existing destination (`renameat2(RENAME_NOREPLACE)`,
  `renameatx_np(RENAME_EXCL)` on macOS), so what appeared since the plan is never overwritten, and
  what is there to move aside must still be what the plan saw. A disk without that rename stops with
  an error. Two targets that differ only in case are a conflict of the plan itself (`CaseOnly`), so
  a dry run shows it and an already-linked one counts, and a target inside another's file spelled
  in another case (`app/a/b` against `App/a`) is one too (`CaseNested`). The comparison is by lowercase only: two spellings of one accent (`é` as one
  character, or `e` and a combining accent) aren't caught yet, so on a disk that treats them as one
  name the second link stops applying partway, with nothing overwritten (#14): on a case-insensitive disk they are one file.
  It is refused on Linux too, where `Makefile` and `makefile` could both exist; there is no flag
  around it. A failure stops applying and says how many steps were made.
- **The state store is checked first.** Before anything in `$HOME` changes, the state folder is
  checked (a link refused) and its lock opened, so a store that would refuse stops the command
  before any change, not after.
- **Unlink** removes only links that point to the package's own file; anything else at the target is
  left and reported. A link is removed only if it still reads as it did when planned: one put back
  pointing elsewhere in the meantime is kept (`Changed`). Directories that become empty are removed,
  up to the package's target, never `$HOME` itself. A selected package that is no package now can
  still be unlinked and dropped. It is taken as an undeclared package: its links are looked for in
  `~/.config/<name>`, with what its folder holds if the folder is still there. The warning says why
  it is no package: the folder left (a target its old declaration gave isn't searched), the manifest
  ignores it, or a declared package takes it as its source. If any package taking it (several may
  share a source) also has the same target, the links are its own now: unlinking the old name
  leaves them and only drops the name from the selection, with a warning naming that package. `apply` gives the same reasons for a
  selected name that is no package.
- **Reports say what was left out.** `link`, `apply` and `unlink` report each package's skipped
  files (a `files` entry not in the repository, a link in it, the walk's limit) next to the
  outcome, so "applied" never hides a missed file.
- **Links of deleted files.** A file deleted from the repository (by a pull or by hand) is no longer
  among a package's files, but its link is still there, dangling. `unlink` finds such links by
  scanning below the package's target: a walk that follows no link and never enters the
  repository, bounded like the repository's walk (it warns when it stops early). Only a *dangling*
  link names a deleted file, and it is removed only if it points to `<repo>/<source>/<path>` for the
  place it sits at; other links found are left alone and not reported. Recording the links homr
  makes, with the scan kept as the fallback, is issue #10.
- **Names in the manifest match exactly.** A declared `source` or `files` entry that the repository
  has only in another case (any letters, not only ASCII) is refused, naming the real one: on a
  case-insensitive disk it would open that one anyway, and on Linux nothing. One missing
  altogether is reported as skipped. The adapter finds each part by its exact name among the
  directory's entries, never by opening the path, so a name written with the other form of an
  accent (macOS) is skipped too.
- **Refresh** (`homr refresh`): fetch and fast-forward only, link what is new, and remove the links of
  files the pull deleted (found as `unlink` finds them; the list of files before the pull is a
  cross-check).

### Selection and profiles

- The **selection** is this machine's set of active packages and its profile, kept outside the
  repository in `$XDG_STATE_HOME/homr/state.toml`. `link` adds to it, `unlink` removes from it,
  `apply` links all of it.
- A **profile** (from the manifest) is a named set of packages: `homr apply --profile work` links them
  and makes them this machine's selection.

### Later: variants and templates

- **Variants** (Phase 5): `kitty.conf##os.macos`, `##os.linux`, `##host.<name>`,
  `##profile.<name>`. The planner picks the best match per file for this machine and links it under
  the plain name. Pure domain rule over `Facts { os, host, profile }`.
- **Templates** (Phase 6): `*.tmpl` files rendered (not linked) with variables from the machine's
  facts and a local, untracked `vars.toml`. Variables only: **no command execution, no file
  includes, no environment lookups from inside a template** (chezmoi's `output` and `include` are
  deliberately left out). Rendered files are written 0600 and tracked in state so `unlink` removes
  only what homr wrote, and only if unchanged.

## 6. Git

homr runs the `git` you have (2.28 or newer), so your SSH agent, credential helper, signing and
`~/.gitconfig` work as usual. Every call is built in one place (`sync/adapter/git_cli/command.rs`).
Each starts `git -c protocol.ext.allow=never --no-replace-objects` (so the history scanned is the
history pushed: `git replace` can't show the scan a clean commit while the push sends the real one),
works on the repository by `-C <repository>` (`init` and `clone`, which make it, by its path), and
puts URLs, paths and revisions after `--end-of-options`:

| Command | git |
|---|---|
| `homr init` | `git init --initial-branch=main <path>` (and a starter `homr.toml`) |
| `homr clone <url>` | `git clone --no-recurse-submodules --origin origin <url> <path>` (whatever `clone.defaultRemoteName` says) |
| `homr remote [<url>]` | `git config --get remote.origin.url` / `git remote add|set-url origin <url>`, refused while `remote.origin.pushurl` is set |
| `homr status` | `git --no-optional-locks status --porcelain=v2 --branch -z --untracked-files=all --ignore-submodules=dirty`, and `git config --get branch.<name>.remote` for the remote the branch follows |
| `homr refresh` | status → `git fetch --prune --no-recurse-submodules origin '+refs/heads/*:refs/remotes/origin/*'` → status → `git merge --ff-only @{upstream}` |
| `homr push` | `git remote get-url --all [--push] origin` (one URL, the same for both) → `git fetch --prune --no-recurse-submodules origin '+refs/heads/*:refs/remotes/origin/*'` → status → secret scan of the changes and of the commits not yet pushed → `git --literal-pathspecs add --all --pathspec-from-file=- --pathspec-file-nul` of exactly the scanned paths that have an unstaged part → `git commit --file=- --cleanup=whitespace` → `git push --no-recurse-submodules --no-follow-tags origin HEAD:<upstream's branch>`, or `git push --no-recurse-submodules --no-follow-tags --set-upstream origin HEAD` for a first push (`HEAD:<its branch>` if the branch already follows one on `origin` that `origin`'s fetch doesn't cover, as after a single-branch clone); nothing before the first commit |

The commits a push would send are those on no `origin` branch (`git rev-list HEAD --not
--remotes=origin`). Their files come from one `git diff-tree --stdin -r -z --no-renames -m --root`
(against each parent of a merge, so what a resolution added is seen; a rename as an addition;
deletions left out), and their contents from one `git cat-file --batch`, read as it streams: only the
first 64 KiB of each file is kept, however large it is, and each is scanned as it comes, then let
go; a blob several files share is read once. Only regular files are read: a link or a submodule has
no content of its own. A blob git can't find stops the push. Submodules are never pushed (whatever
`submodule.recurse` or `push.recurseSubmodules` say): their commits aren't scanned. So homr can
publish a pointer to a submodule commit that exists only on this machine, which another machine then
can't check out: push the submodule itself with git first.

Leaving out the commits on `origin`'s branches is only sound if those references say what the push's
destination holds, so two things make sure of it. The fetch names every branch
(`+refs/heads/*:refs/remotes/origin/*`) whatever `remote.origin.fetch` covers, so its prune leaves no
reference to a branch `origin` no longer has (a narrowed fetch, `git remote set-branches`, prunes only
what it covers). And a push must go to exactly the one URL the fetch reads (`git remote get-url --all`
and `--push --all` give the same, single URL): a push URL of its own (`remote.origin.pushurl`), a
second `remote.origin.url` (a fetch reads only the first, a push goes to all) or a push-only rewrite
(`url.<base>.pushInsteadOf`) stops it before the fetch. For such a rewrite (an HTTPS `origin`
pushed over SSH, a common global setting), pointing `origin` at the address it pushes to
(`homr remote <url>`) makes the two agree. The full prune also deletes other references kept under
`refs/remotes/origin/` (pull requests mapped to `origin/pr/*`, say); a plain `git fetch` brings them
back if the remote still has them. Tags aren't pushed either (`--no-follow-tags`, whatever
`push.followTags` says): an annotated tag's message isn't scanned.

A `pre-commit` hook runs after the scan: one that stages files adds content homr never saw.

Fetch and fast-forward are two steps rather than `git pull --ff-only`, so homr checks the fresh
ahead/behind counts in between and says plainly when the branches have diverged. What needs no
network (a conflict, a detached `HEAD`, no upstream) is checked before fetching. A push fetches first
too, a first one included, so a branch behind its upstream stops before a commit is made, and so
does an unreachable remote. A first push has no upstream to compare with, though: to a remote that
already has commits (a new GitHub repository made with a README, say), git refuses it after homr has
committed. The commit is kept; merge with git, then push again. Fetching prunes: after `homr remote
<url>`, the old remote's branches don't pass for the new one's, so an upstream the new remote doesn't
have isn't on the remote (the push makes it, on the same branch, and sends what it lacks; `refresh` says
there's nothing to pull: the same as a new, empty remote's), and the old remote's history isn't taken
as already pushed: the scan covers every commit the new remote lacks. The remote a branch follows,
and its branch there, are read from the branch's settings (`branch.<name>.remote` and `.merge`),
which hold them before its first commit, after its upstream is gone, and where git shows no upstream
at all (a URL, a remote whose fetch doesn't cover the branch): any remote but `origin` blocks. `homr remote <url>` is refused while `origin` has a push URL of its own
(`remote.origin.pushurl`): `git remote set-url` would leave pushes going to the old remote. A rename only in the working tree (`.R`, after `git add -N` of the new name) is the new
file and the old one's deletion, both staged. Only the paths the scan
saw are staged, and of them only those with a part in the working tree not yet staged: what git
staged itself (`git mv`, `git rm`, `git rm --cached`) is committed as it is, and git isn't handed a
path it no longer has. A file created during the scan isn't swept in unscanned; one edited during it
can be, as `git add` reads it again. An untracked folder that is a git repository of its own (a
plugin cloned in place) blocks the push: git would commit only a link to it, and another machine
would get an empty folder. Make it a submodule, or remove its `.git`. A submodule counts as changed
only when it points at another commit: files it made itself (a plugin's `doc/tags`) are nothing to
commit here (`--ignore-submodules=dirty`).

git commands have no time limit: a remote that stops answering holds homr until git gives up.

**`origin` only.** homr fetches from and pushes to `origin`. A branch that follows another remote
blocks `refresh` and `push` with a message saying so, rather than being pointed at `origin` behind
your back. A push names `origin` and the upstream's branch there, so a local branch `laptop` that
follows `origin/main` pushes to `main`.

**Names must be UTF-8.** git gives file and branch names as bytes. One that isn't valid UTF-8 stops
the command and is named: converting it lossily could make two files one, for the scan and for
`--allow-secret`. The advice depends on where it is. In the working tree or the index: rename it
(with `git mv`, and commit that, if git tracks it). In a commit not pushed yet: rename it in that
commit, which the message names (`git commit --amend`, `git rebase -i`), since a later commit that renames it would still push
the first. In a branch name: rename the branch.

## 7. Security design

**What we protect.** Your home directory and what's in it (keys in `~/.ssh`, tokens in
`~/.config/gh`, cloud credentials), and your dotfiles repository's remote, which is often public.

**Who we don't trust.**
- **The repository's contents.** Usually your own, but it may be cloned from someone else's, or a
  pull may bring changes from another machine. File names, the manifest and symlinks inside it are
  treated as input.
- **Text from git and remotes.** A server's messages (`remote: …`) and file names reach your terminal.

**Defences.**

1. *Nothing outside `$HOME`, as the manifest says it.* Targets are `RelPath`s joined to `$HOME`: no
   absolute paths, no `..`, checked when the manifest is read (kernel). Package names can't contain a
   separator. The planner refuses a target outside `$HOME`, and one that is, really, inside the
   repository or holds it, all the same. (Your own links among the parents are followed: see 2.)
2. *Never write through a link we didn't expect.* Each directory on the way to a target is inspected
   without following links. A parent that is a link is followed only if it leads to a directory and
   no hop of it is in the repository; a link to a file, to nowhere, or through the repository is a
   conflict. So neither a folded stow link nor a file of the repository turned into a link to a
   directory can make homr write into the repository, or where the repository chooses. The checks
   against the repository are made on the real path the walk arrives at. Links are created with
   `symlink(2)`, which fails if anything appeared at the target since it was planned: no overwrite,
   ever.
3. *Never delete your data.* Conflicts stop the command by default. `--backup` renames, `--adopt`
   renames into the repository (in git's reach). `unlink` removes only a link whose target is the
   package's file, checked again right before removing.
4. *Links in the repository are not followed.* A symlink committed into a package
   (`nvim/x -> /etc/passwd` or `-> ~/.ssh/id_ed25519`) is skipped and reported; walking never follows
   one. Non-UTF-8 names, sockets and devices are skipped too.
5. *Bounded input.* `homr.toml` and homr's own config are refused past 64 KiB; walking stops at
   100,000 entries read (of every kind: folders and links count, and so do the lookups of a
   package's `files` names, all from one budget; a folder looked in is read once per package) or depth 64 per package, and so does the scan of a target for links.
6. *git can't be pointed elsewhere.*
   - Remote URLs are a `RemoteUrl`: `https://`, `ssh://`, `user@host:path`, `file:///…` or an
     absolute path. `http://` and `git://` (no encryption) are refused, as are transport helpers
     (`ext::…`, `fd::…`, `1x::…`: by git's own rule, scheme characters then `::`, so `ssh://[::1]/x`
     is fine),
     a leading `-`, a user, host or scp path starting with `-` (ssh could take it for an option), and
     **credentials inside a URL** (`https://user:token@…`, `user:pw@host:path`, or a `?`/`#` where a
     token hides: they would be stored in plain text in `.git/config` and printed). Use a credential
     helper, or ssh. A token's shape anywhere in the URL (as the user name, say) counts as
     credentials. No control or invisible characters; no space in a network address; at most
     2,048 characters. A relative local path is refused: absolute only. A scheme is kept in
     lowercase, the only case git reads (`SSH://` would send it looking for a `remote-SSH` helper).
     A password with a `/` isn't taken for a path (`me:pa/ss@host:dots`), nor for a port and a path
     (`https://me:12/34@host/…`; this also refuses the rare `https://host:8443/@me/…`).
     A refused URL is shown filtered, then redacted, whatever the reason: the part before the
     host's `@` (in scp's syntax, all up to the last `@`) and any `?`/`#` part become `***`. The URL
     isn't shown at all if an `@` comes after a `://` URL's address (a password holding `/`, `?` or
     `#`: where it ends can't be told), or if a token's shape is still left.
   - URLs and paths go after `--end-of-options`; `-c protocol.ext.allow=never` on every call.
   - git starts without the environment variables that redirect it (`GIT_DIR`, `GIT_WORK_TREE`,
     `GIT_INDEX_FILE`, `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_COUNT`, …): every `GIT_*` except an
     allowlist for authentication, identity and your own configuration files (`GIT_SSH`,
     `GIT_SSH_COMMAND`, `GIT_SSH_VARIANT`, `GIT_ASKPASS`, `GIT_TERMINAL_PROMPT`, `GIT_AUTHOR_*`,
     `GIT_COMMITTER_*`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_NOSYSTEM`). `GIT_EXEC_PATH` goes too, and so
     do `GIT_SSL_CAINFO` and `GIT_ALLOW_PROTOCOL`: a certificate file or a protocol rule set there
     belongs in git's configuration (`http.sslCAInfo`, `protocol.allow`) for homr to use it. Always
     `-C <repository>`.
   - No submodules are fetched (`--no-recurse-submodules`).
   - Commit messages go on stdin (`--file=-`), never on the command line.
7. *Secrets don't get pushed by accident.* Before `homr push` stages anything, each changed file is
   checked by name, case aside (`id_rsa`, `id_ed25519` and the other SSH keys, `*.pem`, `*.key`,
   `*.p12`, `*.pfx`, `*.jks`, `*.keystore`, `.env` and `.env.*` but not `.env.example`, `.sample`,
   `.template` or `.dist`, `.netrc`, `.git-credentials`, `.pgpass`, `.htpasswd`, `.pypirc`,
   `secring.*`, `gh/hosts.yml`, `aws/credentials`), and its first 64 KiB by content (private-key
   headers; GitHub, AWS, Slack, Anthropic and OpenAI token shapes, each starting a word). A finding
   stops the push and names the file; `--allow-secret <path>` lets one through, by its exact path.
   The commits a push would send are scanned the same way (the files each adds or changes, as the
   commit holds them): a secret committed with plain `git commit` stops the push too, and the
   finding names the commit, since deleting the file later leaves it in the history.
   The rules catch the common accident, not every secret.
8. *Untrusted text is printed through `text::plain`*: control characters (escape sequences),
   bidi controls, zero-width and tag characters are dropped from file names, package names from the
   repository, and everything git prints. git's output is captured and filtered, never passed through;
   in what git says, a URL is redacted as a refused one is, from its scheme to the next space (a quote
   or a bracket may be part of a password), and a token's shape becomes `***`;
   prompts for passwords and passphrases go to the terminal directly, as git and ssh open it themselves.
9. *State is private.* `~/.local/state/homr` is created 0700 (a link there is refused) and
   `state.toml` 0600, written to a new file and renamed into place. It is changed under a lock
   (`flock` on `state.lock`), so two homr processes can't lose each other's change. Backups keep
   their modes.

**Not defended.** Someone who can already write to your home directory (they could edit `~/.zshrc`
themselves); a race in which another process swaps a directory for a link between homr's check and
its write (the window is one syscall; `openat`-style walking would close it, and may come later).

## 8. Command line

```
homr init [--repo <path>]            create a repository and point homr at it
homr clone <url> [--repo <path>]     clone yours, point homr at it
homr remote [<url>]                  show or set origin
homr list                            packages, whether active, linked or in conflict
homr status [<pkg>…]                 each file's state, and the repository's
homr link <pkg>… [--backup|--adopt] [--dry-run]
homr unlink <pkg>… [--dry-run]
homr apply [--profile <name>] [--backup|--adopt] [--dry-run]
homr profiles                        the manifest's profiles
homr refresh  (alias: pull)          pull, then relink active packages
homr push [-m <msg>] [--allow-secret <path>]…   (alias: update)
homr                                 the TUI picker (Phase 4); prints help until then
```

Global: `--repo <path>` (else `repo` in `~/.config/homr/config.toml`, else `~/dotfiles`).

- **Folders.** `config.toml` is in `$XDG_CONFIG_HOME/homr`, else `~/.config/homr`; `state.toml` in
  `$XDG_STATE_HOME/homr`, else `~/.local/state/homr`. On macOS too, never `~/Library`. An XDG
  variable that is empty or relative is ignored, as the spec says. `$HOME` must be set and absolute.
- **`config.toml`.** One key for now, `repo`: an absolute path, `~`, or one starting with `~/`. A relative
  one is refused (relative to what?), and so is an unknown key, a file past 64 KiB, or one that isn't
  UTF-8. `--repo` may be relative: to the working directory.
- **`init` and `clone`** point homr at the repository they make. With no `config.toml` (and a
  repository other than `~/dotfiles`), one is written naming it by its real path (`..` resolved,
  links followed), as `repo = "~/…"` below `$HOME`. One that is there
  is never rewritten: homr prints the line to put in it. `init` writes a starter `homr.toml`, all
  comments, unless the repository has one.
- **`status`** ends with the repository's state when no package is named: the branch, `origin`, how
  the branch stands against what it follows (as of the last fetch: `status` doesn't fetch), and the
  changes a push would commit (named up to 20). Counts are shown only when they mean something: a
  detached `HEAD`, no commit yet, no upstream, a branch that follows a remote other than `origin`
  (shown redacted) and an upstream that isn't on the remote are said instead. `homr push` is offered
  only when a push could go ahead; a branch behind is pointed to `git pull --ff-only` until `homr
  refresh` exists. A remote that can't be read is a warning, not "no remote". git failing doesn't fail
  `status`: the packages' part stands, with a warning.
- **`push`** says what it committed and that it pushed, or "Nothing to push" ("yet", before the first
  commit). A finding stops it with exit 1: each file and each kind of secret it holds (one
  `--allow-secret` covers them all, so none may hide behind another), with every commit not pushed
  yet that holds it, then how to take it out or let it through. A file let through with
  `--allow-secret`, and an `--allow-secret` that matched nothing, are warnings. A URL is taken as
  text and checked by homr, so a refused one is shown redacted (clap would quote it whole).
- **Exit status.** 0 when done; 1 on an error, or when a plan has conflicts (then nothing changed, a
  dry run included, so a script can ask "would this work?"); 2 for a command line homr can't read.
  An error can come after a change (`PartlyApplied` says how far it got). A closed pipe (`homr list |
  head -1`) stops a report quietly and keeps the code. Any other failure to print is said on stderr:
  `list`, `status`, `profiles` and `remote` (showing it) then exit 1, since their report is their
  result; `link`, `unlink`
  and `apply` keep their code, since their changes were made. Warnings still reach stderr after
  stdout fails.
- **Output.** Results to stdout, warnings and errors to stderr (`homr: warning: …`,
  `homr: error: …`, one line with its causes, each said once). Paths below `$HOME` print as `~/…`.
  Every line is filtered through `text::plain` in one place, whatever it holds, clap's messages
  included (they quote what was
  typed). A parser's error says where (`line 2, column 1: unknown field`) instead of quoting the
  file. The CLI is parsed with clap (derive; no colour or terminal detection).

## 9. Testing

- Domain: the planner, manifest rules, `RemoteUrl`, the secret scanner, selection — pure unit tests.
- Services: against in-memory fakes of their ports.
- Adapters: `adapter/fs` against a `tempfile` directory standing in for `$HOME` and the repository;
  `adapter/git_cli` against real `git` with a local bare repository as `origin` (no network), with
  `-c` overrides for identity, signing and hooks so a developer's global config doesn't leak in.
- App: the `homr` binary run with `HOME`, `XDG_CONFIG_HOME` and `XDG_STATE_HOME` pointing into a
  temporary directory.

## 10. Platforms

macOS and Linux. Windows symlinks need Developer Mode or admin rights; it is not supported yet
(`TargetFs` returns `Unsupported`), and would arrive as a copy-based adapter.

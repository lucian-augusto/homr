# homr

> Keep your dotfiles in one git repository and link the ones you want into place.

**Status: planning.** Nothing is usable yet. The design is in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and the phased plan in [docs/ROADMAP.md](docs/ROADMAP.md).

homr is a dotfiles manager for the terminal, written in Rust:

- **Linking, as `stow` does.** Each package (a directory in your repository, or files you name in
  `homr.toml`) is linked file by file into `~/.config/<package>` or wherever in `$HOME` you say.
  homr never overwrites anything: conflicts stop it, unless you ask for a backup or to adopt the file.
- **Per-machine choices, like `chezmoi`.** Pick which packages this machine uses, save sets of them
  as profiles, limit packages to macOS or Linux; later, per-machine variants and templates.
- **Git, wrapped.** `homr clone`, `homr refresh` (pull and relink), `homr push` (commit and push, after
  a scan for secrets), using your own `git`, keys and credential helpers.
- **A TUI** to tick packages on and off (planned).

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option.

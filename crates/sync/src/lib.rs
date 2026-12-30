//! Sync: the dotfiles repository's git chores (init, clone, the `origin`
//! remote, status, fast-forward pull, push) and the scan for secrets before
//! a push. A feature module (hexagon); see `docs/ARCHITECTURE.md` §3 and §6.
//!
//! - [`domain`]: remote URLs, commit messages, the repository's status and
//!   the secret scanner (no I/O)

pub mod domain;

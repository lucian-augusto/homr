//! Packages: the repository's manifest, linking files into `$HOME`, and the
//! machine's selection of what is active. A feature module (hexagon); see
//! `docs/ARCHITECTURE.md` §3.
//!
//! - [`domain`]: the manifest, link plans, the selection (no I/O)
//! - [`application`]: the service behind the inbound ports
//! - [`port`]: what the feature offers the UI (`inbound`) and what it needs
//!   from the outside world (`outbound`)
//! - [`adapter`]: implementations of the outbound ports

pub mod adapter;
pub mod application;
pub mod domain;
pub mod port;

//! Packages: the repository's manifest, linking files into `$HOME`, and the
//! machine's selection of what is active. A feature module (hexagon); see
//! `docs/ARCHITECTURE.md` §3. Phase 1 builds it step by step: the domain's
//! manifest rules first.

pub mod domain;

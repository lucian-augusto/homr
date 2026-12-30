//! Use cases: the service implements the inbound port by orchestrating the
//! domain and the outbound port. The rules stay in the domain.

mod service;

pub use service::SyncService;

//! Use cases: the service implements the inbound ports by orchestrating the
//! domain and the outbound ports. The rules stay in the domain.

mod service;

pub use service::PackagesService;
